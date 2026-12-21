//! Configuration: TOML schema, defaults and validation.
//!
//! The file lives at `$XDG_CONFIG_HOME/alloy/config.toml`. A missing file uses
//! defaults silently; an unreadable or invalid file also uses defaults but
//! reports a warning so the app never crashes because of configuration.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::filesystem::entry::{SortKey, SortState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    #[default]
    List,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortField {
    #[default]
    Name,
    Size,
    Type,
    Date,
}

impl SortField {
    pub fn to_sort_key(self) -> SortKey {
        match self {
            Self::Name => SortKey::Name,
            Self::Size => SortKey::Size,
            Self::Type => SortKey::Type,
            Self::Date => SortKey::Date,
        }
    }
}

impl From<SortKey> for SortField {
    fn from(key: SortKey) -> Self {
        match key {
            SortKey::Name => Self::Name,
            SortKey::Size => Self::Size,
            SortKey::Type => Self::Type,
            SortKey::Date => Self::Date,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DeleteMode {
    #[default]
    Trash,
    Permanent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub start_dir: String,
    pub show_hidden: bool,
    pub confirm_delete: bool,
    pub delete_mode: DeleteMode,
    pub images_in_viewer: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            start_dir: "~".to_string(),
            show_hidden: false,
            confirm_delete: true,
            delete_mode: DeleteMode::Trash,
            images_in_viewer: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct View {
    pub mode: ViewMode,
    pub icon_size: i32,
    pub dirs_first: bool,
    pub sort_by: SortField,
    pub sort_desc: bool,
    pub preview: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            mode: ViewMode::List,
            icon_size: 64,
            dirs_first: true,
            sort_by: SortField::Name,
            sort_desc: false,
            preview: true,
        }
    }
}

impl View {
    pub fn sort_state(&self) -> SortState {
        SortState {
            key: self.sort_by.to_sort_key(),
            descending: self.sort_desc,
            dirs_first: self.dirs_first,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Thumbnails {
    pub enabled: bool,
    pub max_px: u32,
    pub memory_cache_mb: u64,
    pub disk_cache_mb: u64,
}

impl Default for Thumbnails {
    fn default() -> Self {
        Self {
            enabled: true,
            max_px: 256,
            memory_cache_mb: 32,
            disk_cache_mb: 256,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Theme {
    pub mode: ThemeMode,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub view: View,
    pub thumbnails: Thumbnails,
    pub theme: Theme,
}

impl Config {
    pub fn default_path() -> PathBuf {
        gtk::glib::user_config_dir().join("alloy/config.toml")
    }

    /// Loads the configuration, returning a warning when the file exists but
    /// cannot be used.
    pub fn load() -> (Self, Option<String>) {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &Path) -> (Self, Option<String>) {
        match fs::read_to_string(path) {
            Ok(text) => match toml::from_str::<Self>(&text) {
                Ok(mut config) => {
                    config.validate();
                    (config, None)
                }
                Err(error) => (
                    Self::default(),
                    Some(format!("{}: {error}", path.display())),
                ),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Self::default(), None),
            Err(error) => (
                Self::default(),
                Some(format!("{}: {error}", path.display())),
            ),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let text = toml::to_string_pretty(self).map_err(|error| error.to_string())?;
        fs::write(path, text).map_err(|error| error.to_string())
    }

    /// Keeps numeric options inside ranges that the UI can handle.
    fn validate(&mut self) {
        self.view.icon_size = self.view.icon_size.clamp(16, 128);
        self.thumbnails.max_px = self.thumbnails.max_px.clamp(32, 1024);
        self.thumbnails.memory_cache_mb = self.thumbnails.memory_cache_mb.clamp(4, 512);
        self.thumbnails.disk_cache_mb = self.thumbnails.disk_cache_mb.min(4096);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn missing_file_uses_defaults_without_warning() {
        let dir = tempdir().unwrap();
        let (config, warning) = Config::load_from(&dir.path().join("nope.toml"));

        assert!(warning.is_none());
        assert_eq!(config.view.mode, ViewMode::List);
        assert_eq!(config.general.start_dir, "~");
    }

    #[test]
    fn partial_file_keeps_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[view]\nmode = \"grid\"\n").unwrap();

        let (config, warning) = Config::load_from(&path);

        assert!(warning.is_none());
        assert_eq!(config.view.mode, ViewMode::Grid);
        assert!(config.general.confirm_delete);
        assert_eq!(config.thumbnails.memory_cache_mb, 32);
    }

    #[test]
    fn invalid_toml_falls_back_to_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[view\nmode = ???").unwrap();

        let (config, warning) = Config::load_from(&path);

        assert!(warning.is_some());
        assert_eq!(config.view.mode, ViewMode::List);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "future_option = 1\n[view]\nmode = \"grid\"\n").unwrap();

        let (config, warning) = Config::load_from(&path);

        assert!(warning.is_none());
        assert_eq!(config.view.mode, ViewMode::Grid);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[view]\nicon_size = 9999\n\n[thumbnails]\nmax_px = 1\nmemory_cache_mb = 0\ndisk_cache_mb = 999999\n",
        )
        .unwrap();

        let (config, warning) = Config::load_from(&path);

        assert!(warning.is_none());
        assert_eq!(config.view.icon_size, 128);
        assert_eq!(config.thumbnails.max_px, 32);
        assert_eq!(config.thumbnails.memory_cache_mb, 4);
        assert_eq!(config.thumbnails.disk_cache_mb, 4096);
    }

    #[test]
    fn round_trip_preserves_every_field() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nested/config.toml");

        let mut config = Config::default();
        config.general.start_dir = "/tmp".to_string();
        config.general.show_hidden = true;
        config.general.delete_mode = DeleteMode::Permanent;
        config.view.mode = ViewMode::Grid;
        config.view.icon_size = 96;
        config.view.sort_by = SortField::Date;
        config.view.sort_desc = true;
        config.thumbnails.enabled = false;
        config.thumbnails.memory_cache_mb = 64;
        config.theme.mode = ThemeMode::Dark;

        config.save_to(&path).unwrap();
        let (loaded, warning) = Config::load_from(&path);

        assert!(warning.is_none());
        assert_eq!(loaded.general.start_dir, "/tmp");
        assert!(loaded.general.show_hidden);
        assert_eq!(loaded.general.delete_mode, DeleteMode::Permanent);
        assert_eq!(loaded.view.mode, ViewMode::Grid);
        assert_eq!(loaded.view.icon_size, 96);
        assert_eq!(loaded.view.sort_by, SortField::Date);
        assert!(loaded.view.sort_desc);
        assert!(!loaded.thumbnails.enabled);
        assert_eq!(loaded.thumbnails.memory_cache_mb, 64);
        assert_eq!(loaded.theme.mode, ThemeMode::Dark);
    }

    #[test]
    fn sort_fields_map_to_sort_keys() {
        for field in [
            SortField::Name,
            SortField::Size,
            SortField::Type,
            SortField::Date,
        ] {
            assert_eq!(SortField::from(field.to_sort_key()), field);
        }
    }

    #[test]
    fn view_builds_the_sort_state() {
        let view = View {
            sort_by: SortField::Size,
            sort_desc: true,
            dirs_first: false,
            ..View::default()
        };
        let state = view.sort_state();

        assert_eq!(state.key, SortKey::Size);
        assert!(state.descending);
        assert!(!state.dirs_first);
    }
}
