//! What the app remembers between runs.

use directories::{ProjectDirs, UserDirs};
use eframe::egui::ThemePreference;
use rustydc::bridge::DEFAULT_HOST;
use rustydc::device::PRESET_COUNT;
use rustydc::overlay::Style;
use rustydc::program::Program;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub port: String,
    pub baud: u32,
    pub address: u8,
    pub bridge_host: String,
    pub bridge_password: String,
    pub interval_ms: u64,
    pub record_only_changes: bool,
    pub overlay_on: bool,
    pub overlay_port: u16,
    pub overlay_style: Style,
    pub theme: ThemePreference,
    pub program: Program,
    pub saved_programs: BTreeMap<String, Program>,
    /// Names for M1 to M6. The supply has nowhere to keep them, so they are
    /// kept here, separately for each model and address.
    pub preset_names: BTreeMap<String, [String; PRESET_COUNT]>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud: 9600,
            address: 1,
            bridge_host: DEFAULT_HOST.into(),
            bridge_password: String::new(),
            interval_ms: 100,
            record_only_changes: false,
            overlay_on: false,
            overlay_port: 8305,
            overlay_style: Style::default(),
            theme: ThemePreference::System,
            program: Program::default(),
            saved_programs: BTreeMap::new(),
            preset_names: BTreeMap::new(),
        }
    }
}

fn path() -> Option<PathBuf> {
    Some(
        ProjectDirs::from("", "", "RustyDC")?
            .config_dir()
            .join("settings.json"),
    )
}

impl Settings {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Written to one side first, so a crash cannot leave half a file.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = path() else { return Ok(()) };
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let draft = path.with_extension("json.new");
        std::fs::write(&draft, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(draft, path)
    }
}

/// Documents/RustyDC, or the nearest thing to it.
pub fn recordings_folder() -> PathBuf {
    UserDirs::new()
        .map(|d| d.document_dir().unwrap_or(d.home_dir()).join("RustyDC"))
        .unwrap_or_else(|| PathBuf::from("RustyDC"))
}
