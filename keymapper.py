"""Turns keyboard and mouse input into multi-touch on the phone.

All positions in a keymap are fractions of the screen (0..1, landscape),
so a keymap works at any mirror resolution.
"""

import json
import math
import time

LOOK_ID = 1
STICK_ID = 2
BUTTON_ID_BASE = 10
DOWN, UP, MOVE = 0, 1, 2

BUTTON_MODES = ("hold", "tap", "free_mouse")

DEFAULT_KEYMAP = {
    "name": "New keymap",
    "toggle_key": "`",
    "look": {"anchor": [0.62, 0.40], "sens_x": 1.0, "sens_y": 1.0,
             "radius": 0.30, "idle_release_ms": 150},
    "joystick": {"center": [0.14, 0.72], "radius": 0.12,
                 "up": "w", "left": "a", "down": "s", "right": "d",
                 "sprint_key": "left shift", "sprint_radius": 0.22},
    "buttons": [],
}


def load_keymap(path):
    with open(path, "r", encoding="utf-8") as f:
        km = json.load(f)
    merged = json.loads(json.dumps(DEFAULT_KEYMAP))
    for k, v in km.items():
        if isinstance(v, dict) and isinstance(merged.get(k), dict):
            merged[k].update(v)
        else:
            merged[k] = v
    for b in merged["buttons"]:
        b.setdefault("mode", "hold")
        b.setdefault("name", b.get("key", "?"))
    return merged


def save_keymap(km, path):
    with open(path, "w", encoding="utf-8") as f:
        json.dump(km, f, indent=2)


class KeyMapper:
    def __init__(self, keymap, send):
        """send(action, pointer_id, x_px, y_px) in video pixels."""
        self.km = keymap
        self.send = send
        self.size = (0, 0)
        self.held = set()
        self.active = {}           # pointer id -> (x, y) currently down
        self.look_pos = None
        self.look_last = 0.0
        self.stick_down = False

    # ---------------------------------------------------------- helpers
    def set_size(self, w, h):
        if (w, h) != self.size:
            self.release_all()
            self.size = (w, h)

    def px(self, pos):
        w, h = self.size
        return pos[0] * w, pos[1] * h

    def _down(self, pid, x, y):
        if pid in self.active:
            self.send(UP, pid, *self.active[pid])
        self.active[pid] = (x, y)
        self.send(DOWN, pid, x, y)

    def _move(self, pid, x, y):
        if pid in self.active:
            self.active[pid] = (x, y)
            self.send(MOVE, pid, x, y)

    def _up(self, pid):
        if pid in self.active:
            x, y = self.active.pop(pid)
            self.send(UP, pid, x, y)

    def release_all(self):
        for pid in list(self.active):
            self._up(pid)
        self.held.clear()
        self.look_pos = None
        self.stick_down = False

    # ---------------------------------------------------------- input
    def key_down(self, name):
        """Returns 'free_mouse' when the binding asks to leave game mode."""
        if name in self.held:
            return None
        self.held.add(name)
        result = None
        for i, b in enumerate(self.km["buttons"]):
            if b.get("key") != name:
                continue
            pid = BUTTON_ID_BASE + i
            x, y = self.px(b["pos"])
            if b["mode"] == "hold":
                self._down(pid, x, y)
            else:
                self._down(pid, x, y)
                self._up(pid)
                if b["mode"] == "free_mouse":
                    result = "free_mouse"
        if self._is_stick_key(name):
            self._update_stick()
        if name.startswith("wheel_"):
            self.held.discard(name)
        return result

    def key_up(self, name):
        if name not in self.held:
            return
        self.held.discard(name)
        for i, b in enumerate(self.km["buttons"]):
            if b.get("key") == name and b["mode"] == "hold":
                self._up(BUTTON_ID_BASE + i)
        if self._is_stick_key(name):
            self._update_stick()

    def mouse_motion(self, dx, dy, now=None):
        if not self.size[0] or (dx == 0 and dy == 0):
            return
        now = time.monotonic() if now is None else now
        lk = self.km["look"]
        w, h = self.size
        scale = h / 1080.0                    # same feel at any mirror size
        mx = dx * lk["sens_x"] * scale
        my = dy * lk["sens_y"] * scale
        ax, ay = self.px(lk["anchor"])
        limit = lk["radius"] * h
        # a fast flick can be longer than the finger's room: split it up
        steps = max(1, math.ceil(math.hypot(mx, my) / (limit * 0.8)))
        sx, sy = mx / steps, my / steps
        for _ in range(steps):
            if self.look_pos is None:
                self.look_pos = (ax, ay)
                self._down(LOOK_ID, ax, ay)
            nx, ny = self.look_pos[0] + sx, self.look_pos[1] + sy
            if math.hypot(nx - ax, ny - ay) > limit or not (0 < nx < w - 1 and 0 < ny < h - 1):
                # finger ran out of room: lift it and put it back at the anchor
                self._up(LOOK_ID)
                self._down(LOOK_ID, ax, ay)
                nx, ny = ax + sx, ay + sy
            self.look_pos = (nx, ny)
            self._move(LOOK_ID, nx, ny)
        self.look_last = now

    def tick(self, now=None):
        """Call every frame. Lifts the look finger after the mouse rests."""
        now = time.monotonic() if now is None else now
        lk = self.km["look"]
        if self.look_pos is not None and now - self.look_last > lk["idle_release_ms"] / 1000.0:
            self._up(LOOK_ID)
            self.look_pos = None

    # ---------------------------------------------------------- joystick
    def _is_stick_key(self, name):
        js = self.km["joystick"]
        return name in (js["up"], js["down"], js["left"], js["right"], js.get("sprint_key"))

    def _update_stick(self):
        js = self.km["joystick"]
        vx = (js["right"] in self.held) - (js["left"] in self.held)
        vy = (js["down"] in self.held) - (js["up"] in self.held)
        if vx == 0 and vy == 0:
            self._up(STICK_ID)
            self.stick_down = False
            return
        mag = math.hypot(vx, vy)
        r = js["radius"]
        if js.get("sprint_key") in self.held and vy < 0:
            r = js["sprint_radius"]
        h = self.size[1]
        cx, cy = self.px(js["center"])
        tx, ty = cx + vx / mag * r * h, cy + vy / mag * r * h
        if not self.stick_down:
            self._down(STICK_ID, cx, cy)
            self.stick_down = True
            # half-way step so the game sees a drag, not a jump
            self._move(STICK_ID, (cx + tx) / 2, (cy + ty) / 2)
        self._move(STICK_ID, tx, ty)
