use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::component::ThemeMode;
use serde::{Deserialize, Serialize};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

impl ColorScheme {
    pub fn to_theme_mode(self) -> ThemeMode {
        match self {
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
        }
    }

    pub fn from_theme_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::Light,
            ThemeMode::Dark => Self::Dark,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub color_scheme: ColorScheme,
}

/// Returns the OS-standard `config.json` path for `todo-txt-rs`.
pub fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("todo-txt-rs").join("config.json"))
}

impl AppConfig {
    /// Loads config from `path`, falling back to `Default` if missing or invalid.
    pub fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&content).unwrap_or_default()
    }

    /// Atomically writes config as pretty-printed JSON to `path`.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let mut json = serde_json::to_string_pretty(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        json.push('\n');

        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".config.{}.{}.tmp", std::process::id(), seq));

        let write_result = (|| -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            let _ = file.sync_all();
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Err(_rename_err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            fs::write(path, json.as_bytes())?;
        }

        Ok(())
    }

    /// Loads config from the OS app config directory, falling back to `Default`.
    pub fn load() -> Self {
        config_path()
            .map(|path| Self::load_from(&path))
            .unwrap_or_default()
    }

    /// Saves config to the OS app config directory.
    pub fn save(&self) -> io::Result<()> {
        let Some(path) = config_path() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "could not determine OS config directory",
            ));
        };
        self.save_to(&path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn missing_config_returns_default_light() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("todo-txt-rs").join("config.json");
        assert_eq!(
            AppConfig::load_from(&path),
            AppConfig {
                color_scheme: ColorScheme::Light
            }
        );
    }

    #[test]
    fn round_trip_save_and_load_creates_parent_dirs() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("nested").join("todo-txt-rs").join("config.json");

        let dark = AppConfig {
            color_scheme: ColorScheme::Dark,
        };
        dark.save_to(&path).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"color_scheme\": \"dark\""));
        assert_eq!(AppConfig::load_from(&path), dark);

        let light = AppConfig {
            color_scheme: ColorScheme::Light,
        };
        light.save_to(&path).unwrap();
        let raw_light = fs::read_to_string(&path).unwrap();
        assert!(raw_light.contains("\"color_scheme\": \"light\""));
        assert_eq!(AppConfig::load_from(&path), light);
    }

    #[test]
    fn malformed_or_partial_json_falls_back_gracefully() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");

        fs::write(&path, "{not valid json").unwrap();
        assert_eq!(AppConfig::load_from(&path), AppConfig::default());

        fs::write(&path, "{}").unwrap();
        assert_eq!(AppConfig::load_from(&path), AppConfig::default());
    }
}
