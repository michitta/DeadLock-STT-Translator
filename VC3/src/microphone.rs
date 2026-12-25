use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{cell::UnsafeCell, mem, ptr};
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator},
        System::Com::{
            CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
            STGM_READ,
            StructuredStorage::{PropVariantClear, PropVariantToString},
        },
    },
    core::PCWSTR,
};
use windows_sys::Win32::Media::Audio::{
    HWAVEIN, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WAVEINCAPSW, WHDR_DONE, waveInAddBuffer,
    waveInClose, waveInGetDevCapsW, waveInGetID, waveInGetNumDevs, waveInMessage, waveInOpen,
    waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader,
};
use windows_sys::Win32::Media::Multimedia::{
    DRV_QUERYFUNCTIONINSTANCEID, DRV_QUERYFUNCTIONINSTANCEIDSIZE,
};

const SAMPLE_RATE: usize = 16000;
pub const FRAME_MS: usize = 20;
pub const FRAME_SAMPLES: usize = SAMPLE_RATE * FRAME_MS / 1000;
pub type Frame = [i16; FRAME_SAMPLES];
const FRAME_BYTES: u32 = size_of::<Frame>() as u32;
const HEADER_BYTES: u32 = size_of::<WAVEHDR>() as u32;
const BUFFER_COUNT: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub id: String,
    pub name: String,
}

// WinMM indexes change when devices are reconnected. Resolve by endpoint ID, never by display name.
fn endpoint(index: u32) -> Option<String> {
    let device = index as usize as HWAVEIN;
    let mut bytes = 0u32;
    unsafe {
        if waveInMessage(
            device,
            DRV_QUERYFUNCTIONINSTANCEIDSIZE,
            (&raw mut bytes) as usize,
            0,
        ) != 0
            || !(4..=65536).contains(&bytes)
            || !bytes.is_multiple_of(2)
        {
            return None;
        }
        let mut buffer = vec![0u16; bytes as usize / 2];
        if waveInMessage(
            device,
            DRV_QUERYFUNCTIONINSTANCEID,
            buffer.as_mut_ptr() as usize,
            bytes as usize,
        ) != 0
        {
            return None;
        }
        wide(&buffer)
    }
}

fn wide(text: &[u16]) -> Option<String> {
    let end = text.iter().position(|&v| v == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&text[..end]))
}

fn friendly_name(enumerator: &IMMDeviceEnumerator, id: &str) -> Option<String> {
    let id: Vec<_> = id.encode_utf16().chain([0]).collect();
    unsafe {
        let device = enumerator.GetDevice(PCWSTR(id.as_ptr())).ok()?;
        let props = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut value = props.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let mut name = [0; 512];
        let result = PropVariantToString(&value, &mut name);
        let _ = PropVariantClear(&mut value);
        result.ok()?;
        wide(&name)
    }
}

fn short_name(index: u32) -> Option<String> {
    let mut caps = WAVEINCAPSW::default();
    if unsafe { waveInGetDevCapsW(index as usize, &mut caps, size_of::<WAVEINCAPSW>() as u32) } != 0
    {
        return None;
    }
    let name = caps.szPname;
    wide(&name)
}

pub fn inputs() -> Vec<Input> {
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let enumerator: Option<IMMDeviceEnumerator> =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
    let mut list = Vec::new();
    for index in 0..unsafe { waveInGetNumDevs() } {
        let Some(id) = endpoint(index) else { continue };
        let name = enumerator
            .as_ref()
            .and_then(|e| friendly_name(e, &id))
            .or_else(|| short_name(index))
            .unwrap_or_else(|| format!("Микрофон {}", index + 1));
        list.push(Input { id, name });
    }
    drop(enumerator);
    if initialized {
        unsafe { CoUninitialize() }
    }
    list.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    for i in (0..list.len()).rev() {
        let count = list[..i].iter().filter(|d| d.name == list[i].name).count();
        if count > 0 {
            list[i].name.push_str(&format!(" ({})", count + 1));
        }
    }
    list
}

fn resolve(
    input: Option<&Input>,
    count: u32,
    query: impl Fn(u32) -> Option<String>,
) -> Result<u32> {
    let Some(input) = input else {
        return Ok(WAVE_MAPPER);
    };
    (0..count)
        .find(|&index| query(index).as_deref() == Some(&input.id))
        .context("Выбранный микрофон недоступен. Подключите его или выберите другой.")
}

#[repr(C, align(8))]
struct Buffer {
    header: WAVEHDR,
    samples: Frame,
}

pub struct Microphone {
    device: HWAVEIN,
    buffers: Box<[UnsafeCell<Buffer>]>,
    prepared: usize,
    next: usize,
}

fn check(status: u32) -> Result<()> {
    ensure!(
        status == 0,
        "Проверьте выбранный микрофон и доступ к нему в Windows ({status})."
    );
    Ok(())
}

impl Microphone {
    pub fn open(input: Option<&Input>) -> Result<Self> {
        let index = resolve(input, unsafe { waveInGetNumDevs() }, endpoint)?;
        let format = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 1,
            nSamplesPerSec: SAMPLE_RATE as u32,
            nAvgBytesPerSec: SAMPLE_RATE as u32 * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let buffers = (0..BUFFER_COUNT)
            .map(|_| {
                UnsafeCell::new(Buffer {
                    header: WAVEHDR::default(),
                    samples: [0; FRAME_SAMPLES],
                })
            })
            .collect();
        let mut device = ptr::null_mut();
        check(unsafe { waveInOpen(&mut device, index, &format, 0, 0, 0) })?;
        let mut mic = Self {
            device,
            buffers,
            prepared: 0,
            next: 0,
        };
        if let Some(selected) = input {
            let mut actual = 0;
            check(unsafe { waveInGetID(device, &raw mut actual) })?;
            ensure!(
                endpoint(actual).as_ref() == Some(&selected.id),
                "Список микрофонов изменился. Выберите микрофон заново."
            );
        }
        for buffer in &mic.buffers {
            let slot = buffer.get();
            unsafe {
                let header = &raw mut (*slot).header;
                (*header).lpData = (&raw mut (*slot).samples).cast();
                (*header).dwBufferLength = FRAME_BYTES;
                check(waveInPrepareHeader(device, header, HEADER_BYTES))?;
                mic.prepared += 1;
                check(waveInAddBuffer(device, header, HEADER_BYTES))?;
            }
        }
        check(unsafe { waveInStart(device) })?;
        Ok(mic)
    }

    pub fn read(&mut self) -> Result<Option<Frame>> {
        let slot = self.buffers[self.next].get();
        unsafe {
            let header = &raw mut (*slot).header;
            let flags = ptr::read_volatile(&raw const (*header).dwFlags);
            if flags & WHDR_DONE == 0 {
                return Ok(None);
            }
            ensure!(
                (*header).dwBytesRecorded == FRAME_BYTES,
                "Микрофон отключён. Проверьте устройство."
            );
            let frame = (*slot).samples;
            check(waveInAddBuffer(self.device, header, HEADER_BYTES))?;
            self.next = (self.next + 1) % self.buffers.len();
            Ok(Some(frame))
        }
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        let mut pending = false;
        unsafe {
            waveInReset(self.device);
            for slot in &self.buffers[..self.prepared] {
                let header = &raw mut (*slot.get()).header;
                pending |= waveInUnprepareHeader(self.device, header, HEADER_BYTES) != 0;
            }
            waveInClose(self.device);
        }
        if pending {
            mem::forget(mem::take(&mut self.buffers));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follows_endpoint_not_position_or_name() -> Result<()> {
        let selected = Input {
            id: "usb".into(),
            name: "Микрофон".into(),
        };
        for (ids, expected) in [(["usb", "builtin"], 0), (["builtin", "usb"], 1)] {
            assert_eq!(
                resolve(Some(&selected), 2, |i| Some(ids[i as usize].into()))?,
                expected
            );
        }
        assert!(resolve(Some(&selected), 1, |_| Some("builtin".into())).is_err());
        assert_eq!(resolve(None, 0, |_| unreachable!())?, WAVE_MAPPER);
        Ok(())
    }

    #[test]
    fn enumerate_without_starting_capture() {
        let devices = inputs();
        for input in &devices {
            assert!(!input.name.is_empty());
            assert!(!input.id.is_empty());
        }
        eprintln!("Windows input count: {}", devices.len());
    }
}
