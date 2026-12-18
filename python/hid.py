"""Phone keymapper mode: the PC's keyboard and mouse appear on the phone as a
real USB keyboard and mouse (Android UHID, through the scrcpy server), so a
keymapper app on the phone (Mantis, Panda...) can use them like an OTG mouse.
Works over USB and Wi-Fi.

Report descriptors and report layouts follow scrcpy's (app/src/hid/).
"""

import struct

MSG_UHID_CREATE = 12
MSG_UHID_INPUT = 13
MSG_UHID_DESTROY = 14

KEYBOARD_ID = 1
MOUSE_ID = 2
KEYBOARD_KEYS = 0x66            # HID usages 0..0x65
MAX_KEYS = 6

KEYBOARD_DESC = bytes([
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01,             # Generic Desktop, Keyboard, Application
    0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7,             # modifiers E0..E7
    0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02,
    0x75, 0x08, 0x95, 0x01, 0x81, 0x01,             # reserved byte
    0x05, 0x08, 0x19, 0x01, 0x29, 0x05,             # LEDs (output)
    0x75, 0x01, 0x95, 0x05, 0x91, 0x02,
    0x75, 0x03, 0x95, 0x01, 0x91, 0x01,
    0x05, 0x07, 0x19, 0x00, 0x29, KEYBOARD_KEYS - 1,  # 6 key slots
    0x15, 0x00, 0x25, KEYBOARD_KEYS - 1, 0x75, 0x08, 0x95, MAX_KEYS, 0x81, 0x00,
    0xC0,
])

MOUSE_DESC = bytes([
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01,             # Generic Desktop, Mouse, Application
    0x09, 0x01, 0xA1, 0x00,                         # Pointer, Physical
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05,             # 5 buttons
    0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x03, 0x81, 0x01,             # padding
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38,  # X, Y, wheel (relative)
    0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06,
    0x05, 0x0C, 0x0A, 0x38, 0x02,                   # AC Pan (horizontal wheel)
    0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06,
    0xC0, 0xC0,
])

# pygame mouse button -> HID button bit
MOUSE_BITS = {1: 0, 3: 1, 2: 2, 6: 3, 7: 4}


def _create(hid_id, name, desc):
    n = name.encode("utf-8")[:127]
    return (struct.pack(">BHHH", MSG_UHID_CREATE, hid_id, 0, 0) + bytes([len(n)]) + n
            + struct.pack(">H", len(desc)) + desc)


def _input(hid_id, data):
    return struct.pack(">BHH", MSG_UHID_INPUT, hid_id, len(data)) + bytes(data)


def _clamp(v):
    return max(-127, min(127, int(v)))


class HidBridge:
    def __init__(self, send):
        """send(bytes) writes a control message to the phone."""
        self.send = send
        self.keys = set()          # pressed HID usages (non-modifier)
        self.mods = 0
        self.buttons = 0
        self.open = False

    def create(self):
        self.send(_create(KEYBOARD_ID, "CODM PC Keyboard", KEYBOARD_DESC))
        self.send(_create(MOUSE_ID, "CODM PC Mouse", MOUSE_DESC))
        self.open = True

    def destroy(self):
        if self.open:
            self.release_all()
            for hid_id in (KEYBOARD_ID, MOUSE_ID):
                self.send(struct.pack(">BH", MSG_UHID_DESTROY, hid_id))
            self.open = False

    # ---------------------------------------------------------- keyboard
    def key(self, scancode, down):
        """scancode: SDL scancode, which is the USB HID usage number."""
        if 0xE0 <= scancode <= 0xE7:
            bit = 1 << (scancode - 0xE0)
            self.mods = (self.mods | bit) if down else (self.mods & ~bit)
        elif 0 < scancode < KEYBOARD_KEYS:
            (self.keys.add if down else self.keys.discard)(scancode)
        else:
            return
        self._send_keys()

    def _send_keys(self):
        keys = sorted(self.keys)
        slots = [0x01] * MAX_KEYS if len(keys) > MAX_KEYS else (keys + [0] * MAX_KEYS)[:MAX_KEYS]
        self.send(_input(KEYBOARD_ID, [self.mods, 0] + slots))

    # ---------------------------------------------------------- mouse
    def mouse_button(self, button, down):
        bit = MOUSE_BITS.get(button)
        if bit is None:
            return
        self.buttons = (self.buttons | (1 << bit)) if down else (self.buttons & ~(1 << bit))
        self.send(_input(MOUSE_ID, [self.buttons, 0, 0, 0, 0]))

    def mouse_move(self, dx, dy):
        # one report carries at most 127 per axis: split bigger moves
        dx, dy = int(dx), int(dy)
        while dx or dy:
            sx, sy = _clamp(dx), _clamp(dy)
            self.send(_input(MOUSE_ID, [self.buttons, sx & 0xFF, sy & 0xFF, 0, 0]))
            dx -= sx
            dy -= sy

    def wheel(self, dy, dx=0):
        self.send(_input(MOUSE_ID, [self.buttons, 0, 0, _clamp(dy) & 0xFF, _clamp(dx) & 0xFF]))

    def release_all(self):
        if self.keys or self.mods:
            self.keys.clear()
            self.mods = 0
            self._send_keys()
        if self.buttons:
            self.buttons = 0
            self.send(_input(MOUSE_ID, [0, 0, 0, 0, 0]))
