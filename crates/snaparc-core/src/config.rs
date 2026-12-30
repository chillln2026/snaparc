use crate::planner::{ConflictPolicy, SmartExtractMode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DoubleClickAction {
    #[default]
    OpenPreview,
    QuickExtract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMaterial {
    #[default]
    Acrylic,
    Solid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickExtractConfig {
    pub smart_mode: SmartExtractMode,
    pub conflict_policy: ConflictPolicy,
    pub open_folder_after: bool,
    pub move_archive_to_trash: bool,
    /// Suppress floating HUD for ultra-fast extractions finishing under this threshold (ms).
    pub hud_delay_ms: u64,
    /// Encoding override: `"auto"`, `"gb18030"`, `"utf-8"`, `"shift_jis"`, `"big5"`, `"euc-kr"`.
    pub default_encoding: String,
}

impl Default for QuickExtractConfig {
    fn default() -> Self {
        Self {
            smart_mode: SmartExtractMode::Smart,
            conflict_policy: ConflictPolicy::AutoRename,
            open_folder_after: true,
            move_archive_to_trash: false,
            hud_delay_ms: 120,
            default_encoding: "auto".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: ThemeMode,
    pub material: SurfaceMaterial,
    pub show_status_bar: bool,
    pub show_sidebar_tree: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            material: SurfaceMaterial::Acrylic,
            show_status_bar: true,
            show_sidebar_tree: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub double_click_action: DoubleClickAction,
    pub quick_extract: QuickExtractConfig,
    pub appearance: AppearanceConfig,
    /// Max NTFS write worker threads (`0` = automatic `min(cpu_cores, 8)`).
    pub io_threads: usize,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            double_click_action: DoubleClickAction::OpenPreview,
            quick_extract: QuickExtractConfig::default(),
            appearance: AppearanceConfig::default(),
            io_threads: 0,
        }
    }
}

impl AppConfig {
    /// Resolve the config file path: portable `<exe_dir>/snaparc.toml` if present,
    /// otherwise `%APPDATA%/SnapArc/config.toml` (or `$XDG_CONFIG_HOME/snaparc/config.toml`).
    pub fn default_path() -> PathBuf {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let portable = dir.join("snaparc.toml");
            if portable.exists() {
                return portable;
            }
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("SnapArc").join("config.toml");
        }
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("snaparc").join("config.toml");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("snaparc")
                .join("config.toml");
        }
        PathBuf::from("snaparc.toml")
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path()).unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        toml::from_str(&text).map_err(|e| e.to_string())
    }

    pub fn save_default(&self) -> Result<(), String> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, body).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn config_roundtrip() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let cfg = AppConfig {
            double_click_action: DoubleClickAction::QuickExtract,
            quick_extract: QuickExtractConfig {
                move_archive_to_trash: true,
                ..Default::default()
            },
            appearance: AppearanceConfig {
                material: SurfaceMaterial::Solid,
                ..Default::default()
            },
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();

        let loaded = AppConfig::load_from(&path).unwrap();
        assert_eq!(loaded.double_click_action, DoubleClickAction::QuickExtract);
        assert!(loaded.quick_extract.move_archive_to_trash);
        assert_eq!(loaded.appearance.material, SurfaceMaterial::Solid);
    }
}
