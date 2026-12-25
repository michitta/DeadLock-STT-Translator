use crate::{hotkeys::Binding, microphone::Input};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use uuid::Uuid;

const SETTINGS_FILE: &str = "voice-settings.json";
pub const THRESHOLD_STEP: i32 = 50;
pub const MAX_THRESHOLD: i32 = 2000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Model {
    #[default]
    Small,
    Large,
}

impl Model {
    pub fn file(self) -> &'static str {
        match self {
            Self::Small => "ggml-small-q5_1.bin",
            Self::Large => "ggml-large-v3-q5_0.bin",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub microphone: Option<Input>,
    pub model: Model,
    pub translate_to_english: bool,
    pub threshold: i32,
    pub binds: [String; 4],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            microphone: None,
            model: Model::Small,
            translate_to_english: true,
            threshold: 350,
            binds: ["F6", "F8", "F9", "F7"].map(str::to_owned),
        }
    }
}

impl Settings {
    pub fn load(directory: &Path) -> Result<Self> {
        let path = directory.join(SETTINGS_FILE);
        let legacy = directory.join("hotkeys.txt");
        let mut settings = Self::default();
        if path.try_exists()? {
            let contents = fs::read_to_string(path)?;
            settings = serde_json::from_str(contents.trim_start_matches('\u{feff}'))?;
        } else if legacy.try_exists()? {
            let keys = fs::read_to_string(legacy)?;
            for (bind, line) in settings
                .binds
                .iter_mut()
                .zip(keys.trim_start_matches('\u{feff}').lines())
            {
                *bind = line.to_owned();
            }
        }
        settings.validate()?;
        Ok(settings)
    }

    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            (THRESHOLD_STEP..=MAX_THRESHOLD).contains(&self.threshold)
                && self.threshold % THRESHOLD_STEP == 0,
            "Порог: от {THRESHOLD_STEP} до {MAX_THRESHOLD} с шагом {THRESHOLD_STEP}."
        );
        for index in 0..self.binds.len() {
            let name = Binding::parse(&self.binds[index])?.name;
            ensure!(
                !self.binds[..index].contains(&name),
                "{name} уже назначена. Выберите другую клавишу."
            );
            self.binds[index] = name;
        }
        Ok(())
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        let target = directory.join(SETTINGS_FILE);
        let temporary = directory.join(format!("{SETTINGS_FILE}.{}", Uuid::new_v4()));
        let contents = serde_json::to_vec_pretty(self)?;
        let result = fs::write(&temporary, contents).and_then(|_| fs::rename(&temporary, target));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result.context("Не удалось записать настройки. Проверьте права на папку приложения.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_old_keys_and_prefers_saved_settings() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path();
        assert_eq!(Settings::load(path)?, Settings::default());
        fs::write(path.join("hotkeys.txt"), "\u{feff}F3\r\nF8\r\nF9\r\n")?;
        let mut settings = Settings::load(path)?;
        assert_eq!(settings.binds, ["F3", "F8", "F9", "F7"]);
        fs::write(path.join(SETTINGS_FILE), r#"{"threshold":350}"#)?;
        assert_eq!(Settings::load(path)?.microphone, None);
        assert!(Settings::load(path)?.translate_to_english);
        settings.save(path)?;
        settings.binds[0] = "Ctrl+G".into();
        settings.model = Model::Large;
        settings.threshold = 600;
        settings.microphone = Some(Input {
            id: "endpoint".into(),
            name: "USB микрофон".into(),
        });
        settings.save(path)?;
        assert_eq!(settings, Settings::load(path)?);
        assert_eq!(fs::read_dir(path)?.count(), 2);
        Ok(())
    }

    #[test]
    fn invalid_settings_do_not_replace_the_file() -> Result<()> {
        let directory = tempfile::tempdir()?;
        for contents in [
            r#"{"model":"invalid"}"#,
            r#"{"translate_to_english":"false"}"#,
            r#"{"threshold":75}"#,
            r#"{"binds":["F6","F8","f6","F7"]}"#,
        ] {
            let path = directory.path().join(SETTINGS_FILE);
            fs::write(&path, contents)?;
            assert!(Settings::load(directory.path()).is_err());
            assert_eq!(fs::read_to_string(path)?, contents);
        }
        Ok(())
    }
}
