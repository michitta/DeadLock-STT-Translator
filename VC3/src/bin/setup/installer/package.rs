use super::update::{Hash, Update};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const INVALID: &str = "Повреждён манифест установщика.";

fn safe_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name.contains(['/', ':', '<', '>', '"', '|', '?', '*', '~'])
        && !name.chars().any(char::is_control)
        && !matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|number| number.chars().count() == 1 && "0123456789¹²³".contains(number))
}

fn parse_path(relative: &str, names: &mut HashSet<String>) -> Result<()> {
    let upper = relative.to_uppercase();
    ensure!(
        upper.split('\\').all(safe_name)
            && !matches!(
                upper.split('\\').next(),
                Some("PAIR" | "VOICE-SETTINGS.JSON" | "HOTKEYS.TXT")
            )
            && !upper.ends_with(".BAK")
            && !upper.ends_with(".VPK")
            && names.insert(upper),
        "Неверный путь в установщике: {relative}"
    );
    Ok(())
}

fn parse_hash(text: &str) -> Result<Hash> {
    ensure!(
        text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{INVALID}"
    );
    let mut hash = [0; 32];
    for (index, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)?;
    }
    Ok(hash)
}

pub(super) fn unpack(
    package: &Path,
    app: &Path,
    update: &mut Update,
    progress: &mut impl FnMut(&str),
) -> Result<PathBuf> {
    let mut file = File::open(package)?;
    let end = file.seek(SeekFrom::End(-16)).context(INVALID)?;
    let mut footer = [0; 16];
    file.read_exact(&mut footer)?;
    let length = u64::from_le_bytes(footer[..8].try_into()?);
    ensure!(
        &footer[8..] == b"DVPKG001" && (1..=1024 * 1024).contains(&length) && length < end,
        "{INVALID}"
    );
    let mut start = end - length;
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes)?;
    let manifest = std::str::from_utf8(&bytes).context(INVALID)?;
    let mut entries = Vec::new();
    let mut names = HashSet::new();
    for line in manifest.lines() {
        let (hash, rest) = line.split_once('\t').context(INVALID)?;
        let (size, relative) = rest.split_once('\t').context(INVALID)?;
        ensure!(size.bytes().all(|byte| byte.is_ascii_digit()), "{INVALID}");
        let size = size.parse::<u64>().context(INVALID)?;
        start = start.checked_sub(size).context(INVALID)?;
        parse_path(relative, &mut names)?;
        entries.push((relative, size, parse_hash(hash)?));
    }
    ensure!(start > 0, "Установщик загружен не полностью.");
    ensure!(names.contains("TEAM.TEMPLATE"), "В установщике нет мода.");
    ensure!(names.contains("CALLS.EXE"), "В установщике нет Calls.exe.");
    file.seek(SeekFrom::Start(start))?;
    let mut template = None;
    for (relative, size, hash) in entries {
        progress(relative);
        let staged = update.stage(&app.join(relative), &mut file, size, hash)?;
        if relative.eq_ignore_ascii_case("team.template") {
            template = Some(staged);
        }
    }
    template.context("В установщике нет мода.")
}
