//! config.json in the data folder. Unknown keys are kept as they are, so the
//! file stays readable by older and newer versions of the app.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::paths::data_dir;

/// Ask the phone's encoder for real-time, no-buffering mode (Android 11+).
pub const LOW_LATENCY_OPTIONS: &str = "priority:int=0,latency:int=0,max-bframes:int=0";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub adb: String,
    pub serial: String,
    pub keymap: String,
    pub max_size: u32,
    pub bit_rate: u32,
    pub codec: String,
    pub pc_audio: bool,
    pub phone_audio: bool,
    pub audio_buffer_ms: u32,
    pub scale_filter: String,
    pub max_fps: u32,
    pub hw_decode: String,
    pub wifi_bit_rate: u32,
    pub wifi_max_size: u32,
    pub video_encoder: String,
    pub codec_options: String,
    pub config_version: u32,
    pub window_width: u32,
    pub screen_off_on_start: bool,
    pub phone_keymapper: bool,
    pub vsync: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            adb: String::new(),
            serial: String::new(),
            keymap: "keymaps/codm_mp.json".into(),
            max_size: 0,
            bit_rate: 16_000_000,
            codec: "h264".into(),
            pc_audio: true,
            phone_audio: false,
            audio_buffer_ms: 50,
            scale_filter: "BICUBIC".into(),
            max_fps: 0,
            hw_decode: "auto".into(),
            wifi_bit_rate: 8_000_000,
            wifi_max_size: 1920,
            video_encoder: String::new(),
            codec_options: LOW_LATENCY_OPTIONS.into(),
            config_version: 3,
            window_width: 0,
            screen_off_on_start: false,
            phone_keymapper: false,
            vsync: false,
            extra: Map::new(),
        }
    }
}

fn path() -> std::path::PathBuf {
    data_dir().join("config.json")
}

pub fn load() -> Config {
    crate::paths::ensure_user_keymaps();
    let p = path();
    let Ok(text) = std::fs::read_to_string(&p) else {
        let cfg = Config::default();
        save(&cfg);
        return cfg;
    };
    let mut cfg: Config = match serde_json::from_str(&text) {
        Ok(c) => c,
        Err(e) => {
            crate::log!("config.json could not be read ({e}); using defaults for this run");
            return Config::default();
        }
    };
    if cfg.config_version < 3 {
        // v1.3: uncapped fps (was 60), low-latency encoder options
        if cfg.max_fps == 60 {
            cfg.max_fps = 0;
        }
        if cfg.scale_filter == "LANCZOS" {
            cfg.scale_filter = "BICUBIC".into();
        }
        if cfg.codec_options.is_empty() {
            cfg.codec_options = LOW_LATENCY_OPTIONS.into();
        }
        cfg.config_version = 3;
        save(&cfg);
    }
    cfg
}

pub fn save(cfg: &Config) {
    if let Ok(text) = serde_json::to_string_pretty(cfg) {
        if let Err(e) = std::fs::write(path(), text) {
            crate::log!("Could not save config.json: {e}");
        }
    }
}

impl Config {
    pub fn keymap_path(&self) -> std::path::PathBuf {
        let p = std::path::Path::new(&self.keymap);
        if p.is_absolute() { p.to_path_buf() } else { data_dir().join(p) }
    }
}
