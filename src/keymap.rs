//! Keymap files (keymaps\*.json). Positions are fractions of the landscape
//! screen (0..1), so a keymap works at any mirror resolution. The format is
//! the same one the Python versions wrote; unknown keys are kept.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

pub const CODM_APPS: [&str; 4] = [
    "com.garena.game.codm",
    "com.activision.callofduty.shooter",
    "com.vng.codmvn",
    "com.tencent.tmgp.kr.codm",
];

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Keymap {
    #[serde(default = "d_name")]
    pub name: String,
    #[serde(default = "d_toggle")]
    pub toggle_key: String,
    #[serde(default = "d_look")]
    pub look: Option<Look>,
    #[serde(default = "d_joystick")]
    pub joystick: Option<Joystick>,
    #[serde(default)]
    pub buttons: Vec<Button>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<Vec<String>>,
    #[serde(default = "d_format")]
    pub format: u32,
    /// A new finger never reuses the phone's pointer id of one lifted less
    /// than this long ago (see mapper.rs). 34 ms = 2 frames at 60 fps.
    #[serde(default = "d_reuse")]
    pub touch_reuse_ms: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Look {
    pub anchor: [f64; 2],
    pub sens_x: f64,
    pub sens_y: f64,
    pub radius: f64,
    pub idle_release_ms: f64,
    pub recenter_gap_ms: f64,
    pub press_settle_ms: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            anchor: [0.62, 0.45],
            sens_x: 1.0,
            sens_y: 1.0,
            radius: 0.42,
            idle_release_ms: 1000.0,
            recenter_gap_ms: 20.0,
            press_settle_ms: 17.0,
            extra: Map::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Joystick {
    pub center: [f64; 2],
    pub radius: f64,
    pub up: String,
    pub left: String,
    pub down: String,
    pub right: String,
    pub sprint_key: String,
    pub sprint_radius: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Joystick {
    fn default() -> Self {
        Joystick {
            center: [0.14, 0.72],
            radius: 0.08,
            up: "w".into(),
            left: "a".into(),
            down: "s".into(),
            right: "d".into(),
            sprint_key: String::new(),
            sprint_radius: 0.16,
            extra: Map::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Button {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub key: String,
    #[serde(default = "d_pos")]
    pub pos: [f64; 2],
    #[serde(default = "d_mode")]
    pub mode: String,
    #[serde(default = "d_size")]
    pub size: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn d_name() -> String { "New keymap".into() }
fn d_toggle() -> String { "`".into() }
fn d_look() -> Option<Look> { Some(Look::default()) }
fn d_joystick() -> Option<Joystick> { Some(Joystick::default()) }
fn d_format() -> u32 { 1 }
fn d_reuse() -> f64 { 34.0 }
fn d_pos() -> [f64; 2] { [0.5, 0.5] }
fn d_mode() -> String { "hold".into() }
fn d_size() -> f64 { 0.045 }

pub fn load(path: &Path) -> Result<Keymap, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut km: Keymap =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if km.format < 2 {
        // v1.1 smoothness fix: bigger aim area, longer aim hold, no sprint lock
        if let Some(lk) = km.look.as_mut() {
            lk.radius = lk.radius.max(0.42);
            lk.idle_release_ms = lk.idle_release_ms.max(1000.0);
        }
        if let Some(js) = km.joystick.as_mut() {
            js.radius = js.radius.min(0.08);
            js.sprint_key.clear();
        }
        km.format = 2;
    }
    if km.format < 3 {
        // v1.2: profiles switch by themselves for the app on the phone
        if km.apps.is_none() && km.name.to_lowercase().contains("codm") {
            km.apps = Some(CODM_APPS.iter().map(|s| s.to_string()).collect());
        }
        km.format = 3;
    }
    if km.apps.is_none() {
        km.apps = Some(Vec::new());
    }
    for b in km.buttons.iter_mut() {
        if b.name.is_empty() {
            b.name = if b.key.is_empty() { "?".into() } else { b.key.clone() };
        }
    }
    Ok(km)
}

pub fn save(km: &Keymap, path: &Path) -> Result<(), String> {
    let text = serde_json::to_string_pretty(km).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// All keymap files in the data folder, sorted by name.
pub fn profiles() -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(crate::paths::keymaps_dir())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn bundled_keymap_round_trips() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let km = super::load(&root.join("keymaps/codm_mp.json")).unwrap();
        assert!(!km.buttons.is_empty());
        assert!(km.look.is_some() && km.joystick.is_some());
        let tmp = std::env::temp_dir().join("codm_km_test.json");
        super::save(&km, &tmp).unwrap();
        let again = super::load(&tmp).unwrap();
        assert_eq!(serde_json::to_value(&km).unwrap(), serde_json::to_value(&again).unwrap());
    }

    #[test]
    fn null_look_means_no_aim_area() {
        let tmp = std::env::temp_dir().join("codm_km_null.json");
        std::fs::write(&tmp, r#"{"name":"x","look":null,"format":3,"buttons":[{"key":"e","pos":[0.5,0.5]}]}"#).unwrap();
        let km = super::load(&tmp).unwrap();
        assert!(km.look.is_none());
        assert!(km.joystick.is_some());
        assert_eq!(km.buttons[0].name, "e");
        assert_eq!(km.buttons[0].mode, "hold");
        let text = serde_json::to_string(&km).unwrap();
        assert!(text.contains("\"look\":null"));
    }
}
