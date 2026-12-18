//! The window: connects to the phone, shows the video and turns keyboard and
//! mouse into touches. Modes: menu (mouse clicks are taps) and game (mouse
//! locked, keymap active).

use sdl3_sys::everything::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::adb::{Adb, find_adb};
use crate::audio::AudioPlayer;
use crate::config::{self, Config};
use crate::gfx::{Gfx, Rgba};
use crate::keymap::{self, Keymap};
use crate::keys;
use crate::log;
use crate::mapper::{DOWN, KeyMapper, MOVE, UP};
use crate::phone::{self, Phone};

const PASSTHROUGH_ID: i64 = 99;
const BG: Rgba = (12, 12, 16, 255);
const WHITE: Rgba = (255, 255, 255, 255);

const HELP_LINES: [&str; 4] = [
    "`  game mode on/off (locks the mouse)",
    "F1 show buttons   F3 help   F4 delay/fps",
    "F5/F6 look speed -/+   F7 next profile   F8 phone screen off/on",
    "F11 fullscreen   Esc / right click (menu mode) = Back",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Menu,
    Game,
}

struct Wake(u32);

impl Wake {
    fn push(&self) {
        unsafe {
            let mut ev: SDL_Event = std::mem::zeroed();
            ev.r#type = self.0;
            SDL_PushEvent(&mut ev);
        }
    }
}

pub struct App {
    window: *mut SDL_Window,
    gfx: Gfx,
    cfg: Config,
    keymap_path: PathBuf,
    mapper: KeyMapper,
    phone: Option<Phone>,
    connecting: Option<Receiver<Result<Phone, String>>>,
    status: Arc<Mutex<String>>,
    retry_at: Option<Instant>,
    audio: Option<Arc<AudioPlayer>>,
    wake_type: u32,
    mode: Mode,
    show_overlay: bool,
    show_help: bool,
    show_debug: bool,
    toast: (String, Instant),
    passthrough_down: bool,
    screen_on: bool,
    held_scancodes: HashMap<String, SDL_Scancode>,
    window_video_size: (u32, u32),
    epoch: Instant,
    // stats
    shown: u64,
    loops: u64,
    stats: String,
    stats_t: Instant,
    stats_prev: (u64, u64, u64),
    lat: Option<[f64; 4]>,
    last_draw: Instant,
    quit: bool,
}

fn connect(cfg: &Config, status: &Mutex<String>, wake: Arc<Wake>, audio: Option<Arc<AudioPlayer>>) -> Result<Phone, String> {
    let set = |s: &str| *status.lock().unwrap() = s.to_string();
    set("Looking for your phone...");
    let mut adb = Adb::new(find_adb(&cfg.adb)?);
    adb.pick_device(&cfg.serial)?;
    set(&format!("Starting mirror on {} ...", adb.serial));
    let wifi = adb.serial.contains(':');
    let (mut max_size, mut bit_rate) = (cfg.max_size, cfg.bit_rate);
    if wifi {
        // Wi-Fi carries less, and a smaller stream arrives sooner
        bit_rate = bit_rate.min(cfg.wifi_bit_rate);
        if cfg.wifi_max_size > 0 && (max_size == 0 || max_size > cfg.wifi_max_size) {
            max_size = cfg.wifi_max_size;
        }
        log!("Wi-Fi mode: {max_size} px, {} Mbps", bit_rate / 1_000_000);
    }
    let make_opts = |codec_options: &str| phone::Options {
        max_size,
        bit_rate,
        max_fps: cfg.max_fps,
        port: 27199,
        video_encoder: cfg.video_encoder.clone(),
        codec_options: codec_options.to_string(),
        codec: if cfg.codec == "h265" { "h265".into() } else { "h264".into() },
        audio: audio.is_some(),
        phone_audio: cfg.phone_audio,
        hw_decode: cfg.hw_decode != "off",
    };
    let start = |opts: phone::Options| -> Result<Phone, String> {
        let w = wake.clone();
        let on_audio: Option<Box<dyn Fn(&[u8]) + Send>> = audio.clone().map(|a| {
            Box::new(move |pcm: &[u8]| a.push(pcm)) as Box<dyn Fn(&[u8]) + Send>
        });
        let p = Phone::start(adb.clone(), opts, Box::new(move || w.push()), on_audio)?;
        // the encoder is set up after the connection: wait for real video
        let t = Instant::now();
        while p.shared.is_alive()
            && p.shared.decoded.load(std::sync::atomic::Ordering::Relaxed) == 0
            && t.elapsed() < Duration::from_secs(8)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !p.shared.is_alive() || p.shared.decoded.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            let err = p.shared.error.lock().unwrap().clone();
            return Err(err.unwrap_or_else(|| "The phone stopped sending video".into()));
        }
        Ok(p)
    };
    match start(make_opts(&cfg.codec_options)) {
        Ok(p) => Ok(p),
        Err(e) if !cfg.codec_options.is_empty() => {
            // this phone's encoder may not like the low-latency options
            log!("Start failed ({e}); retrying without encoder options");
            std::thread::sleep(Duration::from_millis(300));
            start(make_opts(""))
        }
        Err(e) => Err(e),
    }
}

impl App {
    pub fn new(window: *mut SDL_Window, renderer: *mut SDL_Renderer, cfg: Config) -> App {
        let keymap_path = cfg.keymap_path();
        let km = keymap::load(&keymap_path).unwrap_or_else(|e| {
            log!("Could not load keymap: {e}");
            serde_json::from_str::<Keymap>("{}").unwrap()
        });
        let audio = if cfg.pc_audio {
            match AudioPlayer::new(cfg.audio_buffer_ms) {
                Ok(a) => Some(Arc::new(a)),
                Err(e) => {
                    log!("No PC sound (sound stays on the phone): {e}");
                    None
                }
            }
        } else {
            None
        };
        let wake_type = unsafe { SDL_RegisterEvents(1) };
        let mut gfx = Gfx::new(renderer);
        gfx.scale = unsafe { SDL_GetWindowDisplayScale(window) }.max(1.0);
        let now = Instant::now();
        App {
            window,
            gfx,
            cfg,
            keymap_path,
            mapper: KeyMapper::new(km),
            phone: None,
            connecting: None,
            status: Arc::new(Mutex::new(String::new())),
            retry_at: Some(now),
            audio,
            wake_type,
            mode: Mode::Menu,
            show_overlay: false,
            show_help: true,
            show_debug: false,
            toast: (String::new(), now),
            passthrough_down: false,
            screen_on: true,
            held_scancodes: HashMap::new(),
            window_video_size: (0, 0),
            epoch: now,
            shown: 0,
            loops: 0,
            stats: String::new(),
            stats_t: now,
            stats_prev: (0, 0, 0),
            lat: None,
            last_draw: now,
            quit: false,
        }
    }

    fn say(&mut self, text: &str, secs: f32) {
        log!("{text}");
        self.toast = (text.to_string(), Instant::now() + Duration::from_secs_f32(secs));
    }

    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    fn video_size(&self) -> (u32, u32) {
        self.phone.as_ref().map(|p| p.shared.video_size()).unwrap_or((0, 0))
    }

    /// Where the video goes in the window, in pixels (letterboxed).
    fn video_rect(&self) -> SDL_FRect {
        let (ww, wh) = self.gfx.output_size();
        let (vw, vh) = self.video_size();
        if vw == 0 {
            return SDL_FRect { x: 0.0, y: 0.0, w: ww, h: wh };
        }
        let s = (ww / vw as f32).min(wh / vh as f32);
        let (w, h) = ((vw as f32 * s).round(), (vh as f32 * s).round());
        SDL_FRect { x: ((ww - w) / 2.0).floor(), y: ((wh - h) / 2.0).floor(), w, h }
    }

    /// Window coordinates (events) to pixels (rendering).
    fn to_pixels(&self, x: f32, y: f32) -> (f32, f32) {
        let (mut w, mut h) = (0, 0);
        unsafe { SDL_GetWindowSize(self.window, &mut w, &mut h) };
        let (ow, oh) = self.gfx.output_size();
        if w <= 0 || h <= 0 {
            return (x, y);
        }
        (x * ow / w as f32, y * oh / h as f32)
    }

    fn send_touches(&mut self) {
        if self.mapper.out.is_empty() {
            return;
        }
        let touches = std::mem::take(&mut self.mapper.out);
        if let Some(p) = self.phone.as_ref() {
            for (action, pid, x, y) in &touches {
                p.touch(*action, *pid, *x, *y);
            }
        }
        self.mapper.out = touches;
        self.mapper.out.clear();
    }

    fn set_mode(&mut self, mode: Mode) {
        self.mapper.release_all();
        self.send_touches();
        self.held_scancodes.clear();
        if self.passthrough_down {
            if let Some(p) = self.phone.as_ref() {
                p.touch(UP, PASSTHROUGH_ID, 0.0, 0.0);
            }
            self.passthrough_down = false;
        }
        self.mode = mode;
        let game = mode == Mode::Game;
        if game {
            self.show_help = false;
        }
        unsafe { SDL_SetWindowRelativeMouseMode(self.window, game) };
        match mode {
            Mode::Game => self.say("GAME MODE - press ` to free the mouse", 2.5),
            Mode::Menu => self.say("Menu mode - mouse clicks are taps", 2.5),
        }
    }

    fn save_keymap(&mut self) {
        if let Err(e) = keymap::save(&self.mapper.km, &self.keymap_path) {
            self.say(&format!("Could not save: {e}"), 4.0);
        }
    }

    fn switch_profile(&mut self, path: PathBuf) {
        match keymap::load(&path) {
            Ok(km) => {
                self.mapper.set_keymap(km);
                self.send_touches();
                self.keymap_path = path.clone();
                let rel = path
                    .strip_prefix(crate::paths::data_dir())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| path.to_string_lossy().to_string());
                self.cfg.keymap = rel;
                config::save(&self.cfg);
                let name = self.mapper.km.name.clone();
                self.say(&format!("Profile: {name}"), 2.5);
            }
            Err(e) => self.say(&format!("Could not load profile: {e}"), 4.0),
        }
    }

    fn next_profile(&mut self) {
        let files = keymap::profiles();
        if files.is_empty() {
            return;
        }
        let idx = files.iter().position(|f| *f == self.keymap_path);
        let next = files[idx.map(|i| (i + 1) % files.len()).unwrap_or(0)].clone();
        if next != self.keymap_path {
            self.switch_profile(next);
        }
    }

    // ------------------------------------------------------------ events

    /// Keys that work in every mode. Returns true if used.
    fn global_key(&mut self, name: &str, sc: SDL_Scancode) -> bool {
        if name == self.mapper.km.toggle_key {
            if self.phone.is_some() {
                self.set_mode(if self.mode == Mode::Game { Mode::Menu } else { Mode::Game });
            }
            return true;
        }
        match sc {
            SDL_SCANCODE_F1 => self.show_overlay = !self.show_overlay,
            SDL_SCANCODE_F2 => self.say("The layout editor comes in the next test build (use v1.4.0 for now)", 4.0),
            SDL_SCANCODE_F3 => self.show_help = !self.show_help,
            SDL_SCANCODE_F4 => self.show_debug = !self.show_debug,
            SDL_SCANCODE_F5 | SDL_SCANCODE_F6 => {
                let f = if sc == SDL_SCANCODE_F6 { 1.1 } else { 1.0 / 1.1 };
                let Some(lk) = self.mapper.km.look.as_mut() else { return true };
                lk.sens_x = (lk.sens_x * f * 1000.0).round() / 1000.0;
                lk.sens_y = (lk.sens_y * f * 1000.0).round() / 1000.0;
                let s = lk.sens_x;
                self.save_keymap();
                self.say(&format!("Look speed {s:.2} (saved)"), 2.5);
            }
            SDL_SCANCODE_F7 => self.next_profile(),
            SDL_SCANCODE_F8 => {
                self.screen_on = !self.screen_on;
                if let Some(p) = self.phone.as_ref() {
                    p.set_screen_power(self.screen_on);
                }
                let s = if self.screen_on { "Phone screen on" } else { "Phone screen off (still mirroring)" };
                self.say(s, 2.5);
            }
            SDL_SCANCODE_F11 => unsafe {
                let fs = SDL_GetWindowFlags(self.window).0 & SDL_WINDOW_FULLSCREEN.0 != 0;
                SDL_SetWindowFullscreen(self.window, !fs);
            },
            SDL_SCANCODE_ESCAPE if self.mode == Mode::Menu => {
                if let Some(p) = self.phone.as_ref() {
                    p.back();
                }
            }
            _ => return false,
        }
        true
    }

    fn handle_event(&mut self, ev: &SDL_Event, motion: &mut (f64, f64)) {
        let ty = unsafe { ev.r#type };
        if ty == self.wake_type {
            return;
        }
        let ty = SDL_EventType(ty);
        match ty {
            SDL_EVENT_QUIT => self.quit = true,
            SDL_EVENT_WINDOW_FOCUS_LOST => {
                if self.mode == Mode::Game {
                    self.set_mode(Mode::Menu);
                }
            }
            SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED => {
                self.gfx.scale = unsafe { SDL_GetWindowDisplayScale(self.window) }.max(1.0);
            }
            SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
                let k = unsafe { ev.key };
                let name = keys::key_name(k.key, k.scancode);
                if k.down {
                    if k.repeat {
                        return;
                    }
                    if self.global_key(&name, k.scancode) {
                        return;
                    }
                    if self.mode == Mode::Game {
                        self.held_scancodes.insert(name.clone(), k.scancode);
                        if self.mapper.key_down(&name) {
                            self.set_mode(Mode::Menu);
                        }
                    }
                } else if self.mode == Mode::Game {
                    self.held_scancodes.remove(&name);
                    self.mapper.key_up(&name);
                }
            }
            SDL_EVENT_MOUSE_MOTION => {
                let m = unsafe { ev.motion };
                if self.mode == Mode::Game {
                    motion.0 += m.xrel as f64;
                    motion.1 += m.yrel as f64;
                } else if self.passthrough_down {
                    let (x, y) = self.to_phone(m.x, m.y);
                    if let Some(p) = self.phone.as_ref() {
                        p.touch(MOVE, PASSTHROUGH_ID, x, y);
                    }
                }
            }
            SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                let b = unsafe { ev.button };
                if self.mode == Mode::Game {
                    if let Some(name) = keys::mouse_name(b.button) {
                        if b.down {
                            if self.mapper.key_down(name) {
                                self.set_mode(Mode::Menu);
                            }
                        } else {
                            self.mapper.key_up(name);
                        }
                    }
                    return;
                }
                let Some(p) = self.phone.as_ref() else { return };
                let (x, y) = self.to_phone(b.x, b.y);
                let (px, py) = self.to_pixels(b.x, b.y);
                let r = self.video_rect();
                let inside = px >= r.x && py >= r.y && px < r.x + r.w && py < r.y + r.h;
                match (b.button as i32, b.down) {
                    (1, true) if inside => {
                        p.touch(DOWN, PASSTHROUGH_ID, x, y);
                        self.passthrough_down = true;
                    }
                    (1, false) if self.passthrough_down => {
                        p.touch(UP, PASSTHROUGH_ID, x, y);
                        self.passthrough_down = false;
                    }
                    (3, true) => p.back(),
                    _ => {}
                }
            }
            SDL_EVENT_MOUSE_WHEEL => {
                let w = unsafe { ev.wheel };
                if self.mode == Mode::Game && w.y != 0.0 {
                    self.mapper.key_down(if w.y > 0.0 { "wheel_up" } else { "wheel_down" });
                }
            }
            _ => {}
        }
    }

    fn to_phone(&self, wx: f32, wy: f32) -> (f64, f64) {
        let (px, py) = self.to_pixels(wx, wy);
        let r = self.video_rect();
        let (vw, vh) = self.video_size();
        (((px - r.x) / r.w * vw as f32) as f64, ((py - r.y) / r.h * vh as f32) as f64)
    }

    // ------------------------------------------------------------ window

    /// Size the window to the phone's orientation (at start and when the
    /// phone rotates, e.g. CODM switching to landscape).
    fn fit_window(&mut self) {
        let (vw, vh) = self.video_size();
        if vw == 0 {
            return;
        }
        self.window_video_size = (vw, vh);
        let name = self.phone.as_ref().map(|p| p.device_name.clone()).unwrap_or_default();
        let title = std::ffi::CString::new(format!("CODM PC - {name} ({vw}x{vh} {})", self.cfg.codec)).unwrap_or_default();
        unsafe {
            SDL_SetWindowTitle(self.window, title.as_ptr());
            if SDL_GetWindowFlags(self.window).0 & SDL_WINDOW_FULLSCREEN.0 != 0 {
                return; // fullscreen already letterboxes any orientation
            }
            let display = SDL_GetDisplayForWindow(self.window);
            let mut b: SDL_Rect = std::mem::zeroed();
            if !SDL_GetDisplayUsableBounds(display, &mut b) {
                return;
            }
            let density = SDL_GetWindowPixelDensity(self.window).max(0.1);
            let (vwf, vhf) = (vw as f32, vh as f32);
            let (w, h) = if self.cfg.window_width > 0 && vw >= vh {
                let w = self.cfg.window_width as f32 / density;
                (w, w * vhf / vwf)
            } else {
                // as big as fits in 90% of the screen, keeping the phone's shape
                let s = (b.w as f32 * 0.9 / vwf).min(b.h as f32 * 0.9 / vhf);
                (vwf * s, vhf * s)
            };
            SDL_SetWindowSize(self.window, w.round() as i32, h.round() as i32);
            SDL_SetWindowPosition(self.window, SDL_WINDOWPOS_CENTERED_MASK as i32, SDL_WINDOWPOS_CENTERED_MASK as i32);
        }
    }

    // ------------------------------------------------------------ drawing

    fn draw(&mut self) {
        self.gfx.clear(BG);
        let (ww, wh) = self.gfx.output_size();
        let r = self.video_rect();
        if self.phone.is_some() && self.gfx.video.is_some() {
            self.gfx.draw_video(r);
        } else {
            let msg = self.status.lock().unwrap().clone();
            let (tw, _) = self.gfx.measure(&msg, 20.0);
            self.gfx.text(&msg, ((ww - tw) / 2.0).max(10.0), wh / 2.0 - 20.0, 20.0, WHITE, false);
            let hint = "Phone: USB debugging on, plugged in and unlocked.";
            let (hw, _) = self.gfx.measure(hint, 14.0);
            self.gfx.text(hint, ((ww - hw) / 2.0).max(10.0), wh / 2.0 + 16.0, 14.0, (170, 170, 180, 255), false);
        }
        if self.phone.is_some() {
            if self.show_overlay {
                self.draw_overlay(r);
            }
            if self.show_debug {
                self.draw_debug(r);
            }
            let mut y = 8.0;
            if self.show_help {
                for line in HELP_LINES {
                    let (_, h) = self.gfx.text(line, 10.0, y, 14.0, WHITE, true);
                    y += h + 2.0;
                }
            }
            let (badge, col) = match self.mode {
                Mode::Game => ("GAME", (60, 200, 90, 255)),
                Mode::Menu => ("MENU", (200, 200, 60, 255)),
            };
            let (bw, _) = self.gfx.measure(badge, 18.0);
            self.gfx.text(badge, ww - bw - 16.0, 8.0, 18.0, col, true);
        }
        if !self.toast.0.is_empty() && Instant::now() < self.toast.1 {
            let t = self.toast.0.clone();
            self.gfx.text(&t, 10.0, wh - 30.0 * self.gfx.scale, 18.0, WHITE, true);
        }
        self.gfx.present();
        self.last_draw = Instant::now();
    }

    fn short_key(key: &str) -> String {
        match key {
            "mouse_left" => "LMB".into(),
            "mouse_right" => "RMB".into(),
            "mouse_middle" => "MMB".into(),
            "mouse_x1" => "M4".into(),
            "mouse_x2" => "M5".into(),
            "wheel_up" => "WhUp".into(),
            "wheel_down" => "WhDn".into(),
            "left ctrl" => "Ctrl".into(),
            "left shift" => "Shift".into(),
            "left alt" => "Alt".into(),
            "space" => "Space".into(),
            "escape" => "Esc".into(),
            "tab" => "Tab".into(),
            "return" => "Enter".into(),
            "caps lock" => "Caps".into(),
            "" => "-".into(),
            k if k.chars().count() == 1 => k.to_uppercase(),
            k => k.to_string(),
        }
    }

    fn draw_overlay(&mut self, r: SDL_FRect) {
        let to_win = |p: [f64; 2]| (r.x + p[0] as f32 * r.w, r.y + p[1] as f32 * r.h);
        let km = self.mapper.km.clone();
        if let Some(js) = km.joystick.as_ref() {
            let (x, y) = to_win(js.center);
            let rad = js.radius as f32 * r.h;
            self.gfx.disc(x, y, rad, (80, 160, 255, 50));
            self.gfx.circle(x, y, rad, 2.0, (80, 160, 255, 220));
            let label = format!("{}{}{}{}", Self::short_key(&js.up), Self::short_key(&js.left), Self::short_key(&js.down), Self::short_key(&js.right));
            let (tw, th) = self.gfx.measure(&label, 13.0);
            self.gfx.text(&label, x - tw / 2.0, y - th / 2.0, 13.0, WHITE, true);
        }
        if let Some(lk) = km.look.as_ref() {
            let (x, y) = to_win(lk.anchor);
            self.gfx.circle(x, y, lk.radius as f32 * r.h, 1.0, (255, 90, 90, 120));
            self.gfx.disc(x, y, 5.0, (255, 90, 90, 220));
        }
        for b in &km.buttons {
            let (x, y) = to_win(b.pos);
            let rad = (b.size as f32 * r.h).max(8.0);
            let col = match b.mode.as_str() {
                "free_mouse" => (70, 220, 120, 255),
                "tap" => (255, 255, 255, 255),
                _ => (255, 170, 40, 255),
            };
            self.gfx.disc(x, y, rad, (col.0, col.1, col.2, 45));
            self.gfx.circle(x, y, rad, 2.0, col);
            let label = Self::short_key(&b.key);
            let (tw, th) = self.gfx.measure(&label, 13.0);
            self.gfx.text(&label, x - tw / 2.0, y - th / 2.0, 13.0, WHITE, true);
        }
    }

    fn draw_debug(&mut self, r: SDL_FRect) {
        let (_, wh) = self.gfx.output_size();
        let line = 22.0 * self.gfx.scale;
        let stats = if self.stats.is_empty() { "measuring...".to_string() } else { self.stats.clone() };
        self.gfx.text(&stats, 10.0, wh - 2.0 * line - 34.0, 14.0, WHITE, true);
        if let (Some(l), Some(p)) = (self.lat, self.phone.as_ref()) {
            let kind = *p.shared.decoder_kind.lock().unwrap();
            let s = format!(
                "PC delay: {:.1} ms  (decode {:.1} [{kind}], upload {:.1}, to screen {:.1})   + phone encode + cable/Wi-Fi + monitor",
                l[3], l[0], l[1], l[2]
            );
            self.gfx.text(&s, 10.0, wh - 4.0 * line - 34.0, 14.0, WHITE, true);
        }
        let held: Vec<String> = {
            let mut v: Vec<String> = self.mapper.held.iter().cloned().collect();
            v.sort();
            v
        };
        let s = format!(
            "aim: {}   keys: {}",
            self.mapper.look_state.name(),
            if held.is_empty() { "-".to_string() } else { held.join(" ") }
        );
        self.gfx.text(&s, 10.0, wh - 3.0 * line - 34.0, 14.0, WHITE, true);
        let (vw, vh) = self.video_size();
        if vw == 0 {
            return;
        }
        let active = self.mapper.active.clone();
        for (pid, (x, y)) in active {
            let wx = r.x + x as f32 / vw as f32 * r.w;
            let wy = r.y + y as f32 / vh as f32 * r.h;
            let col = match pid {
                1 | 3 => (255, 80, 80, 255),
                2 => (80, 160, 255, 255),
                _ => WHITE,
            };
            self.gfx.circle(wx, wy, 9.0, 3.0, col);
        }
        if let Some(lk) = self.mapper.km.look.clone() {
            let (ax, ay) = (r.x + lk.anchor[0] as f32 * r.w, r.y + lk.anchor[1] as f32 * r.h);
            self.gfx.circle(ax, ay, lk.radius as f32 * r.h, 1.0, (255, 80, 80, 255));
        }
    }

    // ------------------------------------------------------------ session

    fn start_connecting(&mut self) {
        let (tx, rx) = channel();
        let cfg = self.cfg.clone();
        let status = self.status.clone();
        let wake = Arc::new(Wake(self.wake_type));
        let audio = self.audio.clone();
        std::thread::spawn(move || {
            let res = connect(&cfg, &status, wake.clone(), audio);
            let _ = tx.send(res);
            wake.push();
        });
        self.connecting = Some(rx);
        self.retry_at = None;
    }

    fn poll_connecting(&mut self) {
        let Some(rx) = self.connecting.as_ref() else { return };
        let Ok(res) = rx.try_recv() else { return };
        self.connecting = None;
        match res {
            Ok(p) => {
                self.phone = Some(p);
                self.mapper.release_all();
                self.mapper.out.clear();
                self.screen_on = true;
                self.fit_window();
                if self.cfg.screen_off_on_start {
                    self.screen_on = false;
                    if let Some(p) = self.phone.as_ref() {
                        p.set_screen_power(false);
                    }
                }
                if self.cfg.phone_keymapper {
                    self.say("Phone keymapper mode comes in a later test build; using the PC keymap", 5.0);
                } else {
                    self.say("Menu mode. Open a match, then press ` for game mode.", 5.0);
                }
            }
            Err(e) => {
                log!("Connect failed: {e}");
                *self.status.lock().unwrap() = e;
                self.retry_at = Some(Instant::now() + Duration::from_secs(3));
            }
        }
    }

    fn end_session(&mut self) {
        if self.mode == Mode::Game {
            self.set_mode(Mode::Menu);
        }
        self.mapper.release_all();
        self.send_touches();
        if let Some(p) = self.phone.take() {
            if !self.screen_on && p.shared.is_alive() {
                p.set_screen_power(true);
                std::thread::sleep(Duration::from_millis(100));
            }
            let err = p.shared.error.lock().unwrap().clone();
            p.stop();
            if let Some(e) = err {
                *self.status.lock().unwrap() = format!("Disconnected: {e}. Reconnecting...");
            }
        }
        self.gfx.video = None;
        self.window_video_size = (0, 0);
    }

    // ------------------------------------------------------------ main loop

    pub fn run(&mut self) {
        let mut last_resync = Instant::now();
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        while !self.quit {
            // wait for input or a new frame; wake often while the aim finger
            // has timers running
            let timeout = if self.mode == Mode::Game && self.mapper.busy() {
                1
            } else if self.phone.is_some() {
                8
            } else {
                50
            };
            let mut motion = (0.0f64, 0.0f64);
            unsafe {
                if SDL_WaitEventTimeout(&mut ev, timeout) {
                    self.handle_event(&ev, &mut motion);
                    while SDL_PollEvent(&mut ev) {
                        self.handle_event(&ev, &mut motion);
                    }
                }
            }
            self.poll_connecting();
            if self.phone.is_none() && self.connecting.is_none() {
                if self.retry_at.is_some_and(|t| Instant::now() >= t) {
                    self.start_connecting();
                }
            }
            if self.phone.as_ref().is_some_and(|p| !p.shared.is_alive()) {
                self.end_session();
                self.retry_at = Some(Instant::now() + Duration::from_secs(2));
            }
            if self.phone.is_some() {
                let vs = self.video_size();
                if vs.0 != 0 && vs != self.window_video_size {
                    self.fit_window();
                }
            }

            if self.mode == Mode::Game && self.phone.is_some() {
                let now = self.now();
                let (vw, vh) = self.video_size();
                self.mapper.set_size(vw, vh);
                if motion != (0.0, 0.0) {
                    self.mapper.mouse_motion(motion.0, motion.1, now);
                }
                self.mapper.tick(now);
                if last_resync.elapsed() > Duration::from_millis(50) {
                    last_resync = Instant::now();
                    let state = unsafe {
                        let mut n = 0;
                        let p = SDL_GetKeyboardState(&mut n);
                        std::slice::from_raw_parts(p, n as usize)
                    };
                    let held = &self.held_scancodes;
                    self.mapper.resync(|name| match held.get(name) {
                        Some(sc) => state.get(sc.0 as usize).copied().unwrap_or(true),
                        None => true,
                    });
                }
                self.send_touches();
            }
            self.loops += 1;
            self.update_stats();

            let frame = self.phone.as_ref().and_then(|p| p.shared.take_frame());
            if let Some(f) = frame {
                let ok = self.gfx.upload(&f);
                let t_up = Instant::now();
                if let Err(e) = ok {
                    log!("Upload failed: {e}");
                }
                self.draw();
                let t_shown = Instant::now();
                self.shown += 1;
                let ms = |a: Instant, b: Instant| b.duration_since(a).as_secs_f64() * 1000.0;
                let sample = [ms(f.t_recv, f.t_decoded), ms(f.t_decoded, t_up), ms(t_up, t_shown), ms(f.t_recv, t_shown)];
                self.lat = Some(match self.lat {
                    None => sample,
                    Some(l) => std::array::from_fn(|i| l[i] * 0.9 + sample[i] * 0.1),
                });
                if let Some(p) = self.phone.as_ref() {
                    p.shared.give_back(f);
                }
            } else if self.last_draw.elapsed() > Duration::from_millis(33) {
                self.draw();
            }
        }
        self.end_session();
    }

    fn update_stats(&mut self) {
        let dt = self.stats_t.elapsed().as_secs_f64();
        if dt < 1.0 {
            return;
        }
        let (decoded, skipped) = self
            .phone
            .as_ref()
            .map(|p| {
                (
                    p.shared.decoded.load(std::sync::atomic::Ordering::Relaxed),
                    p.shared.skipped.load(std::sync::atomic::Ordering::Relaxed),
                )
            })
            .unwrap_or((0, 0));
        let (pd, ps, pk) = self.stats_prev;
        self.stats = format!(
            "video in {:.0} fps   shown {:.0} fps   skipped {:.0}/s   input loop {:.0} Hz",
            decoded.saturating_sub(pd) as f64 / dt,
            self.shown.saturating_sub(ps) as f64 / dt,
            skipped.saturating_sub(pk) as f64 / dt,
            self.loops as f64 / dt
        );
        self.stats_prev = (decoded, self.shown, skipped);
        self.stats_t = Instant::now();
        self.loops = 0;
    }
}
