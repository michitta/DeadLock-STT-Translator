mod package;
mod update;

#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use rand::{RngCore, rngs::OsRng};
use regex::Regex;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::{Component, Path, PathBuf},
};
use update::{Update, check_path};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

const GAME_INFO: &str = r"game\citadel\gameinfo.gi";
const ADDONS: &str = r"game\citadel\addons";
const PAIR_MOD: &str = r"Pair\pak01_dir.vpk";
const PAIR_KEY: &str = r"Pair\key.txt";
const ENDPOINT: &[u8] = b"https://localhost:17869/v3/";
const MOD_LIMIT: u64 = 2 * 1024 * 1024;
const CONFIG_LIMIT: u64 = 8 * 1024 * 1024;
const VPK_ENTRY: &[u8] = b"vjs_c\0panorama/scripts\0dlt_chat\0";
const CRC_OFFSET: usize = 12 + VPK_ENTRY.len();
const BAD_TEMPLATE: &str = "Повреждён шаблон мода.";

fn check_closed() -> Result<()> {
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    let _snapshot = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Process32FirstW(handle, &mut entry) };
    while found != 0 {
        let length = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
        for blocked in [
            "Calls.exe",
            "VoiceHost.exe",
            "SpeechGpu.exe",
            "deadlock.exe",
        ] {
            ensure!(
                !name.eq_ignore_ascii_case(blocked),
                "Закройте {blocked} и повторите установку."
            );
        }
        found = unsafe { Process32NextW(handle, &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error.into());
    }
    Ok(())
}

pub fn is_game(game: &Path) -> bool {
    game.join(GAME_INFO).is_file() && game.join(r"game\bin\win64\deadlock.exe").is_file()
}

pub fn is_installation(app: &Path) -> bool {
    app.is_absolute() && app.join("team.template").is_file() && app.join(PAIR_KEY).is_file()
}

fn check_destination(app: &Path) -> Result<()> {
    ensure!(
        app.is_absolute()
            && app.file_name().is_some()
            && !app
                .components()
                .any(|part| matches!(part, Component::ParentDir)),
        "Выберите отдельную папку для Deadlock Voice."
    );
    check_path(app)?;
    if !app.try_exists()? {
        return Ok(());
    }
    for subfolder in ["GPU", "Pair"] {
        check_path(&app.join(subfolder))?;
    }
    ensure!(
        fs::read_dir(app)?.next().is_none() || is_installation(app),
        "Выберите пустую папку или папку прежней установки с team.template и Pair\\key.txt."
    );
    Ok(())
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    check_path(path)?;
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "Слишком большой файл: {}",
        path.display()
    );
    Ok(bytes)
}

fn addon_config(game: &Path) -> Result<(String, Option<String>)> {
    ensure!(is_game(game), r"Укажите папку Deadlock в steamapps\common.");
    let text = String::from_utf8(read_limited(&game.join(GAME_INFO), CONFIG_LIMIT)?)?;
    let section = Regex::new(r#"(?im)^[ \t]*"?SearchPaths"?\s*\{(?<paths>[^{}]+)\}"#)?;
    let mut sections = section.captures_iter(&text);
    let message = "Не удалось определить SearchPaths. Подключите citadel/addons в менеджере модов.";
    let paths = sections
        .next()
        .and_then(|capture| capture.name("paths"))
        .context(message)?;
    ensure!(sections.next().is_none(), "{message}");
    let entry = Regex::new(
        r#"(?im)^(?<indent>[ \t]*)"?Game"?[ \t]+"?citadel(?<addon>[/\\]addons)?"?[ \t]*(?://[^\r\n]*)?\r?$"#,
    )?;
    let mut base = None;
    for line in entry.captures_iter(paths.as_str()) {
        if line.name("addon").is_some() {
            return Ok((text, None));
        }
        base.get_or_insert(line.name("indent").unwrap());
    }
    let indent = base.context(
        "Неизвестная структура gameinfo.gi. Настройте папку addons через менеджер модов.",
    )?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut edited = text.clone();
    edited.insert_str(
        paths.start() + indent.start(),
        &format!("{}Game    citadel/addons{newline}", indent.as_str()),
    );
    Ok((text, Some(edited)))
}

pub fn needs_addons(game: &Path) -> Result<bool> {
    Ok(addon_config(game)?.1.is_some())
}

fn new_key() -> Result<String> {
    let mut bytes = [0; 32];
    OsRng.try_fill_bytes(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn read_key(path: &Path) -> Result<String> {
    Ok(String::from_utf8(read_limited(path, 1024)?)?
        .trim_start_matches('\u{feff}')
        .trim()
        .to_owned())
}

fn pair(mut template: Vec<u8>, key: &str) -> Result<Vec<u8>> {
    ensure!(
        key.len() == 64
            && key
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "Повреждён ключ сопряжения. Восстановите папку Pair из резервной копии."
    );
    ensure!(
        template.len() >= CRC_OFFSET + 18
            && template.starts_with(b"\x34\x12\xaa\x55\x01\0\0\0")
            && &template[12..CRC_OFFSET] == VPK_ENTRY,
        "{BAD_TEMPLATE}"
    );
    let tree_size = u32::from_le_bytes(template[8..12].try_into()?) as usize;
    let size = u32::from_le_bytes(template[CRC_OFFSET + 12..CRC_OFFSET + 16].try_into()?) as usize;
    let start = 12_usize.checked_add(tree_size).context(BAD_TEMPLATE)?;
    let end = start.checked_add(size).context(BAD_TEMPLATE)?;
    let mut markers = template
        .windows(64)
        .enumerate()
        .filter(|(_, bytes)| *bytes == [b'X'; 64]);
    let (offset, _) = markers.next().context(BAD_TEMPLATE)?;
    ensure!(
        start >= CRC_OFFSET + 18
            && end <= template.len()
            && offset >= start
            && offset + 64 <= end
            && markers.next().is_none(),
        "{BAD_TEMPLATE}"
    );
    template[offset..offset + 64].copy_from_slice(key.as_bytes());
    let crc = crc32fast::hash(&template[start..end]);
    template[CRC_OFFSET..CRC_OFFSET + 4].copy_from_slice(&crc.to_le_bytes());
    Ok(template)
}

fn destination(
    folder: &Path,
    previous: Option<&[u8]>,
    paired: &[u8],
) -> Result<(PathBuf, Option<Vec<u8>>)> {
    check_path(folder)?;
    let mut occupied = HashSet::new();
    let mut existing = None;
    if folder.try_exists()? {
        for item in fs::read_dir(folder)? {
            let item = item?;
            let name = item.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.starts_with("pak") || !name.ends_with(".vpk") {
                continue;
            }
            if let Some((number, _)) = name.split_once('_') {
                occupied.insert(number.to_owned());
            }
            if !name.ends_with("_dir.vpk")
                || item.file_type()?.is_dir()
                || item.metadata()?.len() > MOD_LIMIT
            {
                continue;
            }
            let data = read_limited(&item.path(), MOD_LIMIT)?;
            if !data.windows(ENDPOINT.len()).any(|part| part == ENDPOINT) {
                continue;
            }
            ensure!(
                existing.is_none() && (data == paired || previous == Some(&data)),
                "Найден другой мод Deadlock Voice.\n{}\nВыберите папку прежней установки или отключите этот мод в менеджере.",
                item.path().display()
            );
            existing = Some((item.path(), Some(data)));
        }
    }
    if let Some(target) = existing {
        return Ok(target);
    }
    for number in 1..=99 {
        let prefix = format!("pak{number:02}");
        if !occupied.contains(&prefix) {
            return Ok((folder.join(format!("{prefix}_dir.vpk")), None));
        }
    }
    bail!("Нет свободного номера VPK в citadel/addons.")
}

pub fn install(
    package: &Path,
    app: &Path,
    game: &Path,
    allow_config: bool,
    progress: impl FnMut(&str),
) -> Result<PathBuf> {
    install_with(package, app, game, allow_config, progress, check_closed)
}

fn install_with(
    package: &Path,
    app: &Path,
    game: &Path,
    allow_config: bool,
    mut progress: impl FnMut(&str),
    mut closed: impl FnMut() -> Result<()>,
) -> Result<PathBuf> {
    closed()?;
    check_destination(app)?;
    let (original, config) = addon_config(game)?;
    ensure!(
        config.is_none() || allow_config,
        "Папка addons не подключена. Запустите установку ещё раз."
    );
    let key_path = app.join(PAIR_KEY);
    let mod_path = app.join(PAIR_MOD);
    let fresh = !key_path.try_exists()?;
    ensure!(
        !fresh || !mod_path.try_exists()?,
        "Ключ не найден. Восстановите папку Pair перед обновлением."
    );
    let key = if fresh {
        new_key()?
    } else {
        read_key(&key_path)?
    };
    let previous = mod_path
        .try_exists()?
        .then(|| read_limited(&mod_path, MOD_LIMIT))
        .transpose()?;
    Update::run(|update| {
        let template = package::unpack(package, app, update, &mut progress)?;
        let paired = pair(read_limited(&template, MOD_LIMIT)?, &key)?;
        progress("Мод Deadlock");
        let (target, current) = destination(&game.join(ADDONS), previous.as_deref(), &paired)?;
        if fresh {
            update.write(&key_path, None, key.as_bytes(), false)?;
        } else {
            ensure!(
                read_key(&key_path)? == key,
                "Ключ сопряжения изменён во время установки."
            );
        }
        update.write(&mod_path, previous.as_deref(), &paired, false)?;
        update.write(&target, current.as_deref(), &paired, false)?;
        let game_info = game.join(GAME_INFO);
        ensure!(
            read_limited(&game_info, CONFIG_LIMIT)? == original.as_bytes(),
            "Конфигурация игры изменилась во время установки."
        );
        if let Some(config) = config {
            update.write(
                &game_info,
                Some(original.as_bytes()),
                config.as_bytes(),
                true,
            )?;
        }
        closed()?;
        Ok(target)
    })
}
