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
use crate::editor::{self, Editor, View};
use crate::hid::HidBridge;
use crate::home::{self, Home};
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
    "F1 show buttons   F2 edit layout   F3 help   F4 delay/fps",
    "F5/F6 look speed -/+   F7 next profile   F8 phone screen off/on",
    "F11 fullscreen   Esc / right click (menu mode) = Back",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Session,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Menu,
    Game,
    Edit,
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
    screen: Screen,
    home: Home,
    adb: Option<Adb>,
    wifi: Option<Receiver<Result<String, String>>>,
    updating: Option<Receiver<Result<(), String>>>,
    hid: Option<HidBridge>,
    hid_rest: (f64, f64),
    /// From the app watcher: the app in front on the phone, and a profile
    /// linked to it that should be switched to.
    watch: Arc<Mutex<(String, Option<PathBuf>)>>,
    mouse: (f32, f32),
    editor: Editor,
    start_edit: bool,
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
    events: u64,
    /// Mouse motion not yet turned into touches: sent at most every 2 ms,
    /// like the Python version, so a fast gaming mouse doesn't flood the
    /// phone with thousands of touch moves a second.
    motion_acc: (f64, f64),
    motion_sent: Instant,
    stats: String,
    stats_t: Instant,
    stats_prev: (u64, u64, u64),
    lat: Option<[f64; 4]>,
    last_draw: Instant,
    quit: bool,
}

fn connect(cfg: &Config, adb: Adb, status: &Mutex<String>, wake: Arc<Wake>, audio: Option<Arc<AudioPlayer>>) -> Result<Phone, String> {
    let set = |s: &str| *status.lock().unwrap() = s.to_string();
    set("Connecting to your phone...");
    let mut adb = adb;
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
        let gfx = Gfx::new(renderer);
        let home = Home::new();
        let (adb, adb_err) = match find_adb(&cfg.adb) {
            Ok(p) => (Some(Adb::new(p)), String::new()),
            Err(e) => (None, e),
        };
        home.start_scanning(adb.clone(), adb_err, cfg.serial.clone());
        {
            let text = home.update_text.clone();
            let update = home.update.clone();
            std::thread::spawn(move || match crate::updater::check() {
                Ok(Some(r)) => {
                    *text.lock().unwrap() = format!("Version {} is available", r.version);
                    *update.lock().unwrap() = Some(r);
                }
                Ok(None) => *text.lock().unwrap() = format!("You have the latest version ({})", crate::VERSION),
                Err(e) => {
                    log!("Update check failed: {e}");
                    *text.lock().unwrap() = format!("Version {} (couldn't check for updates)", crate::VERSION);
                }
            });
        }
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
            screen: Screen::Home,
            home,
            adb,
            wifi: None,
            updating: None,
            hid: None,
            hid_rest: (0.0, 0.0),
            watch: Arc::new(Mutex::new((String::new(), None))),
            mouse: (0.0, 0.0),
            editor: Editor::default(),
            start_edit: false,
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
            events: 0,
            motion_acc: (0.0, 0.0),
            motion_sent: now,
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

    fn flush_hid(&mut self) {
        if let Some(h) = self.hid.as_mut() {
            let msgs = std::mem::take(&mut h.out);
            if let Some(p) = self.phone.as_ref() {
                for m in &msgs {
                    p.send_raw(m);
                }
            }
        }
    }

    fn set_mode(&mut self, mode: Mode) {
        self.motion_acc = (0.0, 0.0);
        self.mapper.release_all();
        self.send_touches();
        if let Some(h) = self.hid.as_mut() {
            h.release_all();
        }
        self.flush_hid();
        self.held_scancodes.clear();
        if self.passthrough_down {
            if let Some(p) = self.phone.as_ref() {
                p.touch(UP, PASSTHROUGH_ID, 0.0, 0.0);
            }
            self.passthrough_down = false;
        }
        if self.mode == Mode::Edit && mode != Mode::Edit && self.editor.dirty {
            self.save_keymap();
        }
        if mode == Mode::Edit {
            self.editor.reset();
            self.run_editor_cmds();
        }
        self.mode = mode;
        let game = mode == Mode::Game;
        if game {
            self.show_help = false;
        }
        unsafe { SDL_SetWindowRelativeMouseMode(self.window, game) };
        match mode {
            Mode::Edit => self.say("Edit layout: click a control to set its key, drag to move", 3.0),
            Mode::Game if self.hid.is_some() => {
                self.say("PHONE KEYMAPPER: mouse and keyboard go to the phone. F12 = mouse back", 3.0)
            }
            Mode::Game => self.say("GAME MODE - press ` to free the mouse", 2.5),
            Mode::Menu => self.say("Menu mode - mouse clicks are taps", 2.5),
        }
    }

    fn save_keymap(&mut self) {
        match keymap::save(&self.mapper.km, &self.keymap_path) {
            Ok(()) => {
                self.editor.dirty = false;
                let f = self.keymap_path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                self.say(&format!("Saved {f}"), 2.5);
            }
            Err(e) => self.say(&format!("Could not save: {e}"), 4.0),
        }
    }

    fn run_editor_cmds(&mut self) {
        let cmds = std::mem::take(&mut self.editor.cmds);
        for c in cmds {
            match c {
                editor::Cmd::Say(t, secs) => self.say(&t, secs),
                editor::Cmd::Save => self.save_keymap(),
                editor::Cmd::NextProfile => self.next_profile(),
                editor::Cmd::NewProfile => self.new_profile(),
                editor::Cmd::BindToCurrentApp => self.bind_profile_to_current_app(),
                editor::Cmd::Done => self.set_mode(Mode::Menu),
                editor::Cmd::StartTextInput => unsafe {
                    SDL_StartTextInput(self.window);
                },
                editor::Cmd::StopTextInput => unsafe {
                    SDL_StopTextInput(self.window);
                },
            }
        }
        // the keymap may have changed: the mapper must not keep stale fingers
        self.send_touches();
    }

    fn new_profile(&mut self) {
        if self.editor.dirty {
            self.save_keymap();
        }
        let dir = crate::paths::keymaps_dir();
        let mut n = 1;
        while dir.join(format!("profile_{n}.json")).exists() {
            n += 1;
        }
        let path = dir.join(format!("profile_{n}.json"));
        let mut km = self.mapper.km.clone(); // start from a copy of the current one
        km.name = format!("Profile {n}");
        km.apps = Some(Vec::new());
        if let Err(e) = keymap::save(&km, &path) {
            self.say(&format!("Could not make a profile: {e}"), 4.0);
            return;
        }
        self.switch_profile_quiet(path, false);
        self.editor.start_rename(&self.mapper.km, editor::RenameTarget::Profile);
        self.run_editor_cmds();
        self.say("New profile made from this one. Type a name, then Enter.", 4.0);
    }

    fn bind_profile_to_current_app(&mut self) {
        let cur = self.watch.lock().unwrap().0.clone();
        if cur.is_empty() {
            self.say("Don't know which app is open on the phone yet", 2.5);
            return;
        }
        let apps = self.mapper.km.apps.get_or_insert_with(Vec::new);
        if !apps.contains(&cur) {
            apps.push(cur.clone());
        }
        // one app belongs to one profile: take it away from the others
        for f in keymap::profiles() {
            if f == self.keymap_path {
                continue;
            }
            if let Ok(mut other) = keymap::load(&f) {
                if let Some(a) = other.apps.as_mut() {
                    if let Some(i) = a.iter().position(|x| *x == cur) {
                        a.remove(i);
                        let _ = keymap::save(&other, &f);
                    }
                }
            }
        }
        self.editor.dirty = true;
        self.say(&format!("This profile now opens by itself for {cur}"), 2.5);
    }

    fn switch_profile(&mut self, path: PathBuf) {
        self.switch_profile_quiet(path, true);
    }

    fn switch_profile_quiet(&mut self, path: PathBuf, announce: bool) {
        if path == self.keymap_path {
            return;
        }
        if self.editor.dirty {
            self.save_keymap();
        }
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
                self.editor.reset();
                self.editor.undo_stack.clear();
                self.editor.dirty = false;
                self.run_editor_cmds();
                if announce {
                    let name = self.mapper.km.name.clone();
                    self.say(&format!("Profile: {name}"), 2.5);
                }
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
        self.watch.lock().unwrap().1 = None; // your pick wins over the app watcher
    }

    // ------------------------------------------------------------ events

    /// Keys that work in every mode. Returns true if used.
    fn global_key(&mut self, name: &str, sc: SDL_Scancode) -> bool {
        if self.hid.is_some() {
            // phone keymapper: every key goes to the phone, except F12
            if self.mode == Mode::Game {
                if sc == SDL_SCANCODE_F12 {
                    self.set_mode(Mode::Menu);
                    return true;
                }
                return false;
            }
            if sc == SDL_SCANCODE_F12 || name == "`" {
                self.set_mode(Mode::Game);
                return true;
            }
        }
        if self.mode == Mode::Edit && self.editor.capturing_keys() {
            return false;
        }
        if name == self.mapper.km.toggle_key && self.mode != Mode::Edit {
            if self.phone.is_some() {
                self.set_mode(if self.mode == Mode::Game { Mode::Menu } else { Mode::Game });
            }
            return true;
        }
        match sc {
            SDL_SCANCODE_F1 => self.show_overlay = !self.show_overlay,
            SDL_SCANCODE_F2 => self.set_mode(if self.mode == Mode::Edit { Mode::Menu } else { Mode::Edit }),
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
            SDL_SCANCODE_F7 if self.mode != Mode::Edit => self.next_profile(),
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
        if ty == SDL_EVENT_MOUSE_MOTION {
            let m = unsafe { ev.motion };
            self.mouse = self.to_pixels(m.x, m.y);
        }
        if self.screen == Screen::Home {
            match ty {
                SDL_EVENT_QUIT => self.quit = true,
                SDL_EVENT_MOUSE_BUTTON_DOWN => {
                    let b = unsafe { ev.button };
                    let (x, y) = self.to_pixels(b.x, b.y);
                    if b.button == 1 {
                        if let Some(a) = self.home.click(x, y) {
                            self.home_action(a);
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if self.mode == Mode::Game && self.hid.is_some() {
            let h = self.hid.as_mut().unwrap();
            match ty {
                SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
                    let k = unsafe { ev.key };
                    if k.scancode == SDL_SCANCODE_F12 && k.down {
                        self.set_mode(Mode::Menu);
                    } else if !k.repeat {
                        h.key(k.scancode.0, k.down);
                    }
                }
                SDL_EVENT_MOUSE_MOTION => {
                    let m = unsafe { ev.motion };
                    motion.0 += m.xrel as f64;
                    motion.1 += m.yrel as f64;
                }
                SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                    let b = unsafe { ev.button };
                    h.mouse_button(b.button, b.down);
                }
                SDL_EVENT_MOUSE_WHEEL => {
                    let w = unsafe { ev.wheel };
                    h.wheel(w.integer_y, w.integer_x);
                }
                SDL_EVENT_QUIT => self.quit = true,
                SDL_EVENT_WINDOW_FOCUS_LOST => self.set_mode(Mode::Menu),
                _ => {}
            }
            self.flush_hid();
            return;
        }
        if self.mode == Mode::Edit {
            let v = View { r: self.video_rect() };
            match ty {
                SDL_EVENT_QUIT => self.quit = true,
                SDL_EVENT_KEY_DOWN => {
                    let k = unsafe { ev.key };
                    if k.repeat && self.editor.rename.is_none() {
                        return;
                    }
                    let name = keys::key_name(k.key, k.scancode);
                    if !self.global_key(&name, k.scancode) && self.mode == Mode::Edit {
                        let ctrl = k.r#mod.0 & SDL_KMOD_CTRL.0 != 0;
                        self.editor.key_down(&mut self.mapper.km, &name, ctrl);
                    }
                }
                SDL_EVENT_TEXT_INPUT => {
                    let t = unsafe { ev.text };
                    if !t.text.is_null() {
                        let text = unsafe { std::ffi::CStr::from_ptr(t.text) }.to_string_lossy().to_string();
                        self.editor.text_input(&text);
                    }
                }
                SDL_EVENT_MOUSE_BUTTON_DOWN => {
                    let b = unsafe { ev.button };
                    let pos = self.to_pixels(b.x, b.y);
                    self.mouse = pos;
                    self.editor.mouse_down(&mut self.mapper.km, &v, b.button, pos);
                }
                SDL_EVENT_MOUSE_BUTTON_UP => {
                    let b = unsafe { ev.button };
                    self.editor.mouse_up(b.button);
                }
                SDL_EVENT_MOUSE_MOTION => {
                    let pos = self.mouse;
                    self.editor.mouse_motion(&mut self.mapper.km, &v, pos);
                }
                SDL_EVENT_MOUSE_WHEEL => {
                    let w = unsafe { ev.wheel };
                    if w.y != 0.0 {
                        self.editor.wheel(&mut self.mapper.km, &v, w.y > 0.0);
                    }
                }
                _ => {}
            }
            self.run_editor_cmds();
            return;
        }
        match ty {
            SDL_EVENT_QUIT => self.quit = true,
            SDL_EVENT_WINDOW_FOCUS_LOST => {
                if self.mode == Mode::Game {
                    self.set_mode(Mode::Menu);
                }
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
                        self.mapper.now = self.now();
                        self.held_scancodes.insert(name.clone(), k.scancode);
                        if self.mapper.key_down(&name) {
                            self.set_mode(Mode::Menu);
                        }
                    }
                } else if self.mode == Mode::Game {
                    self.mapper.now = self.now();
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
                    self.mapper.now = self.now();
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
                    self.mapper.now = self.now();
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
            if self.mode == Mode::Edit || self.show_overlay {
                let v = View { r };
                let cur = self.watch.lock().unwrap().0.clone();
                let toast_on = !self.toast.0.is_empty() && Instant::now() < self.toast.1;
                let km = self.mapper.km.clone();
                self.editor.draw(&mut self.gfx, &km, &v, self.mode != Mode::Edit, &cur, toast_on);
            }
            if self.show_debug {
                self.draw_debug(r);
            }
            let mut y = 8.0;
            if self.show_help && self.mode != Mode::Edit {
                for line in HELP_LINES {
                    let (_, h) = self.gfx.text(line, 10.0, y, 14.0, WHITE, true);
                    y += h + 2.0;
                }
            }
            let badge = match self.mode {
                Mode::Game => Some(("GAME", (60, 200, 90, 255))),
                Mode::Menu => Some(("MENU", (200, 200, 60, 255))),
                Mode::Edit => None,
            };
            if let Some((badge, col)) = badge {
                let (bw, _) = self.gfx.measure(badge, 18.0);
                self.gfx.text(badge, ww - bw - 16.0, 8.0, 18.0, col, true);
            }
        }
        if !self.toast.0.is_empty() && Instant::now() < self.toast.1 {
            let t = self.toast.0.clone();
            self.gfx.text(&t, 10.0, wh - 30.0 * self.gfx.scale, 18.0, WHITE, true);
        }
        self.gfx.present();
        self.last_draw = Instant::now();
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

    // ------------------------------------------------------------ home

    fn home_size(&self) -> (i32, i32) {
        unsafe {
            let display = SDL_GetDisplayForWindow(self.window);
            let mut b: SDL_Rect = std::mem::zeroed();
            SDL_GetDisplayUsableBounds(display, &mut b);
            let density = SDL_GetWindowPixelDensity(self.window).max(0.1);
            let scale = SDL_GetDisplayContentScale(display).max(1.0);
            // 900x740 at 100%, bigger on high-DPI screens, but always fits
            let w = (900.0 * scale / density).min(b.w as f32 * 0.95);
            let h = (740.0 * scale / density).min(b.h as f32 * 0.95);
            (w as i32, h as i32)
        }
    }

    fn show_home(&mut self) {
        self.screen = Screen::Home;
        self.home.paused.store(false, std::sync::atomic::Ordering::SeqCst);
        let (w, h) = self.home_size();
        unsafe {
            SDL_SetWindowRelativeMouseMode(self.window, false);
            if SDL_GetWindowFlags(self.window).0 & SDL_WINDOW_FULLSCREEN.0 != 0 {
                SDL_SetWindowFullscreen(self.window, false);
            }
            let t = std::ffi::CString::new(format!("CODM PC {}", crate::VERSION)).unwrap();
            SDL_SetWindowTitle(self.window, t.as_ptr());
            SDL_SetWindowSize(self.window, w, h);
            SDL_SetWindowPosition(self.window, SDL_WINDOWPOS_CENTERED_MASK as i32, SDL_WINDOWPOS_CENTERED_MASK as i32);
        }
    }

    fn update_scale(&mut self) {
        // UI scale: 1 at 1080p-ish 100%, like the Python version
        let scale = unsafe { SDL_GetDisplayContentScale(SDL_GetDisplayForWindow(self.window)) };
        self.gfx.scale = scale.max(1.0);
    }

    fn home_action(&mut self, a: home::Action) {
        let busy = !self.home.busy.lock().unwrap().is_empty();
        match a {
            home::Action::Play | home::Action::EditLayout if !busy => {
                self.start_edit = a == home::Action::EditLayout;
                self.start_connecting();
            }
            home::Action::Wifi if !busy => self.start_wifi(),
            home::Action::OpenFolder => {
                let dir = crate::paths::data_dir();
                let opener = if cfg!(windows) { "explorer" } else { "xdg-open" };
                if let Err(e) = std::process::Command::new(opener).arg(dir).spawn() {
                    log!("Settings folder: {} ({e})", dir.display());
                }
            }
            home::Action::Update if !busy => self.start_update(),
            home::Action::Setting(key) if !busy => {
                home::cycle(&mut self.cfg, key);
                if key == "keymap" {
                    self.keymap_path = self.cfg.keymap_path();
                    if let Ok(km) = keymap::load(&self.keymap_path) {
                        self.mapper.set_keymap(km);
                        self.mapper.out.clear();
                    }
                }
            }
            _ => {}
        }
    }

    fn start_update(&mut self) {
        let Some(rel) = self.home.update.lock().unwrap().take() else { return };
        self.home.error.clear();
        let busy = self.home.busy.clone();
        *busy.lock().unwrap() = "Downloading update...".into();
        let (tx, rx) = channel();
        let wake = Wake(self.wake_type);
        let adb = self.adb.clone();
        std::thread::spawn(move || {
            let res = crate::updater::download_and_run(&rel, |f| {
                *busy.lock().unwrap() = format!("Downloading update... {}%", (f * 100.0).min(100.0) as u32);
            });
            if res.is_ok() {
                *busy.lock().unwrap() = "Installing update, the app will reopen...".into();
                // let the installer replace adb.exe
                if let Some(a) = adb {
                    let _ = a.run_opts(&["kill-server"], false, Duration::from_secs(5), false);
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            let _ = tx.send(res);
            wake.push();
        });
        self.updating = Some(rx);
    }

    fn poll_update(&mut self) {
        let Some(rx) = self.updating.as_ref() else { return };
        let Ok(res) = rx.try_recv() else { return };
        self.updating = None;
        match res {
            Ok(()) => self.quit = true,
            Err(e) => {
                self.home.busy.lock().unwrap().clear();
                self.home.error = format!("Update failed: {e}");
            }
        }
    }

    fn start_wifi(&mut self) {
        let Some(mut adb) = self.adb.clone() else { return };
        self.home.error.clear();
        *self.home.busy.lock().unwrap() = "Setting up Wi-Fi (keep the USB cable in)...".into();
        let (tx, rx) = channel();
        let wake = Wake(self.wake_type);
        std::thread::spawn(move || {
            let _ = tx.send(home::setup_wifi(&mut adb));
            wake.push();
        });
        self.wifi = Some(rx);
    }

    fn poll_wifi(&mut self) {
        let Some(rx) = self.wifi.as_ref() else { return };
        let Ok(res) = rx.try_recv() else { return };
        self.wifi = None;
        self.home.busy.lock().unwrap().clear();
        match res {
            Ok(addr) => {
                log!("Wi-Fi ready: {addr}. You can unplug the cable.");
                self.cfg.serial = addr;
                config::save(&self.cfg);
            }
            Err(e) => self.home.error = e,
        }
    }

    // ------------------------------------------------------------ session

    fn start_connecting(&mut self) {
        let Some(adb) = self.adb.clone() else { return };
        self.home.error.clear();
        self.home.paused.store(true, std::sync::atomic::Ordering::SeqCst);
        // pick the phone the home screen sees, preferring the saved one
        let ready: Vec<String> = self
            .home
            .scan
            .lock()
            .unwrap()
            .devices
            .iter()
            .filter(|d| d.state == "device")
            .map(|d| d.serial.clone())
            .collect();
        let mut cfg = self.cfg.clone();
        if !ready.contains(&cfg.serial) {
            cfg.serial = ready.first().cloned().unwrap_or_default();
        }
        let (tx, rx) = channel();
        let status = self.home.busy.clone();
        let wake = Arc::new(Wake(self.wake_type));
        let audio = self.audio.clone();
        std::thread::spawn(move || {
            let res = connect(&cfg, adb, &status, wake.clone(), audio);
            let _ = tx.send(res);
            wake.push();
        });
        self.connecting = Some(rx);
    }

    fn poll_connecting(&mut self) {
        let Some(rx) = self.connecting.as_ref() else { return };
        let Ok(res) = rx.try_recv() else { return };
        self.connecting = None;
        self.home.busy.lock().unwrap().clear();
        match res {
            Ok(p) => {
                self.phone = Some(p);
                self.screen = Screen::Session;
                self.mode = Mode::Menu;
                self.show_help = true;
                self.mapper.release_all();
                self.mapper.out.clear();
                self.screen_on = true;
                self.lat = None;
                self.fit_window();
                self.start_app_watcher();
                if self.cfg.screen_off_on_start {
                    self.screen_on = false;
                    if let Some(p) = self.phone.as_ref() {
                        p.set_screen_power(false);
                    }
                }
                if self.cfg.phone_keymapper {
                    let mut h = HidBridge::default();
                    h.create();
                    self.hid = Some(h);
                    self.flush_hid();
                    self.say("Phone keymapper mode: press ` to send mouse and keyboard to the phone", 6.0);
                } else {
                    self.say("Menu mode. Open a match, then press ` for game mode.", 5.0);
                }
                if self.start_edit {
                    self.set_mode(Mode::Edit);
                }
            }
            Err(e) => {
                log!("ERROR: {e}");
                self.home.error = e;
                self.home.paused.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    /// Every 2 s: which app is in front on the phone? Switch to the profile
    /// linked to it.
    fn start_app_watcher(&mut self) {
        let Some(p) = self.phone.as_ref() else { return };
        let adb = p.adb.clone();
        let shared = p.shared.clone();
        let watch = self.watch.clone();
        *watch.lock().unwrap() = (String::new(), None);
        std::thread::spawn(move || {
            let mut last = String::new();
            while shared.is_alive() {
                let out = adb
                    .run_opts(
                        &["shell", "dumpsys window | grep -E 'mCurrentFocus|mFocusedApp'"],
                        false,
                        Duration::from_secs(5),
                        true,
                    )
                    .unwrap_or_default();
                if let Some(pkg) = home::focused_package(&out) {
                    let mut w = watch.lock().unwrap();
                    w.0 = pkg.clone();
                    if pkg != last {
                        last = pkg.clone();
                        for f in keymap::profiles() {
                            let apps = std::fs::read_to_string(&f)
                                .ok()
                                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                                .and_then(|v| v.get("apps").cloned());
                            let has = apps
                                .as_ref()
                                .and_then(|a| a.as_array())
                                .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(pkg.as_str())));
                            if has {
                                w.1 = Some(f);
                                break;
                            }
                        }
                    }
                }
                for _ in 0..20 {
                    if !shared.is_alive() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }

    fn end_session(&mut self) {
        if self.mode != Mode::Menu {
            self.set_mode(Mode::Menu);
        }
        if self.editor.dirty {
            self.save_keymap();
        }
        self.mapper.release_all();
        self.send_touches();
        if let Some(h) = self.hid.as_mut() {
            h.destroy();
        }
        self.flush_hid();
        self.hid = None;
        if let Some(p) = self.phone.take() {
            if !self.screen_on && p.shared.is_alive() {
                p.set_screen_power(true);
                std::thread::sleep(Duration::from_millis(100));
            }
            let err = p.shared.error.lock().unwrap().clone();
            p.stop();
            if let Some(e) = err {
                self.home.error = format!("Phone disconnected: {e}");
            }
        }
        self.gfx.video = None;
        self.window_video_size = (0, 0);
    }

    // ------------------------------------------------------------ main loop

    pub fn run(&mut self) {
        self.update_scale();
        self.show_home();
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
                33
            };
            let mut motion = (0.0f64, 0.0f64);
            let waited = Instant::now();
            let got = unsafe { SDL_WaitEventTimeout(&mut ev, timeout) };
            if got {
                self.handle_event(&ev, &mut motion);
                self.events += 1;
                while unsafe { SDL_PollEvent(&mut ev) } {
                    self.handle_event(&ev, &mut motion);
                    self.events += 1;
                }
            } else if waited.elapsed() < Duration::from_micros(300) {
                // the wait came back at once (seen on some Windows PCs): don't
                // spin a CPU core, wait 1 ms instead
                std::thread::sleep(Duration::from_millis(1));
            }
            self.motion_acc.0 += motion.0;
            self.motion_acc.1 += motion.1;
            let motion = if self.motion_acc != (0.0, 0.0) && self.motion_sent.elapsed() >= Duration::from_millis(2) {
                self.motion_sent = Instant::now();
                std::mem::take(&mut self.motion_acc)
            } else {
                (0.0, 0.0)
            };
            self.poll_connecting();
            self.poll_wifi();
            self.poll_update();
            if self.screen == Screen::Home {
                self.update_scale();
                let mouse = self.mouse;
                self.home.draw(&mut self.gfx, &self.cfg, mouse);
                continue;
            }
            if self.phone.as_ref().is_some_and(|p| !p.shared.is_alive()) {
                self.end_session();
                self.show_home();
                continue;
            }
            let vs = self.video_size();
            if vs.0 != 0 && vs != self.window_video_size {
                self.fit_window();
            }
            let pending = self.watch.lock().unwrap().1.take();
            if let Some(path) = pending {
                if path != self.keymap_path {
                    self.switch_profile(path);
                }
            }

            if self.mode == Mode::Game && self.hid.is_some() {
                if motion != (0.0, 0.0) {
                    // whole pixels only; keep the rest for next time
                    let (x, y) = (motion.0 + self.hid_rest.0, motion.1 + self.hid_rest.1);
                    let (ix, iy) = (x.trunc() as i32, y.trunc() as i32);
                    self.hid_rest = (x - ix as f64, y - iy as f64);
                    if let Some(h) = self.hid.as_mut() {
                        h.mouse_move(ix, iy);
                    }
                    self.flush_hid();
                }
            } else if self.mode == Mode::Game {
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
            "video in {:.0} fps   shown {:.0} fps   skipped {:.0}/s   input loop {:.0} Hz   events {:.0}/s",
            decoded.saturating_sub(pd) as f64 / dt,
            self.shown.saturating_sub(ps) as f64 / dt,
            skipped.saturating_sub(pk) as f64 / dt,
            self.loops as f64 / dt,
            self.events as f64 / dt
        );
        self.events = 0;
        self.stats_prev = (decoded, self.shown, skipped);
        self.stats_t = Instant::now();
        self.loops = 0;
    }
}
