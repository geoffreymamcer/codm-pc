//! Layout editor (F2): add, delete, bind, move and resize on-screen controls.
//! A port of the Python editor (v1.2+):
//!   - Toolbar: + Tap, + Hold, + Joystick, + Aim area, + Free mouse, Delete,
//!     Undo, Save, profile switcher, New profile, Done.
//!   - Click a control, then press any key or mouse button: that becomes its
//!     key (for Left mouse, click the same control a second time).
//!   - Drag a control to move it; drag the small square at its corner (or
//!     use the wheel) to resize it.
//!   - The side panel shows the selected control's name, key, type, size.

use sdl3_sys::everything::SDL_FRect;
use std::time::Instant;

use crate::gfx::{Gfx, Rgba};
use crate::keymap::{Button, Joystick, Keymap, Look};

const ACCENT: Rgba = (255, 170, 40, 255);
const WHITE: Rgba = (255, 255, 255, 255);
const BLUE: Rgba = (80, 160, 255, 255);
const RED: Rgba = (255, 90, 90, 255);
const GREEN: Rgba = (70, 220, 120, 255);
const MIN_SIZE: f64 = 0.015;
const MODES: [&str; 3] = ["tap", "hold", "free_mouse"];
const STICK_STEPS: [&str; 4] = ["up", "left", "down", "right"];

pub fn mode_label(m: &str) -> &'static str {
    match m {
        "tap" => "Tap",
        "hold" => "Hold",
        "free_mouse" => "Free mouse",
        _ => "",
    }
}

pub fn short(key: &str) -> String {
    match key {
        "mouse_left" => "LMB".into(),
        "mouse_right" => "RMB".into(),
        "mouse_middle" => "MMB".into(),
        "mouse_x1" => "M4".into(),
        "mouse_x2" => "M5".into(),
        "wheel_up" => "WhUp".into(),
        "wheel_down" => "WhDn".into(),
        "left ctrl" => "Ctrl".into(),
        "right ctrl" => "RCtrl".into(),
        "left shift" => "Shift".into(),
        "right shift" => "RShift".into(),
        "left alt" => "Alt".into(),
        "right alt" => "RAlt".into(),
        "space" => "Space".into(),
        "escape" => "Esc".into(),
        "tab" => "Tab".into(),
        "return" => "Enter".into(),
        "backspace" => "Bksp".into(),
        "caps lock" => "Caps".into(),
        "" => "-".into(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => {
            // title case, like Python's str.title()
            let mut out = String::new();
            let mut up = true;
            for c in k.chars() {
                out.extend(if up { c.to_uppercase().collect::<Vec<_>>() } else { c.to_lowercase().collect() });
                up = !c.is_alphanumeric();
            }
            out
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sel {
    Button(usize),
    Stick,
    Look,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Key,
    Sprint,
    Stick(usize), // index into STICK_STEPS
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RenameTarget {
    Profile,
    Button(usize),
}

/// What the editor asks the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Say(String, f32),
    Save,
    NextProfile,
    NewProfile,
    BindToCurrentApp,
    Done,
    StartTextInput,
    StopTextInput,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Add(&'static str),
    Delete,
    Undo,
    Save,
    NextProfile,
    NewProfile,
    Done,
    Rename(RenameTarget),
    Bind(Field),
    CycleMode,
    LookSpeed(bool),
    BindApp,
    ClearApps,
}

struct Drag {
    resize: bool,
    moved: bool,
    start: (f32, f32),
    offset: (f32, f32),
    snap: String,
}

pub struct Editor {
    pub sel: Option<Sel>,
    drag: Option<Drag>,
    pub binding: Option<(Sel, Field)>,
    pub rename: Option<(RenameTarget, String, bool)>, // target, text, fresh
    pub undo_stack: Vec<String>,
    pub dirty: bool,
    hits: Vec<((f32, f32, f32, f32), Act)>,
    mouse: (f32, f32),
    pub cmds: Vec<Cmd>,
    t0: Instant,
}

/// Where the video is on screen, for converting positions.
#[derive(Clone, Copy)]
pub struct View {
    pub r: SDL_FRect,
}

impl View {
    pub fn to_win(&self, p: [f64; 2]) -> (f32, f32) {
        (self.r.x + p[0] as f32 * self.r.w, self.r.y + p[1] as f32 * self.r.h)
    }
    pub fn to_norm(&self, p: (f32, f32)) -> [f64; 2] {
        [((p.0 - self.r.x) / self.r.w) as f64, ((p.1 - self.r.y) / self.r.h) as f64]
    }
    pub fn h(&self) -> f32 {
        self.r.h
    }
}

impl Default for Editor {
    fn default() -> Self {
        Editor {
            sel: None,
            drag: None,
            binding: None,
            rename: None,
            undo_stack: Vec::new(),
            dirty: false,
            hits: Vec::new(),
            mouse: (0.0, 0.0),
            cmds: Vec::new(),
            t0: Instant::now(),
        }
    }
}

impl Editor {
    pub fn reset(&mut self) {
        self.sel = None;
        self.binding = None;
        self.drag = None;
        if self.rename.take().is_some() {
            self.cmds.push(Cmd::StopTextInput);
        }
    }

    fn say(&mut self, s: impl Into<String>) {
        self.cmds.push(Cmd::Say(s.into(), 2.5));
    }

    fn snapshot(&mut self, km: &Keymap) {
        self.undo_stack.push(serde_json::to_string(km).unwrap_or_default());
        let n = self.undo_stack.len();
        if n > 60 {
            self.undo_stack.drain(..n - 60);
        }
    }

    fn changed(&mut self) {
        self.dirty = true;
    }

    fn undo(&mut self, km: &mut Keymap) {
        let Some(prev) = self.undo_stack.pop() else {
            self.say("Nothing to undo");
            return;
        };
        if let Ok(k) = serde_json::from_str::<Keymap>(&prev) {
            *km = k;
        }
        self.sel = None;
        self.binding = None;
        self.changed();
        self.say("Undone");
    }

    /// True while the editor wants every key (binding or typing).
    pub fn capturing_keys(&self) -> bool {
        self.binding.is_some() || self.rename.is_some()
    }

    fn elements(&self, km: &Keymap, v: &View) -> Vec<(Sel, (f32, f32), f32)> {
        let h = v.h();
        let mut out = Vec::new();
        if let Some(lk) = km.look.as_ref() {
            out.push((Sel::Look, v.to_win(lk.anchor), lk.radius as f32 * h));
        }
        if let Some(js) = km.joystick.as_ref() {
            out.push((Sel::Stick, v.to_win(js.center), js.radius as f32 * h));
        }
        for (i, b) in km.buttons.iter().enumerate() {
            out.push((Sel::Button(i), v.to_win(b.pos), (b.size as f32 * h).max(12.0)));
        }
        out
    }

    fn hit(&self, km: &Keymap, v: &View, pos: (f32, f32)) -> Option<Sel> {
        let mut best = None;
        let mut best_d = f32::MAX;
        for (sel, (cx, cy), r) in self.elements(km, v) {
            let d = (pos.0 - cx).hypot(pos.1 - cy);
            let grab = if matches!(sel, Sel::Button(_)) { r } else { 24.0 }; // rings are big: grab the center
            if d <= grab.max(14.0) && d < best_d {
                best = Some(sel);
                best_d = d;
            }
        }
        best
    }

    fn center_of(&self, km: &Keymap, v: &View, sel: Sel) -> Option<((f32, f32), f32)> {
        self.elements(km, v).into_iter().find(|e| e.0 == sel).map(|e| (e.1, e.2))
    }

    fn handle_pos(&self, km: &Keymap, v: &View) -> Option<(f32, f32)> {
        let ((cx, cy), r) = self.center_of(km, v, self.sel?)?;
        Some((cx + r * 0.707, cy + r * 0.707))
    }

    fn exists(km: &Keymap, sel: Sel) -> bool {
        match sel {
            Sel::Button(i) => i < km.buttons.len(),
            Sel::Stick => km.joystick.is_some(),
            Sel::Look => km.look.is_some(),
        }
    }

    fn set_pos(km: &mut Keymap, sel: Sel, p: [f64; 2]) {
        let p = [(p[0].clamp(0.0, 1.0) * 10000.0).round() / 10000.0, (p[1].clamp(0.0, 1.0) * 10000.0).round() / 10000.0];
        match sel {
            Sel::Button(i) => km.buttons[i].pos = p,
            Sel::Stick => km.joystick.as_mut().unwrap().center = p,
            Sel::Look => km.look.as_mut().unwrap().anchor = p,
        }
    }

    fn size_of(km: &Keymap, sel: Sel) -> f64 {
        match sel {
            Sel::Button(i) => km.buttons[i].size,
            Sel::Stick => km.joystick.as_ref().unwrap().radius,
            Sel::Look => km.look.as_ref().unwrap().radius,
        }
    }

    fn set_size(km: &mut Keymap, sel: Sel, frac: f64) {
        let f = (frac.clamp(MIN_SIZE, 0.8) * 10000.0).round() / 10000.0;
        match sel {
            Sel::Button(i) => km.buttons[i].size = f,
            Sel::Stick => km.joystick.as_mut().unwrap().radius = f,
            Sel::Look => km.look.as_mut().unwrap().radius = f,
        }
    }

    fn name_of(km: &Keymap, sel: Sel) -> String {
        match sel {
            Sel::Button(i) => km.buttons[i].name.clone(),
            Sel::Stick => "Joystick".into(),
            Sel::Look => "Aim area".into(),
        }
    }

    // ------------------------------------------------------------ actions

    fn add(&mut self, km: &mut Keymap, kind: &'static str) {
        self.snapshot(km);
        match kind {
            "stick" => {
                if km.joystick.is_some() {
                    self.say("There is already a joystick");
                    return;
                }
                km.joystick = Some(Joystick::default());
                self.sel = Some(Sel::Stick);
            }
            "look" => {
                if km.look.is_some() {
                    self.say("There is already an aim area");
                    return;
                }
                km.look = Some(Look::default());
                self.sel = Some(Sel::Look);
            }
            mode => {
                let n = km.buttons.len() + 1;
                km.buttons.push(Button {
                    name: format!("Button {n}"),
                    key: String::new(),
                    pos: [0.5, 0.5],
                    mode: mode.into(),
                    size: 0.045,
                    extra: Default::default(),
                });
                self.sel = Some(Sel::Button(km.buttons.len() - 1));
                self.start_binding(Field::Key);
            }
        }
        self.changed();
    }

    fn delete(&mut self, km: &mut Keymap) {
        let Some(sel) = self.sel.filter(|s| Self::exists(km, *s)) else {
            self.say("Click a control first, then Delete");
            return;
        };
        self.snapshot(km);
        let name = Self::name_of(km, sel);
        match sel {
            Sel::Button(i) => {
                km.buttons.remove(i);
            }
            Sel::Stick => km.joystick = None,
            Sel::Look => km.look = None,
        }
        self.sel = None;
        self.binding = None;
        self.changed();
        self.say(format!("Deleted {name}"));
    }

    fn start_binding(&mut self, field: Field) {
        if let Some(sel) = self.sel {
            self.binding = Some((sel, field));
        }
    }

    fn apply_binding(&mut self, km: &mut Keymap, name: &str) {
        let Some((target, field)) = self.binding else { return };
        if !Self::exists(km, target) {
            self.binding = None;
            return;
        }
        self.snapshot(km);
        match (target, field) {
            (Sel::Button(i), _) => {
                let b = &mut km.buttons[i];
                b.key = name.to_string();
                if b.name.starts_with("Button ") {
                    b.name = format!("{} {}", mode_label(&b.mode), short(name));
                }
                self.binding = None;
            }
            (_, Field::Sprint) => {
                km.joystick.as_mut().unwrap().sprint_key = name.to_string();
                self.binding = None;
            }
            (_, Field::Stick(i)) => {
                let js = km.joystick.as_mut().unwrap();
                match i {
                    0 => js.up = name.into(),
                    1 => js.left = name.into(),
                    2 => js.down = name.into(),
                    _ => js.right = name.into(),
                }
                self.binding = if i + 1 < STICK_STEPS.len() { Some((target, Field::Stick(i + 1))) } else { None };
            }
            _ => self.binding = None,
        }
        self.changed();
        self.warn_duplicates(km, name, target);
    }

    fn warn_duplicates(&mut self, km: &Keymap, name: &str, target: Sel) {
        if name.is_empty() {
            return;
        }
        let mut users: Vec<String> = km
            .buttons
            .iter()
            .enumerate()
            .filter(|(i, b)| b.key == name && Sel::Button(*i) != target)
            .map(|(_, b)| b.name.clone())
            .collect();
        if let Some(js) = km.joystick.as_ref() {
            if target != Sel::Stick && [&js.up, &js.left, &js.down, &js.right].iter().any(|k| k.as_str() == name) {
                users.push("Joystick".into());
            }
        }
        if users.is_empty() {
            let n = Self::name_of(km, target);
            self.say(format!("{n} = {}", short(name)));
        } else {
            self.cmds.push(Cmd::Say(format!("{} is also used by: {}", short(name), users.join(", ")), 4.0));
        }
    }

    fn binding_prompt(&self, km: &Keymap) -> String {
        let Some((target, field)) = self.binding else { return String::new() };
        match field {
            Field::Key => format!(
                "Press a key or mouse button for {}  (Left mouse: click it again,  Esc: cancel)",
                if Self::exists(km, target) { Self::name_of(km, target) } else { "?".into() }
            ),
            Field::Sprint => "Press the sprint key  (Backspace: no sprint key,  Esc: cancel)".into(),
            Field::Stick(i) => format!("Joystick: press the key for {}  (Esc: stop)", STICK_STEPS[i].to_uppercase()),
        }
    }

    pub fn start_rename(&mut self, km: &Keymap, target: RenameTarget) {
        let text = match target {
            RenameTarget::Profile => km.name.clone(),
            RenameTarget::Button(i) => km.buttons.get(i).map(|b| b.name.clone()).unwrap_or_default(),
        };
        self.rename = Some((target, text, true));
        self.cmds.push(Cmd::StartTextInput);
    }

    fn finish_rename(&mut self, km: &mut Keymap, keep: bool) {
        let Some((target, text, _)) = self.rename.take() else { return };
        self.cmds.push(Cmd::StopTextInput);
        let new = text.trim().to_string();
        if keep && !new.is_empty() {
            self.snapshot(km);
            match target {
                RenameTarget::Profile => km.name = new,
                RenameTarget::Button(i) => {
                    if let Some(b) = km.buttons.get_mut(i) {
                        b.name = new;
                    }
                }
            }
            self.changed();
        }
    }

    fn cycle_mode(&mut self, km: &mut Keymap) {
        let Some(Sel::Button(i)) = self.sel else { return };
        self.snapshot(km);
        let b = &mut km.buttons[i];
        let old = b.mode.clone();
        let next = match MODES.iter().position(|m| *m == old) {
            Some(p) => MODES[(p + 1) % MODES.len()],
            None => "tap",
        };
        b.mode = next.into();
        let ol = mode_label(&old);
        if !ol.is_empty() && b.name.starts_with(ol) {
            b.name = b.name.replacen(ol, mode_label(next), 1);
        }
        self.changed();
    }

    fn look_speed(&mut self, km: &mut Keymap, faster: bool) {
        let f = if faster { 1.1 } else { 1.0 / 1.1 };
        self.snapshot(km);
        if let Some(lk) = km.look.as_mut() {
            lk.sens_x = (lk.sens_x * f * 1000.0).round() / 1000.0;
            lk.sens_y = (lk.sens_y * f * 1000.0).round() / 1000.0;
        }
        self.changed();
    }

    fn run(&mut self, km: &mut Keymap, act: Act) {
        match act {
            Act::Add(k) => self.add(km, k),
            Act::Delete => self.delete(km),
            Act::Undo => self.undo(km),
            Act::Save => self.cmds.push(Cmd::Save),
            Act::NextProfile => self.cmds.push(Cmd::NextProfile),
            Act::NewProfile => self.cmds.push(Cmd::NewProfile),
            Act::Done => self.cmds.push(Cmd::Done),
            Act::Rename(t) => self.start_rename(km, t),
            Act::Bind(f) => self.start_binding(f),
            Act::CycleMode => self.cycle_mode(km),
            Act::LookSpeed(f) => self.look_speed(km, f),
            Act::BindApp => self.cmds.push(Cmd::BindToCurrentApp),
            Act::ClearApps => {
                self.snapshot(km);
                km.apps = Some(Vec::new());
                self.changed();
            }
        }
    }

    // ------------------------------------------------------------ input

    /// A key press in edit mode. `name` is the keymap name of the key.
    pub fn key_down(&mut self, km: &mut Keymap, name: &str, ctrl: bool) {
        if let Some((_, text, fresh)) = self.rename.as_mut() {
            match name {
                "return" | "enter" => self.finish_rename(km, true),
                "escape" => self.finish_rename(km, false),
                "backspace" => {
                    if *fresh {
                        text.clear();
                    } else {
                        text.pop();
                    }
                    *fresh = false;
                }
                _ => {}
            }
            return;
        }
        if let Some((_, field)) = self.binding {
            if name == "escape" {
                self.binding = None;
                self.say("Cancelled");
            } else if name == "backspace" && field == Field::Sprint {
                self.apply_binding(km, "");
            } else {
                self.apply_binding(km, name);
            }
            return;
        }
        match name {
            "delete" | "backspace" => self.delete(km),
            "z" if ctrl => self.undo(km),
            "s" if ctrl => self.cmds.push(Cmd::Save),
            "escape" => self.sel = None,
            "return" | "enter" => match self.sel {
                Some(Sel::Button(_)) => self.start_binding(Field::Key),
                Some(Sel::Stick) => self.start_binding(Field::Stick(0)),
                _ => {}
            },
            _ => {}
        }
    }

    /// Typed text while renaming (SDL text input).
    pub fn text_input(&mut self, s: &str) {
        if let Some((_, text, fresh)) = self.rename.as_mut() {
            let s: String = s.chars().filter(|c| !c.is_control()).collect();
            if s.is_empty() {
                return;
            }
            // the first letter typed replaces the old name
            if *fresh {
                text.clear();
                *fresh = false;
            }
            for c in s.chars() {
                if text.chars().count() < 30 {
                    text.push(c);
                }
            }
        }
    }

    pub fn wheel(&mut self, km: &mut Keymap, v: &View, up: bool) {
        if let Some((target, _)) = self.binding {
            let _ = target;
            self.apply_binding(km, if up { "wheel_up" } else { "wheel_down" });
            return;
        }
        let target = self.hit(km, v, self.mouse).or(self.sel).filter(|s| Self::exists(km, *s));
        if let Some(t) = target {
            self.snapshot(km);
            let f = if up { 1.08 } else { 1.0 / 1.08 };
            Self::set_size(km, t, Self::size_of(km, t) * f);
            self.changed();
        }
    }

    /// button: SDL button (1 left, 2 middle, 3 right, 4/5 side).
    pub fn mouse_down(&mut self, km: &mut Keymap, v: &View, button: u8, pos: (f32, f32)) {
        self.mouse = pos;
        if let Some((target, field)) = self.binding {
            if button != 1 {
                if let Some(n) = crate::keys::mouse_name(button) {
                    self.apply_binding(km, n);
                }
                return;
            }
            if self.hit(km, v, pos) == Some(target) && field == Field::Key {
                self.apply_binding(km, "mouse_left");
                return;
            }
            self.binding = None; // clicked elsewhere: stop binding, carry on
        }
        if button != 1 {
            return;
        }
        if let Some(act) = self.hits.iter().find(|((x, y, w, h), _)| pos.0 >= *x && pos.1 >= *y && pos.0 < x + w && pos.1 < y + h).map(|h| h.1) {
            self.run(km, act);
            return;
        }
        if self.rename.is_some() {
            self.finish_rename(km, true);
        }
        if let Some((hx, hy)) = self.handle_pos(km, v) {
            if (pos.0 - hx).hypot(pos.1 - hy) <= 12.0 {
                self.snapshot(km);
                self.drag = Some(Drag { resize: true, moved: false, start: pos, offset: (0.0, 0.0), snap: String::new() });
                return;
            }
        }
        let Some(target) = self.hit(km, v, pos) else {
            self.sel = None;
            return;
        };
        self.sel = Some(target);
        let ((cx, cy), _) = self.center_of(km, v, target).unwrap();
        self.drag = Some(Drag {
            resize: false,
            moved: false,
            start: pos,
            offset: (cx - pos.0, cy - pos.1),
            snap: serde_json::to_string(km).unwrap_or_default(),
        });
    }

    pub fn mouse_motion(&mut self, km: &mut Keymap, v: &View, pos: (f32, f32)) {
        self.mouse = pos;
        let Some(sel) = self.sel else { return };
        let Some(d) = self.drag.as_mut() else { return };
        if !Self::exists(km, sel) {
            return;
        }
        if !d.resize {
            if !d.moved && (pos.0 - d.start.0).hypot(pos.1 - d.start.1) < 5.0 {
                return;
            }
            if !d.moved {
                let snap = std::mem::take(&mut d.snap);
                d.moved = true;
                let offset = d.offset;
                self.undo_stack.push(snap);
                Self::set_pos(km, sel, v.to_norm((pos.0 + offset.0, pos.1 + offset.1)));
            } else {
                let offset = d.offset;
                Self::set_pos(km, sel, v.to_norm((pos.0 + offset.0, pos.1 + offset.1)));
            }
        } else {
            d.moved = true;
            if let Some(((cx, cy), _)) = self.center_of(km, v, sel) {
                let r = (pos.0 - cx).hypot(pos.1 - cy);
                Self::set_size(km, sel, (r / v.h().max(1.0)) as f64);
            }
        }
        self.changed();
    }

    pub fn mouse_up(&mut self, button: u8) {
        if button != 1 {
            return;
        }
        let Some(d) = self.drag.take() else { return };
        if !d.resize && !d.moved {
            // a click (not a drag) on a control: wait for its new key
            match self.sel {
                Some(Sel::Button(_)) => self.start_binding(Field::Key),
                Some(Sel::Stick) => self.start_binding(Field::Stick(0)),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------ drawing

    fn label(g: &mut Gfx, s: &str, cx: f32, cy: f32, color: Rgba) {
        let (w, h) = g.measure(s, 13.0);
        g.text(s, cx - w / 2.0, cy - h / 2.0, 13.0, color, true);
    }

    pub fn draw(&mut self, g: &mut Gfx, km: &Keymap, v: &View, view_only: bool, current_app: &str, toast_on: bool) {
        let h = v.h();
        let pulse = 0.5 + 0.5 * (self.t0.elapsed().as_secs_f32() * 8.0).sin();
        for (sel, (cx, cy), r) in self.elements(km, v) {
            let selected = Some(sel) == self.sel && !view_only;
            let binding = self.binding.is_some_and(|b| b.0 == sel);
            let (mut col, label, rc) = match sel {
                Sel::Look => {
                    g.circle(cx, cy, r, 2.0, (RED.0, RED.1, RED.2, 70));
                    (RED, "AIM".to_string(), 20.0)
                }
                Sel::Stick => {
                    let js = km.joystick.as_ref().unwrap();
                    g.disc(cx, cy, r, (BLUE.0, BLUE.1, BLUE.2, 40));
                    g.circle(cx, cy, r, 2.0, (BLUE.0, BLUE.1, BLUE.2, 160));
                    if !js.sprint_key.is_empty() {
                        g.circle(cx, cy, js.sprint_radius as f32 * h, 1.0, (BLUE.0, BLUE.1, BLUE.2, 60));
                    }
                    let keys = [&js.up, &js.left, &js.down, &js.right];
                    for (k, (dx, dy)) in keys.iter().zip([(0.0, -1.0), (-1.0, 0.0), (0.0, 1.0), (1.0, 0.0)]) {
                        Self::label(g, &short(k), cx + dx * r * 0.7, cy + dy * r * 0.7, WHITE);
                    }
                    (BLUE, "MOVE".to_string(), 20.0)
                }
                Sel::Button(i) => {
                    let b = &km.buttons[i];
                    g.disc(cx, cy, r, (0, 0, 0, 120));
                    (WHITE, if b.key.is_empty() { "?".into() } else { short(&b.key) }, r)
                }
            };
            if binding {
                let k = 0.6 + 0.4 * pulse;
                col = ((GREEN.0 as f32 * k) as u8, (GREEN.1 as f32 * k) as u8, (GREEN.2 as f32 * k) as u8, 255);
            } else if selected {
                col = ACCENT;
            }
            g.circle(cx, cy, rc, if selected || binding { 3.0 } else { 2.0 }, (col.0, col.1, col.2, 230));
            Self::label(g, &label, cx, cy, WHITE);
            if let (Sel::Button(i), false) = (sel, view_only) {
                let b = &km.buttons[i];
                let tag = if b.mode == "hold" { b.name.clone() } else { format!("{} · {}", b.name, mode_label(&b.mode)) };
                Self::label(g, &tag, cx, cy + r + 10.0, WHITE);
            }
            if selected {
                let (hx, hy) = (cx + r * 0.707, cy + r * 0.707);
                g.fill_rect(hx - 6.0, hy - 6.0, 12.0, 12.0, ACCENT);
                g.rect(hx - 6.0, hy - 6.0, 12.0, 12.0, (0, 0, 0, 255));
            }
        }
        if view_only {
            return;
        }
        self.hits.clear();
        self.draw_toolbar(g, km);
        self.draw_panel(g, km, v, current_app);
        let (ww, wh) = g.output_size();
        if self.binding.is_some() {
            let p = self.binding_prompt(km);
            let (w, _) = g.measure(&p, 16.0);
            g.text(&p, (ww - w) / 2.0, 64.0 * g.scale, 16.0, GREEN, true);
        } else if self.rename.is_none() && !toast_on {
            let tip = "Click = set key   Drag = move   Corner = resize   Del = delete   Ctrl+Z = undo";
            let (w, h) = g.measure(tip, 13.0);
            g.text(tip, (ww - w) / 2.0, wh - h - 10.0, 13.0, WHITE, true);
        }
    }

    fn button(&mut self, g: &mut Gfx, rect: (f32, f32, f32, f32), label: &str, act: Act, enabled: bool, highlight: bool) {
        let (x, y, w, h) = rect;
        let hover = enabled && self.mouse.0 >= x && self.mouse.1 >= y && self.mouse.0 < x + w && self.mouse.1 < y + h;
        let bg = if highlight {
            (120, 80, 20, 235)
        } else if hover {
            (70, 76, 92, 235)
        } else {
            (40, 44, 56, 225)
        };
        g.fill_rect(x, y, w, h, bg);
        let (tw, th) = g.measure(label, 13.0);
        g.text(label, x + (w - tw) / 2.0 - 3.0, y + (h - th) / 2.0 - 1.0, 13.0, if enabled { WHITE } else { (120, 120, 130, 255) }, false);
        if enabled {
            self.hits.push((rect, act));
        }
    }

    fn draw_toolbar(&mut self, g: &mut Gfx, km: &Keymap) {
        let u = g.scale;
        let name: String = km.name.chars().take(18).collect();
        let items: Vec<(String, Act, bool)> = vec![
            ("+ Tap".into(), Act::Add("tap"), true),
            ("+ Hold".into(), Act::Add("hold"), true),
            ("+ Joystick".into(), Act::Add("stick"), km.joystick.is_none()),
            ("+ Aim area".into(), Act::Add("look"), km.look.is_none()),
            ("+ Free mouse".into(), Act::Add("free_mouse"), true),
            ("Delete".into(), Act::Delete, self.sel.is_some()),
            ("Undo".into(), Act::Undo, !self.undo_stack.is_empty()),
            ("Save".into(), Act::Save, true),
            (format!("Profile: {name} >"), Act::NextProfile, true),
            ("New profile".into(), Act::NewProfile, true),
            ("Done".into(), Act::Done, true),
        ];
        let (ww, _) = g.output_size();
        let (mut x, mut y) = (8.0, 8.0);
        for (label, act, enabled) in items {
            let (tw, _) = g.measure(&label, 13.0);
            let w = tw + 14.0 * u;
            if x + w > ww - 8.0 {
                x = 8.0;
                y += 34.0 * u;
            }
            let hl = act == Act::Save && self.dirty;
            self.button(g, (x, y, w, 28.0 * u), &label, act, enabled, hl);
            x += w + 6.0;
        }
    }

    fn draw_panel(&mut self, g: &mut Gfx, km: &Keymap, v: &View, current_app: &str) {
        let u = g.scale;
        let pw = 300.0 * u;
        let sel = self.sel.filter(|s| Self::exists(km, *s));
        let renaming = |t: RenameTarget| self.rename.as_ref().filter(|r| r.0 == t).map(|r| format!("{}|", r.1));
        let (title, rows): (&str, Vec<(&str, String, Option<Act>)>) = match sel {
            Some(Sel::Button(i)) => {
                let b = &km.buttons[i];
                let name = renaming(RenameTarget::Button(i)).unwrap_or_else(|| b.name.clone());
                (
                    "BUTTON",
                    vec![
                        ("Name", name, Some(Act::Rename(RenameTarget::Button(i)))),
                        ("Key", if b.key.is_empty() { "not set".into() } else { short(&b.key) }, Some(Act::Bind(Field::Key))),
                        ("Type", mode_label(&b.mode).to_string(), Some(Act::CycleMode)),
                        ("Size", format!("{:.1}%  (corner / wheel)", b.size * 100.0), None),
                    ],
                )
            }
            Some(Sel::Stick) => {
                let js = km.joystick.as_ref().unwrap();
                let keys = [&js.up, &js.left, &js.down, &js.right].iter().map(|k| short(k)).collect::<Vec<_>>().join(" ");
                (
                    "JOYSTICK",
                    vec![
                        ("Keys", keys, Some(Act::Bind(Field::Stick(0)))),
                        ("Reach", format!("{:.1}%  (corner / wheel)", js.radius * 100.0), None),
                        (
                            "Sprint key",
                            if js.sprint_key.is_empty() { "none".into() } else { short(&js.sprint_key) },
                            Some(Act::Bind(Field::Sprint)),
                        ),
                    ],
                )
            }
            Some(Sel::Look) => {
                let lk = km.look.as_ref().unwrap();
                (
                    "AIM AREA",
                    vec![
                        ("Speed", format!("{:.2}   [click: faster]", lk.sens_x), Some(Act::LookSpeed(true))),
                        ("", "[click: slower]".into(), Some(Act::LookSpeed(false))),
                        ("Drag room", format!("{:.0}%  (corner / wheel)", lk.radius * 100.0), None),
                    ],
                )
            }
            None => {
                let pname = renaming(RenameTarget::Profile).unwrap_or_else(|| km.name.clone());
                let apps = km.apps.as_ref().filter(|a| !a.is_empty()).map(|a| a.join(", ")).unwrap_or_else(|| "none (pick it by hand)".into());
                let cur: String = if current_app.is_empty() { "unknown".into() } else { current_app.chars().take(26).collect() };
                (
                    "PROFILE  (click a control to edit it)",
                    vec![
                        ("Profile", pname, Some(Act::Rename(RenameTarget::Profile))),
                        ("Auto for apps", apps, None),
                        ("", format!("[use for {cur}]"), Some(Act::BindApp)),
                        ("", "[clear apps]".into(), Some(Act::ClearApps)),
                    ],
                )
            }
        };
        // put the panel on the side away from the selected control
        let (ww, _) = g.output_size();
        let sx = sel.and_then(|s| self.center_of(km, v, s)).map(|c| c.0.0);
        let right = sx.is_none_or(|x| x < ww / 2.0);
        let x = if right { ww - pw - 8.0 } else { 8.0 };
        let y = 84.0 * u;
        let row_h = 44.0 * u;
        g.fill_rect(x, y, pw, 34.0 * u + rows.len() as f32 * row_h, (18, 20, 28, 230));
        g.text(title, x + 10.0, y + 8.0, 13.0, ACCENT, false);
        let mut yy = y + 34.0 * u;
        for (label, value, act) in rows {
            if !label.is_empty() {
                g.text(label, x + 10.0, yy - 2.0, 12.0, (150, 155, 170, 255), false);
            }
            let rect = (x + 8.0, yy + 16.0 * u, pw - 16.0, 24.0 * u);
            if let Some(a) = act {
                let hover = self.mouse.0 >= rect.0 && self.mouse.1 >= rect.1 && self.mouse.0 < rect.0 + rect.2 && self.mouse.1 < rect.1 + rect.3;
                g.fill_rect(rect.0, rect.1, rect.2, rect.3, if hover { (60, 66, 82, 240) } else { (36, 40, 52, 240) });
                self.hits.push((rect, a));
            }
            let value: String = value.chars().take(34).collect();
            g.text(&value, rect.0 + 4.0, rect.1 + 2.0, 13.0, WHITE, false);
            yy += row_h;
        }
    }
}
