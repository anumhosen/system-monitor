use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayPosition {
    #[default]
    TaskbarBottom,
    TaskbarTop,
    TopLeft,
    TopRight,
}

impl OverlayPosition {
    pub fn label(self) -> &'static str {
        match self {
            Self::TaskbarBottom => "Bottom taskbar",
            Self::TaskbarTop => "Top taskbar",
            Self::TopLeft => "Screen top left",
            Self::TopRight => "Screen top right",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub minimize_to_tray: bool,
    pub start_with_windows: bool,
    pub theme: ThemeMode,
    pub overlay_enabled: bool,
    pub show_cpu: bool,
    pub show_ram: bool,
    pub show_network: bool,
    pub overlay_position: OverlayPosition,
    pub right_offset: u32,
    pub update_interval_ms: u32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            minimize_to_tray: true,
            start_with_windows: false,
            theme: ThemeMode::Dark,
            overlay_enabled: true,
            show_cpu: true,
            show_ram: true,
            show_network: true,
            overlay_position: OverlayPosition::TaskbarBottom,
            right_offset: 240,
            update_interval_ms: 1000,
        }
    }
}

impl AppSettings {
    pub fn load() -> Result<Self, String> {
        let path = settings_path()?;
        match std::fs::read_to_string(&path) {
            Ok(contents) => serde_json::from_str(&contents)
                .map_err(|error| format!("Could not parse {}: {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("Could not read {}: {error}", path.display())),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = settings_path()?;
        let parent = path
            .parent()
            .ok_or_else(|| "Settings path has no parent directory.".to_owned())?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
        let contents = serde_json::to_string_pretty(self)
            .map_err(|error| format!("Could not serialize settings: {error}"))?;
        std::fs::write(&path, contents)
            .map_err(|error| format!("Could not write {}: {error}", path.display()))
    }
}

fn settings_path() -> Result<PathBuf, String> {
    dirs_next::config_dir()
        .map(|path| path.join("system-monitor").join("settings.json"))
        .ok_or_else(|| "Could not locate the user configuration directory.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::{AppSettings, OverlayPosition};

    #[test]
    fn partial_settings_preserve_defaults_for_new_fields() {
        let settings: AppSettings =
            serde_json::from_str(r#"{"overlay_enabled":false}"#).expect("valid settings");
        assert!(settings.minimize_to_tray);
        assert!(!settings.overlay_enabled);
        assert!(settings.show_cpu);
        assert!(settings.show_ram);
        assert!(settings.show_network);
        assert_eq!(settings.overlay_position, OverlayPosition::TaskbarBottom);
        assert_eq!(settings.right_offset, 240);
        assert_eq!(settings.update_interval_ms, 1000);
    }
}
