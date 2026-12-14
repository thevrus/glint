//! Persistent app config (one JSON file in the app config dir): last zone colours,
//! user presets, adaptive settings.
use crate::adaptive::Adaptive;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub builtin: bool,
    /// A built-in preset the user has changed. Set on the way out, never read from the file.
    #[serde(default, skip_deserializing)]
    pub edited: bool,
    #[serde(default)]
    pub icon: String,
    pub front_on: bool,
    pub brightness: u16,
    pub temperature: u16,
    pub back_on: bool,
    pub back_brightness: u8,
    pub zones: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Config {
    pub zones: Option<Vec<String>>,
    pub presets: Vec<Preset>,
    pub adaptive: Adaptive,
    /// Inverted so that a config written before updates existed still checks.
    pub skip_update_check: bool,
    /// A version the user chose to skip: background checks do not open the update window for it.
    pub skip_version: Option<String>,
    pub camera: crate::camera::Camera,
    pub away: crate::away::Away,
    pub hotkeys: crate::hotkeys::Hotkeys,
    /// Left click on the menu bar icon opens the plain menu instead of the panel.
    pub plain_menu: bool,
}

impl Preset {
    /// Values the light accepts. A preset from an older or hand-edited config may hold ones it
    /// refuses.
    pub fn clamped(mut self) -> Self {
        self.brightness = self.brightness.clamp(30, 400);
        self.temperature = snap_temp(self.temperature);
        self.back_brightness = self.back_brightness.clamp(1, 100);
        self
    }
}

impl Config {
    /// The saved zone colours, or white.
    pub fn zones_or_white(&self) -> Vec<String> {
        self.zones.clone().unwrap_or_else(default_zones)
    }
}

pub struct Store {
    path: PathBuf,
    pub cfg: Config,
}

impl Store {
    pub fn load(dir: PathBuf) -> Store {
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("config.json");
        let cfg = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Store { path, cfg }
    }

    pub fn save(&self) {
        let tmp = self.path.with_extension("json.tmp");
        if let Ok(s) = serde_json::to_string_pretty(&self.cfg) {
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    // from_str_radix alone would take a sign, so "+12345" would pass as a colour
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

pub fn to_hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Zones on the back light.
pub const ZONES: usize = 7;

pub fn default_zones() -> Vec<String> {
    vec!["#ffffff".to_string(); ZONES]
}

/// The light takes temperatures in steps of 100 K inside its range; anything else is refused.
pub fn snap_temp(k: u16) -> u16 {
    ((k + 50) / 100 * 100).clamp(2700, 6500)
}

/// The seven zones numbered 1..=7, as the light takes them. A bad or missing colour is white.
pub fn numbered(zones: &[String]) -> Vec<(u8, [u8; 3])> {
    (0..ZONES).map(|i| (i as u8 + 1, zones.get(i).and_then(|h| parse_hex(h)).unwrap_or([255; 3]))).collect()
}

/// A zone list of the wrong length is not trusted: start again from white.
pub fn zones_or_default(zones: Vec<String>) -> Vec<String> {
    if zones.len() == ZONES { zones } else { default_zones() }
}

fn ramp(from: [u8; 3], to: [u8; 3]) -> Vec<String> {
    (0..ZONES)
        .map(|i| {
            let t = i as f32 / (ZONES - 1) as f32;
            let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
            to_hex([m(from[0], to[0]), m(from[1], to[1]), m(from[2], to[2])])
        })
        .collect()
}

pub fn builtins() -> Vec<Preset> {
    let p = |id: &str, name: &str, icon: &str, fo, br, t, bo, bb, zones: Vec<String>| Preset {
        id: id.into(),
        name: name.into(),
        builtin: true,
        edited: false,
        icon: icon.into(),
        front_on: fo,
        brightness: br,
        temperature: t,
        back_on: bo,
        back_brightness: bb,
        zones,
    };
    vec![
        p("daylight", "Daylight", "sun", true, 240, 5600, false, 30, vec!["#fff4e8".into(); ZONES]),
        p("warm", "Warm", "bulb", true, 160, 3200, false, 30, vec!["#ffb46b".into(); ZONES]),
        p("evening", "Soft Evening", "moon", true, 70, 2700, true, 25, ramp([0xff, 0x8a, 0x3d], [0xff, 0xc2, 0x7a])),
        p("call", "Video Call", "video", true, 280, 4800, true, 35, vec!["#ffe6cc".into(); ZONES]),
        p("focus", "Cool Focus", "focus", true, 330, 6200, false, 30, vec!["#e8f1ff".into(); ZONES]),
        p("sunset", "Sunset", "sunset", true, 90, 2900, true, 70, ramp([0xd6, 0x22, 0x2e], [0xff, 0xa8, 0x3a])),
    ]
}

/// The built-in presets, each replaced by the user's version if they changed it, then the
/// user's own. A changed built-in is stored with the built-in's id and keeps its place.
pub fn merge_presets(saved: Vec<Preset>) -> Vec<Preset> {
    let mut out: Vec<Preset> = builtins()
        .into_iter()
        .map(|b| match saved.iter().find(|u| u.id == b.id) {
            Some(u) => Preset { builtin: true, edited: true, icon: b.icon, ..u.clone() },
            None => b,
        })
        .collect();
    let ids: Vec<String> = out.iter().map(|b| b.id.clone()).collect();
    out.extend(saved.into_iter().filter(|u| !ids.contains(&u.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(id: &str, name: &str, brightness: u16) -> Preset {
        Preset { id: id.into(), name: name.into(), brightness, builtin: false, edited: false, icon: "slider".into(), ..builtins()[0].clone() }
    }

    #[test]
    fn a_changed_builtin_replaces_the_original_in_place() {
        let all = merge_presets(vec![saved("u1", "Mine", 100), saved("warm", "My Warm", 333)]);
        assert_eq!(all.len(), builtins().len() + 1);
        let warm = &all[1];
        assert_eq!((warm.id.as_str(), warm.name.as_str(), warm.brightness), ("warm", "My Warm", 333));
        assert!(warm.builtin && warm.edited);
        assert_eq!(warm.icon, "bulb", "keeps the built-in's icon");
        assert!(!all[0].edited);
        assert_eq!(all.last().unwrap().id, "u1");
        assert!(!all.last().unwrap().builtin);
    }

    #[test]
    fn edited_is_never_read_from_the_config() {
        let mut p = saved("u1", "Mine", 100);
        p.edited = true;
        let back: Preset = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert!(!back.edited);
    }

    #[test]
    fn hex_parses_only_six_hex_digits() {
        assert_eq!(parse_hex("#ff8a3d"), Some([0xff, 0x8a, 0x3d]));
        assert_eq!(parse_hex(" FF8A3D "), Some([0xff, 0x8a, 0x3d]));
        for bad in ["", "#fff", "#ff8a3d00", "gggggg", "+12345", "-12345"] {
            assert_eq!(parse_hex(bad), None, "{bad:?}");
        }
        assert_eq!(parse_hex(&to_hex([1, 20, 255])), Some([1, 20, 255]));
    }
}
