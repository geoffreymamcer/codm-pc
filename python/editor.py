"""Layout editor (F2): add, delete, bind, move and resize on-screen controls.

How it works for the user:
  - Toolbar: + Tap, + Hold, + Joystick, + Aim area, + Free mouse, Delete, Undo, Save,
    profile switcher, New profile, Done.
  - Click a control, then press any key or mouse button: that becomes its key.
    (For Left mouse, click the same control a second time.)
  - Drag a control to move it. Drag the small square at its corner to resize it.
  - The side panel shows the selected control's name, key, type and size.
"""

import copy
import json
import math
import time

KEY_NAMES = {"mouse_left": "LMB", "mouse_right": "RMB", "mouse_middle": "MMB",
             "mouse_x1": "M4", "mouse_x2": "M5", "wheel_up": "WhUp", "wheel_down": "WhDn",
             "left ctrl": "Ctrl", "right ctrl": "RCtrl", "left shift": "Shift",
             "right shift": "RShift", "left alt": "Alt", "right alt": "RAlt",
             "space": "Space", "escape": "Esc", "tab": "Tab", "return": "Enter",
             "backspace": "Bksp", "caps lock": "Caps", "": "-"}
MOUSE_NAMES = {1: "mouse_left", 2: "mouse_middle", 3: "mouse_right", 6: "mouse_x1", 7: "mouse_x2"}
MODES = ("tap", "hold", "free_mouse")
MODE_LABEL = {"tap": "Tap", "hold": "Hold", "free_mouse": "Free mouse"}
STICK_STEPS = ("up", "left", "down", "right")

ACCENT = (255, 170, 40)
WHITE = (255, 255, 255)
BLUE = (80, 160, 255)
RED = (255, 90, 90)
GREEN = (70, 220, 120)
MIN_SIZE = 0.015


def short(key):
    return KEY_NAMES.get(key, key.upper() if len(key) == 1 else key.title())


class Editor:
    def __init__(self, app):
        self.app = app
        self.pg = app.pg
        self.sel = None              # ("button", i) | ("stick",) | ("look",) | None
        self.drag = None             # {"kind": "move"|"resize", ...}
        self.binding = None          # {"target": sel, "field": "key"|"sprint"|stick step}
        self.rename = None           # text being typed for the name
        self.undo_stack = []
        self.toolbar = []
        self.panel = []
        self.hint = ""

    # ------------------------------------------------------------ helpers
    @property
    def km(self):
        return self.app.km

    def h(self):
        return self.app.video_rect().h

    def snapshot(self):
        self.undo_stack.append(json.dumps(self.km))
        del self.undo_stack[:-60]

    def changed(self):
        self.app.dirty_keymap = True

    def undo(self):
        if not self.undo_stack:
            self.app.say("Nothing to undo")
            return
        self.app.set_keymap(json.loads(self.undo_stack.pop()))
        self.sel = None
        self.binding = None
        self.changed()
        self.app.say("Undone")

    def capturing_keys(self):
        """True while the editor wants every key (binding or typing)."""
        return self.binding is not None or self.rename is not None

    def elements(self):
        """(sel, center window pos, radius in px, kind)."""
        h = self.h()
        out = []
        js, lk = self.km.get("joystick"), self.km.get("look")
        if lk:
            out.append((("look",), self.app.to_win(lk["anchor"]), lk["radius"] * h, "look"))
        if js:
            out.append((("stick",), self.app.to_win(js["center"]), js["radius"] * h, "stick"))
        for i, b in enumerate(self.km["buttons"]):
            out.append((("button", i), self.app.to_win(b["pos"]),
                        max(b.get("size", 0.045) * h, 12), "button"))
        return out

    def hit(self, pos):
        best, best_d = None, 1e9
        for sel, (cx, cy), r, kind in self.elements():
            d = math.hypot(pos[0] - cx, pos[1] - cy)
            grab = r if kind == "button" else 24      # rings are big: grab the center
            if d <= max(grab, 14) and d < best_d:
                best, best_d = sel, d
        return best

    def handle_pos(self):
        if not self.sel:
            return None
        for sel, (cx, cy), r, _ in self.elements():
            if sel == self.sel:
                return (cx + r * 0.707, cy + r * 0.707)
        return None

    def get(self, sel):
        if sel is None:
            return None
        if sel[0] == "button":
            return self.km["buttons"][sel[1]] if sel[1] < len(self.km["buttons"]) else None
        return self.km.get("joystick" if sel[0] == "stick" else "look")

    def set_pos(self, sel, npos):
        npos = [round(min(max(npos[0], 0.0), 1.0), 4), round(min(max(npos[1], 0.0), 1.0), 4)]
        el = self.get(sel)
        key = {"button": "pos", "stick": "center", "look": "anchor"}[sel[0]]
        el[key] = npos

    def set_size(self, sel, frac):
        el = self.get(sel)
        frac = round(max(MIN_SIZE, min(frac, 0.8)), 4)
        if sel[0] == "button":
            el["size"] = frac
        else:
            el["radius"] = frac

    def size_of(self, sel):
        el = self.get(sel)
        return el.get("size", 0.045) if sel[0] == "button" else el["radius"]

    def name_of(self, sel):
        if sel[0] == "button":
            return self.get(sel)["name"]
        return "Joystick" if sel[0] == "stick" else "Aim area"

    # ------------------------------------------------------------ actions
    def add(self, kind):
        self.snapshot()
        if kind == "stick":
            if self.km.get("joystick"):
                self.app.say("There is already a joystick")
                return
            self.km["joystick"] = {"center": [0.14, 0.72], "radius": 0.08, "up": "w", "left": "a",
                                   "down": "s", "right": "d", "sprint_key": "", "sprint_radius": 0.16}
            self.sel = ("stick",)
        elif kind == "look":
            if self.km.get("look"):
                self.app.say("There is already an aim area")
                return
            from keymapper import DEFAULT_KEYMAP
            self.km["look"] = copy.deepcopy(DEFAULT_KEYMAP["look"])
            self.sel = ("look",)
        else:
            n = len(self.km["buttons"]) + 1
            self.km["buttons"].append({"name": f"Button {n}", "key": "", "pos": [0.5, 0.5],
                                       "mode": kind, "size": 0.045})
            self.sel = ("button", len(self.km["buttons"]) - 1)
            self.start_binding("key")
        self.changed()

    def delete(self):
        if not self.sel:
            self.app.say("Click a control first, then Delete")
            return
        self.snapshot()
        name = self.name_of(self.sel)
        if self.sel[0] == "button":
            self.km["buttons"].pop(self.sel[1])
        else:
            self.km["joystick" if self.sel[0] == "stick" else "look"] = None
        self.sel = None
        self.binding = None
        self.changed()
        self.app.say(f"Deleted {name}")

    def start_binding(self, field):
        if self.sel:
            self.binding = {"target": self.sel, "field": field}

    def apply_binding(self, name):
        b = self.binding
        el = self.get(b["target"])
        if el is None:
            self.binding = None
            return
        self.snapshot()
        field = b["field"]
        if field == "key":
            el["key"] = name
            if el["name"].startswith("Button "):
                el["name"] = f"{MODE_LABEL[el['mode']]} {short(name)}"
            self.binding = None
        elif field == "sprint":
            el["sprint_key"] = name
            self.binding = None
        else:                                  # joystick, one direction at a time
            el[field] = name
            i = STICK_STEPS.index(field)
            self.binding = ({"target": b["target"], "field": STICK_STEPS[i + 1]}
                            if i + 1 < len(STICK_STEPS) else None)
        self.changed()
        self.warn_duplicates(name, b["target"])

    def warn_duplicates(self, name, target):
        if not name:
            return
        users = [bt["name"] for i, bt in enumerate(self.km["buttons"])
                 if bt.get("key") == name and ("button", i) != target]
        js = self.km.get("joystick")
        if js and target != ("stick",) and name in [js[k] for k in STICK_STEPS]:
            users.append("Joystick")
        if users:
            self.app.say(f"{short(name)} is also used by: {', '.join(users)}", 4)
        else:
            self.app.say(f"{self.name_of(target)} = {short(name)}")

    def binding_prompt(self):
        b = self.binding
        if b["field"] == "key":
            return (f"Press a key or mouse button for {self.name_of(b['target'])}"
                    "  (Left mouse: click it again,  Esc: cancel)")
        if b["field"] == "sprint":
            return "Press the sprint key  (Backspace: no sprint key,  Esc: cancel)"
        return f"Joystick: press the key for {b['field'].upper()}  (Esc: stop)"

    # ------------------------------------------------------------ events
    def handle(self, e):
        pg = self.pg
        if self.rename is not None and e.type == pg.KEYDOWN:
            self.type_name(e)
            return
        if self.binding is not None:
            name = None
            if e.type == pg.KEYDOWN:
                if e.key == pg.K_ESCAPE:
                    self.binding = None
                    self.app.say("Cancelled")
                    return
                if e.key == pg.K_BACKSPACE and self.binding["field"] == "sprint":
                    name = ""
                else:
                    name = pg.key.name(e.key)
            elif e.type == pg.MOUSEWHEEL:
                name = "wheel_up" if e.y > 0 else "wheel_down"
            elif e.type == pg.MOUSEBUTTONDOWN and e.button in MOUSE_NAMES and e.button != 1:
                name = MOUSE_NAMES[e.button]
            elif e.type == pg.MOUSEBUTTONDOWN and e.button == 1:
                if self.hit(e.pos) == self.binding["target"] and self.binding["field"] == "key":
                    name = "mouse_left"
                else:
                    self.binding = None        # clicked elsewhere: stop binding, carry on
            if name is not None:
                self.apply_binding(name)
                return
            if self.binding is not None:
                return

        if e.type == pg.MOUSEBUTTONDOWN and e.button == 1:
            self.mouse_down(e.pos)
        elif e.type == pg.MOUSEMOTION and self.drag:
            self.mouse_drag(e.pos)
        elif e.type == pg.MOUSEBUTTONUP and e.button == 1 and self.drag:
            d = self.drag
            self.drag = None
            if d["kind"] == "move" and not d["moved"]:
                # a click (not a drag) on a control: wait for its new key
                if self.sel[0] == "button":
                    self.start_binding("key")
                elif self.sel[0] == "stick":
                    self.start_binding("up")
        elif e.type == pg.MOUSEWHEEL:
            target = self.hit(self.pg.mouse.get_pos()) or self.sel
            if target:
                self.snapshot()
                self.set_size(target, self.size_of(target) * (1.08 if e.y > 0 else 1 / 1.08))
                self.changed()
        elif e.type == pg.KEYDOWN:
            mods = e.mod | pg.key.get_mods()
            if e.key in (pg.K_DELETE, pg.K_BACKSPACE):
                self.delete()
            elif e.key == pg.K_z and mods & pg.KMOD_CTRL:
                self.undo()
            elif e.key == pg.K_s and mods & pg.KMOD_CTRL:
                self.app.save()
            elif e.key == pg.K_ESCAPE:
                self.sel = None
            elif e.key in (pg.K_RETURN, pg.K_KP_ENTER) and self.sel:
                if self.sel[0] == "button":
                    self.start_binding("key")
                elif self.sel[0] == "stick":
                    self.start_binding("up")

    def mouse_down(self, pos):
        for rect, action in self.toolbar + self.panel:
            if rect.collidepoint(pos):
                action()
                return
        hp = self.handle_pos()
        if hp and math.hypot(pos[0] - hp[0], pos[1] - hp[1]) <= 12:
            self.snapshot()
            self.drag = {"kind": "resize", "moved": False}
            return
        target = self.hit(pos)
        if target is None:
            self.sel = None
            self.rename = None
            return
        self.sel = target
        self.rename = None
        cx, cy = next(c for s, c, _, _ in self.elements() if s == target)
        self.drag = {"kind": "move", "moved": False, "start": pos,
                     "offset": (cx - pos[0], cy - pos[1]), "snap": json.dumps(self.km)}

    def mouse_drag(self, pos):
        d = self.drag
        if d["kind"] == "move":
            if not d["moved"] and math.hypot(pos[0] - d["start"][0], pos[1] - d["start"][1]) < 5:
                return
            if not d["moved"]:
                self.undo_stack.append(d["snap"])
                d["moved"] = True
            self.set_pos(self.sel, self.app.to_norm((pos[0] + d["offset"][0], pos[1] + d["offset"][1])))
        else:
            cx, cy = next(c for s, c, _, _ in self.elements() if s == self.sel)
            r = math.hypot(pos[0] - cx, pos[1] - cy) / 1.0
            self.set_size(self.sel, r / max(self.h(), 1))
            d["moved"] = True
        self.changed()

    def type_name(self, e):
        pg = self.pg
        if e.key in (pg.K_RETURN, pg.K_KP_ENTER):
            target = self.rename_target
            new = self.rename.strip()
            if new:
                self.snapshot()
                if target == "profile":
                    self.km["name"] = new
                else:
                    self.get(target)["name"] = new
                self.changed()
            self.rename = None
        elif e.key == pg.K_ESCAPE:
            self.rename = None
        elif e.key == pg.K_BACKSPACE:
            self.rename = "" if self.rename_fresh else self.rename[:-1]
            self.rename_fresh = False
        elif e.unicode and e.unicode.isprintable() and len(self.rename) < 30:
            # the first letter typed replaces the old name
            self.rename = (e.unicode if self.rename_fresh else self.rename + e.unicode)
            self.rename_fresh = False

    def start_rename(self, target):
        self.rename_target = target
        self.rename_fresh = True
        self.rename = self.km["name"] if target == "profile" else self.get(target)["name"]

    def cycle_mode(self):
        el = self.get(self.sel)
        self.snapshot()
        old = el["mode"]
        el["mode"] = MODES[(MODES.index(old) + 1) % len(MODES)] if old in MODES else "tap"
        if el["name"].startswith(MODE_LABEL.get(old, "~")):
            el["name"] = el["name"].replace(MODE_LABEL[old], MODE_LABEL[el["mode"]], 1)
        self.changed()

    def look_speed(self, f):
        lk = self.km["look"]
        self.snapshot()
        lk["sens_x"] = round(lk["sens_x"] * f, 3)
        lk["sens_y"] = round(lk["sens_y"] * f, 3)
        self.changed()

    # ------------------------------------------------------------ drawing
    def draw(self, overlay, view_only=False):
        pg = self.pg
        h = self.h()
        pulse = 0.5 + 0.5 * math.sin(time.monotonic() * 8)
        for sel, (cx, cy), r, kind in self.elements():
            cx, cy, r = int(cx), int(cy), int(r)
            selected = sel == self.sel and not view_only
            binding = self.binding and self.binding["target"] == sel
            if kind == "look":
                el = self.km["look"]
                pg.draw.circle(overlay, (*RED, 70), (cx, cy), r, 2)
                col, label, rc = RED, "AIM", 20
            elif kind == "stick":
                el = self.km["joystick"]
                pg.draw.circle(overlay, (*BLUE, 40), (cx, cy), r)
                pg.draw.circle(overlay, (*BLUE, 160), (cx, cy), r, 2)
                if el.get("sprint_key"):
                    pg.draw.circle(overlay, (*BLUE, 60), (cx, cy), int(el["sprint_radius"] * h), 1)
                col, rc = BLUE, 20
                label = "MOVE"
                for k, (dx, dy) in zip(STICK_STEPS, ((0, -1), (-1, 0), (0, 1), (1, 0))):
                    self.app.text(short(el[k]), (cx + dx * r * 0.7, cy + dy * r * 0.7),
                                  small=True, center=True, surf=overlay)
            else:
                el = self.km["buttons"][sel[1]]
                col, rc = WHITE, r
                label = short(el.get("key", "")) if el.get("key") else "?"
                pg.draw.circle(overlay, (0, 0, 0, 120), (cx, cy), r)
            if binding:
                col = tuple(int(c * (0.6 + 0.4 * pulse)) for c in GREEN)
            elif selected:
                col = ACCENT
            pg.draw.circle(overlay, (*col, 230), (cx, cy), rc, 3 if (selected or binding) else 2)
            self.app.text(label, (cx, cy), small=True, center=True, surf=overlay)
            if kind == "button" and not view_only:
                tag = el["name"] + ("" if el["mode"] == "hold" else f" · {MODE_LABEL.get(el['mode'], '')}")
                self.app.text(tag, (cx, cy + r + 10), small=True, center=True, surf=overlay)
            if selected:
                hx, hy = cx + r * 0.707, cy + r * 0.707
                pg.draw.rect(overlay, ACCENT, (int(hx) - 6, int(hy) - 6, 12, 12))
                pg.draw.rect(overlay, (0, 0, 0), (int(hx) - 6, int(hy) - 6, 12, 12), 1)
        if not view_only:
            self.draw_toolbar(overlay)
            self.draw_panel(overlay)
            if self.binding:
                self.app.text(self.binding_prompt(), (overlay.get_width() // 2, 64),
                              center=True, surf=overlay, color=GREEN)

    def button(self, overlay, rect, label, action, enabled=True, highlight=False):
        pg = self.pg
        hover = rect.collidepoint(pg.mouse.get_pos()) and enabled
        bg = (70, 76, 92, 235) if hover else (40, 44, 56, 225)
        if highlight:
            bg = (120, 80, 20, 235)
        pg.draw.rect(overlay, bg, rect, border_radius=6)
        img = self.app.font_small.render(label, True, WHITE if enabled else (120, 120, 130))
        overlay.blit(img, img.get_rect(center=rect.center))
        if enabled:
            return (rect, action)
        return None

    def draw_toolbar(self, overlay):
        pg = self.pg
        f = self.app.font_small
        items = [
            ("+ Tap", lambda: self.add("tap"), True),
            ("+ Hold", lambda: self.add("hold"), True),
            ("+ Joystick", lambda: self.add("stick"), not self.km.get("joystick")),
            ("+ Aim area", lambda: self.add("look"), not self.km.get("look")),
            ("+ Free mouse", lambda: self.add("free_mouse"), True),
            ("Delete", self.delete, self.sel is not None),
            ("Undo", self.undo, bool(self.undo_stack)),
            ("Save", self.app.save, True),
            (f"Profile: {self.km.get('name', '?')[:18]} >", self.app.next_profile, True),
            ("New profile", self.app.new_profile, True),
            ("Done", lambda: self.app.set_mode("menu"), True),
        ]
        x, y = 8, 8
        self.toolbar = []
        for label, action, enabled in items:
            w = f.size(label)[0] + 20
            if x + w > overlay.get_width() - 8:
                x, y = 8, y + 34
            hit = self.button(overlay, pg.Rect(x, y, w, 28), label, action, enabled,
                              highlight=(label == "Save" and self.app.dirty_keymap))
            if hit:
                self.toolbar.append(hit)
            x += w + 6

    def draw_panel(self, overlay):
        pg = self.pg
        W = 270
        rows = []          # (label, value, action or None)
        sel = self.sel if self.get(self.sel) is not None else None
        if sel and sel[0] == "button":
            b = self.get(sel)
            name = (self.rename + "|") if self.rename is not None and self.rename_target == sel else b["name"]
            rows = [("Name", name, lambda: self.start_rename(sel)),
                    ("Key", short(b.get("key", "")) if b.get("key") else "not set",
                     lambda: self.start_binding("key")),
                    ("Type", MODE_LABEL.get(b["mode"], b["mode"]), self.cycle_mode),
                    ("Size", f"{b.get('size', 0.045) * 100:.1f}%  (corner / wheel)", None)]
            title = "BUTTON"
        elif sel and sel[0] == "stick":
            js = self.get(sel)
            rows = [("Keys", " ".join(short(js[k]) for k in STICK_STEPS),
                     lambda: self.start_binding("up")),
                    ("Reach", f"{js['radius'] * 100:.1f}%  (corner / wheel)", None),
                    ("Sprint key", short(js.get("sprint_key", "")) if js.get("sprint_key") else "none",
                     lambda: self.start_binding("sprint"))]
            title = "JOYSTICK"
        elif sel and sel[0] == "look":
            lk = self.get(sel)
            rows = [("Speed", f"{lk['sens_x']:.2f}   [click: faster]", lambda: self.look_speed(1.1)),
                    ("", "[click: slower]", lambda: self.look_speed(1 / 1.1)),
                    ("Drag room", f"{lk['radius'] * 100:.0f}%  (corner / wheel)", None)]
            title = "AIM AREA"
        else:
            pname = (self.rename + "|") if self.rename is not None and self.rename_target == "profile" \
                else self.km.get("name", "?")
            apps = ", ".join(self.km.get("apps", [])) or "none (pick it by hand)"
            cur = self.app.current_app or "unknown"
            rows = [("Profile", pname, lambda: self.start_rename("profile")),
                    ("Auto for apps", apps, None),
                    ("", f"[use for {cur[:26]}]", self.app.bind_profile_to_current_app),
                    ("", "[clear apps]", self.app.clear_profile_apps)]
            title = "PROFILE  (click a control to edit it)"
        # put the panel on the side away from the selected control
        sx = None
        if sel:
            sx = next((c[0] for s, c, _, _ in self.elements() if s == sel), None)
        right = sx is None or sx < overlay.get_width() / 2
        x = overlay.get_width() - W - 8 if right else 8
        y = 84
        panel_h = 34 + len(rows) * 44
        pg.draw.rect(overlay, (18, 20, 28, 230), (x, y, W, panel_h), border_radius=8)
        self.app.text(title, (x + 10, y + 8), small=True, surf=overlay, color=ACCENT)
        self.panel = []
        yy = y + 34
        for label, value, action in rows:
            if label:
                overlay.blit(self.app.font_small.render(label, True, (150, 155, 170)), (x + 10, yy))
            rect = pg.Rect(x + 8, yy + 16, W - 16, 24)
            if action:
                hover = rect.collidepoint(pg.mouse.get_pos())
                pg.draw.rect(overlay, (60, 66, 82, 240) if hover else (36, 40, 52, 240), rect,
                             border_radius=5)
                self.panel.append((rect, action))
            overlay.blit(self.app.font_small.render(str(value)[:34], True, WHITE), (rect.x + 6, rect.y + 4))
            yy += 44
        toast_on = self.app.toast[0] and time.monotonic() < self.app.toast[1]
        if not self.binding and self.rename is None and not toast_on:
            tip = "Click = set key   Drag = move   Corner = resize   Del = delete   Ctrl+Z = undo"
            self.app.text(tip, (overlay.get_width() // 2, overlay.get_height() - 18),
                          small=True, center=True, surf=overlay)
