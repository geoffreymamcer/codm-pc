//! CODM PC: mirror your phone and play with keyboard and mouse.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod adb;
mod app;
mod audio;
mod config;
mod decoder;
mod editor;
mod gfx;
mod hid;
mod home;
mod keymap;
mod keys;
mod mapper;
mod paths;
mod phone;
mod updater;

use sdl3_sys::everything::*;
use std::ffi::CString;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn hint(name: *const std::ffi::c_char, value: &str) {
    let v = CString::new(value).unwrap();
    unsafe { SDL_SetHint(name, v.as_ptr()) };
}

#[cfg(windows)]
fn platform_setup() {
    unsafe {
        // 1 video pixel = 1 screen pixel at 125%/150% display scaling (sharp)
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        // 1 ms timer resolution: short waits in the input loop stay short
        windows_sys::Win32::Media::timeBeginPeriod(1);
    }
}

#[cfg(not(windows))]
fn platform_setup() {}

/// Checks that everything the app needs loads (used by the build on a real
/// Windows machine): FFmpeg DLLs, decoders, GPU decoding, config, keymap,
/// bundled adb and scrcpy server.
fn smoke_test() -> i32 {
    let cfg = config::load();
    let mut ok = true;
    match keymap::load(&cfg.keymap_path()) {
        Ok(km) => log!("smoke: keymap {} with {} buttons", km.name, km.buttons.len()),
        Err(e) => {
            log!("smoke: keymap FAILED {e}");
            ok = false;
        }
    }
    for (codec, hw) in [("h264", true), ("h265", true), ("h264", false)] {
        match decoder::Decoder::new(codec, hw) {
            Ok(d) => log!("smoke: {codec} decoder ok ({})", d.kind),
            Err(e) => {
                log!("smoke: {codec} decoder FAILED {e}");
                ok = false;
            }
        }
    }
    match adb::find_adb(&cfg.adb) {
        Ok(p) => log!("smoke: adb {}", p.display()),
        Err(e) => {
            log!("smoke: adb FAILED {e}");
            ok = false;
        }
    }
    let server = paths::app_dir().join("bin").join(format!("scrcpy-server-v{}", phone::SERVER_VERSION));
    if !server.is_file() {
        log!("smoke: scrcpy server missing");
        ok = false;
    }
    log!("smoke: {}", if ok { "SMOKE OK" } else { "SMOKE FAILED" });
    if ok { 0 } else { 1 }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        log!("CRASH: {info}");
    }));
    log!("CODM PC {VERSION} starting, data folder {}", paths::data_dir().display());
    platform_setup();
    if std::env::args().any(|a| a == "--smoke") {
        std::process::exit(smoke_test());
    }
    let cfg = config::load();

    hint(SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES, "512");
    hint(SDL_HINT_MOUSE_RELATIVE_SYSTEM_SCALE, "0");
    hint(SDL_HINT_VIDEO_MINIMIZE_ON_FOCUS_LOSS, "0");
    unsafe {
        if !SDL_Init(SDL_INIT_VIDEO | SDL_INIT_AUDIO | SDL_INIT_EVENTS) {
            log!("SDL_Init failed: {}", gfx::sdl_error());
            std::process::exit(1);
        }
        let title = CString::new(format!("CODM PC {VERSION}")).unwrap();
        let flags = SDL_WindowFlags(SDL_WINDOW_RESIZABLE.0 | SDL_WINDOW_HIGH_PIXEL_DENSITY.0);
        let window = SDL_CreateWindow(title.as_ptr(), 960, 540, flags);
        if window.is_null() {
            log!("Could not open the window: {}", gfx::sdl_error());
            std::process::exit(1);
        }
        let renderer = SDL_CreateRenderer(window, std::ptr::null());
        if renderer.is_null() {
            log!("Could not start the renderer: {}", gfx::sdl_error());
            std::process::exit(1);
        }
        let name = SDL_GetRendererName(renderer);
        if !name.is_null() {
            log!("Renderer: {}", std::ffi::CStr::from_ptr(name).to_string_lossy());
        }
        SDL_SetRenderVSync(renderer, if cfg.vsync { 1 } else { SDL_RENDERER_VSYNC_DISABLED });
        let mut app = app::App::new(window, renderer, cfg);
        app.run();
        drop(app);
        SDL_DestroyRenderer(renderer);
        SDL_DestroyWindow(window);
        SDL_Quit();
    }
}
