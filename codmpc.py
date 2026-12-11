"""CODM PC - mirror your phone and play with keyboard and mouse.

Run:  python codmpc.py               (start)
      python codmpc.py wifi          (switch the phone to Wi-Fi, USB needed once)
      python codmpc.py --keymap keymaps/other.json
"""

import argparse
import json
import os
import shutil
import sys
import time

from device import APP_DIR, DATA_DIR, Adb, DeviceError, Phone, find_adb, log, setup_wifi
from keymapper import BUTTON_MODES, DOWN, MOVE, UP, KeyMapper, load_keymap, save_keymap

CONFIG_PATH = os.path.join(DATA_DIR, "config.json")
DEFAULT_CONFIG = {
    "adb": "",
    "serial": "",
    "keymap": "keymaps/codm_mp.json",
    "max_size": 0,
    "bit_rate": 16000000,
    "codec": "h264",
    "pc_audio": True,
    "phone_audio": False,
    "audio_buffer_ms": 50,
    "scale_filter": "LANCZOS",
    "max_fps": 60,
    "video_encoder": "",
    "codec_options": "",
    "window_width": 0,
    "screen_off_on_start": False,
}

PASSTHROUGH_ID = 99
MOUSE_NAMES = {1: "mouse_left", 2: "mouse_middle", 3: "mouse_right", 6: "mouse_x1", 7: "mouse_x2"}

HELP_LINES = [
    "`  game mode on/off (locks the mouse)",
    "F1 show buttons   F2 edit layout   F3 help   F4 debug",
    "F5/F6 look speed -/+   F8 phone screen off/on",
    "F11 fullscreen   Esc / right click (menu mode) = Back",
]
EDIT_HELP = [
    "EDIT: drag a circle to move it",
    "N new button at cursor   Enter (on circle) change key",
    "M (on circle) hold/tap/free_mouse   Del (on circle) delete",
    "Wheel on joystick/look = size (Shift = sprint ring)",
    "Ctrl+S save   F2 save and leave edit",
]


def enable_dpi_awareness():
    """Stop Windows from stretching our window at 125%/150% display scaling,
    which blurs the picture. With this, 1 video pixel = 1 screen pixel."""
    if os.name != "nt":
        return
    try:
        import ctypes
        try:
            ctypes.windll.shcore.SetProcessDpiAwareness(2)
        except Exception:
            ctypes.windll.user32.SetProcessDPIAware()
    except Exception:
        pass


def ensure_user_keymaps():
    """First run of an installed copy: put the bundled keymaps in the user's
    data folder, where edits survive updates."""
    src = os.path.join(APP_DIR, "keymaps")
    dst = os.path.join(DATA_DIR, "keymaps")
    if os.path.abspath(src) == os.path.abspath(dst) or not os.path.isdir(src):
        return
    os.makedirs(dst, exist_ok=True)
    for name in os.listdir(src):
        if not os.path.exists(os.path.join(dst, name)):
            shutil.copy(os.path.join(src, name), os.path.join(dst, name))


def keymap_full_path(rel):
    return rel if os.path.isabs(rel) else os.path.join(DATA_DIR, rel)


def load_config():
    ensure_user_keymaps()
    cfg = dict(DEFAULT_CONFIG)
    if os.path.isfile(CONFIG_PATH):
        with open(CONFIG_PATH, encoding="utf-8") as f:
            cfg.update(json.load(f))
    else:
        save_config(cfg)
    return cfg


def save_config(cfg):
    with open(CONFIG_PATH, "w", encoding="utf-8") as f:
        json.dump(cfg, f, indent=2)


def short(key):
    table = {"mouse_left": "LMB", "mouse_right": "RMB", "mouse_middle": "MMB",
             "mouse_x1": "M4", "mouse_x2": "M5", "wheel_up": "WhUp", "wheel_down": "WhDn",
             "left ctrl": "Ctrl", "left shift": "Shift", "left alt": "Alt",
             "space": "Space", "escape": "Esc", "tab": "Tab", "return": "Enter"}
    return table.get(key, key.upper() if len(key) == 1 else key.title())


class App:
    def __init__(self, cfg, keymap_path, phone):
        import pygame
        self.pg = pygame
        self.cfg = cfg
        self.keymap_path = keymap_path
        self.km = load_keymap(keymap_path)
        self.phone = phone
        self.mapper = KeyMapper(self.km, self._send_touch)
        self.mode = "menu"            # menu | game | edit
        self.show_overlay = False
        self.show_help = True
        self.toast = ("", 0.0)
        self.surface = None
        self.surface_frame = -1
        self.surface_size = (0, 0)
        self.drag = None              # marker being dragged in edit mode
        self.wait_key_for = None      # marker waiting for a new key
        self.passthrough_down = False
        self.dirty_keymap = False
        self.quit_requested = False
        self.show_debug = False
        self.shown = 0
        self.loops = 0
        self.stats = ""
        self.stats_t = time.monotonic()
        self.stats_prev = (0, 0, 0)
        self.scale_filter = cfg.get("scale_filter", "LANCZOS")

    # ------------------------------------------------------------ plumbing
    def _send_touch(self, action, pid, x, y):
        self.phone.touch(action, pid, x, y)

    def say(self, text, secs=2.5):
        log(text)
        self.toast = (text, time.monotonic() + secs)

    def video_rect(self):
        ww, wh = self.screen.get_size()
        vw, vh = self.phone.video_size
        if not vw:
            return self.pg.Rect(0, 0, ww, wh)
        s = min(ww / vw, wh / vh)
        w, h = int(vw * s), int(vh * s)
        return self.pg.Rect((ww - w) // 2, (wh - h) // 2, w, h)

    def to_norm(self, pos):
        r = self.video_rect()
        return ((pos[0] - r.x) / r.w, (pos[1] - r.y) / r.h)

    def to_win(self, npos):
        r = self.video_rect()
        return (r.x + npos[0] * r.w, r.y + npos[1] * r.h)

    def set_mode(self, mode):
        pg = self.pg
        self.mapper.release_all()
        if self.passthrough_down:
            self.phone.touch(UP, PASSTHROUGH_ID, 0, 0)
            self.passthrough_down = False
        if self.mode == "edit" and mode != "edit" and self.dirty_keymap:
            self.save()
        self.mode = mode
        game = mode == "game"
        if game:
            self.show_help = False
        pg.mouse.set_relative_mode(game)
        pg.event.set_grab(game)
        pg.mouse.set_visible(not game)
        self.say({"game": "GAME MODE - press ` to free the mouse",
                  "menu": "Menu mode - mouse clicks are taps",
                  "edit": "Edit layout - F3 for help"}[mode])

    def save(self):
        save_keymap(self.km, self.keymap_path)
        self.dirty_keymap = False
        self.say(f"Saved {os.path.basename(self.keymap_path)}")

    # ------------------------------------------------------------ markers
    def markers(self):
        """Everything editable: (kind, index, normalized pos, label, ring radius)."""
        h = self.video_rect().h
        js, lk = self.km["joystick"], self.km["look"]
        out = [("stick", 0, js["center"], "WASD", js["radius"] * h),
               ("look", 0, lk["anchor"], "LOOK", 18)]
        for i, b in enumerate(self.km["buttons"]):
            out.append(("button", i, b["pos"], short(b["key"]), 18))
        return out

    def marker_at(self, pos):
        best, best_d = None, 26
        for m in self.markers():
            wx, wy = self.to_win(m[2])
            d = ((wx - pos[0]) ** 2 + (wy - pos[1]) ** 2) ** 0.5
            if d < best_d:
                best, best_d = m, d
        return best

    def set_marker_pos(self, m, npos):
        npos = [round(min(max(npos[0], 0.0), 1.0), 4), round(min(max(npos[1], 0.0), 1.0), 4)]
        kind, i = m[0], m[1]
        if kind == "stick":
            self.km["joystick"]["center"] = npos
        elif kind == "look":
            self.km["look"]["anchor"] = npos
        else:
            self.km["buttons"][i]["pos"] = npos
        self.dirty_keymap = True

    # ------------------------------------------------------------ events
    def key_name(self, event):
        return self.pg.key.name(event.key)

    def handle_edit_event(self, e):
        pg = self.pg
        if self.wait_key_for is not None:
            name = None
            if e.type == pg.KEYDOWN:
                if e.key == pg.K_ESCAPE:
                    self.wait_key_for = None
                    self.say("Cancelled")
                    return
                name = self.key_name(e)
            elif e.type == pg.MOUSEBUTTONDOWN and e.button in MOUSE_NAMES:
                name = MOUSE_NAMES[e.button]
            elif e.type == pg.MOUSEWHEEL:
                name = "wheel_up" if e.y > 0 else "wheel_down"
            if name:
                b = self.km["buttons"][self.wait_key_for]
                b["key"] = name
                if b.get("name", "").startswith("Button"):
                    b["name"] = f"Button {short(name)}"
                self.wait_key_for = None
                self.dirty_keymap = True
                self.say(f"{b['name']} -> {short(name)}")
            return

        mouse = pg.mouse.get_pos()
        if e.type == pg.MOUSEBUTTONDOWN and e.button == 1:
            self.drag = self.marker_at(e.pos)
        elif e.type == pg.MOUSEBUTTONUP and e.button == 1:
            self.drag = None
        elif e.type == pg.MOUSEMOTION and self.drag:
            self.set_marker_pos(self.drag, self.to_norm(e.pos))
        elif e.type == pg.MOUSEWHEEL:
            m = self.marker_at(mouse)
            if m and m[0] in ("stick", "look"):
                step = 0.01 * (1 if e.y > 0 else -1)
                if m[0] == "stick":
                    key = "sprint_radius" if pg.key.get_mods() & pg.KMOD_SHIFT else "radius"
                    js = self.km["joystick"]
                    js[key] = round(max(0.03, js[key] + step), 3)
                    self.say(f"Joystick {key} {js[key]}")
                else:
                    lk = self.km["look"]
                    lk["radius"] = round(max(0.05, lk["radius"] + step), 3)
                    self.say(f"Look drag room {lk['radius']}")
                self.dirty_keymap = True
        elif e.type == pg.KEYDOWN:
            m = self.marker_at(mouse)
            if e.key == pg.K_s and e.mod & pg.KMOD_CTRL:
                self.save()
            elif e.key == pg.K_n:
                n = len(self.km["buttons"]) + 1
                self.km["buttons"].append({"name": f"Button {n}", "key": "?",
                                           "pos": [0.5, 0.5], "mode": "tap"})
                idx = len(self.km["buttons"]) - 1
                self.set_marker_pos(("button", idx), self.to_norm(mouse))
                self.wait_key_for = idx
                self.say("Press the key or mouse button for the new button")
            elif m and m[0] == "button" and e.key in (pg.K_RETURN, pg.K_KP_ENTER):
                self.wait_key_for = m[1]
                self.say(f"Press the new key for {self.km['buttons'][m[1]]['name']}")
            elif m and m[0] == "button" and e.key in (pg.K_DELETE, pg.K_BACKSPACE):
                b = self.km["buttons"].pop(m[1])
                self.dirty_keymap = True
                self.say(f"Deleted {b['name']}")
            elif m and m[0] == "button" and e.key == pg.K_m:
                b = self.km["buttons"][m[1]]
                b["mode"] = BUTTON_MODES[(BUTTON_MODES.index(b["mode"]) + 1) % len(BUTTON_MODES)]
                self.dirty_keymap = True
                self.say(f"{b['name']}: {b['mode']}")

    def handle_game_event(self, e, motion):
        pg = self.pg
        name = None
        down = None
        if e.type in (pg.KEYDOWN, pg.KEYUP):
            name, down = self.key_name(e), e.type == pg.KEYDOWN
        elif e.type in (pg.MOUSEBUTTONDOWN, pg.MOUSEBUTTONUP) and e.button in MOUSE_NAMES:
            name, down = MOUSE_NAMES[e.button], e.type == pg.MOUSEBUTTONDOWN
        elif e.type == pg.MOUSEWHEEL:
            name, down = ("wheel_up" if e.y > 0 else "wheel_down"), True
        elif e.type == pg.MOUSEMOTION:
            motion[0] += e.rel[0]
            motion[1] += e.rel[1]
            return
        if name is None:
            return
        if down:
            if self.mapper.key_down(name) == "free_mouse":
                self.set_mode("menu")
        else:
            self.mapper.key_up(name)

    def handle_menu_event(self, e):
        pg = self.pg
        r = self.video_rect()
        vw, vh = self.phone.video_size
        if not vw:
            return
        if e.type in (pg.MOUSEBUTTONDOWN, pg.MOUSEMOTION, pg.MOUSEBUTTONUP) and hasattr(e, "pos"):
            nx, ny = self.to_norm(e.pos)
            x, y = nx * vw, ny * vh
            if e.type == pg.MOUSEBUTTONDOWN and e.button == 1 and r.collidepoint(e.pos):
                self.phone.touch(DOWN, PASSTHROUGH_ID, x, y)
                self.passthrough_down = True
            elif e.type == pg.MOUSEMOTION and self.passthrough_down:
                self.phone.touch(MOVE, PASSTHROUGH_ID, x, y)
            elif e.type == pg.MOUSEBUTTONUP and e.button == 1 and self.passthrough_down:
                self.phone.touch(UP, PASSTHROUGH_ID, x, y)
                self.passthrough_down = False
            elif e.type == pg.MOUSEBUTTONDOWN and e.button == 3:
                self.phone.back()

    def handle_global_key(self, e):
        """Keys that work in every mode. Returns True if used."""
        pg = self.pg
        if e.type != pg.KEYDOWN:
            return False
        if self.wait_key_for is not None:
            return False
        name = self.key_name(e)
        if name == self.km.get("toggle_key", "`") and self.mode != "edit":
            self.set_mode("menu" if self.mode == "game" else "game")
        elif e.key == pg.K_F1:
            self.show_overlay = not self.show_overlay
        elif e.key == pg.K_F2:
            self.set_mode("menu" if self.mode == "edit" else "edit")
        elif e.key == pg.K_F4:
            self.show_debug = not self.show_debug
        elif e.key == pg.K_F3:
            self.show_help = not self.show_help
        elif e.key in (pg.K_F5, pg.K_F6):
            lk = self.km["look"]
            f = 1.1 if e.key == pg.K_F6 else 1 / 1.1
            lk["sens_x"] = round(lk["sens_x"] * f, 3)
            lk["sens_y"] = round(lk["sens_y"] * f, 3)
            save_keymap(self.km, self.keymap_path)
            self.say(f"Look speed {lk['sens_x']:.2f} (saved)")
        elif e.key == pg.K_F8:
            self.screen_on = not getattr(self, "screen_on", True)
            self.phone.set_screen_power(self.screen_on)
            self.say("Phone screen " + ("on" if self.screen_on else "off (still mirroring)"))
        elif e.key == pg.K_F11:
            pg.display.toggle_fullscreen()
        elif e.key == pg.K_ESCAPE and self.mode == "menu":
            self.phone.back()
        else:
            return False
        return True

    def key_still_down(self, name):
        try:
            return self.pg.key.get_pressed()[self.pg.key.key_code(name)]
        except Exception:  # noqa: BLE001  (unknown name: trust the events)
            return True

    def draw_debug(self):
        pg = self.pg
        self.text(self.stats or "measuring...", (10, self.screen.get_height() - 56), small=True)
        vw, vh = self.phone.video_size
        if not vw:
            return
        r = self.video_rect()
        for pid, (x, y) in list(self.mapper.active.items()):
            wx, wy = r.x + x / vw * r.w, r.y + y / vh * r.h
            col = (255, 80, 80) if pid in (1, 3) else (80, 160, 255) if pid == 2 else (255, 255, 255)
            pg.draw.circle(self.screen, col, (int(wx), int(wy)), 9, 3)
        lk = self.km["look"]
        ax, ay = self.to_win(lk["anchor"])
        pg.draw.circle(self.screen, (255, 80, 80), (int(ax), int(ay)), int(lk["radius"] * r.h), 1)
        self.text(f"aim: {self.mapper.look_state}   keys: {' '.join(sorted(self.mapper.held)) or '-'}",
                  (10, self.screen.get_height() - 80), small=True)

    # ------------------------------------------------------------ drawing
    def draw(self):
        pg = self.pg
        scr = self.screen
        scr.fill((12, 12, 16))
        r = self.video_rect()
        self.phone.target_size = r.size
        self.phone.scale_filter = self.scale_filter
        ready = self.phone.latest_rgb
        if ready is not None and self.surface_frame != self.phone.frame_id:
            size, data = ready
            if size == r.size:
                self.surface = pg.image.frombuffer(data, size, "RGB")
                self.surface_frame = self.phone.frame_id
                self.shown += 1
        if self.surface is not None:
            if self.surface.get_size() != r.size:      # window just resized
                self.surface = pg.transform.smoothscale(self.surface, r.size)
            scr.blit(self.surface, r.topleft)
        else:
            self.text("Waiting for video...", (20, 20))

        if self.mode == "edit" or self.show_overlay:
            self.draw_markers()
        if self.show_debug:
            self.draw_debug()
        lines = []
        if self.show_help:
            lines = EDIT_HELP if self.mode == "edit" else HELP_LINES
        y = 8
        for line in lines:
            self.text(line, (10, y), small=True)
            y += 18
        badge = {"game": ("GAME", (60, 200, 90)), "menu": ("MENU", (200, 200, 60)),
                 "edit": ("EDIT", (230, 120, 60))}[self.mode]
        self.text(badge[0], (scr.get_width() - 70, 8), color=badge[1])
        msg, until = self.toast
        if msg and time.monotonic() < until:
            self.text(msg, (10, scr.get_height() - 30))
        pg.display.flip()

    def draw_markers(self):
        pg = self.pg
        overlay = pg.Surface(self.screen.get_size(), pg.SRCALPHA)
        h = self.video_rect().h
        js = self.km["joystick"]
        for kind, i, npos, label, ring in self.markers():
            x, y = map(int, self.to_win(npos))
            col = {"stick": (80, 160, 255), "look": (255, 90, 90), "button": (255, 255, 255)}[kind]
            if kind == "stick":
                pg.draw.circle(overlay, (*col, 60), (x, y), int(ring), 2)
                pg.draw.circle(overlay, (*col, 40), (x, y), int(js["sprint_radius"] * h), 1)
            if kind == "look":
                pg.draw.circle(overlay, (*col, 50), (x, y), int(self.km["look"]["radius"] * h), 1)
            pg.draw.circle(overlay, (0, 0, 0, 140), (x, y), 18)
            pg.draw.circle(overlay, (*col, 220), (x, y), 18, 2)
            if kind == "button" and self.mode == "edit":
                b = self.km["buttons"][i]
                sub = b["name"] + ("" if b["mode"] == "hold" else f" ({b['mode']})")
                self.text(sub, (x - 40, y + 20), small=True, surf=overlay)
            self.text(label, (x, y), small=True, center=True, surf=overlay)
        if self.wait_key_for is not None:
            self.text("Press a key or mouse button... (Esc cancels)",
                      (self.screen.get_width() // 2, 40), center=True, surf=overlay)
        self.screen.blit(overlay, (0, 0))

    def text(self, s, pos, small=False, color=(255, 255, 255), center=False, surf=None):
        font = self.font_small if small else self.font
        img = font.render(s, True, color)
        bg = self.pg.Surface((img.get_width() + 6, img.get_height() + 2), self.pg.SRCALPHA)
        bg.fill((0, 0, 0, 150))
        x, y = pos
        if center:
            x -= bg.get_width() // 2
            y -= bg.get_height() // 2
        target = surf or self.screen
        target.blit(bg, (x, y))
        target.blit(img, (x + 3, y + 1))

    # ------------------------------------------------------------ window
    def window_size_for(self, vw, vh):
        dw, dh = self.pg.display.get_desktop_sizes()[0]
        ww = self.cfg["window_width"]
        if ww and vw >= vh:
            return ww, int(ww * vh / vw)
        # auto: as big as fits in 90% of the monitor, keeping the phone's shape
        s = min(dw * 0.9 / vw, dh * 0.9 / vh)
        return int(vw * s), int(vh * s)

    def fit_window(self):
        """Size the window to the phone's current orientation. Called at start
        and whenever the phone rotates (e.g. CODM switching to landscape)."""
        pg = self.pg
        vw, vh = self.phone.video_size if self.phone.video_size[0] else (16, 9)
        self.window_video_size = (vw, vh)
        pg.display.set_caption(f"CODM PC - {self.phone.device_name} "
                               f"({vw}x{vh} {self.cfg['codec']})")
        if getattr(self, "screen", None) is not None:
            if getattr(pg.display, "is_fullscreen", lambda: False)():
                return      # fullscreen already letterboxes any orientation          # fullscreen already letterboxes any orientation
        self.screen = pg.display.set_mode(self.window_size_for(vw, vh), pg.RESIZABLE)
        try:            # keep the resized window on screen
            import warnings
            with warnings.catch_warnings():
                warnings.simplefilter("ignore")
                pg.Window.from_display_module().position = pg.WINDOWPOS_CENTERED
        except Exception:
            pass
        self.surface_frame = -1

    # ------------------------------------------------------------ main loop
    def run(self):
        pg = self.pg
        enable_dpi_awareness()
        pg.init()
        pg.display.set_caption("CODM PC")
        while not self.phone.video_size[0] and self.phone.alive:
            time.sleep(0.05)
        self.fit_window()
        self.font = pg.font.SysFont("consolas,menlo,monospace", 18, bold=True)
        self.font_small = pg.font.SysFont("consolas,menlo,monospace", 14, bold=True)
        if self.cfg.get("screen_off_on_start"):
            self.screen_on = False
            self.phone.set_screen_power(False)
        self.say("Menu mode. Open a match, then press ` for game mode.", 5)

        clock = pg.time.Clock()
        self.running = True
        last_draw = 0.0
        last_frame = -1
        last_resync = 0.0
        while self.running and self.phone.alive:
            motion = [0, 0]
            for e in pg.event.get():
                if e.type == pg.QUIT:
                    self.running = False
                    self.quit_requested = True
                elif e.type == pg.WINDOWFOCUSLOST:
                    if self.mode == "game":
                        self.set_mode("menu")
                elif self.handle_global_key(e):
                    pass
                elif self.mode == "game":
                    self.handle_game_event(e, motion)
                elif self.mode == "edit":
                    self.handle_edit_event(e)
                else:
                    self.handle_menu_event(e)
            if self.phone.video_size[0] and self.phone.video_size != self.window_video_size:
                self.fit_window()
            now = time.monotonic()
            if self.mode == "game":
                self.mapper.set_size(*self.phone.video_size)
                if motion != [0, 0]:
                    self.mapper.mouse_motion(*motion, now=now)
                self.mapper.tick(now)
                if now - last_resync > 0.05:
                    last_resync = now
                    self.mapper.resync(self.key_still_down)
            self.loops += 1
            if now - self.stats_t >= 1.0:
                dt = now - self.stats_t
                self.stats = (f"video in {(self.phone.decoded - self.stats_prev[0]) / dt:.0f} fps   "
                              f"shown {(self.shown - self.stats_prev[1]) / dt:.0f} fps   "
                              f"skipped {(self.phone.skipped - self.stats_prev[2]) / dt:.0f}/s   "
                              f"input loop {self.loops / dt:.0f} Hz")
                self.stats_prev = (self.phone.decoded, self.shown, self.phone.skipped)
                self.stats_t, self.loops = now, 0
            if self.phone.frame_id != last_frame or now - last_draw > 1 / 30:
                last_frame = self.phone.frame_id
                last_draw = now
                self.draw()
            clock.tick(500)

        self.mapper.release_all()
        if self.dirty_keymap:
            self.save()
        if not getattr(self, "screen_on", True):
            self.phone.set_screen_power(True)
            time.sleep(0.1)
        if self.phone.error:
            log("Disconnected:", self.phone.error)


def start_session(cfg, adb, serial=None, keymap=None):
    """Connects to the phone. Returns (phone, audio_player, keymap_path)."""
    adb.pick_device(serial or cfg["serial"])
    keymap_path = keymap_full_path(keymap or cfg["keymap"])
    player = None
    if cfg["pc_audio"]:
        try:
            from audio import AudioPlayer
            player = AudioPlayer(cfg["audio_buffer_ms"])
        except Exception as e:  # noqa: BLE001
            log("No PC sound (sound stays on the phone):", e)
    phone = Phone(adb, max_size=cfg["max_size"], bit_rate=cfg["bit_rate"],
                  max_fps=cfg["max_fps"], video_encoder=cfg["video_encoder"],
                  codec_options=cfg["codec_options"], codec=cfg["codec"],
                  audio=player is not None, phone_audio=cfg["phone_audio"],
                  on_audio=player.push if player else None)
    try:
        phone.start()
    except Exception:
        phone.stop()
        if player:
            player.close()
        raise
    return phone, player, keymap_path


def end_session(phone, player):
    phone.stop()
    if player:
        player.close()


def main():
    ap = argparse.ArgumentParser(description="CODM PC")
    ap.add_argument("command", nargs="?", default="gui", choices=["gui", "play", "wifi"])
    ap.add_argument("--keymap")
    ap.add_argument("--serial")
    args = ap.parse_args()

    cfg = load_config()
    if args.command == "gui":
        from home import Home
        Home(cfg).run()
        return
    try:
        adb = Adb(find_adb(cfg["adb"]))
        if args.command == "wifi":
            addr = setup_wifi(adb)
            cfg["serial"] = addr
            save_config(cfg)
            log(f"Wi-Fi ready: {addr}. You can unplug the cable now.")
            return
        phone, player, keymap_path = start_session(cfg, adb, args.serial, args.keymap)
    except DeviceError as e:
        log("ERROR:", e)
        sys.exit(1)
    try:
        App(cfg, keymap_path, phone).run()
    finally:
        end_session(phone, player)
        import pygame
        pygame.quit()


if __name__ == "__main__":
    main()
