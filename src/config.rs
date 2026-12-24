use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::component::ThemeMode;
use serde::{Deserialize, Serialize};

use crate::todo::SortOrder;

pub const MAX_RECENT_FILES: usize = 10;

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

fn default_true() -> bool {
    true
}

/// Trims whitespace and strips an optional leading `v` from a skipped version string.
pub fn normalize_skipped_version(raw: Option<String>) -> Option<String> {
    raw.and_then(|value| {
        let trimmed = value.trim();
        let stripped = trimmed.strip_prefix('v').unwrap_or(trimmed).trim();
        if stripped.is_empty() {
            None
        } else {
            Some(stripped.to_string())
        }
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    #[serde(default = "default_true")]
    pub auto_check: bool,
    #[serde(default = "default_true")]
    pub auto_download: bool,
    pub skipped_version: Option<String>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            auto_download: true,
            skipped_version: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub color_scheme: ColorScheme,
    pub sort_order: SortOrder,
    pub recent_files: Vec<PathBuf>,
    pub updates: UpdateConfig,
}

/// Formats a recent file path as `(file_name, parent_dir_display)`, replacing `home` with `~`.
pub fn format_recent_file_display(path: &Path, home: Option<&Path>) -> (String, Option<String>) {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.display().to_string());

    let parent_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|parent| {
            if let Some(home) = home
                && let Ok(rel) = parent.strip_prefix(home)
            {
                if rel.as_os_str().is_empty() {
                    "~".to_string()
                } else {
                    Path::new("~").join(rel).display().to_string()
                }
            } else {
                parent.display().to_string()
            }
        });

    (file_name, parent_dir)
}

/// Formats a list of recent file paths for display, showing the parent directory
/// only for entries whose filename appears more than once in `paths`.
pub fn format_recent_files_display(
    paths: &[PathBuf],
    home: Option<&Path>,
) -> Vec<(String, Option<String>)> {
    let entries: Vec<(String, Option<String>)> = paths
        .iter()
        .map(|p| format_recent_file_display(p, home))
        .collect();

    let mut counts: HashMap<String, usize> = HashMap::with_capacity(entries.len());
    for (name, _) in &entries {
        *counts.entry(name.to_lowercase()).or_insert(0) += 1;
    }

    entries
        .into_iter()
        .map(|(name, parent)| {
            let show_parent = counts.get(&name.to_lowercase()).copied().unwrap_or(0) > 1;
            (name, if show_parent { parent } else { None })
        })
        .collect()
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
        let mut cfg: Self = serde_json::from_str(&content).unwrap_or_default();
        cfg.updates.skipped_version = normalize_skipped_version(cfg.updates.skipped_version);
        cfg
    }

    pub fn set_skipped_update_version(&mut self, version: Option<String>) {
        self.updates.skipped_version = normalize_skipped_version(version);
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

    /// Records `path` as the most recently opened file, deduplicating and capping
    /// at [`MAX_RECENT_FILES`]. Returns `true` if `recent_files` changed.
    pub fn record_recent_file(&mut self, path: PathBuf) -> bool {
        if path.as_os_str().is_empty() {
            return false;
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        if self.recent_files.first() == Some(&path)
            && self.recent_files.len() <= MAX_RECENT_FILES
            && self.recent_files[1..].iter().all(|p| p != &path)
        {
            return false;
        }
        self.recent_files.retain(|p| p != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(MAX_RECENT_FILES);
        true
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
                color_scheme: ColorScheme::Light,
                sort_order: SortOrder::Priority,
                recent_files: Vec::new(),
                updates: UpdateConfig::default(),
            }
        );
    }

    #[test]
    fn round_trip_save_and_load_creates_parent_dirs() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("nested").join("todo-txt-rs").join("config.json");

        let dark = AppConfig {
            color_scheme: ColorScheme::Dark,
            sort_order: SortOrder::DueDate,
            recent_files: vec![PathBuf::from("/tmp/a.txt"), PathBuf::from("/tmp/b.txt")],
            updates: UpdateConfig {
                auto_check: false,
                auto_download: false,
                skipped_version: Some("2026.12.24".to_string()),
            },
        };
        dark.save_to(&path).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"color_scheme\": \"dark\""));
        assert!(raw.contains("\"sort_order\": \"due_date\""));
        assert!(raw.contains("\"auto_check\": false"));
        assert!(raw.contains("\"auto_download\": false"));
        assert!(raw.contains("\"skipped_version\": \"2026.12.24\""));
        assert_eq!(AppConfig::load_from(&path), dark);

        let light = AppConfig {
            color_scheme: ColorScheme::Light,
            ..Default::default()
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

        fs::write(&path, r#"{"color_scheme": "dark"}"#).unwrap();
        assert_eq!(
            AppConfig::load_from(&path),
            AppConfig {
                color_scheme: ColorScheme::Dark,
                sort_order: SortOrder::Priority,
                recent_files: Vec::new(),
                updates: UpdateConfig::default(),
            }
        );

        fs::write(&path, r#"{"updates": {}}"#).unwrap();
        let loaded = AppConfig::load_from(&path);
        assert!(loaded.updates.auto_check);
        assert!(loaded.updates.auto_download);
        assert_eq!(loaded.updates.skipped_version, None);

        fs::write(
            &path,
            r#"{"updates": {"auto_check": false, "skipped_version": "  v2027.1.5  "}}"#,
        )
        .unwrap();
        let loaded = AppConfig::load_from(&path);
        assert!(!loaded.updates.auto_check);
        assert!(loaded.updates.auto_download);
        assert_eq!(loaded.updates.skipped_version.as_deref(), Some("2027.1.5"));
    }

    #[test]
    fn normalize_skipped_version_trims_and_strips_leading_v() {
        assert_eq!(normalize_skipped_version(None), None);
        assert_eq!(normalize_skipped_version(Some("".to_string())), None);
        assert_eq!(normalize_skipped_version(Some("   ".to_string())), None);
        assert_eq!(normalize_skipped_version(Some(" v ".to_string())), None);
        assert_eq!(
            normalize_skipped_version(Some("  v2027.1.5  ".to_string())),
            Some("2027.1.5".to_string())
        );
        assert_eq!(
            normalize_skipped_version(Some("2027.1.5".to_string())),
            Some("2027.1.5".to_string())
        );

        let mut cfg = AppConfig::default();
        cfg.set_skipped_update_version(Some(" v2026.12.24 ".to_string()));
        assert_eq!(cfg.updates.skipped_version.as_deref(), Some("2026.12.24"));
        cfg.set_skipped_update_version(Some("   ".to_string()));
        assert_eq!(cfg.updates.skipped_version, None);
    }

    #[test]
    fn round_trip_all_sort_orders() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");

        for order in [
            SortOrder::Priority,
            SortOrder::DueDate,
            SortOrder::CreatedDate,
            SortOrder::FileOrder,
        ] {
            let cfg = AppConfig {
                sort_order: order,
                ..Default::default()
            };
            cfg.save_to(&path).unwrap();
            assert_eq!(AppConfig::load_from(&path).sort_order, order);
        }
    }

    #[test]
    fn record_recent_file_deduplicates_orders_mru_and_truncates() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.record_recent_file(PathBuf::new()));

        let first = PathBuf::from("/tmp/todo-1.txt");
        let second = PathBuf::from("/tmp/todo-2.txt");
        assert!(cfg.record_recent_file(first.clone()));
        assert!(!cfg.record_recent_file(first.clone()));

        assert!(cfg.record_recent_file(second.clone()));
        assert_eq!(
            cfg.recent_files,
            vec![
                std::path::absolute(&second).unwrap(),
                std::path::absolute(&first).unwrap(),
            ]
        );

        // Re-recording an older entry moves it to front without duplicates.
        assert!(cfg.record_recent_file(first.clone()));
        assert_eq!(
            cfg.recent_files,
            vec![
                std::path::absolute(&first).unwrap(),
                std::path::absolute(&second).unwrap(),
            ]
        );

        for i in 0..(MAX_RECENT_FILES + 5) {
            assert!(cfg.record_recent_file(PathBuf::from(format!("/tmp/extra-{i}.txt"))));
        }
        assert_eq!(cfg.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(
            cfg.recent_files[0],
            std::path::absolute(format!("/tmp/extra-{}.txt", MAX_RECENT_FILES + 4)).unwrap()
        );
    }

    #[test]
    fn format_recent_file_display_formats_home_and_non_home_paths() {
        let home = Path::new("/Users/alice");

        assert_eq!(
            format_recent_file_display(Path::new("/Users/alice/todo.txt"), Some(home)),
            ("todo.txt".to_string(), Some("~".to_string()))
        );
        assert_eq!(
            format_recent_file_display(Path::new("/Users/alice/notes/work.txt"), Some(home)),
            (
                "work.txt".to_string(),
                Some(Path::new("~").join("notes").display().to_string())
            )
        );
        assert_eq!(
            format_recent_file_display(Path::new("/opt/lists/errands.txt"), Some(home)),
            (
                "errands.txt".to_string(),
                Some("/opt/lists".to_string())
            )
        );
        assert_eq!(
            format_recent_file_display(Path::new("todo.txt"), Some(home)),
            ("todo.txt".to_string(), None)
        );
    }

    #[test]
    fn format_recent_files_display_hides_parent_for_unique_filenames() {
        let home = Path::new("/Users/alice");

        // Single file -> no parent line
        assert_eq!(
            format_recent_files_display(&[PathBuf::from("/Users/alice/todo.txt")], Some(home)),
            vec![("todo.txt".to_string(), None)]
        );

        // Multiple distinct filenames -> no parent lines
        let unique = vec![
            PathBuf::from("/Users/alice/todo.txt"),
            PathBuf::from("/Users/alice/notes/work.txt"),
            PathBuf::from("/opt/lists/errands.txt"),
        ];
        assert_eq!(
            format_recent_files_display(&unique, Some(home)),
            vec![
                ("todo.txt".to_string(), None),
                ("work.txt".to_string(), None),
                ("errands.txt".to_string(), None),
            ]
        );

        // Duplicate filenames (case-insensitive) -> parent shown only for duplicates
        let mixed = vec![
            PathBuf::from("/Users/alice/todo.txt"),
            PathBuf::from("/Users/alice/notes/work.txt"),
            PathBuf::from("/opt/lists/Todo.txt"),
        ];
        assert_eq!(
            format_recent_files_display(&mixed, Some(home)),
            vec![
                ("todo.txt".to_string(), Some("~".to_string())),
                ("work.txt".to_string(), None),
                ("Todo.txt".to_string(), Some("/opt/lists".to_string())),
            ]
        );
    }
}
