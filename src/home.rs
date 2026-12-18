//! The home screen: phone status, Play, Wi-Fi setup, settings and the log.
//! Same layout and settings as the Python version's home window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::adb::Adb;
use crate::config::Config;
use crate::gfx::{Gfx, Rgba};
use crate::keymap;
use crate::paths::{data_dir, recent_logs};

const BG: Rgba = (16, 18, 24, 255);
const CARD: Rgba = (28, 31, 40, 255);
const CARD_HOVER: Rgba = (38, 42, 54, 255);
const TEXT: Rgba = (235, 236, 240, 255);
const MUTED: Rgba = (140, 146, 160, 255);
const ACCENT: Rgba = (255, 170, 40, 255);
const GREEN: Rgba = (60, 190, 100, 255);
const RED: Rgba = (230, 80, 80, 255);

pub const QUALITY: [(&str, u32, u32); 4] = [
    ("Sharpest (full 2460, may cap fps)", 0, 16_000_000),
    ("Smooth 90 fps (1920)", 1920, 12_000_000),
    ("Fastest (1600)", 1600, 8_000_000),
    ("Lowest delay (1280)", 1280, 6_000_000),
];
pub const SOUND: [(&str, bool, bool); 3] =
    [("PC headset", true, false), ("PC + phone (Android 13+)", true, true), ("Phone only", false, false)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Play,
    EditLayout,
    Wifi,
    OpenFolder,
    Update,
    Setting(&'static str),
}

#[derive(Clone, Debug)]
pub struct Device {
    pub serial: String,
    pub state: String,
    pub model: String,
}

/// What the background scanner found.
#[derive(Default)]
pub struct Scan {
    pub devices: Vec<Device>,
    pub status: String,
}

pub struct Home {
    pub scan: Arc<Mutex<Scan>>,
    pub paused: Arc<AtomicBool>,
    pub busy: Arc<Mutex<String>>,
    pub error: String,
    pub update_text: Arc<Mutex<String>>,
    pub update: Arc<Mutex<Option<crate::updater::Release>>>,
    hits: Vec<(f32, f32, f32, f32, Action, bool)>,
}

impl Home {
    pub fn new() -> Home {
        Home {
            scan: Arc::new(Mutex::new(Scan { devices: Vec::new(), status: "Looking for adb...".into() })),
            paused: Arc::new(AtomicBool::new(false)),
            busy: Arc::new(Mutex::new(String::new())),
            error: String::new(),
            update_text: Arc::new(Mutex::new("Checking for updates...".into())),
            update: Arc::new(Mutex::new(None)),
            hits: Vec::new(),
        }
    }

    /// Every 2 s: which phones does adb see? Also re-tries a saved Wi-Fi phone.
    pub fn start_scanning(&self, adb: Option<Adb>, adb_error: String, saved_serial: String) {
        let scan = self.scan.clone();
        let paused = self.paused.clone();
        let Some(adb) = adb else {
            scan.lock().unwrap().status = format!("adb problem: {adb_error}");
            return;
        };
        std::thread::spawn(move || {
            let mut last_wifi_try: Option<Instant> = None;
            loop {
                if !paused.load(Ordering::SeqCst) {
                    let mut devices = list_devices(&adb);
                    let ready = |d: &Vec<Device>| d.iter().any(|x| x.serial == saved_serial && x.state == "device");
                    if saved_serial.contains(':')
                        && !ready(&devices)
                        && last_wifi_try.is_none_or(|t| t.elapsed() > Duration::from_secs(15))
                    {
                        last_wifi_try = Some(Instant::now());
                        scan.lock().unwrap().status = format!("Trying Wi-Fi {saved_serial}...");
                        adb.connect(&saved_serial);
                        devices = list_devices(&adb);
                    }
                    let status = describe(&devices);
                    let mut s = scan.lock().unwrap();
                    s.devices = devices;
                    s.status = status;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
    }

    pub fn phone_ready(&self) -> bool {
        self.scan.lock().unwrap().devices.iter().any(|d| d.state == "device")
    }

    pub fn usb_phone(&self) -> bool {
        self.scan.lock().unwrap().devices.iter().any(|d| d.state == "device" && !d.serial.contains(':'))
    }

    pub fn click(&self, x: f32, y: f32) -> Option<Action> {
        self.hits
            .iter()
            .find(|(hx, hy, hw, hh, _, enabled)| *enabled && x >= *hx && y >= *hy && x < hx + hw && y < hy + hh)
            .map(|h| h.4)
    }

    fn hover(mouse: (f32, f32), x: f32, y: f32, w: f32, h: f32) -> bool {
        mouse.0 >= x && mouse.1 >= y && mouse.0 < x + w && mouse.1 < y + h
    }

    fn button(&mut self, g: &mut Gfx, label: &str, rect: (f32, f32, f32, f32), action: Action, primary: bool, enabled: bool, mouse: (f32, f32)) {
        let (x, y, w, h) = rect;
        let u = g.scale;
        let hov = enabled && Self::hover(mouse, x, y, w, h);
        let col = if primary {
            if !enabled { (60, 70, 66, 255) } else if hov { (85, 215, 125, 255) } else { GREEN }
        } else if hov {
            (58, 63, 78, 255)
        } else {
            (44, 48, 60, 255)
        };
        g.round_rect(x, y, w, h, 10.0 * u, col);
        let size = if primary { 24.0 } else { 18.0 };
        let (tw, th) = g.measure(label, size);
        g.text(label, x + (w - tw) / 2.0 - 3.0, y + (h - th) / 2.0 - 1.0, size, if enabled { TEXT } else { MUTED }, false);
        self.hits.push((x, y, w, h, action, enabled));
    }

    pub fn draw(&mut self, g: &mut Gfx, cfg: &Config, mouse: (f32, f32)) {
        self.hits.clear();
        let u = g.scale;
        let (w, h) = g.output_size();
        g.clear(BG);
        g.ui = true;
        g.text("CODM PC", 40.0 * u, 26.0 * u, 40.0, ACCENT, false);
        g.text(&format!("v{}", crate::VERSION), 40.0 * u, 80.0 * u, 14.0, MUTED, false);

        let ready = self.phone_ready();
        let status = self.scan.lock().unwrap().status.clone();
        g.disc(48.0 * u, 122.0 * u, 7.0 * u, if ready { GREEN } else { RED });
        g.text(&status, 62.0 * u, 110.0 * u, 18.0, TEXT, false);

        let busy = self.busy.lock().unwrap().clone();
        let idle = busy.is_empty();
        let row_y = 150.0 * u;
        let bh = 64.0 * u;
        self.button(g, "PLAY", (40.0 * u, row_y, 230.0 * u, bh), Action::Play, true, ready && idle, mouse);
        self.button(g, "Edit layout", (282.0 * u, row_y, 180.0 * u, bh), Action::EditLayout, false, ready && idle, mouse);
        let usb = self.usb_phone();
        self.button(g, "Set up Wi-Fi", (474.0 * u, row_y, 180.0 * u, bh), Action::Wifi, false, usb && idle, mouse);
        self.button(g, "Settings folder", (666.0 * u, row_y, 194.0 * u, bh), Action::OpenFolder, false, true, mouse);

        let upd_text = self.update_text.lock().unwrap().clone();
        let (tw, _) = g.measure(&upd_text, 14.0);
        g.text(&upd_text, w - tw - 40.0 * u, 88.0 * u, 14.0, MUTED, false);
        let update = self.update.lock().unwrap().as_ref().map(|r| r.version.clone());
        if let Some(ver) = update {
            self.button(g, &format!("Update to {ver}"), (w - 240.0 * u, 34.0 * u, 200.0 * u, 44.0 * u), Action::Update, false, idle, mouse);
        }

        g.text("SETTINGS (click to change)", 40.0 * u, 232.0 * u, 14.0, MUTED, false);
        let mut y = 260.0 * u;
        for (label, value, key) in setting_rows(cfg) {
            let (rx, rw, rh) = (40.0 * u, w - 80.0 * u, 44.0 * u);
            let hov = idle && Self::hover(mouse, rx, y, rw, rh);
            g.round_rect(rx, y, rw, rh, 8.0 * u, if hov { CARD_HOVER } else { CARD });
            g.text(label, rx + 12.0 * u, y + 10.0 * u, 18.0, TEXT, false);
            let v = format!("{value}  >");
            let (vw, _) = g.measure(&v, 18.0);
            g.text(&v, rx + rw - vw - 12.0 * u, y + 10.0 * u, 18.0, ACCENT, false);
            self.hits.push((rx, y, rw, rh, Action::Setting(key), idle));
            y += 52.0 * u;
        }
        y += 8.0 * u;
        if !busy.is_empty() {
            g.text(&busy, 40.0 * u, y, 18.0, ACCENT, false);
        } else if !self.error.is_empty() {
            let e: String = self.error.chars().take(110).collect();
            g.text(&e, 40.0 * u, y, 18.0, RED, false);
        } else {
            g.text("In game: ` = lock mouse,  F2 = edit layout,  F7 = next profile,  F3 = help", 40.0 * u, y, 14.0, MUTED, false);
        }
        g.ui = false; // the log is easier to read in the monospace font
        let top = y + 34.0 * u;
        let line_h = 18.0 * u;
        let n = (((h - top) / line_h).floor().max(1.0)) as usize;
        for (i, l) in recent_logs(n).iter().enumerate() {
            let l: String = l.chars().take(140).collect();
            g.text(&l, 40.0 * u, top + i as f32 * line_h, 12.5, (100, 105, 120, 255), false);
        }
        g.present();
    }
}

fn list_devices(adb: &Adb) -> Vec<Device> {
    let Ok(out) = adb.run_opts(&["devices", "-l"], false, Duration::from_secs(10), false) else {
        return Vec::new();
    };
    out.lines()
        .skip(1)
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 {
                return None;
            }
            let model = parts
                .iter()
                .find_map(|p| p.strip_prefix("model:"))
                .map(|m| m.replace('_', " "))
                .unwrap_or_default();
            Some(Device { serial: parts[0].into(), state: parts[1].into(), model })
        })
        .collect()
}

fn describe(devices: &[Device]) -> String {
    if let Some(d) = devices.iter().find(|d| d.state == "device") {
        let how = if d.serial.contains(':') { "Wi-Fi" } else { "USB" };
        let model = if d.model.is_empty() { "Phone" } else { &d.model };
        return format!("{model} connected by {how}");
    }
    if devices.iter().any(|d| d.state == "unauthorized") {
        return "Unlock your phone and tap Allow on the USB debugging prompt".into();
    }
    "No phone. Plug in USB (USB debugging on) or set up Wi-Fi".into()
}

pub fn profile_name(rel: &str) -> String {
    let p = data_dir().join(rel);
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())
}

fn setting_rows(c: &Config) -> Vec<(&'static str, String, &'static str)> {
    let q = QUALITY.iter().position(|x| x.1 == c.max_size && x.2 == c.bit_rate);
    let snd = SOUND
        .iter()
        .position(|x| x.1 == c.pc_audio && (x.2 == c.phone_audio || !x.1))
        .unwrap_or(0);
    vec![
        ("Picture quality", q.map(|i| QUALITY[i].0.to_string()).unwrap_or_else(|| "Custom (config.json)".into()), "quality"),
        ("Video codec", if c.codec == "h265" { "H.265 (sharper)" } else { "H.264 (works everywhere)" }.into(), "codec"),
        ("Game sound", SOUND[snd].0.into(), "sound"),
        ("Phone screen while playing", if c.screen_off_on_start { "Off (saves battery)" } else { "On" }.into(), "screen"),
        (
            "Controls",
            if c.phone_keymapper { "Keymapper app on the phone (OTG)" } else { "CODM PC keymapper (built in)" }.into(),
            "controls",
        ),
        ("Button layout (profile)", profile_name(&c.keymap), "keymap"),
    ]
}

/// Click on a setting row: go to its next value.
pub fn cycle(c: &mut Config, key: &str) {
    match key {
        "quality" => {
            let q = QUALITY.iter().position(|x| x.1 == c.max_size && x.2 == c.bit_rate);
            let next = QUALITY[q.map(|i| (i + 1) % QUALITY.len()).unwrap_or(0)];
            c.max_size = next.1;
            c.bit_rate = next.2;
        }
        "codec" => c.codec = if c.codec == "h265" { "h264".into() } else { "h265".into() },
        "sound" => {
            let cur = SOUND.iter().position(|x| x.1 == c.pc_audio && (x.2 == c.phone_audio || !x.1)).unwrap_or(0);
            let next = SOUND[(cur + 1) % SOUND.len()];
            c.pc_audio = next.1;
            c.phone_audio = next.2;
        }
        "controls" => c.phone_keymapper = !c.phone_keymapper,
        "screen" => c.screen_off_on_start = !c.screen_off_on_start,
        "keymap" => {
            let maps: Vec<String> = keymap::profiles()
                .iter()
                .filter_map(|p| p.strip_prefix(data_dir()).ok().map(|r| r.to_string_lossy().replace('\\', "/")))
                .collect();
            if !maps.is_empty() {
                let i = maps.iter().position(|m| *m == c.keymap);
                c.keymap = maps[i.map(|i| (i + 1) % maps.len()).unwrap_or(0)].clone();
            }
        }
        _ => {}
    }
    crate::config::save(c);
}

/// Phone must be on USB once. Switches adb to TCP and connects.
pub fn setup_wifi(adb: &mut Adb) -> Result<String, String> {
    let devs = adb.devices()?;
    let usb = devs
        .iter()
        .find(|(s, st)| st == "device" && !s.contains(':'))
        .map(|(s, _)| s.clone())
        .ok_or("Plug the phone in with USB first (USB debugging on).")?;
    adb.serial = usb;
    let ip = phone_wifi_ip(adb);
    if ip.is_empty() {
        return Err("Could not find the phone's Wi-Fi IP. Is Wi-Fi on?".into());
    }
    adb.run(&["tcpip", "5555"])?;
    std::thread::sleep(Duration::from_secs(2));
    let addr = format!("{ip}:5555");
    for _ in 0..5 {
        if adb.connect(&addr) {
            return Ok(addr);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err(format!("adb connect {addr} failed. Are the PC and phone on the same Wi-Fi?"))
}

fn phone_wifi_ip(adb: &Adb) -> String {
    let t = Duration::from_secs(10);
    if let Ok(out) = adb.run_opts(&["shell", "ip", "-f", "inet", "addr", "show", "wlan0"], false, t, true) {
        for line in out.lines() {
            if let Some(rest) = line.trim().strip_prefix("inet ") {
                if let Some(ip) = rest.split('/').next() {
                    return ip.trim().to_string();
                }
            }
        }
    }
    if let Ok(out) = adb.run_opts(&["shell", "ip", "route"], false, t, true) {
        for line in out.lines() {
            if line.contains("wlan") {
                if let Some(after) = line.split(" src ").nth(1) {
                    return after.split_whitespace().next().unwrap_or("").to_string();
                }
            }
        }
    }
    String::new()
}

/// Which app is in front on the phone ("com.garena.game.codm"), from
/// `dumpsys window` output.
pub fn focused_package(out: &str) -> Option<String> {
    for line in out.lines() {
        for tok in line.split_whitespace() {
            let Some((pkg, _)) = tok.split_once('/') else { continue };
            let pkg = pkg.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
            let valid = pkg.contains('.')
                && pkg.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && pkg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
                && !pkg.ends_with('.')
                && !pkg.contains("..");
            if valid {
                return Some(pkg.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_focused_app() {
        let out = "  mCurrentFocus=Window{4f2a u0 com.garena.game.codm/com.unity3d.player.UnityPlayerActivity}\n  mFocusedApp=ActivityRecord{1b u0 com.garena.game.codm/.Main t12}";
        assert_eq!(super::focused_package(out).as_deref(), Some("com.garena.game.codm"));
        assert_eq!(super::focused_package("mCurrentFocus=null"), None);
    }
}
