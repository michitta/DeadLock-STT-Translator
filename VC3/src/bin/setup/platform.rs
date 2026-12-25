use crate::installer;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    env,
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface},
};
use windows_registry::CURRENT_USER;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

const PREFERENCES: &str = r"Software\DeadlockVoice";

fn stored_path(key: &str, value: &str) -> Option<PathBuf> {
    let path = PathBuf::from(CURRENT_USER.open(key).ok()?.get_string(value).ok()?);
    path.is_absolute().then_some(path)
}

// Steam may return a lower-case path with forward slashes. Keep the
// selected location, even when Windows resolves a junction to another path.
pub fn windows_path(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
        return path;
    }
    let mut normal = text.replace('/', r"\");
    if normal.as_bytes().get(1) == Some(&b':') && normal.as_bytes()[0].is_ascii_alphabetic() {
        normal[..1].make_ascii_uppercase();
        if let Ok(actual) = fs::canonicalize(&normal)
            && let Some(local) = actual.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        {
            return restore_matching_suffix_case(&normal, local);
        }
    }
    PathBuf::from(normal)
}

fn restore_matching_suffix_case(selected: &str, resolved: &str) -> PathBuf {
    let mut parts: Vec<_> = selected.split('\\').collect();
    for (part, name) in parts.iter_mut().skip(1).rev().zip(resolved.rsplit('\\')) {
        if !part.eq_ignore_ascii_case(name) {
            break;
        }
        *part = name;
    }
    PathBuf::from(parts.join(r"\"))
}

pub fn app_path() -> Option<PathBuf> {
    env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_owned))
        .filter(|path| installer::is_installation(path))
        .or_else(|| {
            stored_path(PREFERENCES, "InstallPath").filter(|path| installer::is_installation(path))
        })
        .or_else(|| {
            env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("DeadlockVoice"))
        })
}

fn libraries(contents: &str) -> Vec<PathBuf> {
    let pattern = Regex::new(r#"(?im)^\s*"path"\s+"([^"\r\n]+)""#).unwrap();
    pattern
        .captures_iter(contents)
        .map(|name| PathBuf::from(name[1].replace(r"\\", r"\")))
        .filter(|path| path.is_absolute())
        .collect()
}

pub fn game_path() -> Option<PathBuf> {
    let steam = stored_path(r"Software\Valve\Steam", "SteamPath").or_else(|| {
        env::var_os("ProgramFiles(x86)").map(|path| PathBuf::from(path).join("Steam"))
    })?;
    let config =
        fs::read_to_string(steam.join(r"steamapps\libraryfolders.vdf")).unwrap_or_default();
    std::iter::once(steam)
        .chain(libraries(&config))
        .map(|library| library.join(r"steamapps\common\Deadlock"))
        .find(|path| installer::is_game(path))
}

pub fn check_runtime() -> Result<()> {
    let mut buffer = [0; 1024];
    let count = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        (1..buffer.len()).contains(&count),
        "Не удалось найти системную папку Windows."
    );
    let system = PathBuf::from(OsString::from_wide(&buffer[..count]));
    ensure!(
        system.join("vulkan-1.dll").is_file(),
        "Не найден Vulkan. Обновите драйвер видеокарты."
    );
    for file in ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"] {
        ensure!(
            system.join(file).is_file(),
            "Не найден {file}. Установите Microsoft Visual C++ Redistributable x64 по ссылке в README."
        );
    }
    Ok(())
}

pub fn remember(app: &Path) -> Result<()> {
    CURRENT_USER.create(PREFERENCES)?.set_string(
        "InstallPath",
        app.to_str().context("Некорректный путь приложения")?,
    )?;
    Ok(())
}

pub fn shortcut(app: &Path) -> Result<()> {
    let menu = PathBuf::from(env::var_os("APPDATA").context("Нет APPDATA")?)
        .join(r"Microsoft\Windows\Start Menu\Programs\Deadlock Voice.lnk");
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = save_shortcut(app, &menu);
        CoUninitialize();
        result
    }
}

fn save_shortcut(app: &Path, menu: &Path) -> Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(app.join("Calls.exe").as_os_str()))?;
        link.SetWorkingDirectory(&HSTRING::from(app.as_os_str()))?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(menu.as_os_str()), true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_steam_path_uses_disk_spelling_even_in_mod_messages() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let game = temp
            .path()
            .join(r"Program Files\Steam\steamapps\common\Deadlock");
        fs::create_dir_all(&game)?;
        let mixed = format!(
            r"{}/program files/steam\steamapps\common\Deadlock",
            temp.path().display().to_string().to_ascii_lowercase()
        );
        let fixed = windows_path(mixed.into());
        let file = fixed.join(r"game\citadel\addons\pak14_dir.vpk");
        let text = file.display().to_string();
        assert!(text.ends_with(
            r"\Program Files\Steam\steamapps\common\Deadlock\game\citadel\addons\pak14_dir.vpk"
        ));
        assert!(!text.contains('/'));
        assert!(text.as_bytes()[0].is_ascii_uppercase());
        assert_eq!(fs::canonicalize(&game)?, fs::canonicalize(&fixed)?);
        Ok(())
    }

    #[test]
    fn restores_steam_spelling_below_a_short_profile_name() {
        let path = restore_matching_suffix_case(
            r"C:\Users\RUNNER~1\temp\program files\steam",
            r"C:\Users\runneradmin\Temp\Program Files\Steam",
        );
        assert_eq!(
            path.as_os_str(),
            r"C:\Users\RUNNER~1\Temp\Program Files\Steam"
        );
    }

    #[test]
    fn keeps_selected_junction_instead_of_its_target() {
        let path = restore_matching_suffix_case(
            r"D:\Games\library\steamapps\common\deadlock",
            r"E:\Steam\steamapps\common\Deadlock",
        );
        assert_eq!(
            path.as_os_str(),
            r"D:\Games\library\steamapps\common\Deadlock"
        );
    }

    #[test]
    fn keeps_unc_and_nonexistent_folders() {
        assert_eq!(
            windows_path(r"//server/share/Игры\Deadlock".into()).as_os_str(),
            r"\\server\share\Игры\Deadlock"
        );
        assert_eq!(
            windows_path(r"z:/Игры/Deadlock".into()).as_os_str(),
            r"Z:\Игры\Deadlock"
        );
    }

    #[test]
    fn resolves_escaped_steam_paths_without_relative_entries() {
        let config = r#"
        "libraryfolders"
        {
            "path"  "C:\\Steam"
            "label" "Game drive"
            "path"  "D:\\Библиотека игр"
            "path"  "..\\Other"
        }"#;
        assert_eq!(
            libraries(config),
            [
                PathBuf::from(r"C:\Steam"),
                PathBuf::from(r"D:\Библиотека игр")
            ]
        );
    }
}
