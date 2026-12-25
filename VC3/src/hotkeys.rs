use anyhow::{Result, bail, ensure};
use std::{path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
            VK_END, VK_F1, VK_HOME, VK_INSERT, VK_NUMPAD0, VK_PAUSE,
        },
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY,
        },
    },
};

const FIRST_ID: i32 = 612;

pub fn game_in_foreground() -> bool {
    let mut process_id = 0;
    let mut path = [0_u16; 1024];
    let mut length = path.len() as u32;
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut process_id);
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id);
        if handle.is_null() {
            return false;
        }
        let success = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length);
        CloseHandle(handle);
        if success == 0 {
            return false;
        }
    }
    Path::new(&String::from_utf16_lossy(&path[..length as usize]))
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("deadlock.exe"))
}

pub struct Binding {
    pub name: String,
    modifiers: u32,
    code: u32,
}

impl Binding {
    pub fn parse(value: &str) -> Result<Self> {
        let text = value.to_ascii_uppercase();
        let mut parts = text.split('+').map(str::trim);
        let mut key = parts.next_back().unwrap_or_default();
        let mut modifiers = 0;
        for part in parts {
            let flag = match part {
                "CTRL" => MOD_CONTROL,
                "ALT" => MOD_ALT,
                "SHIFT" => MOD_SHIFT,
                _ => bail!("Используйте Ctrl, Alt или Shift."),
            };
            ensure!(modifiers & flag == 0, "Повтор сочетания: {part}.");
            modifiers |= flag;
        }
        ensure!(
            key != "F4" || modifiers & MOD_ALT == 0,
            "Alt+F4 закрывает окно. Выберите другую клавишу."
        );
        if matches!(key.as_bytes(), [b'D', b'0'..=b'9']) {
            key = &key[1..];
        }
        let code = match key {
            "HOME" => VK_HOME,
            "END" => VK_END,
            "INSERT" => VK_INSERT,
            "PAUSE" => VK_PAUSE,
            "F10" => VK_F1 + 9,
            "F11" => VK_F1 + 10,
            _ => match key.as_bytes() {
                [b'F', digit @ b'1'..=b'9'] => VK_F1 + u16::from(digit - b'1'),
                [b'N', b'U', b'M', b'P', b'A', b'D', digit @ b'0'..=b'9'] => {
                    VK_NUMPAD0 + u16::from(digit - b'0')
                }
                [letter] if modifiers != 0 && letter.is_ascii_alphanumeric() => u16::from(*letter),
                _ => bail!("Нужна F1–F11 или сочетание, например Ctrl+G."),
            },
        };
        let mut name = String::new();
        for (flag, prefix) in [
            (MOD_CONTROL, "Ctrl+"),
            (MOD_ALT, "Alt+"),
            (MOD_SHIFT, "Shift+"),
        ] {
            if modifiers & flag != 0 {
                name.push_str(prefix);
            }
        }
        name.push_str(key);
        Ok(Self {
            name,
            modifiers,
            code: code.into(),
        })
    }
}

pub struct Hotkeys {
    registered: i32,
}

impl Hotkeys {
    pub fn register(bindings: &[String; 4]) -> Result<Self> {
        let mut keys = Self { registered: 0 };
        for value in bindings {
            let key = Binding::parse(value)?;
            let success = unsafe {
                RegisterHotKey(
                    null_mut(),
                    FIRST_ID + keys.registered,
                    key.modifiers | MOD_NOREPEAT,
                    key.code,
                )
            };
            ensure!(
                success != 0,
                "{} занята другой программой. Измените назначение.",
                key.name
            );
            keys.registered += 1;
        }
        Ok(keys)
    }

    pub fn read(&self) -> Option<usize> {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }
            != 0
        {
            let index = message.wParam as i32 - FIRST_ID;
            if (0..self.registered).contains(&index) {
                return Some(index as usize);
            }
        }
        None
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        for index in 0..self.registered {
            unsafe { UnregisterHotKey(null_mut(), FIRST_ID + index) };
        }
        while self.read().is_some() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_legacy_shortcuts() -> Result<()> {
        assert_eq!(
            Binding::parse(" shift + ctrl + alt + g ")?.name,
            "Ctrl+Alt+Shift+G"
        );
        assert_eq!(Binding::parse("Alt+D5")?.name, "Alt+5");
        assert_eq!(Binding::parse("NumPad9")?.code, u32::from(VK_NUMPAD0 + 9));
        assert_eq!(Binding::parse("F11")?.code, u32::from(VK_F1 + 10));
        Ok(())
    }

    #[test]
    fn rejects_reserved_or_ambiguous_shortcuts() {
        for value in [
            "F12",
            "ALT+F4",
            "Ctrl+Alt+F4",
            "G",
            "5",
            "Ctrl+Ctrl+G",
            "F01",
            "Ctrl+",
            "Win+G",
        ] {
            assert!(Binding::parse(value).is_err(), "{value}");
        }
    }
}
