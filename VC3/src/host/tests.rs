use super::*;
use crate::{
    bridge::now_ms,
    microphone::{FRAME_SAMPLES, Frame},
};
use std::{env, fs, path::Path};

#[test]
fn failed_commands_preserve_the_last_saved_settings() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut controller = Controller::new(root.path().to_owned());
    controller.apply(Command::Model(Model::Large))?;
    controller.apply(Command::Threshold(450))?;
    let saved = Settings::load(root.path())?;
    assert_eq!(saved.threshold, 450);
    assert_eq!(saved.model, Model::Large);
    assert!(controller.apply(Command::Bind(1, "F6".into())).is_err());
    assert!(controller.apply(Command::Bind(4, "F3".into())).is_err());
    assert!(controller.apply(Command::Threshold(49)).is_err());
    assert!(controller.apply(Command::Power(true)).is_err());
    assert_eq!(controller.view.state, State::Off);
    assert_eq!(controller.view.settings, saved);
    assert_eq!(Settings::load(root.path())?, saved);
    Ok(())
}

fn capture(bridge: &Bridge) -> Destination {
    let version = bridge.version();
    Destination {
        version,
        stamp: bridge.capture(version, true),
        channel: bridge.channel(),
    }
}

#[test]
fn translation_toggle_persists_and_discards_previous_results() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut controller = Controller::new(root.path().to_owned());
    assert!(controller.view.settings.translate_to_english);
    let previous = capture(&controller.bridge.lock().unwrap());
    controller.apply(Command::Translate(false))?;
    let mut bridge = controller.bridge.lock().unwrap();
    controller
        .view
        .record(&mut bridge, previous, now_ms(), "Retreat!".into(), false);
    assert!(controller.view.history.is_empty());
    let current = capture(&bridge);
    controller
        .view
        .record(&mut bridge, current, now_ms(), "Отходим!".into(), false);
    assert_eq!(controller.view.history[0].text, "Отходим!");
    let mut reopened = Controller::new(root.path().to_owned());
    assert!(!reopened.view.settings.translate_to_english);
    reopened.apply(Command::Translate(true))?;
    assert!(Settings::load(root.path())?.translate_to_english);
    Ok(())
}

#[test]
fn changing_channel_cancels_audio_and_history_stays_bounded() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut controller = Controller::new(root.path().to_owned());
    let mut bridge = Bridge::default();
    bridge.arm(true);
    bridge.request("1", "online.allies.closed.ok", "blocked");
    bridge.request("1", "online.allies.closed.ok", "team");
    let old = capture(&bridge);
    assert!(old.stamp.is_some());
    assert!(bridge.switch(3, true));
    controller
        .view
        .record(&mut bridge, old, now_ms(), "Cancel".into(), true);
    assert!(controller.view.history.is_empty());
    for index in 0..=HISTORY_LIMIT {
        let target = capture(&bridge);
        controller
            .view
            .record(&mut bridge, target, now_ms(), index.to_string(), false);
    }
    assert_eq!(controller.view.history.len(), HISTORY_LIMIT);
    assert_eq!(controller.view.history[0].text, HISTORY_LIMIT.to_string());
    controller.apply(Command::Clear)?;
    assert!(controller.view.history.is_empty());
    Ok(())
}

fn clip(path: &Path, bridge: &Bridge) -> Result<Phrase> {
    let pcm = fs::read(path)?;
    let mut detector = Segmenter::default();
    let frames = pcm.chunks(FRAME_SAMPLES * 2).map(|bytes| {
        let mut frame: Frame = [0; FRAME_SAMPLES];
        for (sample, pair) in frame.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *sample = i16::from_le_bytes(*pair);
        }
        frame
    });
    frames
        .chain([[0; FRAME_SAMPLES]; 16])
        .find_map(|frame| detector.feed(frame, 350, || capture(bridge)))
        .context("No speech detected in the test clip")
}

fn wait(worker: &mut Worker) -> Result<Event> {
    loop {
        if let Some(event) = worker.poll()? {
            return Ok(event);
        }
        thread::sleep(POLL_INTERVAL);
    }
}

#[test]
#[ignore = "requires packaged GPU files, a Vulkan device and Russian 16 kHz PCM fixtures"]
fn local_translation_on_both_models() -> Result<()> {
    let gpu = PathBuf::from(env::var_os("VOICE_GPU").context("Set VOICE_GPU")?);
    let clips = fs::read_dir(env::var_os("VOICE_FIXTURES").context("Set VOICE_FIXTURES")?)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "pcm"))
        .collect::<Vec<_>>();
    ensure!(!clips.is_empty(), "No .pcm clips found");
    let reports = [
        ("0", "ChatDisabled.unknown.closed.ok"),
        ("1", "tools.unknown.closed.ok"),
        ("1", "practice.allies.disabled.ok"),
        ("1", "lobby.party.draft.ok"),
        ("0", "TeamSpectator.unknown.closed.ok"),
        ("0", "GameStateWaitForMapToLoad.unknown.closed.ok"),
        ("1", "online.allies.open.ok"),
    ];
    let mut view = Snapshot::default();
    let mut bridge = Bridge::default();
    bridge.arm(true);
    for model in [Model::Small, Model::Large] {
        let mut worker = Worker::start(&gpu, model)?;
        assert!(matches!(wait(&mut worker)?, Event::Ready));
        let count = clips.len().max(reports.len());
        for request in 0..count * 2 {
            let index = request / 2;
            let translate = request.is_multiple_of(2);
            let (session, report) = reports[index % reports.len()];
            bridge.request(session, report, "blocked");
            let phrase = clip(&clips[index % clips.len()], &bridge)?;
            assert!(phrase.destination.stamp.is_none());
            bridge.request("2", "practice.allies.closed.ok", "blocked");
            bridge.request("2", "practice.allies.closed.ok", "team");
            assert!(capture(&bridge).stamp.is_some());
            worker.submit(phrase, translate)?;
            let Event::Text {
                destination,
                ended,
                text,
            } = wait(&mut worker)?
            else {
                anyhow::bail!("Missing Whisper result")
            };
            ensure!(
                !text.is_empty(),
                "{model:?}, clip {index}, translate={translate}: empty result"
            );
            if !translate {
                ensure!(
                    text.contains(|symbol| matches!(symbol, 'А'..='я' | 'Ё' | 'ё')),
                    "{model:?}, clip {index}: expected Russian text"
                );
            }
            view.history.clear();
            view.record(&mut bridge, destination, ended, text, true);
            assert_eq!(view.history[0].channel, "Локально");
        }
        println!("{model:?}: {count} translations and {count} transcriptions");
    }
    Ok(())
}

#[test]
fn microphone_selection_persists_without_starting_capture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let input = Input {
        id: "test_device".into(),
        name: "Мой микрофон".into(),
    };
    let mut controller = Controller::new(dir.path().to_owned());
    controller.apply(Command::Microphone(Some(input.clone())))?;
    controller.apply(Command::Reset)?;
    let mut reopened = Controller::new(dir.path().to_owned());
    assert_eq!(reopened.view.settings.microphone, Some(input));
    assert!(reopened.session.is_none());
    reopened.apply(Command::Microphone(None))?;
    assert_eq!(Settings::load(dir.path())?.microphone, None);
    Ok(())
}
