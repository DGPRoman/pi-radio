//! Settings changed from the phone: weather location and screen colors.
//! Stations live in mpd's playlist and Wi-Fi in NetworkManager, not here.
use log::warn;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;

/// Screen color slots: label for the settings page, default RGB.
pub const COLORS: [(&str, u32); 10] = [
    ("Background", 0x000000),
    ("Station name", 0xEBEBEB),
    ("Track title", 0xFFA000),
    ("Status, volume, list", 0x646464),
    ("Accent: play mark, volume bar", 0xFFA000),
    ("Selected row", 0x313952),
    ("Clock digits", 0xEBEBEB),
    ("Clock colon", 0xFFA000),
    ("Temperature", 0xFFA000),
    ("Weather condition", 0xEBEBEB),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub location: Option<Location>,
    /// One RGB value per [`COLORS`] slot.
    pub colors: Vec<u32>,
    /// 5..=100 %; the backlight is always on, so colors are scaled instead.
    pub brightness: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            location: None,
            colors: default_colors(),
            brightness: 100,
        }
    }
}

pub fn default_colors() -> Vec<u32> {
    COLORS.iter().map(|c| c.1).collect()
}

fn path() -> PathBuf {
    // systemd's StateDirectory=pi-radio sets this
    let dir = std::env::var_os("STATE_DIRECTORY").unwrap_or_else(|| "/var/lib/pi-radio".into());
    PathBuf::from(dir).join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let mut s: Settings = match std::fs::read(path()) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                warn!("settings: {e}; using defaults");
                Settings::default()
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Settings::default(),
            Err(e) => {
                warn!("settings: {e}; using defaults");
                Settings::default()
            }
        };
        s.fix();
        s
    }

    /// Keep values in range after loading an older or hand-edited file.
    fn fix(&mut self) {
        if self.colors.len() != COLORS.len() {
            self.colors = default_colors();
        }
        self.brightness = self.brightness.clamp(5, 100);
    }

    pub fn save(&self) -> io::Result<()> {
        let p = path();
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_get_defaults() {
        let mut s: Settings = serde_json::from_str(r#"{"colors":[1,2],"brightness":0}"#).unwrap();
        s.fix();
        assert_eq!(s.colors, default_colors());
        assert_eq!(s.brightness, 5);
        assert_eq!(s.location, None);
    }
}
