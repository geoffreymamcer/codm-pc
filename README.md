# CODM PC

Our own app for playing CODM on your Infinix Note 10 Pro from the PC. It mirrors the phone into a window and turns your keyboard and mouse into multi-touch. Every button can be moved and rebound inside the app, no JSON editing needed.

Under the hood it uses only the small scrcpy *server* that runs on the phone. The window, video, keymapper and editor are all ours. Since v2.0 the app is written in Rust: one small program with no garbage-collector pauses, video decoded on the graphics card and drawn there directly, for the lowest delay we can get on the PC side.

## Install (Windows)

1. Download **CODM-PC-Setup-x.y.z.exe** from [Releases](https://github.com/geoffreymamcer/codm-pc/releases/latest) and run it. Nothing else to install: adb and everything else are inside.
   Windows may show "Windows protected your PC" because the installer isn't signed: click **More info > Run anyway**.
2. Open **CODM PC** from the desktop or Start menu.
3. On the phone, keep **USB debugging** on and plug in USB. Tap **Allow** if the phone asks.
4. When the dot turns green, click **PLAY**.

The home window has your settings (picture quality, codec, sound, phone screen, button layout), a **Set up Wi-Fi** button, and an **Update** button that appears when a new version is out. One click downloads it, installs it and reopens the app. Your settings and button layouts are kept in `%APPDATA%\CODM PC` so updates never touch them.

## Playing

1. The window opens in **MENU mode**: your mouse clicks are taps, so you can move around CODM's menus. Right click is Back.
2. Start an MP match, then press **`** (backtick, left of 1). Now you're in **GAME mode**: the mouse is locked and aims.
3. Press **`** again, or **Tab** / **Esc** in a match, to get your mouse back.

| Key | Action |
|---|---|
| W A S D | Move |
| Mouse | Look and aim |
| Left click / Right click | Fire / Aim down sights |
| Space / C / Ctrl | Jump / Crouch / Prone |
| R / Q | Reload / Swap weapon |
| G / T (hold, release to throw) | Lethal / Tactical |
| E | Operator skill |
| 1 2 3 | Scorestreaks |
| V | Melee |
| Tab / Esc | Scoreboard / Settings, and frees the mouse |

App keys, in any mode:

| Key | What it does |
|---|---|
| F1 | Show the button circles over the game |
| F2 | Layout editor (press again to save and leave) |
| F7 | Next profile |
| F3 | Show or hide help |
| F4 | Debug overlay: fps, the PC-side delay (decode, upload to the graphics card, to screen), where each finger is touching, which keys are held |
| F5 / F6 | Look speed down / up (saved right away) |
| F8 | Turn the phone's own screen off to save battery (mirroring keeps working) |
| F11 | Fullscreen |
| Esc in MENU mode | Back on the phone (close the window to quit) |

## Making your own layout (layout editor)

Open it with **Edit layout** on the home window, or **F2** while playing. Your phone's live screen stays in the background.

- **Add:** use the toolbar: **+ Tap** (one quick tap), **+ Hold** (held while the key is down), **+ Joystick** (WASD movement), **+ Aim area** (mouse look), **+ Free mouse** (taps, then gives you the mouse back, for scoreboard or menus).
- **Set a key:** click a control, then press any key or mouse button, including side buttons and the scroll wheel. For **Left mouse**, click the same control a second time. Clicking the joystick asks for Up, Left, Down, Right one after another.
- **Move:** drag it.
- **Resize:** drag the small orange square at its corner, or scroll over it. For the joystick, the size is how far it pushes. For the aim area, it's how far the finger drags before re-centering. For buttons it's just how big it looks, because the tap always lands in the middle.
- **Delete:** select it and press **Delete** (or the toolbar button). **Ctrl+Z** undoes. The side panel lets you rename it and switch between Tap, Hold and Free mouse.
- **Save**, then **Done**. It also saves when you leave.

### Profiles per app

- **New profile** copies the current layout so you can change it, for example for BR. Type its name and press Enter.
- With no control selected, the side panel shows the profile. **Use for (app)** links it to the app open on the phone right now, and the app switches to that profile by itself whenever you open that app. The CODM profile is already linked to CODM.
- **F7** while playing, or **Button layout** on the home window, switches profiles by hand, for example between MP and BR inside the same CODM app.

## Playing over Wi-Fi

1. Phone and PC on the same Wi-Fi. Plug the phone in with USB.
2. Click **Set up Wi-Fi** in the home window.
3. Unplug the cable. From now on the app reconnects over Wi-Fi by itself.
4. After the phone restarts, Wi-Fi debugging turns off. Click **Set up Wi-Fi** again with USB.

Wi-Fi adds some delay. If it stutters, lower `bit_rate` in `config.json` to `4000000`, or use USB.

## Sound on your PC headset

Game sound plays on the PC by default and the phone goes quiet. This needs Android 11 or newer. **On Android 11, unlock the phone before you start the app**, or the phone refuses to share its sound. The log at the bottom of the home window says "PC audio on: (your headset)" when it works.

- Sound plays on whatever Windows has as its **default output**. Set your headset as default in Windows sound settings before starting.
- Sound crackles or cuts out: raise `audio_buffer_ms` to 80 or 100. It's 50 by default, which keeps it in sync with the picture.
- Want sound on both the PC and the phone: set `phone_audio` to `true` (Android 13+ only).
- Want sound on the phone only: set `pc_audio` to `false`.

## Advanced settings (`config.json`)

Most settings are on the home window. The rest are in `config.json`, which **Settings folder** opens.

| Setting | Meaning |
|---|---|
| `max_size` | `0` = the phone's full 2460x1080 (default). If the phone's encoder can't handle it, the app steps down to 2560, 1920... by itself. Set 1920 or 1600 only if the video lags. |
| `bit_rate` | Video quality. 16000000 (default) for USB. Try 8000000 on Wi-Fi. |
| `codec` | `h264` (default) or `h265`. H.265 is sharper at the same bit rate if the phone supports it. |
| `vsync` | `false` (default) shows each frame the moment it arrives, for the lowest delay. Set `true` if you see tearing lines. |
| `pc_audio` | `true` = game sound on the PC (default). |
| `phone_audio` | `true` = also keep sound on the phone (Android 13+). |
| `audio_buffer_ms` | Sound buffer. Lower = more in sync, higher = no crackle. |
| `window_width` | `0` = 90% of your monitor. Or set a width in pixels. |
| `max_fps` | `0` = as fast as the phone (default). |
| `hw_decode` | `auto` = decode on the graphics card when possible, `off` = CPU only. |
| `wifi_bit_rate` / `wifi_max_size` | Lighter stream used automatically over Wi-Fi (8 Mbps, 1920). |
| `serial` | Saved by **Set up Wi-Fi**. Clear it to go back to USB only. |
| `keymap` | Which keymap file to load. Copy `codm_mp.json` to make others, such as one for BR. |
| `screen_off_on_start` | `true` turns the phone screen off when the app starts. |
| `codec_options` | Advanced. Try `latency:int=0` for lower delay on some phones. |

## Phone keymapper mode (PC as OTG mouse and keyboard)

Want to use a keymapper app on the phone instead (Mantis, Panda, and similar)? On the home window, set **Controls** to **Keymapper app on the phone (OTG)**.

- The PC's mouse and keyboard show up on the phone as a real USB mouse and keyboard ("CODM PC Keyboard" / "CODM PC Mouse"), over USB **and** Wi-Fi. The phone app does the key mapping; the PC only mirrors the screen and sound, at the same fps and resolution.
- Press **`** (or F12) to send the mouse and keyboard to the phone. Every key goes to the phone, F keys and ` included. Press **F12** to get the mouse back on the PC.
- In menu mode, PC clicks are still taps, so you can use the phone normally.
- Activate your keymapper app the way it normally needs. Whether CODM treats a mouse and keyboard differently is up to the game.

## Smooth aim and movement

- The aim finger has a big drag area (the red ring with F4). When it reaches the edge, it lifts and presses again at the center, with a one-frame pause so CODM doesn't lose or jump the motion. If aim still catches during long turns, make the aim area bigger (F2, drag its corner).
- WASD stays inside the joystick ring, so it never triggers CODM's sprint lock. For sprinting, turn on CODM's own **Auto sprint**, or set `sprint_key` (for example `"left shift"`) in your keymap file. Note that CODM's sprint lock keeps running until you pull back.
- If something feels stuck, press F4: it shows exactly which keys and fingers are down.

## FPS and delay

- The mirror runs as fast as your phone's screen: up to **90 fps** on your 90 Hz phone. It can't go higher than the phone, because the phone only makes that many frames. Your PC monitor also needs 90 Hz or more to show all of them, since a 60 Hz monitor shows 60.
- In CODM, set the frame rate to the highest option (and the phone's display to 90 Hz), or the phone itself only makes 60.
- Full resolution (2460) can be too much for some phone encoders to do at 90 fps. If **F4** shows "video in" stuck below 90, pick **Smooth 90 fps (1920)** under Picture quality.
- Over **Wi-Fi**, the app automatically sends a lighter stream (1920, 8 Mbps) so it arrives sooner. Change `wifi_max_size` / `wifi_bit_rate` in `config.json` if your Wi-Fi is strong. A 5 GHz Wi-Fi network, with the phone close to the router, makes the biggest difference. USB is still the lowest delay.
- The phone's video encoder runs in low-latency mode. If your phone doesn't support it, the app turns it off by itself.
- Video is decoded on your graphics card when possible (falls back to the CPU by itself).
- **F4** shows the delay added on the PC (from the moment a frame arrives to the moment it's on screen). The full delay you feel also includes the phone capturing and encoding the frame, the cable or Wi-Fi, and your monitor.

## Picture quality

Three things make mirrored games look pixelated, and the app handles all of them:

1. **Low mirror resolution.** Most tools send 1280 or 1600 wide. We send the phone's full 2460x1080 by default.
2. **Low bit rate.** We use 16 Mbps (twice scrcpy's default), so movement doesn't smear into blocks.
3. **Windows display scaling.** At 125% or 150% scaling, Windows quietly stretches the window, which blurs everything. The app turns that off for itself, so one video pixel lands on one screen pixel. The graphics card does the resizing.

For the sharpest picture, press **F11** for fullscreen. The window title shows the resolution and codec the phone is actually sending.

## If something goes wrong

- **"No phone found"**: check the cable, and that USB debugging is on. Unplug and plug in again.
- **"not authorized"**: unlock the phone and tap Allow on the prompt.
- **Camera spins or stops when you flick fast**: raise the LOOK radius in the editor (scroll over LOOK).
- **Moving is jerky or doesn't run**: resize the joystick ring (scroll over WASD) so it matches CODM's joystick.
- **Black window or the phone server exits**: close it and start again. If it keeps happening, set `max_size` to 1920 and `codec` to `h264`.
- **Video lags or stutters**: lower `bit_rate` to 8000000, then `max_size` to 1920.
- The home window shows the latest log lines. The full log is `codmpc.log` in the settings folder: send it if you need help.

## Making a new release (for the developer)

Bump `version` in `Cargo.toml` and push to main. GitHub Actions builds the app on Windows, runs the tests, builds the installer, installs it over the previous release on a Windows machine, and publishes it as a release. Installed apps then show the Update button. Pushes to other branches run the same checks and upload a portable zip (Actions > the run > Artifacts) without releasing anything.

To build it yourself: `cargo build --release` with Rust, CMake, LLVM (for bindgen) and an FFmpeg 7 or 8 shared build in `FFMPEG_DIR`. `cargo test` checks the keymapper against the Python version touch for touch. `tools/fake_phone.py` stands in for adb and the phone, so the whole app can be tried without a phone.

## Files

- `src/main.rs`: start-up, window and renderer
- `src/app.rs`: the window's modes (menu, game, edit), drawing, the F keys
- `src/home.rs`: the home window, settings, Wi-Fi setup
- `src/mapper.rs`: keys and mouse to touches (joystick, aim finger, buttons)
- `src/editor.rs`: the layout editor
- `src/phone.rs`, `src/adb.rs`: adb, the scrcpy server on the phone, touch messages
- `src/decoder.rs`, `src/gfx.rs`: video decoding (FFmpeg, on the graphics card) and drawing (SDL3)
- `src/audio.rs`: plays the phone's sound on the PC
- `src/hid.rs`: Phone keymapper mode (USB keyboard and mouse on the phone)
- `src/updater.rs`: one-click updates from GitHub Releases
- `installer/`: the Windows installer
- `keymaps/codm_mp.json`: your layout
- `python/`: the Python version (v1.x), kept for reference
