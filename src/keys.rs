//! Key names, the same ones the Python (pygame) versions saved in keymaps:
//! "w", "space", "left ctrl", "mouse_left", "wheel_up", ...

use sdl3_sys::everything::*;

pub fn mouse_name(button: u8) -> Option<&'static str> {
    match button as i32 {
        1 => Some("mouse_left"),
        2 => Some("mouse_middle"),
        3 => Some("mouse_right"),
        4 => Some("mouse_x1"),
        5 => Some("mouse_x2"),
        _ => None,
    }
}

pub fn key_name(key: SDL_Keycode, sc: SDL_Scancode) -> String {
    let named = match sc {
        SDL_SCANCODE_SPACE => "space",
        SDL_SCANCODE_RETURN => "return",
        SDL_SCANCODE_ESCAPE => "escape",
        SDL_SCANCODE_TAB => "tab",
        SDL_SCANCODE_BACKSPACE => "backspace",
        SDL_SCANCODE_DELETE => "delete",
        SDL_SCANCODE_INSERT => "insert",
        SDL_SCANCODE_HOME => "home",
        SDL_SCANCODE_END => "end",
        SDL_SCANCODE_PAGEUP => "page up",
        SDL_SCANCODE_PAGEDOWN => "page down",
        SDL_SCANCODE_UP => "up",
        SDL_SCANCODE_DOWN => "down",
        SDL_SCANCODE_LEFT => "left",
        SDL_SCANCODE_RIGHT => "right",
        SDL_SCANCODE_LSHIFT => "left shift",
        SDL_SCANCODE_RSHIFT => "right shift",
        SDL_SCANCODE_LCTRL => "left ctrl",
        SDL_SCANCODE_RCTRL => "right ctrl",
        SDL_SCANCODE_LALT => "left alt",
        SDL_SCANCODE_RALT => "right alt",
        SDL_SCANCODE_LGUI => "left meta",
        SDL_SCANCODE_RGUI => "right meta",
        SDL_SCANCODE_CAPSLOCK => "caps lock",
        SDL_SCANCODE_NUMLOCKCLEAR => "numlock",
        SDL_SCANCODE_SCROLLLOCK => "scroll lock",
        SDL_SCANCODE_PRINTSCREEN => "print screen",
        SDL_SCANCODE_PAUSE => "pause",
        SDL_SCANCODE_MENU | SDL_SCANCODE_APPLICATION => "menu",
        SDL_SCANCODE_KP_ENTER => "enter",
        SDL_SCANCODE_KP_0 => "[0]",
        SDL_SCANCODE_KP_1 => "[1]",
        SDL_SCANCODE_KP_2 => "[2]",
        SDL_SCANCODE_KP_3 => "[3]",
        SDL_SCANCODE_KP_4 => "[4]",
        SDL_SCANCODE_KP_5 => "[5]",
        SDL_SCANCODE_KP_6 => "[6]",
        SDL_SCANCODE_KP_7 => "[7]",
        SDL_SCANCODE_KP_8 => "[8]",
        SDL_SCANCODE_KP_9 => "[9]",
        SDL_SCANCODE_KP_PERIOD => "[.]",
        SDL_SCANCODE_KP_DIVIDE => "[/]",
        SDL_SCANCODE_KP_MULTIPLY => "[*]",
        SDL_SCANCODE_KP_MINUS => "[-]",
        SDL_SCANCODE_KP_PLUS => "[+]",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    let f1 = SDL_SCANCODE_F1.0;
    if (f1..f1 + 12).contains(&sc.0) {
        return format!("f{}", sc.0 - f1 + 1);
    }
    // printable keys: the character on the key in the user's layout
    let k = key.0;
    if (0x21..0x7f).contains(&k) {
        return (k as u8 as char).to_ascii_lowercase().to_string();
    }
    format!("key {}", sc.0)
}
