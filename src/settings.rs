use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    /// Opening an archive shows its contents instead of extracting it.
    pub look_first: bool,
    /// Extract here instead of next to the archive.
    pub dest: Option<PathBuf>,
    pub open_folder: bool,
    pub recycle: bool,
    pub auto_update: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { look_first: false, dest: None, open_folder: true, recycle: false, auto_update: true }
    }
}

pub fn folder() -> PathBuf {
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME"));
    base.map_or_else(std::env::temp_dir, PathBuf::from).join("Zipwell")
}

impl Settings {
    pub fn load() -> Self {
        fs::read(folder().join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = fs::create_dir_all(folder());
        let _ = fs::write(folder().join("settings.json"), serde_json::to_vec_pretty(self).unwrap());
    }
}
