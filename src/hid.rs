//! Phone keymapper mode: the PC's keyboard and mouse appear on the phone as
//! a real USB keyboard and mouse (Android UHID, through the scrcpy server),
//! so a keymapper app on the phone (Mantis, Panda...) can use them like an
//! OTG mouse. Works over USB and Wi-Fi. Same reports as the Python version
//! (which followed scrcpy's app/src/hid/).

const MSG_UHID_CREATE: u8 = 12;
const MSG_UHID_INPUT: u8 = 13;
const MSG_UHID_DESTROY: u8 = 14;

const KEYBOARD_ID: u16 = 1;
const MOUSE_ID: u16 = 2;
const KEYBOARD_KEYS: u8 = 0x66; // HID usages 0..0x65
const MAX_KEYS: usize = 6;

#[rustfmt::skip]
const KEYBOARD_DESC: [u8; 63] = [
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01,             // Generic Desktop, Keyboard, Application
    0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7,             // modifiers E0..E7
    0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02,
    0x75, 0x08, 0x95, 0x01, 0x81, 0x01,             // reserved byte
    0x05, 0x08, 0x19, 0x01, 0x29, 0x05,             // LEDs (output)
    0x75, 0x01, 0x95, 0x05, 0x91, 0x02,
    0x75, 0x03, 0x95, 0x01, 0x91, 0x01,
    0x05, 0x07, 0x19, 0x00, 0x29, KEYBOARD_KEYS - 1, // 6 key slots
    0x15, 0x00, 0x25, KEYBOARD_KEYS - 1, 0x75, 0x08, 0x95, MAX_KEYS as u8, 0x81, 0x00,
    0xC0,
];

#[rustfmt::skip]
const MOUSE_DESC: [u8; 67] = [
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01,             // Generic Desktop, Mouse, Application
    0x09, 0x01, 0xA1, 0x00,                         // Pointer, Physical
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05,             // 5 buttons
    0x15, 0x00, 0x25, 0x01, 0x95, 0x05, 0x75, 0x01, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x03, 0x81, 0x01,             // padding
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, // X, Y, wheel (relative)
    0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06,
    0x05, 0x0C, 0x0A, 0x38, 0x02,                   // AC Pan (horizontal wheel)
    0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06,
    0xC0, 0xC0,
];

fn create_msg(id: u16, name: &str, desc: &[u8]) -> Vec<u8> {
    let mut n = name.as_bytes().to_vec();
    n.truncate(127);
    let mut m = vec![MSG_UHID_CREATE];
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&0u16.to_be_bytes()); // vendor
    m.extend_from_slice(&0u16.to_be_bytes()); // product
    m.push(n.len() as u8);
    m.extend_from_slice(&n);
    m.extend_from_slice(&(desc.len() as u16).to_be_bytes());
    m.extend_from_slice(desc);
    m
}

fn input_msg(id: u16, data: &[u8]) -> Vec<u8> {
    let mut m = vec![MSG_UHID_INPUT];
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&(data.len() as u16).to_be_bytes());
    m.extend_from_slice(data);
    m
}

fn clamp(v: i32) -> i8 {
    v.clamp(-127, 127) as i8
}

/// SDL mouse button -> HID button bit.
fn mouse_bit(button: u8) -> Option<u8> {
    match button {
        1 => Some(0),
        3 => Some(1),
        2 => Some(2),
        4 => Some(3),
        5 => Some(4),
        _ => None,
    }
}

#[derive(Default)]
pub struct HidBridge {
    keys: Vec<u8>, // pressed HID usages (non-modifier), sorted
    mods: u8,
    buttons: u8,
    open: bool,
    /// Control messages to send, in order.
    pub out: Vec<Vec<u8>>,
}

impl HidBridge {
    pub fn create(&mut self) {
        self.out.push(create_msg(KEYBOARD_ID, "CODM PC Keyboard", &KEYBOARD_DESC));
        self.out.push(create_msg(MOUSE_ID, "CODM PC Mouse", &MOUSE_DESC));
        self.open = true;
    }

    pub fn destroy(&mut self) {
        if self.open {
            self.release_all();
            for id in [KEYBOARD_ID, MOUSE_ID] {
                let mut m = vec![MSG_UHID_DESTROY];
                m.extend_from_slice(&id.to_be_bytes());
                self.out.push(m);
            }
            self.open = false;
        }
    }

    /// scancode: SDL scancode, which is the USB HID usage number.
    pub fn key(&mut self, scancode: i32, down: bool) {
        if (0xE0..=0xE7).contains(&scancode) {
            let bit = 1u8 << (scancode - 0xE0);
            self.mods = if down { self.mods | bit } else { self.mods & !bit };
        } else if scancode > 0 && scancode < KEYBOARD_KEYS as i32 {
            let k = scancode as u8;
            match (down, self.keys.binary_search(&k)) {
                (true, Err(i)) => self.keys.insert(i, k),
                (false, Ok(i)) => {
                    self.keys.remove(i);
                }
                _ => return, // repeat or unknown release
            }
        } else {
            return;
        }
        self.send_keys();
    }

    fn send_keys(&mut self) {
        let mut report = vec![self.mods, 0];
        if self.keys.len() > MAX_KEYS {
            report.extend_from_slice(&[0x01; MAX_KEYS]); // "too many keys"
        } else {
            let mut slots = self.keys.clone();
            slots.resize(MAX_KEYS, 0);
            report.extend_from_slice(&slots);
        }
        self.out.push(input_msg(KEYBOARD_ID, &report));
    }

    pub fn mouse_button(&mut self, button: u8, down: bool) {
        let Some(bit) = mouse_bit(button) else { return };
        self.buttons = if down { self.buttons | (1 << bit) } else { self.buttons & !(1 << bit) };
        self.out.push(input_msg(MOUSE_ID, &[self.buttons, 0, 0, 0, 0]));
    }

    pub fn mouse_move(&mut self, dx: i32, dy: i32) {
        // one report carries at most 127 per axis: split bigger moves
        let (mut dx, mut dy) = (dx, dy);
        while dx != 0 || dy != 0 {
            let (sx, sy) = (clamp(dx), clamp(dy));
            self.out.push(input_msg(MOUSE_ID, &[self.buttons, sx as u8, sy as u8, 0, 0]));
            dx -= sx as i32;
            dy -= sy as i32;
        }
    }

    pub fn wheel(&mut self, dy: i32, dx: i32) {
        self.out.push(input_msg(MOUSE_ID, &[self.buttons, 0, 0, clamp(dy) as u8, clamp(dx) as u8]));
    }

    pub fn release_all(&mut self) {
        if !self.keys.is_empty() || self.mods != 0 {
            self.keys.clear();
            self.mods = 0;
            self.send_keys();
        }
        if self.buttons != 0 {
            self.buttons = 0;
            self.out.push(input_msg(MOUSE_ID, &[0, 0, 0, 0, 0]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_and_reports_match_python() {
        // bytes from hid.py (v1.4.0)
        let kb = create_msg(KEYBOARD_ID, "CODM PC Keyboard", &KEYBOARD_DESC);
        assert_eq!(&kb[..8], &[12, 0, 1, 0, 0, 0, 0, 16]);
        assert_eq!(kb.len(), 8 + 16 + 2 + KEYBOARD_DESC.len());
        let mut h = HidBridge::default();
        h.key(0x04, true); // A
        h.key(0xE1, true); // left shift
        h.mouse_move(300, -5);
        h.mouse_button(3, true);
        h.wheel(1, 0);
        h.release_all();
        let hex: Vec<String> = h.out.iter().map(|m| m.iter().map(|b| format!("{b:02x}")).collect()).collect();
        assert_eq!(
            hex,
            [
                "0d000100080000040000000000",
                "0d000100080200040000000000",
                "0d00020005007ffb0000",
                "0d00020005007f000000",
                "0d00020005002e000000",
                "0d000200050200000000",
                "0d000200050200000100",
                "0d000100080000000000000000",
                "0d000200050000000000",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
        );
    }
}
