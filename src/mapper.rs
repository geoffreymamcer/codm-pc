//! Turns keyboard and mouse input into multi-touch on the phone.
//! A straight port of the Python keymapper (v1.4.0), including the aim
//! re-center state machine that made v1.1 smooth.

use crate::keymap::Keymap;
use std::collections::HashSet;

pub const LOOK_ID: i64 = 1;
pub const LOOK_ID_B: i64 = 3;
pub const STICK_ID: i64 = 2;
pub const BUTTON_ID_BASE: i64 = 10;
pub const DOWN: u8 = 0;
pub const UP: u8 = 1;
pub const MOVE: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LookState {
    Idle,
    Pressed,
    Down,
    Lifted,
}

impl LookState {
    pub fn name(self) -> &'static str {
        match self {
            LookState::Idle => "idle",
            LookState::Pressed => "pressed",
            LookState::Down => "down",
            LookState::Lifted => "lifted",
        }
    }
}

/// One touch to send: (action, pointer id, x, y) in video pixels.
pub type Touch = (u8, i64, f64, f64);

pub struct KeyMapper {
    pub km: Keymap,
    pub size: (u32, u32),
    pub held: HashSet<String>,
    /// Fingers currently down, in the order they went down.
    pub active: Vec<(i64, (f64, f64))>,
    pub out: Vec<Touch>,
    look_pos: Option<(f64, f64)>,
    look_last: f64,
    pub look_state: LookState,
    look_t: f64,
    look_id: i64,
    look_pending: (f64, f64),
    stick_down: bool,
}

impl KeyMapper {
    pub fn new(km: Keymap) -> Self {
        KeyMapper {
            km,
            size: (0, 0),
            held: HashSet::new(),
            active: Vec::new(),
            out: Vec::new(),
            look_pos: None,
            look_last: 0.0,
            look_state: LookState::Idle,
            look_t: 0.0,
            look_id: LOOK_ID,
            look_pending: (0.0, 0.0),
            stick_down: false,
        }
    }

    pub fn set_keymap(&mut self, km: Keymap) {
        self.release_all();
        self.km = km;
    }

    pub fn set_size(&mut self, w: u32, h: u32) {
        if (w, h) != self.size {
            self.release_all();
            self.size = (w, h);
        }
    }

    fn px(&self, pos: [f64; 2]) -> (f64, f64) {
        (pos[0] * self.size.0 as f64, pos[1] * self.size.1 as f64)
    }

    fn down(&mut self, pid: i64, x: f64, y: f64) {
        match self.active.iter_mut().find(|(id, _)| *id == pid) {
            Some((_, p)) => {
                self.out.push((UP, pid, p.0, p.1));
                *p = (x, y);
            }
            None => self.active.push((pid, (x, y))),
        }
        self.out.push((DOWN, pid, x, y));
    }

    fn mv(&mut self, pid: i64, x: f64, y: f64) {
        if let Some((_, p)) = self.active.iter_mut().find(|(id, _)| *id == pid) {
            *p = (x, y);
            self.out.push((MOVE, pid, x, y));
        }
    }

    fn up(&mut self, pid: i64) {
        if let Some(i) = self.active.iter().position(|(id, _)| *id == pid) {
            let (_, (x, y)) = self.active.remove(i);
            self.out.push((UP, pid, x, y));
        }
    }

    pub fn release_all(&mut self) {
        let ids: Vec<i64> = self.active.iter().map(|(id, _)| *id).collect();
        for pid in ids {
            self.up(pid);
        }
        self.held.clear();
        self.look_pos = None;
        self.look_state = LookState::Idle;
        self.look_pending = (0.0, 0.0);
        self.stick_down = false;
    }

    /// Returns true when the binding asks to leave game mode (free mouse).
    pub fn key_down(&mut self, name: &str) -> bool {
        if name.is_empty() || self.held.contains(name) {
            return false;
        }
        self.held.insert(name.to_string());
        let mut free_mouse = false;
        let hits: Vec<(usize, [f64; 2], String)> = self
            .km
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| b.key == name)
            .map(|(i, b)| (i, b.pos, b.mode.clone()))
            .collect();
        for (i, pos, mode) in hits {
            let pid = BUTTON_ID_BASE + i as i64;
            let (x, y) = self.px(pos);
            self.down(pid, x, y);
            if mode != "hold" {
                self.up(pid);
                if mode == "free_mouse" {
                    free_mouse = true;
                }
            }
        }
        if self.is_stick_key(name) {
            self.update_stick();
        }
        if name.starts_with("wheel_") {
            self.held.remove(name);
        }
        free_mouse
    }

    pub fn key_up(&mut self, name: &str) {
        if !self.held.remove(name) {
            return;
        }
        let ids: Vec<i64> = self
            .km
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| b.key == name && b.mode == "hold")
            .map(|(i, _)| BUTTON_ID_BASE + i as i64)
            .collect();
        for pid in ids {
            self.up(pid);
        }
        if self.is_stick_key(name) {
            self.update_stick();
        }
    }

    /// Mouse moved while aiming. Motion is queued and fed to the aim finger
    /// by flush(), which also re-centers the finger at the edge.
    pub fn mouse_motion(&mut self, dx: f64, dy: f64, now: f64) {
        if self.size.0 == 0 || (dx == 0.0 && dy == 0.0) {
            return;
        }
        let Some(lk) = self.km.look.as_ref() else { return };
        let scale = self.size.1 as f64 / 1080.0; // same feel at any mirror size
        self.look_pending.0 += dx * lk.sens_x * scale;
        self.look_pending.1 += dy * lk.sens_y * scale;
        self.look_last = now;
        if self.look_state == LookState::Idle {
            self.look_press(now);
        }
        self.flush(now);
    }

    fn look_press(&mut self, now: f64) {
        // alternate between two finger ids so the game never sees one finger
        // jump from the edge back to the center
        self.look_id = if self.look_id == LOOK_ID { LOOK_ID_B } else { LOOK_ID };
        let anchor = self.km.look.as_ref().map(|l| l.anchor).unwrap_or([0.5, 0.5]);
        let (ax, ay) = self.px(anchor);
        self.look_pos = Some((ax, ay));
        self.down(self.look_id, ax, ay);
        self.look_state = LookState::Pressed;
        self.look_t = now;
    }

    fn flush(&mut self, now: f64) {
        let Some(lk) = self.km.look.clone() else { return };
        if self.look_state == LookState::Lifted && now - self.look_t >= lk.recenter_gap_ms / 1000.0 {
            self.look_press(now);
        }
        if self.look_state == LookState::Pressed && now - self.look_t >= lk.press_settle_ms / 1000.0 {
            // the game reads a new touch on its next frame; moving before
            // that would be swallowed, so we waited one frame
            self.look_state = LookState::Down;
        }
        if self.look_state != LookState::Down {
            return;
        }
        let (pdx, pdy) = self.look_pending;
        if pdx == 0.0 && pdy == 0.0 {
            return;
        }
        let (w, h) = (self.size.0 as f64, self.size.1 as f64);
        let (ax, ay) = self.px(lk.anchor);
        let limit = lk.radius * h;
        let (x0, y0) = self.look_pos.unwrap_or((ax, ay));
        let fits = |x: f64, y: f64| {
            (x - ax).hypot(y - ay) <= limit && 1.0 < x && x < w - 2.0 && 1.0 < y && y < h - 2.0
        };
        let (nx, ny) = (x0 + pdx, y0 + pdy);
        if fits(nx, ny) {
            self.look_pending = (0.0, 0.0);
            self.look_pos = Some((nx, ny));
            self.mv(self.look_id, nx, ny);
            return;
        }
        // go as far as the room allows, then lift and re-center
        let (mut lo, mut hi) = (0.0f64, 1.0f64);
        for _ in 0..16 {
            let mid = (lo + hi) / 2.0;
            if fits(x0 + pdx * mid, y0 + pdy * mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let (tx, ty) = (x0 + pdx * lo, y0 + pdy * lo);
        if lo > 0.0 {
            self.mv(self.look_id, tx, ty);
        }
        self.look_pending = (pdx * (1.0 - lo), pdy * (1.0 - lo));
        self.up(self.look_id);
        self.look_state = LookState::Lifted;
        self.look_t = now;
    }

    /// Call every loop: drives re-centering and lifts the aim finger after
    /// the mouse has rested for a while.
    pub fn tick(&mut self, now: f64) {
        self.flush(now);
        let Some(idle_ms) = self.km.look.as_ref().map(|l| l.idle_release_ms) else { return };
        if matches!(self.look_state, LookState::Down | LookState::Lifted)
            && self.look_pending == (0.0, 0.0)
            && now - self.look_last > idle_ms / 1000.0
        {
            self.up(self.look_id);
            self.look_state = LookState::Idle;
            self.look_pos = None;
        }
    }

    /// True while the aim finger needs fast ticks (timers are running).
    pub fn busy(&self) -> bool {
        self.look_state != LookState::Idle
    }

    /// Release keys the PC says are no longer down (a lost key-up would
    /// otherwise leave a button or the joystick stuck).
    pub fn resync(&mut self, still_pressed: impl Fn(&str) -> bool) {
        let names: Vec<String> = self.held.iter().cloned().collect();
        for name in names {
            if !name.starts_with("mouse_") && !name.starts_with("wheel_") && !still_pressed(&name) {
                self.key_up(&name);
            }
        }
    }

    fn is_stick_key(&self, name: &str) -> bool {
        match self.km.joystick.as_ref() {
            Some(js) if !name.is_empty() => {
                [&js.up, &js.down, &js.left, &js.right, &js.sprint_key].iter().any(|k| k.as_str() == name)
            }
            _ => false,
        }
    }

    fn update_stick(&mut self) {
        let Some(js) = self.km.joystick.clone() else { return };
        let on = |k: &String| !k.is_empty() && self.held.contains(k);
        let vx = on(&js.right) as i32 - on(&js.left) as i32;
        let vy = on(&js.down) as i32 - on(&js.up) as i32;
        if vx == 0 && vy == 0 {
            self.up(STICK_ID);
            self.stick_down = false;
            return;
        }
        let (vx, vy) = (vx as f64, vy as f64);
        let mag = vx.hypot(vy);
        let mut r = js.radius;
        if on(&js.sprint_key) && vy < 0.0 {
            r = js.sprint_radius;
        }
        let h = self.size.1 as f64;
        let (cx, cy) = self.px(js.center);
        let (tx, ty) = (cx + vx / mag * r * h, cy + vy / mag * r * h);
        if !self.stick_down {
            self.down(STICK_ID, cx, cy);
            self.stick_down = true;
            // half-way step so the game sees a drag, not a jump
            self.mv(STICK_ID, (cx + tx) / 2.0, (cy + ty) / 2.0);
        }
        self.mv(STICK_ID, tx, ty);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Same input as tools/mapper_trace.py; every touch must match what the
    /// Python keymapper sent.
    #[test]
    fn matches_python_keymapper() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let trace: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("tests/fixtures/mapper_trace.json")).unwrap()).unwrap();
        let km = crate::keymap::load(&root.join(trace["keymap"].as_str().unwrap())).unwrap();
        let mut m = KeyMapper::new(km);
        for (i, step) in trace["steps"].as_array().unwrap().iter().enumerate() {
            let op = step["op"].as_array().unwrap();
            let f = |j: usize| op[j].as_f64().unwrap();
            let mut free = false;
            match op[0].as_str().unwrap() {
                "size" => m.set_size(f(1) as u32, f(2) as u32),
                "motion" => m.mouse_motion(f(1), f(2), f(3)),
                "down" => free = m.key_down(op[1].as_str().unwrap()),
                "up" => m.key_up(op[1].as_str().unwrap()),
                "tick" => m.tick(f(1)),
                other => panic!("unknown op {other}"),
            }
            let want: Vec<Touch> = step["touches"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    let t = t.as_array().unwrap();
                    (t[0].as_u64().unwrap() as u8, t[1].as_i64().unwrap(), t[2].as_f64().unwrap(), t[3].as_f64().unwrap())
                })
                .collect();
            assert_eq!(m.out.len(), want.len(), "step {i} {op:?}: got {:?} want {want:?}", m.out);
            for (g, w) in m.out.iter().zip(&want) {
                assert!(g.0 == w.0 && g.1 == w.1 && (g.2 - w.2).abs() < 0.01 && (g.3 - w.3).abs() < 0.01,
                    "step {i} {op:?}: got {:?} want {want:?}", m.out);
            }
            assert_eq!(free, step["free_mouse"].as_bool().unwrap(), "step {i}");
            assert_eq!(m.look_state.name(), step["state"].as_str().unwrap(), "step {i}");
            m.out.clear();
        }
    }
}
