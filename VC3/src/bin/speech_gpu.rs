#[path = "speech_gpu/lexicon.rs"]
mod lexicon;
#[path = "../speech_protocol.rs"]
mod speech_protocol;
#[path = "speech_gpu/whisper.rs"]
mod whisper;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use lexicon::{Lexicon, correct_hero, normalize};
use speech_protocol::{READY, TEXT_PREFIX, TRANSCRIBE_PREFIX};
use std::ffi::{CStr, CString, OsString};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::process::ExitCode;
use std::{env, fs};
use whisper::Runtime;

const MIN_SAMPLES: usize = 19_200;
const MAX_LINE: usize = 1_800_000;
const GLOSSARY: &CStr = c"Deadlock, lane, mid, push, gank, flank, ult, cooldown, heal, farm, deny, souls, Rejuvenator, Mid Boss, urn, Walker, Guardian, Patron, parry, buyback.";
const RUSSIAN_PROMPT: &CStr =
    c"Дрём, Дрёма, Дрёму, мид, ульта, Дедлок. Они на линии. Враг слева. Справа двое.";

fn samples(pcm: &[u8]) -> Vec<f32> {
    let mut audio = vec![0.0; MIN_SAMPLES.max(pcm.len() / 2)];
    for (sample, &bytes) in audio.iter_mut().zip(pcm.as_chunks::<2>().0) {
        *sample = f32::from(i16::from_le_bytes(bytes)) / 32768.0;
    }
    audio
}

fn localized(
    lexicon: &Lexicon<'_>,
    sample_count: usize,
    translate: bool,
    mut infer: impl FnMut(bool, &CStr) -> Result<String>,
) -> Result<String> {
    let transcript = infer(false, RUSSIAN_PROMPT)?;
    if !translate {
        return Ok(transcript);
    }
    let russian = normalize(&transcript);
    if let Some(callout) = lexicon.callout(&russian) {
        return Ok(callout);
    }
    let hint = lexicon.hint(&russian);
    let english = if hint.is_empty() {
        infer(true, GLOSSARY)?
    } else {
        let prompt = CString::new(format!("Deadlock, lane, mid, push, ult, souls, {hint}."))?;
        infer(true, &prompt)?
    };
    Ok(correct_hero(english, &russian, sample_count))
}

fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    mut process: impl FnMut(&[f32], bool) -> Result<String>,
) -> Result<()> {
    write!(output, "{READY}\r\n")?;
    output.flush()?;
    let mut line = Vec::new();
    loop {
        line.clear();
        if input
            .by_ref()
            .take((MAX_LINE + TRANSCRIBE_PREFIX.len() + 2) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line == b"QUIT" {
            break;
        }
        let translate = !line.starts_with(TRANSCRIBE_PREFIX.as_bytes());
        if !translate {
            line.drain(..TRANSCRIBE_PREFIX.len());
        }
        ensure!(line.len() <= MAX_LINE, "length");
        line.retain(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'));
        let pcm = STANDARD.decode(&line)?;
        ensure!(!pcm.is_empty() && pcm.len().is_multiple_of(2), "PCM length");
        let text = process(&samples(&pcm), translate)?;
        write!(output, "{TEXT_PREFIX}{text}\r\n")?;
        output.flush()?;
    }
    Ok(())
}

fn model_name(args: &[OsString]) -> Result<&'static CStr> {
    match args.first().map(|name| name.to_str()) {
        None | Some(Some("ggml-small-q5_1.bin")) => Ok(c"ggml-small-q5_1.bin"),
        Some(Some("ggml-large-v3-q5_0.bin")) => Ok(c"ggml-large-v3-q5_0.bin"),
        _ => bail!("model"),
    }
}

fn run() -> Result<()> {
    let executable = env::current_exe()?;
    let directory = executable.parent().context("executable directory")?;
    env::set_current_dir(directory)?;
    let args: Vec<_> = env::args_os().skip(1).collect();
    let command = args.first().and_then(|arg| arg.to_str());
    let data = fs::read_to_string("deadlock-ru.tsv").context("deadlock-ru.tsv")?;
    let lexicon = Lexicon::parse(&data);
    let mut output = io::stdout().lock();
    if command == Some("--lex-check") {
        let rows = fs::read_to_string(args.get(1).context("--lex-check requires a path")?)?;
        for row in rows.trim_start_matches('\u{feff}').lines() {
            let russian = normalize(row);
            let text = lexicon
                .callout(&russian)
                .unwrap_or_else(|| format!("~{}", lexicon.hint(&russian)));
            write!(output, "{text}\r\n")?;
        }
        return Ok(());
    }
    let runtime = Runtime::load(directory)?;
    let mut vad = runtime.vad()?;
    if command == Some("--vad-check") {
        for path in &args[1..] {
            let name = Path::new(path)
                .file_name()
                .context("PCM file name")?
                .to_string_lossy();
            let voice = vad.has_voice(&samples(&fs::read(path)?))?;
            let status = if voice { "VOICE" } else { "REJECT" };
            write!(output, "{name}|{status}\r\n")?;
        }
        return Ok(());
    }
    let beam = args.get(1).is_some_and(|arg| arg == "--beam");
    let mut recognizer = runtime.recognizer(model_name(&args)?, beam)?;
    recognizer.infer(&[0.0; MIN_SAMPLES], false, RUSSIAN_PROMPT)?;
    serve(io::stdin().lock(), output, |audio, translate| {
        if vad.has_voice(audio)? {
            localized(&lexicon, audio.len(), translate, |translate, prompt| {
                recognizer.infer(audio, translate, prompt)
            })
        } else {
            Ok(String::new())
        }
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ERROR {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_models_to_packaged_files() {
        assert_eq!(model_name(&[]).unwrap(), c"ggml-small-q5_1.bin");
        assert_eq!(
            model_name(&["ggml-large-v3-q5_0.bin".into(), "--beam".into()]).unwrap(),
            c"ggml-large-v3-q5_0.bin"
        );
        assert!(model_name(&["../other.bin".into()]).is_err());
    }

    #[test]
    fn skips_second_pass_for_callouts_and_scopes_hints_to_one_request() {
        let lexicon = Lexicon::parse("H\tдрем\tRem");
        let callout = localized(&lexicon, MIN_SAMPLES, true, |translate, prompt| {
            assert!(!translate);
            assert_eq!(prompt, RUSSIAN_PROMPT);
            Ok("Дрём справа!".into())
        })
        .unwrap();
        assert_eq!(callout, "Rem on the right!");
        for (russian, expected) in [
            ("Дрём идёт", c"Deadlock, lane, mid, push, ult, souls, Rem."),
            ("Кто идёт?", GLOSSARY),
        ] {
            let result = localized(&lexicon, MIN_SAMPLES, true, |translate, prompt| {
                if translate {
                    assert_eq!(prompt, expected);
                    Ok("English".into())
                } else {
                    assert_eq!(prompt, RUSSIAN_PROMPT);
                    Ok(russian.into())
                }
            })
            .unwrap();
            assert_eq!(result, "English");
        }
    }

    #[test]
    fn transcription_preserves_russian_even_for_known_callouts() -> Result<()> {
        let lexicon = Lexicon::parse("H\tдрем\tRem");
        for original in ["Дрём справа!", "Кто ещё идёт на мид?"] {
            let mut passes = 0;
            let result = localized(&lexicon, MIN_SAMPLES, false, |translate, prompt| {
                passes += 1;
                assert!(!translate);
                assert_eq!(prompt, RUSSIAN_PROMPT);
                Ok(original.to_owned())
            })?;
            assert_eq!(passes, 1);
            assert_eq!(result, original);
        }
        Ok(())
    }

    #[test]
    fn scales_pcm_and_pads_short_clips() {
        let audio = samples(&[0, 128, 255, 127, 0, 64]);
        assert_eq!(audio.len(), MIN_SAMPLES);
        assert_eq!(&audio[..4], &[-1.0, 32767.0 / 32768.0, 0.5, 0.0]);
        assert_eq!(
            samples(&vec![0; MIN_SAMPLES * 2 + 2]).len(),
            MIN_SAMPLES + 1
        );
    }

    #[test]
    fn one_response_per_request_until_quit() {
        let input = b"A AA=\r\nRU|AEA=\r\nAEA=\nQUIT\r\nbad\n";
        let mut output = Vec::new();
        serve(&input[..], &mut output, |audio, translate| {
            Ok(if audio[0] != 0.5 {
                String::new()
            } else if translate {
                "Focus Rem!".into()
            } else {
                "Фокус Дрёма!".into()
            })
        })
        .unwrap();
        assert_eq!(
            output,
            "READY\r\nTEXT|\r\nTEXT|Фокус Дрёма!\r\nTEXT|Focus Rem!\r\n".as_bytes()
        );
    }

    #[test]
    fn rejects_bad_frames_before_inference() {
        for input in [
            "\n",
            "YQ==\n",
            "invalid!\n",
            "RU|\n",
            "FR|AEA=\n",
            &"A".repeat(MAX_LINE + 1),
        ] {
            let mut output = Vec::new();
            let result = serve(input.as_bytes(), &mut output, |_, _| {
                panic!("invalid frame")
            });
            assert!(result.is_err());
            assert_eq!(output, b"READY\r\n");
        }
    }

    #[test]
    fn accepts_maximum_frame_and_eof() {
        let input = format!("{}\r\n", "A".repeat(MAX_LINE));
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output, |audio, translate| {
            assert!(translate);
            assert_eq!(audio.len(), 675_000);
            Ok(String::new())
        })
        .unwrap();
        assert_eq!(output, b"READY\r\nTEXT|\r\n");
    }
}
