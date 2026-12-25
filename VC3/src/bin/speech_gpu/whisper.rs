use anyhow::{Context, Result, ensure};
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32};
use libloading::{Library, Symbol};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};

#[repr(C)]
struct ContextParams {
    use_gpu: bool,
    flash_attn: bool,
    gpu_device: c_int,
    dtw_token_timestamps: bool,
    dtw_aheads_preset: c_int,
    dtw_n_top: c_int,
    dtw_n_heads: usize,
    dtw_heads: *const c_void,
    dtw_mem_size: usize,
}

#[repr(C)]
struct VadContextParams {
    n_threads: c_int,
    use_gpu: bool,
    gpu_device: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VadParams {
    threshold: f32,
    min_speech_duration_ms: c_int,
    min_silence_duration_ms: c_int,
    max_speech_duration_s: f32,
    speech_pad_ms: c_int,
    samples_overlap: f32,
}

type Handle = *mut c_void;
type LogCallback = unsafe extern "C" fn(c_int, *const c_char, Handle);
type ProgressCallback = unsafe extern "C" fn(Handle, Handle, c_int, Handle);
type EncoderCallback = unsafe extern "C" fn(Handle, Handle, Handle) -> bool;
type AbortCallback = unsafe extern "C" fn(Handle) -> bool;
type LogitsCallback = unsafe extern "C" fn(Handle, Handle, *const c_void, c_int, *mut f32, Handle);

#[repr(C)]
#[derive(Clone, Copy)]
struct FullParams {
    strategy: c_int,
    n_threads: c_int,
    n_max_text_ctx: c_int,
    offset_ms: c_int,
    duration_ms: c_int,
    translate: bool,
    no_context: bool,
    no_timestamps: bool,
    single_segment: bool,
    print_special: bool,
    print_progress: bool,
    print_realtime: bool,
    print_timestamps: bool,
    token_timestamps: bool,
    thold_pt: f32,
    thold_ptsum: f32,
    max_len: c_int,
    split_on_word: bool,
    max_tokens: c_int,
    debug_mode: bool,
    audio_ctx: c_int,
    tdrz_enable: bool,
    suppress_regex: *const c_char,
    initial_prompt: *const c_char,
    carry_initial_prompt: bool,
    prompt_tokens: *const i32,
    prompt_n_tokens: c_int,
    language: *const c_char,
    detect_language: bool,
    suppress_blank: bool,
    suppress_nst: bool,
    temperature: f32,
    max_initial_ts: f32,
    length_penalty: f32,
    temperature_inc: f32,
    entropy_thold: f32,
    logprob_thold: f32,
    no_speech_thold: f32,
    best_of: c_int,
    beam_size: c_int,
    patience: f32,
    new_segment_callback: Option<ProgressCallback>,
    new_segment_callback_user_data: Handle,
    progress_callback: Option<ProgressCallback>,
    progress_callback_user_data: Handle,
    encoder_begin_callback: Option<EncoderCallback>,
    encoder_begin_callback_user_data: Handle,
    abort_callback: Option<AbortCallback>,
    abort_callback_user_data: Handle,
    logits_filter_callback: Option<LogitsCallback>,
    logits_filter_callback_user_data: Handle,
    grammar_rules: *const *const c_void,
    n_grammar_rules: usize,
    i_start_rule: usize,
    grammar_penalty: f32,
    vad: bool,
    vad_model_path: *const c_char,
    vad_params: VadParams,
}

const _: () = {
    assert!(size_of::<ContextParams>() == 48);
    assert!(size_of::<VadContextParams>() == 12);
    assert!(size_of::<FullParams>() == 304);
    assert!(offset_of!(FullParams, translate) == 20);
    assert!(offset_of!(FullParams, max_tokens) == 48);
    assert!(offset_of!(FullParams, audio_ctx) == 56);
    assert!(offset_of!(FullParams, initial_prompt) == 72);
    assert!(offset_of!(FullParams, language) == 104);
    assert!(offset_of!(FullParams, suppress_nst) == 114);
    assert!(offset_of!(FullParams, temperature_inc) == 128);
    assert!(offset_of!(FullParams, best_of) == 144);
    assert!(offset_of!(FullParams, beam_size) == 148);
};

static USING_VULKAN: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn on_log(_level: c_int, text: *const c_char, _user_data: Handle) {
    if !text.is_null()
        && unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .contains("whisper_backend_init_gpu: using Vulkan")
    {
        USING_VULKAN.store(true, Ordering::Relaxed);
    }
}

pub struct Runtime(Library);

impl Runtime {
    pub fn load(directory: &Path) -> Result<Self> {
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        unsafe {
            let library: Library = libloading::os::windows::Library::load_with_flags(
                directory.join("whisper.dll"),
                flags,
            )?
            .into();
            let version: Symbol<unsafe extern "C" fn() -> *const c_char> =
                library.get(b"whisper_version")?;
            let version = version();
            ensure!(
                !version.is_null() && CStr::from_ptr(version) == c"1.8.5",
                "version"
            );
            let set_log: Symbol<unsafe extern "C" fn(LogCallback, Handle)> =
                library.get(b"whisper_log_set")?;
            set_log(on_log, ptr::null_mut());
            Ok(Self(library))
        }
    }

    pub fn vad(&self) -> Result<Vad<'_>> {
        let params = VadContextParams {
            n_threads: 2,
            use_gpu: false,
            gpu_device: 0,
        };
        unsafe {
            let init: Symbol<unsafe extern "C" fn(*const c_char, VadContextParams) -> Handle> =
                self.0.get(b"whisper_vad_init_from_file_with_params")?;
            Ok(Vad {
                detect: self.0.get(b"whisper_vad_detect_speech")?,
                probability_count: self.0.get(b"whisper_vad_n_probs")?,
                probabilities: self.0.get(b"whisper_vad_probs")?,
                free: self.0.get(b"whisper_vad_free")?,
                context: NonNull::new(init(c"silero-vad.bin".as_ptr(), params))
                    .context("VAD model not loaded")?,
            })
        }
    }

    fn parameters(&self, beam: bool) -> Result<FullParams> {
        let mut params = unsafe {
            let defaults: Symbol<unsafe extern "C" fn(c_int) -> FullParams> =
                self.0.get(b"whisper_full_default_params")?;
            defaults(c_int::from(beam))
        };
        let candidates = if beam {
            &mut params.beam_size
        } else {
            &mut params.best_of
        };
        ensure!(
            *candidates == 5
                && !params.language.is_null()
                && unsafe { CStr::from_ptr(params.language) } == c"en",
            "ABI"
        );
        *candidates = if beam { 3 } else { 1 };
        params.n_threads = 3;
        params.n_max_text_ctx = 96;
        params.no_context = true;
        params.no_timestamps = true;
        params.single_segment = true;
        params.print_special = false;
        params.print_progress = false;
        params.print_realtime = false;
        params.print_timestamps = false;
        params.max_tokens = 40;
        params.audio_ctx = 0;
        params.language = c"ru".as_ptr();
        params.suppress_nst = true;
        params.temperature_inc = 0.0;
        Ok(params)
    }

    pub fn recognizer(&self, model: &CStr, beam: bool) -> Result<Recognizer<'_>> {
        let params = self.parameters(beam)?;
        let recognizer = unsafe {
            let defaults: Symbol<unsafe extern "C" fn() -> ContextParams> =
                self.0.get(b"whisper_context_default_params")?;
            let options = ContextParams {
                use_gpu: true,
                flash_attn: true,
                ..defaults()
            };
            let init: Symbol<unsafe extern "C" fn(*const c_char, ContextParams) -> Handle> =
                self.0.get(b"whisper_init_from_file_with_params")?;
            USING_VULKAN.store(false, Ordering::Relaxed);
            Recognizer {
                params,
                full: self.0.get(b"whisper_full")?,
                segment_count: self.0.get(b"whisper_full_n_segments")?,
                segment_text: self.0.get(b"whisper_full_get_segment_text")?,
                free: self.0.get(b"whisper_free")?,
                context: NonNull::new(init(model.as_ptr(), options)).context("Vulkan init")?,
            }
        };
        ensure!(USING_VULKAN.load(Ordering::Relaxed), "Vulkan init");
        Ok(recognizer)
    }
}

pub struct Vad<'library> {
    detect: Symbol<'library, unsafe extern "C" fn(Handle, *const f32, c_int) -> bool>,
    probability_count: Symbol<'library, unsafe extern "C" fn(Handle) -> c_int>,
    probabilities: Symbol<'library, unsafe extern "C" fn(Handle) -> *mut f32>,
    free: Symbol<'library, unsafe extern "C" fn(Handle)>,
    context: NonNull<c_void>,
}

impl Drop for Vad<'_> {
    fn drop(&mut self) {
        unsafe { (self.free)(self.context.as_ptr()) }
    }
}

impl Vad<'_> {
    pub fn has_voice(&mut self, audio: &[f32]) -> Result<bool> {
        let length = c_int::try_from(audio.len())?;
        let context = self.context.as_ptr();
        unsafe {
            ensure!(
                (self.detect)(context, audio.as_ptr(), length),
                "VAD inference"
            );
            let count = (self.probability_count)(context);
            let scores = (self.probabilities)(context);
            ensure!(count > 0 && !scores.is_null(), "VAD probabilities");
            Ok(voice_detected(std::slice::from_raw_parts(
                scores,
                count as usize,
            )))
        }
    }
}

fn voice_detected(scores: &[f32]) -> bool {
    scores
        .windows(6)
        .any(|window| window.iter().all(|&score| score >= 0.62))
}

pub struct Recognizer<'library> {
    params: FullParams,
    full: Symbol<'library, unsafe extern "C" fn(Handle, FullParams, *const f32, c_int) -> c_int>,
    segment_count: Symbol<'library, unsafe extern "C" fn(Handle) -> c_int>,
    segment_text: Symbol<'library, unsafe extern "C" fn(Handle, c_int) -> *const c_char>,
    free: Symbol<'library, unsafe extern "C" fn(Handle)>,
    context: NonNull<c_void>,
}

impl Drop for Recognizer<'_> {
    fn drop(&mut self) {
        unsafe { (self.free)(self.context.as_ptr()) }
    }
}

impl Recognizer<'_> {
    pub fn infer(&mut self, audio: &[f32], translate: bool, prompt: &CStr) -> Result<String> {
        let params = FullParams {
            translate,
            initial_prompt: prompt.as_ptr(),
            ..self.params
        };
        let context = self.context.as_ptr();
        let length = c_int::try_from(audio.len())?;
        let mut text = String::new();
        unsafe {
            ensure!(
                (self.full)(context, params, audio.as_ptr(), length) == 0,
                "inference"
            );
            for index in 0..(self.segment_count)(context) {
                let segment = (self.segment_text)(context, index);
                if !segment.is_null() {
                    text.push_str(&CStr::from_ptr(segment).to_string_lossy());
                }
            }
        }
        Ok(text.trim().replace(['\n', '\r'], " "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_six_uninterrupted_confident_frames() {
        assert!(!voice_detected(&[1.0; 5]));
        assert!(voice_detected(&[0.62; 6]));
        let mut scores = [1.0; 11];
        scores[5] = 0.619;
        assert!(!voice_detected(&scores));
        assert!(voice_detected(&[0.0, 0.62, 0.64, 0.7, 0.9, 0.85, 0.99]));
    }
}
