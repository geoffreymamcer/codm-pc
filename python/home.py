"""The home window: phone status, Play, Wi-Fi setup, settings, updates."""

import glob
import os
import threading
import time

import pygame as pg

from codmpc import DATA_DIR, App, end_session, enable_dpi_awareness, save_config, start_session
from device import LOG_LINES, Adb, DeviceError, find_adb, log, setup_wifi
from version import VERSION

BG = (16, 18, 24)
CARD = (28, 31, 40)
TEXT = (235, 236, 240)
MUTED = (140, 146, 160)
ACCENT = (255, 170, 40)
GREEN = (60, 190, 100)
RED = (230, 80, 80)

QUALITY = [
    ("Sharpest (full 2460, may cap fps)", 0, 16_000_000),
    ("Smooth 90 fps (1920)", 1920, 12_000_000),
    ("Fastest (1600)", 1600, 8_000_000),
    ("Lowest delay (1280)", 1280, 6_000_000),
]
SOUND = [("PC headset", True, False), ("PC + phone (Android 13+)", True, True),
         ("Phone only", False, False)]


class Button:
    def __init__(self, label, action, primary=False):
        self.label = label
        self.action = action
        self.primary = primary
        self.rect = pg.Rect(0, 0, 0, 0)
        self.enabled = True


class Home:
    def __init__(self, cfg):
        self.cfg = cfg
        self.adb = None
        self.devices = []          # [(serial, state, model)]
        self.status = "Looking for adb..."
        self.busy = ""             # text while connecting / setting up
        self.error = ""
        self.update = None         # (version, url)
        self.update_text = "Checking for updates..."
        self.pending = None        # session ready to play
        self.running = True
        self.quit_after = False
        self.rows = []

    # ---------------------------------------------------------- background
    def _bg(self, fn):
        threading.Thread(target=fn, daemon=True).start()

    def _scan_loop(self):
        try:
            self.adb = Adb(find_adb(self.cfg["adb"]))
        except Exception as e:  # noqa: BLE001
            self.status = f"adb problem: {e}"
            return
        last_wifi_try = 0
        while self.running:
            if not self.busy and self.pending is None:
                try:
                    self.devices = self._list_devices()
                    saved = self.cfg.get("serial", "")
                    ready = [d for d in self.devices if d[1] == "device"]
                    if (saved and ":" in saved and saved not in [d[0] for d in ready]
                            and time.time() - last_wifi_try > 15):
                        last_wifi_try = time.time()
                        self.status = f"Trying Wi-Fi {saved}..."
                        self.adb.connect(saved)
                        self.devices = self._list_devices()
                    self.status = self._describe()
                except Exception as e:  # noqa: BLE001
                    self.status = f"adb problem: {e}"
            time.sleep(2)

    def _list_devices(self):
        out = self.adb.run("devices", "-l", serial=False, check=False, timeout=10)
        found = []
        for line in out.splitlines()[1:]:
            parts = line.split()
            if len(parts) < 2:
                continue
            model = next((p[6:].replace("_", " ") for p in parts if p.startswith("model:")), "")
            found.append((parts[0], parts[1], model))
        return found

    def _describe(self):
        ready = [d for d in self.devices if d[1] == "device"]
        if ready:
            s, _, model = ready[0]
            how = "Wi-Fi" if ":" in s else "USB"
            return f"{model or 'Phone'} connected by {how}"
        if any(d[1] == "unauthorized" for d in self.devices):
            return "Unlock your phone and tap Allow on the USB debugging prompt"
        return "No phone. Plug in USB (USB debugging on) or set up Wi-Fi"

    def _check_update(self):
        try:
            import updater
            self.update = updater.check()
            self.update_text = (f"Version {self.update[0]} is available" if self.update
                                else f"You have the latest version ({VERSION})")
        except Exception:  # noqa: BLE001
            self.update_text = f"Version {VERSION} (couldn't check for updates)"

    # ---------------------------------------------------------- actions
    def phone_ready(self):
        return any(d[1] == "device" for d in self.devices)

    def edit_layout(self):
        self.play(start_mode="edit")

    def play(self, start_mode="menu"):
        if self.busy or not self.adb:
            return
        self.start_mode = start_mode
        self.error = ""
        self.busy = "Connecting to your phone..."

        def work():
            try:
                ready = [d[0] for d in self.devices if d[1] == "device"]
                serial = self.cfg["serial"] if self.cfg["serial"] in ready else (ready or [""])[0]
                self.pending = start_session(self.cfg, self.adb, serial)
            except Exception as e:  # noqa: BLE001
                self.error = str(e)
                log("ERROR:", e)
            self.busy = ""
        self._bg(work)

    def wifi(self):
        if self.busy or not self.adb:
            return
        self.error = ""
        self.busy = "Setting up Wi-Fi (keep the USB cable in)..."

        def work():
            try:
                addr = setup_wifi(self.adb)
                self.cfg["serial"] = addr
                save_config(self.cfg)
                self.status = f"Wi-Fi ready ({addr}). You can unplug the cable."
                log("Wi-Fi ready:", addr)
            except DeviceError as e:
                self.error = str(e)
            except Exception as e:  # noqa: BLE001
                self.error = f"Wi-Fi setup failed: {e}"
            self.busy = ""
        self._bg(work)

    def do_update(self):
        if not self.update or self.busy:
            return
        self.busy = "Downloading update..."

        def work():
            try:
                import updater
                updater.download_and_run(
                    self.update[1],
                    progress=lambda f: setattr(self, "busy", f"Downloading update... {int(f * 100)}%"))
                self.busy = "Installing update, the app will reopen..."
                time.sleep(1)
                self.quit_after = True
            except Exception as e:  # noqa: BLE001
                self.error = f"Update failed: {e}"
                self.busy = ""
        self._bg(work)

    def open_folder(self):
        try:
            os.startfile(DATA_DIR)          # Windows
        except Exception:  # noqa: BLE001
            log("Settings folder:", DATA_DIR)

    # ---------------------------------------------------------- settings
    def keymaps(self):
        files = sorted(glob.glob(os.path.join(DATA_DIR, "keymaps", "*.json")))
        return [os.path.relpath(f, DATA_DIR).replace("\\", "/") for f in files]

    def setting_rows(self):
        c = self.cfg
        q = next((i for i, x in enumerate(QUALITY)
                  if x[1] == c["max_size"] and x[2] == c["bit_rate"]), None)
        snd = next((i for i, x in enumerate(SOUND)
                    if x[1] == c["pc_audio"] and (x[2] == c["phone_audio"] or not x[1])), 0)
        return [
            ("Picture quality", QUALITY[q][0] if q is not None else "Custom (config.json)", "quality"),
            ("Video codec", "H.265 (sharper)" if c["codec"] == "h265" else "H.264 (works everywhere)", "codec"),
            ("Game sound", SOUND[snd][0], "sound"),
            ("Phone screen while playing", "Off (saves battery)" if c["screen_off_on_start"] else "On", "screen"),
            ("Controls", "Keymapper app on the phone (OTG)" if c.get("phone_keymapper")
             else "CODM PC keymapper (built in)", "controls"),
            ("Button layout (profile)", self.profile_name(c["keymap"]), "keymap"),
        ]

    def profile_name(self, rel):
        try:
            import json
            with open(os.path.join(DATA_DIR, rel), encoding="utf-8") as f:
                return json.load(f).get("name") or os.path.basename(rel)
        except Exception:  # noqa: BLE001
            return os.path.basename(rel).replace(".json", "")

    def cycle(self, key):
        c = self.cfg
        if key == "quality":
            q = next((i for i, x in enumerate(QUALITY)
                      if x[1] == c["max_size"] and x[2] == c["bit_rate"]), -1)
            _, c["max_size"], c["bit_rate"] = QUALITY[(q + 1) % len(QUALITY)]
        elif key == "codec":
            c["codec"] = "h264" if c["codec"] == "h265" else "h265"
        elif key == "sound":
            cur = next((i for i, x in enumerate(SOUND)
                        if x[1] == c["pc_audio"] and (x[2] == c["phone_audio"] or not x[1])), 0)
            _, c["pc_audio"], c["phone_audio"] = SOUND[(cur + 1) % len(SOUND)]
        elif key == "controls":
            c["phone_keymapper"] = not c.get("phone_keymapper", False)
        elif key == "screen":
            c["screen_off_on_start"] = not c["screen_off_on_start"]
        elif key == "keymap":
            maps = self.keymaps()
            if maps:
                i = maps.index(c["keymap"]) if c["keymap"] in maps else -1
                c["keymap"] = maps[(i + 1) % len(maps)]
        save_config(c)

    # ---------------------------------------------------------- drawing
    def layout(self):
        w, h = self.screen.get_size()
        u = self.u
        self.play_btn.rect = pg.Rect(int(40 * u), int(150 * u), int(230 * u), int(64 * u))
        self.edit_btn.rect = pg.Rect(int(282 * u), int(150 * u), int(180 * u), int(64 * u))
        self.wifi_btn.rect = pg.Rect(int(474 * u), int(150 * u), int(180 * u), int(64 * u))
        self.folder_btn.rect = pg.Rect(int(666 * u), int(150 * u), int(194 * u), int(64 * u))
        self.update_btn.rect = pg.Rect(w - int(240 * u), int(36 * u), int(200 * u), int(44 * u))
        self.rows = []
        y = int(260 * u)
        for label, value, key in self.setting_rows():
            self.rows.append((pg.Rect(int(40 * u), y, w - int(80 * u), int(44 * u)), label, value, key))
            y += int(52 * u)

    def draw_button(self, b):
        hover = b.rect.collidepoint(pg.mouse.get_pos()) and b.enabled
        if b.primary:
            col = GREEN if b.enabled else (60, 70, 66)
        else:
            col = (58, 63, 78) if hover else (44, 48, 60)
        if hover and b.primary:
            col = tuple(min(255, c + 25) for c in col)
        pg.draw.rect(self.screen, col, b.rect, border_radius=int(10 * self.u))
        f = self.f_big if b.primary else self.f_med
        img = f.render(b.label, True, TEXT if b.enabled else MUTED)
        self.screen.blit(img, img.get_rect(center=b.rect.center))

    def draw(self):
        s = self.screen
        u = self.u
        s.fill(BG)
        w, h = s.get_size()
        s.blit(self.f_title.render("CODM PC", True, ACCENT), (int(40 * u), int(28 * u)))
        s.blit(self.f_small.render(f"v{VERSION}", True, MUTED), (int(40 * u), int(82 * u)))

        ok = self.phone_ready()
        pg.draw.circle(s, GREEN if ok else RED, (int(48 * u), int(122 * u)), int(7 * u))
        s.blit(self.f_med.render(self.status, True, TEXT), (int(64 * u), int(110 * u)))

        self.play_btn.enabled = ok and not self.busy
        self.edit_btn.enabled = ok and not self.busy
        self.wifi_btn.enabled = not self.busy and any(
            d[1] == "device" and ":" not in d[0] for d in self.devices)
        self.layout()
        for b in (self.play_btn, self.edit_btn, self.wifi_btn, self.folder_btn):
            self.draw_button(b)

        upd = self.f_small.render(self.update_text, True, MUTED)
        s.blit(upd, (w - upd.get_width() - int(40 * u), int(88 * u)))
        if self.update:
            self.update_btn.label = f"Update to {self.update[0]}"
            self.update_btn.enabled = not self.busy
            self.draw_button(self.update_btn)

        s.blit(self.f_small.render("SETTINGS (click to change)", True, MUTED), (int(40 * u), int(234 * u)))
        mouse = pg.mouse.get_pos()
        for rect, label, value, _ in self.rows:
            pg.draw.rect(s, (38, 42, 54) if rect.collidepoint(mouse) else CARD, rect,
                         border_radius=int(8 * u))
            s.blit(self.f_med.render(label, True, TEXT), (rect.x + int(14 * u), rect.y + int(11 * u)))
            v = self.f_med.render(value + "  >", True, ACCENT)
            s.blit(v, (rect.right - v.get_width() - int(14 * u), rect.y + int(11 * u)))

        y = self.rows[-1][0].bottom + int(16 * u)
        if self.busy:
            s.blit(self.f_med.render(self.busy, True, ACCENT), (int(40 * u), y))
        elif self.error:
            s.blit(self.f_med.render(self.error[:110], True, RED), (int(40 * u), y))
        else:
            tip = "In game: ` = lock mouse,  F2 = edit layout,  F7 = next profile,  F3 = help"
            s.blit(self.f_small.render(tip, True, MUTED), (int(40 * u), y))

        log_top = y + int(34 * u)
        lines = [ln for ln in LOG_LINES if not ln.startswith("[phone]")][-max(1, (h - log_top) // int(18 * u)):]
        for i, ln in enumerate(lines):
            s.blit(self.f_log.render(ln[:140], True, (100, 105, 120)),
                   (int(40 * u), log_top + i * int(18 * u)))
        pg.display.flip()

    # ---------------------------------------------------------- loop
    def open_window(self):
        dh = pg.display.get_desktop_sizes()[0][1]
        self.u = max(1.0, dh / 1080)
        self.screen = pg.display.set_mode((int(900 * self.u), int(740 * self.u)))
        pg.display.set_caption("CODM PC")
        try:
            import warnings
            with warnings.catch_warnings():
                warnings.simplefilter("ignore")
                pg.Window.from_display_module().position = pg.WINDOWPOS_CENTERED
        except Exception:  # noqa: BLE001
            pass
        name = "segoeui,arial,dejavusans"
        self.f_title = pg.font.SysFont(name, int(44 * self.u), bold=True)
        self.f_big = pg.font.SysFont(name, int(26 * self.u), bold=True)
        self.f_med = pg.font.SysFont(name, int(19 * self.u))
        self.f_small = pg.font.SysFont(name, int(15 * self.u))
        self.f_log = pg.font.SysFont("consolas,dejavusansmono,monospace", int(13 * self.u))

    def run(self):
        enable_dpi_awareness()
        pg.init()
        self.play_btn = Button("PLAY", self.play, primary=True)
        self.edit_btn = Button("Edit layout", self.edit_layout)
        self.wifi_btn = Button("Set up Wi-Fi", self.wifi)
        self.folder_btn = Button("Settings folder", self.open_folder)
        self.update_btn = Button("Update", self.do_update)
        self.open_window()
        self._bg(self._scan_loop)
        self._bg(self._check_update)
        clock = pg.time.Clock()
        while self.running:
            for e in pg.event.get():
                if e.type == pg.QUIT:
                    self.running = False
                elif e.type == pg.MOUSEBUTTONDOWN and e.button == 1:
                    for b in (self.play_btn, self.edit_btn, self.wifi_btn, self.folder_btn,
                              self.update_btn):
                        if b.enabled and b.rect.collidepoint(e.pos):
                            b.action()
                            break
                    else:
                        for rect, _, _, key in self.rows:
                            if rect.collidepoint(e.pos) and not self.busy:
                                self.cycle(key)
            if self.pending:
                self.play_session(*self.pending)
                self.pending = None
                if self.running:
                    self.open_window()
            if self.quit_after:
                self.running = False
            self.draw()
            clock.tick(30)
        pg.quit()

    def play_session(self, phone, player, keymap_path):
        app = None
        try:
            app = App(self.cfg, keymap_path, phone, start_mode=getattr(self, "start_mode", "menu"))
            app.run()
        except Exception as e:  # noqa: BLE001
            import traceback
            log("ERROR:", traceback.format_exc())
            self.error = f"Stopped: {e}"
        finally:
            end_session(phone, player)
            pg.mouse.set_relative_mode(False)
            pg.event.set_grab(False)
            pg.mouse.set_visible(True)
        if app is None:
            return
        if app.quit_requested:
            self.running = False      # closing the game window closes the app
        elif phone.error:
            self.error = f"Phone disconnected: {phone.error}"


if __name__ == "__main__":
    from codmpc import load_config
    Home(load_config()).run()

