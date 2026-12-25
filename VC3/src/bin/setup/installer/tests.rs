use super::*;
use sha2::{Digest, Sha256};
use tempfile::{TempDir, tempdir};

const INITIAL: &str = "GameInfo\r\n{\r\n\tSearchPaths\r\n\t{\r\n\t\tGame    citadel\r\n\t}\r\n}";

fn template(version: &[u8]) -> Vec<u8> {
    let script = [version, ENDPOINT, &[b'X'; 64], b"/"].concat();
    let mut tree = VPK_ENTRY.to_vec();
    tree.extend(crc32fast::hash(&script).to_le_bytes());
    tree.extend(0_u16.to_le_bytes());
    tree.extend(32767_u16.to_le_bytes());
    tree.extend(0_u32.to_le_bytes());
    tree.extend((script.len() as u32).to_le_bytes());
    tree.extend([255, 255, 0, 0, 0]);
    let mut data = 0x55aa1234_u32.to_le_bytes().to_vec();
    data.extend(1_u32.to_le_bytes());
    data.extend((tree.len() as u32).to_le_bytes());
    data.extend(tree);
    data.extend(script);
    data
}

fn bundle(payload: &[u8], manifest: &[u8]) -> Vec<u8> {
    [
        b"MZ".as_slice(),
        payload,
        manifest,
        &(manifest.len() as u64).to_le_bytes(),
        b"DVPKG001",
    ]
    .concat()
}

fn package(version: &[u8], extra: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    let mut manifest = String::new();
    for (name, data) in [
        ("Calls.exe", version),
        (r"GPU\SpeechGpu.exe", b"worker"),
        ("team.template", &template(version)),
        (extra, b"data"),
    ] {
        manifest.push_str(&format!(
            "{:X}\t{}\t{name}\n",
            Sha256::digest(data),
            data.len()
        ));
        payload.extend_from_slice(data);
    }
    bundle(&payload, manifest.as_bytes())
}

struct Sandbox {
    _root: TempDir,
    app: PathBuf,
    game: PathBuf,
    package: PathBuf,
    addons: PathBuf,
    info: PathBuf,
}

impl Sandbox {
    fn new() -> Result<Self> {
        let root = tempdir()?;
        let app = root.path().join("Перевод игры");
        let game = root.path().join("Deadlock");
        let addons = game.join(ADDONS);
        let info = game.join(GAME_INFO);
        fs::create_dir_all(&addons)?;
        fs::create_dir_all(game.join(r"game\bin\win64"))?;
        fs::write(game.join(r"game\bin\win64\deadlock.exe"), [])?;
        fs::write(addons.join("pak01_dir.vpk"), "other mod")?;
        fs::write(&info, INITIAL)?;
        let setup = root.path().join("Setup.exe");
        fs::write(&setup, package(b"one", "README.md"))?;
        Ok(Self {
            _root: root,
            app,
            game,
            package: setup,
            addons,
            info,
        })
    }

    fn install(&self, allow: bool) -> Result<PathBuf> {
        install_with(
            &self.package,
            &self.app,
            &self.game,
            allow,
            |_| {},
            || Ok(()),
        )
    }
}

#[test]
#[ignore = "requires a release installer in VOICE_PACKAGE and 1.5 GB temporary space"]
fn installs_and_updates_real_bundle_in_sandbox() -> Result<()> {
    let mut sandbox = Sandbox::new()?;
    sandbox.package = std::env::var_os("VOICE_PACKAGE")
        .context("Set VOICE_PACKAGE")?
        .into();
    let target = sandbox.install(true)?;
    assert_eq!(target, sandbox.addons.join("pak02_dir.vpk"));
    let app = &sandbox.app;
    for file in [
        "Calls.exe",
        r"GPU\SpeechGpu.exe",
        r"GPU\whisper.dll",
        r"GPU\deadlock-ru.tsv",
        r"GPU\silero-vad.bin",
        r"GPU\ggml-small-q5_1.bin",
        r"GPU\ggml-large-v3-q5_0.bin",
        "README.md",
        "DeadlockVoice-source.zip",
        "LICENSE",
        "NOTICE",
        "THIRD-PARTY-NOTICES.md",
        "THIRD-PARTY-RUST.txt",
        r"licenses\MIT.txt",
        r"licenses\Apache-2.0.txt",
        r"VC3\assets\OFL.txt",
    ] {
        assert!(app.join(file).is_file(), "{file}");
    }
    let key = read_key(&app.join(PAIR_KEY))?;
    let personalized = pair(fs::read(app.join("team.template"))?, &key)?;
    assert!(fs::read(&target)? == personalized);
    fs::write(app.join("voice-settings.json"), "user settings")?;
    fs::write(app.join("Calls.exe"), "old version")?;
    assert_eq!(sandbox.install(false)?, target);
    assert!(fs::read(app.join("Calls.exe"))?.starts_with(b"MZ"));
    assert!(read_key(&app.join(PAIR_KEY))? == key);
    assert_eq!(
        fs::read_to_string(app.join("voice-settings.json"))?,
        "user settings"
    );
    assert_eq!(
        fs::read_to_string(sandbox.addons.join("pak01_dir.vpk"))?,
        "other mod"
    );
    Ok(())
}

#[test]
fn install_repair_and_upgrade_preserve_user_files() -> Result<()> {
    let sandbox = Sandbox::new()?;
    let app = &sandbox.app;
    assert!(is_game(&sandbox.game));
    assert!(needs_addons(&sandbox.game)?);
    assert!(
        sandbox
            .install(false)
            .unwrap_err()
            .to_string()
            .contains("addons")
    );
    assert!(!app.exists());
    assert_eq!(fs::read_to_string(&sandbox.info)?, INITIAL);
    assert!(
        check_destination(&sandbox.game)
            .unwrap_err()
            .to_string()
            .contains("пустую папку")
    );
    let target = sandbox.install(true)?;
    assert_eq!(target, sandbox.addons.join("pak02_dir.vpk"));
    assert!(!needs_addons(&sandbox.game)?);
    let expected = INITIAL.replace(
        "Game    citadel",
        "Game    citadel/addons\r\n\t\tGame    citadel",
    );
    assert_eq!(fs::read_to_string(&sandbox.info)?, expected);
    let key = fs::read_to_string(app.join(PAIR_KEY))?;
    assert_eq!(key.len(), 64);
    let paired = fs::read(&target)?;
    assert_eq!(paired, fs::read(app.join(PAIR_MOD))?);
    assert!(paired.windows(64).any(|window| window == key.as_bytes()));
    let start = 12 + u32::from_le_bytes(paired[8..12].try_into()?) as usize;
    assert_eq!(
        paired[CRC_OFFSET..CRC_OFFSET + 4],
        crc32fast::hash(&paired[start..]).to_le_bytes()
    );
    assert!(!app.join("voice-settings.json").exists());
    let personal = [
        "voice-settings.json",
        "hotkeys.txt",
        "notes.txt",
        "user.bak",
        r"GPU\large.bin",
    ];
    for file in personal {
        fs::write(app.join(file), "user")?;
    }
    fs::write(app.join("Calls.exe"), "old binary")?;
    assert_eq!(sandbox.install(false)?, target);
    assert_eq!(fs::read(app.join("Calls.exe"))?, b"one");
    assert_eq!(fs::read(&target)?, paired);
    fs::write(&sandbox.package, package(b"two", "README.md"))?;
    assert_eq!(sandbox.install(false)?, target);
    assert_eq!(fs::read(app.join("Calls.exe"))?, b"two");
    assert_ne!(fs::read(&target)?, paired);
    assert_eq!(fs::read(&target)?, fs::read(app.join(PAIR_MOD))?);
    assert_eq!(fs::read_to_string(app.join(PAIR_KEY))?, key);
    assert_eq!(
        fs::read(sandbox.addons.join("pak01_dir.vpk"))?,
        b"other mod"
    );
    assert_eq!(fs::read_dir(&sandbox.addons)?.count(), 2);
    for file in personal {
        assert_eq!(fs::read(app.join(file))?, b"user");
    }
    let mut backups = Vec::new();
    for item in fs::read_dir(sandbox.info.parent().unwrap())? {
        let path = item?.path();
        if path.extension().is_some_and(|ext| ext == "bak") {
            backups.push(fs::read_to_string(path)?);
        }
    }
    assert_eq!(backups, [INITIAL]);
    Ok(())
}

#[test]
fn conflict_preserves_both_mods_and_old_application() -> Result<()> {
    let sandbox = Sandbox::new()?;
    fs::write(sandbox.addons.join("PAK02_000.VPK"), b"segment")?;
    let target = sandbox.install(true)?;
    assert_eq!(target, sandbox.addons.join("pak03_dir.vpk"));
    let original = fs::read(&target)?;
    let conflict = sandbox.addons.join("pak04_dir.vpk");
    fs::write(&conflict, ENDPOINT)?;
    fs::write(&sandbox.package, package(b"changed", "README.md"))?;
    let message = sandbox.install(false).unwrap_err().to_string();
    assert!(message.contains("другой мод"));
    assert_eq!(message.lines().nth(1), conflict.to_str());
    assert_eq!(fs::read(&target)?, original);
    assert_eq!(fs::read(&conflict)?, ENDPOINT);
    assert_eq!(fs::read(sandbox.app.join("Calls.exe"))?, b"one");
    Ok(())
}

#[test]
fn rollback_restores_replacements_and_preserves_competing_edits() -> Result<()> {
    let root = tempdir()?;
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::write(&first, "before")?;
    let result = Update::run(|update| {
        update.write(&first, Some(b"before"), b"new", true)?;
        update.write(&root.path().join("created"), None, b"new", false)?;
        update.write(&second, None, b"new", false)?;
        fs::write(&second, "competing edit")?;
        Ok(())
    });
    assert!(result.unwrap_err().to_string().contains("изменён"));
    assert_eq!(fs::read(first)?, b"before");
    assert_eq!(fs::read(second)?, b"competing edit");
    assert_eq!(fs::read_dir(root.path())?.count(), 2);
    Ok(())
}

#[test]
fn config_preserves_quoted_paths_comments_and_bom() -> Result<()> {
    let sandbox = Sandbox::new()?;
    let text = "\u{feff}GameInfo\n{\n\"SearchPaths\" {\n  \"Game\"   \"citadel\" // game\n}\n}";
    fs::write(&sandbox.info, text)?;
    let edited = addon_config(&sandbox.game)?.1.unwrap();
    assert_eq!(
        edited,
        text.replace("  \"Game\"", "  Game    citadel/addons\n  \"Game\"")
    );
    fs::write(
        &sandbox.info,
        edited.replace("citadel/addons", "\"Citadel\\AddOns\" // ok"),
    )?;
    assert!(!needs_addons(&sandbox.game)?);
    fs::write(&sandbox.info, format!("{text}\n{text}"))?;
    assert!(needs_addons(&sandbox.game).is_err());
    Ok(())
}

#[test]
fn config_changed_mid_install_does_not_get_overwritten() -> Result<()> {
    let sandbox = Sandbox::new()?;
    let result = install_with(
        &sandbox.package,
        &sandbox.app,
        &sandbox.game,
        true,
        |part| {
            if part == "Мод Deadlock" {
                fs::write(&sandbox.info, "changed").unwrap();
            }
        },
        || Ok(()),
    );
    assert!(result.unwrap_err().to_string().contains("изменилась"));
    assert_eq!(fs::read(&sandbox.info)?, b"changed");
    assert!(!sandbox.app.exists());
    assert_eq!(fs::read_dir(&sandbox.addons)?.count(), 1);
    Ok(())
}

#[test]
fn key_changed_mid_upgrade_keeps_previous_mod() -> Result<()> {
    let sandbox = Sandbox::new()?;
    let target = sandbox.install(true)?;
    let previous = fs::read(&target)?;
    let key = sandbox.app.join(PAIR_KEY);
    fs::write(&sandbox.package, package(b"two", "README.md"))?;
    let result = install_with(
        &sandbox.package,
        &sandbox.app,
        &sandbox.game,
        false,
        |part| {
            if part == "Мод Deadlock" {
                fs::write(&key, "changed").unwrap();
            }
        },
        || Ok(()),
    );
    assert!(result.unwrap_err().to_string().contains("Ключ"));
    assert_eq!(fs::read(key)?, b"changed");
    assert_eq!(fs::read(target)?, previous);
    assert_eq!(fs::read(sandbox.app.join("Calls.exe"))?, b"one");
    Ok(())
}

#[test]
fn verifies_unchanged_files_across_buffer_boundaries() -> Result<()> {
    let sandbox = Sandbox::new()?;
    let payload = vec![b'!'; 1024 * 1024 + 17];
    let mut setup = package(&payload, "README.md");
    fs::write(&sandbox.package, &setup)?;
    sandbox.install(true)?;
    setup[2 + payload.len() - 1] ^= 1;
    fs::write(&sandbox.package, &setup)?;
    assert!(
        sandbox
            .install(false)
            .unwrap_err()
            .to_string()
            .contains("проверка файла")
    );
    assert_eq!(fs::read(sandbox.app.join("Calls.exe"))?, payload);
    Ok(())
}

#[test]
fn reject_bad_template_key_and_duplicate_marker() {
    let key = "a".repeat(64);
    let valid = template(b"one");
    for size in 0..valid.len() {
        assert!(pair(valid[..size].to_vec(), &key).is_err());
    }
    assert!(pair(valid.clone(), &"A".repeat(64)).is_err());
    assert!(pair(template(&[b'X'; 64]), &key).is_err());
    let mut oversized = valid;
    oversized[8..12].fill(255);
    assert!(pair(oversized, &key).is_err());
}

#[test]
fn invalid_paths_lengths_and_hashes_never_commit() -> Result<()> {
    let sandbox = Sandbox::new()?;
    let invalid = |data: &[u8]| -> Result<()> {
        fs::write(&sandbox.package, data)?;
        let result = Update::run(|update| {
            package::unpack(&sandbox.package, &sandbox.app, update, &mut |_| {})
        });
        assert!(result.is_err());
        assert!(!sandbox.app.exists());
        Ok(())
    };
    for name in [
        r"..\escape",
        r"C:\other",
        r"\other",
        r"GPU\..\x",
        "./a",
        "dir\\",
        "a:ads",
        "foo.",
        "NUL.txt",
        "COM1",
        "CALLS.EXE",
        r"pair\key.txt",
        "voice-settings.json",
        "old.bak",
        "foo\0bar",
    ] {
        invalid(&package(b"one", name))?;
    }
    invalid(b"MZ")?;
    invalid(&bundle(b"", b"\xff"))?;
    invalid(&bundle(
        b"",
        format!("{}\t{}\tCalls.exe", "0".repeat(64), u64::MAX).as_bytes(),
    ))?;
    let mut broken = package(b"one", "README.md");
    broken[2] ^= 1;
    invalid(&broken)?;
    let end = broken.len();
    broken[end - 16..end - 8].fill(255);
    invalid(&broken)?;
    Ok(())
}
