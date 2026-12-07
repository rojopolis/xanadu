//! The scope's state that the controls share: its settings (from the knob's menu) and the
//! side tubes' mode. Both live in ~/.local/state/xanadu, which survives reboots on the
//! appliance. The names and colours match prototype/scope-rs/src/settings.rs and scopes.rs.

use std::path::{Path, PathBuf};

pub const SCOPE_MODES: [&str; 5] = ["waveform", "spectrum", "xy", "vu", "chladni"];
pub const PHOSPHORS: [(&str, &str); 4] = [("green", "40ff70"), ("amber", "ffb000"), ("white", "e6eeff"), ("blue", "4fa8ff")];
pub const GREEN: [u8; 3] = [0x40, 0xff, 0x70]; // the scope's default phosphor (P31)

fn state_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state/xanadu")
}

pub fn settings_path() -> PathBuf {
    state_dir().join("settings.json")
}

pub fn scope_mode_path() -> PathBuf {
    state_dir().join("scope-mode")
}

/// The scope's phosphor colour setting as RGB (a colour name, or a hex colour).
pub fn scope_colour() -> [u8; 3] {
    let name = std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("colour").and_then(|c| c.as_str()).map(str::to_string))
        .unwrap_or_else(|| "green".into());
    let hex = PHOSPHORS.iter().find(|p| p.0 == name).map_or(name.as_str(), |p| p.1);
    parse_hex(hex).unwrap_or(GREEN)
}

fn parse_hex(hex: &str) -> Option<[u8; 3]> {
    if hex.len() != 6 {
        return None;
    }
    let ch = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    Some([ch(0)?, ch(2)?, ch(4)?])
}

/// The side tubes' mode, as the scope reads it.
pub fn scope_mode() -> &'static str {
    let mode = std::fs::read_to_string(scope_mode_path()).unwrap_or_default();
    SCOPE_MODES.iter().find(|m| **m == mode.trim()).copied().unwrap_or(SCOPE_MODES[0])
}

pub fn next_scope_mode() -> std::io::Result<()> {
    let i = SCOPE_MODES.iter().position(|m| *m == scope_mode()).unwrap_or(0);
    write_atomic(&scope_mode_path(), format!("{}\n", SCOPE_MODES[(i + 1) % SCOPE_MODES.len()]).as_bytes())
}

/// Write via a temporary file and rename, so readers never see half a file.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}
