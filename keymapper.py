"""Turns keyboard and mouse input into multi-touch on the phone.

All positions in a keymap are fractions of the screen (0..1, landscape),
so a keymap works at any mirror resolution.
"""

import json
import math
import time

LOOK_ID = 1
LOOK_ID_B = 3
STICK_ID = 2
BUTTON_ID_BASE = 10
DOWN, UP, MOVE = 0, 1, 2

BUTTON_MODES = ("hold", "tap", "free_mouse")
CODM_APPS = ("com.garena.game.codm", "com.activision.callofduty.shooter",
             "com.vng.codmvn", "com.tencent.tmgp.kr.codm")

DEFAULT_KEYMAP = {
    "name": "New keymap",
    "toggle_key": "`",
    "look": {"anchor": [0.62, 0.45], "sens_x": 1.0, "sens_y": 1.0,
             "radius": 0.42, "idle_release_ms": 1000,
             "recenter_gap_ms": 20, "press_settle_ms": 17},
    "joystick": {"center": [0.14, 0.72], "radius": 0.08,
                 "up": "w", "left": "a", "down": "s", "right": "d",
                 "sprint_key": "", "sprint_radius": 0.16},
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
            merged[k] = v          # includes None: "no joystick" / "no aim area"
    if merged.get("format", 1) < 2:
        # v1.1 smoothness fix: older layouts had a small aim area that
        # re-centered all the time, an aim finger that let go after 150 ms,
        # and a joystick reach that could trigger CODM's sprint lock
        lk, js = merged["look"], merged["joystick"]
        if lk:
            lk["radius"] = max(lk["radius"], 0.42)
            lk["idle_release_ms"] = max(lk["idle_release_ms"], 1000)
        if js:
            js["radius"] = min(js["radius"], 0.08)
            js["sprint_key"] = ""
        merged["format"] = 2
    if merged["format"] < 3:
        # v1.2: profiles can switch by themselves for the app on the phone
        if "apps" not in km and "codm" in merged.get("name", "").lower():
            merged["apps"] = list(CODM_APPS)
        merged["format"] = 3
    merged.setdefault("apps", [])
    for b in merged["buttons"]:
        b.setdefault("mode", "hold")
        b.setdefault("name", b.get("key", "?"))
        b.setdefault("size", 0.045)
        b.setdefault("key", "")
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
        self.look_state = "idle"       # idle | pressed | down | lifted
        self.look_t = 0.0
        self.look_id = LOOK_ID
        self.look_pending = [0.0, 0.0]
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
        self.look_state = "idle"
        self.look_pending = [0.0, 0.0]
        self.stick_down = False

    # ---------------------------------------------------------- input
    def key_down(self, name):
        """Returns 'free_mouse' when the binding asks to leave game mode."""
        if name in self.held:
            return None
        self.held.add(name)
        result = None
        for i, b in enumerate(self.km["buttons"]):
            if not name or b.get("key") != name:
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
        """Mouse moved while aiming. Motion is queued and fed to the aim
        finger by _flush(), which also handles re-centering the finger."""
        if not self.size[0] or (dx == 0 and dy == 0) or not self.km.get("look"):
            return
        now = time.monotonic() if now is None else now
        lk = self.km["look"]
        scale = self.size[1] / 1080.0         # same feel at any mirror size
        self.look_pending[0] += dx * lk["sens_x"] * scale
        self.look_pending[1] += dy * lk["sens_y"] * scale
        self.look_last = now
        if self.look_state == "idle":
            self._look_press(now)
        self._flush(now)

    def _look_press(self, now):
        # alternate between two finger ids so the game never sees one finger
        # "jump" from the edge back to the center
        self.look_id = LOOK_ID_B if self.look_id == LOOK_ID else LOOK_ID
        ax, ay = self.px(self.km["look"]["anchor"])
        self.look_pos = (ax, ay)
        self._down(self.look_id, ax, ay)
        self.look_state = "pressed"
        self.look_t = now

    def _flush(self, now):
        lk = self.km.get("look")
        if not lk:
            return
        if self.look_state == "lifted" and now - self.look_t >= lk["recenter_gap_ms"] / 1000.0:
            self._look_press(now)
        if self.look_state == "pressed" and now - self.look_t >= lk["press_settle_ms"] / 1000.0:
            # the game reads a new touch on its next frame; moving before
            # that would be swallowed, so we waited one frame
            self.look_state = "down"
        if self.look_state != "down":
            return
        px_, py_ = self.look_pending
        if px_ == 0 and py_ == 0:
            return
        w, h = self.size
        ax, ay = self.px(lk["anchor"])
        limit = lk["radius"] * h
        x0, y0 = self.look_pos
        nx, ny = x0 + px_, y0 + py_
        inside = math.hypot(nx - ax, ny - ay) <= limit and 1 < nx < w - 2 and 1 < ny < h - 2
        if inside:
            self.look_pending = [0.0, 0.0]
            self.look_pos = (nx, ny)
            self._move(self.look_id, nx, ny)
            return
        # go as far as the room allows, then lift and re-center
        lo, hi = 0.0, 1.0                       # binary search for the edge
        for _ in range(16):
            mid = (lo + hi) / 2
            tx, ty = x0 + px_ * mid, y0 + py_ * mid
            if math.hypot(tx - ax, ty - ay) <= limit and 1 < tx < w - 2 and 1 < ty < h - 2:
                lo = mid
            else:
                hi = mid
        tx, ty = x0 + px_ * lo, y0 + py_ * lo
        if lo > 0:
            self._move(self.look_id, tx, ty)
        self.look_pending = [px_ * (1 - lo), py_ * (1 - lo)]
        self._up(self.look_id)
        self.look_state = "lifted"
        self.look_t = now

    def tick(self, now=None):
        """Call often (every loop). Drives re-centering and lifts the aim
        finger after the mouse has rested for a while."""
        now = time.monotonic() if now is None else now
        self._flush(now)
        lk = self.km.get("look")
        if lk and (self.look_state in ("down", "lifted") and self.look_pending == [0.0, 0.0]
                and now - self.look_last > lk["idle_release_ms"] / 1000.0):
            self._up(self.look_id)
            self.look_state = "idle"
            self.look_pos = None

    def resync(self, still_pressed):
        """Release keys the PC says are no longer down (a lost key-up would
        otherwise leave a button or the joystick stuck)."""
        for name in list(self.held):
            if not name.startswith(("mouse_", "wheel_")) and not still_pressed(name):
                self.key_up(name)

    # ---------------------------------------------------------- joystick
    def _is_stick_key(self, name):
        js = self.km.get("joystick")
        if not js or not name:
            return False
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
