//! One mirroring session with the phone through the scrcpy server.
//! Protocol written against scrcpy server v5.0.1 (a client must always match
//! its server version exactly, so the server file is pinned and bundled).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::adb::Adb;
use crate::decoder::{Decoder, Frame};
use crate::log;
use crate::paths::app_dir;

pub const SERVER_VERSION: &str = "5.0.1";
const DEVICE_SERVER_PATH: &str = "/data/local/tmp/codmpc-server.jar";

const MSG_INJECT_TOUCH: u8 = 2;
const MSG_BACK_OR_SCREEN_ON: u8 = 4;
const MSG_SET_DISPLAY_POWER: u8 = 10;

const CODEC_H264: u32 = 0x6832_3634;
const CODEC_H265: u32 = 0x6832_3635;
const CODEC_RAW_AUDIO: u32 = 0x0072_6177;

#[derive(Clone, Debug)]
pub struct Options {
    pub max_size: u32,
    pub bit_rate: u32,
    pub max_fps: u32,
    pub port: u16,
    pub video_encoder: String,
    pub codec_options: String,
    pub codec: String,
    pub audio: bool,
    pub phone_audio: bool,
    pub hw_decode: bool,
}

/// State shared between the network threads and the window.
pub struct Shared {
    pub alive: AtomicBool,
    pub error: Mutex<Option<String>>,
    pub video_size: Mutex<(u32, u32)>,
    /// The newest decoded frame the window hasn't shown yet.
    pub slot: Mutex<Option<Frame>>,
    pub recycle: Mutex<Vec<Frame>>,
    pub decoded: AtomicU64,
    pub skipped: AtomicU64,
    pub decoder_kind: Mutex<&'static str>,
    pub audio_status: Mutex<&'static str>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn fail(&self, msg: String) {
        if self.alive.swap(false, Ordering::SeqCst) {
            log!("Disconnected: {msg}");
            *self.error.lock().unwrap() = Some(msg);
        }
        (self.wake)();
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn video_size(&self) -> (u32, u32) {
        *self.video_size.lock().unwrap()
    }

    pub fn take_frame(&self) -> Option<Frame> {
        self.slot.lock().unwrap().take()
    }

    pub fn give_back(&self, f: Frame) {
        let mut r = self.recycle.lock().unwrap();
        if r.len() < 3 {
            r.push(f);
        }
    }
}

pub struct Phone {
    pub adb: Adb,
    pub shared: Arc<Shared>,
    pub device_name: String,
    control: Mutex<TcpStream>,
    sockets: Vec<TcpStream>,
    server: Mutex<Child>,
    port: u16,
}

fn read_exact(s: &mut impl Read, n: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    s.read_exact(&mut buf)?;
    Ok(buf)
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

impl Phone {
    pub fn start(
        adb: Adb,
        opt: Options,
        wake: Box<dyn Fn() + Send + Sync>,
        on_audio: Option<Box<dyn Fn(&[u8]) + Send>>,
    ) -> Result<Phone, String> {
        let server = app_dir().join("bin").join(format!("scrcpy-server-v{SERVER_VERSION}"));
        if !server.is_file() {
            return Err(format!("Missing {}. Reinstall CODM PC.", server.display()));
        }
        let server_s = server.to_string_lossy().to_string();
        adb.run_opts(&["push", &server_s, DEVICE_SERVER_PATH], true, Duration::from_secs(60), true)?;
        let scid: u32 = {
            use std::hash::{BuildHasher, Hasher};
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(Instant::now().elapsed().as_nanos());
            (h.finish() as u32) & 0x7FFF_FFFF
        };
        let sock_name = format!("localabstract:scrcpy_{scid:08x}");
        adb.run(&["forward", &format!("tcp:{}", opt.port), &sock_name])?;

        let mut args: Vec<String> = vec![
            "shell".into(),
            format!("CLASSPATH={DEVICE_SERVER_PATH}"),
            "app_process".into(),
            "/".into(),
            "com.genymobile.scrcpy.Server".into(),
            SERVER_VERSION.into(),
            format!("scid={scid:08x}"),
            "log_level=info".into(),
            "tunnel_forward=true".into(),
            format!("audio={}", opt.audio),
            "control=true".into(),
            // max_size=0 is the phone's full resolution; if the encoder can't
            // do it, the server retries smaller by itself
            format!("video_codec={}", opt.codec),
            format!("max_size={}", opt.max_size),
            "downsize_on_error=true".into(),
            format!("video_bit_rate={}", opt.bit_rate),
            "clipboard_autosync=false".into(),
            "stay_awake=true".into(),
            "cleanup=true".into(),
        ];
        if !opt.codec_options.is_empty() {
            args.push(format!("video_codec_options={}", opt.codec_options));
        }
        if opt.max_fps > 0 {
            args.push(format!("max_fps={}", opt.max_fps));
        }
        if opt.audio {
            args.push("audio_codec=raw".into());
            if opt.phone_audio {
                // Android 13+: copy the sound and keep playing it on the phone
                args.push("audio_source=playback".into());
                args.push("audio_dup=true".into());
            }
        }
        if !opt.video_encoder.is_empty() {
            args.push(format!("video_encoder={}", opt.video_encoder));
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut child = adb.spawn(&arg_refs)?;
        for pipe in [
            child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
            child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    let line = line.trim_end();
                    if !line.is_empty() {
                        log!("[phone] {line}");
                    }
                }
            });
        }

        let addr: SocketAddr = ([127, 0, 0, 1], opt.port).into();
        let cleanup = |child: &mut Child| {
            let _ = child.kill();
            let _ = adb.run_opts(
                &["forward", "--remove", &format!("tcp:{}", opt.port)],
                false,
                Duration::from_secs(5),
                true,
            );
        };
        let mut video = match connect_first(&addr, &mut child) {
            Ok(s) => s,
            Err(e) => {
                cleanup(&mut child);
                return Err(e);
            }
        };
        let connect = || -> Result<TcpStream, String> {
            let s = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| e.to_string())?;
            s.set_nodelay(true).ok();
            Ok(s)
        };
        let audio = if opt.audio { Some(connect()?) } else { None };
        let control = connect()?;

        let header = (|| -> std::io::Result<(String, u32)> {
            let name = read_exact(&mut video, 64)?;
            let end = name.iter().position(|&b| b == 0).unwrap_or(64);
            let name = String::from_utf8_lossy(&name[..end]).to_string();
            let codec = be32(&read_exact(&mut video, 4)?);
            Ok((name, codec))
        })();
        let (device_name, codec) = match header {
            Ok(h) => h,
            Err(e) => {
                cleanup(&mut child);
                return Err(format!("The phone closed the connection ({e})"));
            }
        };
        let want = if opt.codec == "h265" { CODEC_H265 } else { CODEC_H264 };
        if codec == 0 || codec == 1 {
            cleanup(&mut child);
            return Err("The phone refused to start video capture (see codmpc.log).".into());
        }
        if codec != want {
            cleanup(&mut child);
            return Err(format!("Unexpected video codec 0x{codec:08x}"));
        }

        let shared = Arc::new(Shared {
            alive: AtomicBool::new(true),
            error: Mutex::new(None),
            video_size: Mutex::new((0, 0)),
            slot: Mutex::new(None),
            recycle: Mutex::new(Vec::new()),
            decoded: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
            decoder_kind: Mutex::new("software"),
            audio_status: Mutex::new("off"),
            wake,
        });

        let mut sockets = vec![video.try_clone().map_err(|e| e.to_string())?, control.try_clone().map_err(|e| e.to_string())?];
        {
            let sh = shared.clone();
            let codec = opt.codec.clone();
            let hw = opt.hw_decode;
            std::thread::Builder::new()
                .name("video".into())
                .spawn(move || video_loop(video, sh, &codec, hw))
                .map_err(|e| e.to_string())?;
        }
        {
            let mut ctl = control.try_clone().map_err(|e| e.to_string())?;
            let sh = shared.clone();
            std::thread::spawn(move || {
                // the phone may send clipboard or other messages; ignore them
                let mut buf = [0u8; 4096];
                while sh.is_alive() {
                    match ctl.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
            });
        }
        if let Some(a) = audio {
            sockets.push(a.try_clone().map_err(|e| e.to_string())?);
            let sh = shared.clone();
            std::thread::Builder::new()
                .name("audio".into())
                .spawn(move || audio_loop(a, sh, on_audio))
                .map_err(|e| e.to_string())?;
        }
        log!("Connected to {device_name} ({})", adb.serial);
        Ok(Phone {
            adb,
            shared,
            device_name,
            control: Mutex::new(control),
            sockets,
            server: Mutex::new(child),
            port: opt.port,
        })
    }

    fn send(&self, data: &[u8]) {
        if !self.shared.is_alive() {
            return;
        }
        let mut c = self.control.lock().unwrap();
        if let Err(e) = c.write_all(data) {
            self.shared.fail(format!("control: {e}"));
        }
    }

    #[allow(dead_code)] // phone keymapper (UHID) mode, next build
    pub fn send_raw(&self, data: &[u8]) {
        self.send(data);
    }

    /// x, y in video pixels. The phone ignores touches with a stale size.
    pub fn touch(&self, action: u8, pointer_id: i64, x: f64, y: f64) {
        let (w, h) = self.shared.video_size();
        if w == 0 {
            return;
        }
        let x = x.clamp(0.0, (w - 1) as f64) as i32;
        let y = y.clamp(0.0, (h - 1) as f64) as i32;
        let mut m = Vec::with_capacity(32);
        m.push(MSG_INJECT_TOUCH);
        m.push(action);
        m.extend_from_slice(&pointer_id.to_be_bytes());
        m.extend_from_slice(&x.to_be_bytes());
        m.extend_from_slice(&y.to_be_bytes());
        m.extend_from_slice(&(w as u16).to_be_bytes());
        m.extend_from_slice(&(h as u16).to_be_bytes());
        m.extend_from_slice(&0xFFFFu16.to_be_bytes()); // pressure
        m.extend_from_slice(&0i32.to_be_bytes()); // action button
        m.extend_from_slice(&0i32.to_be_bytes()); // buttons
        self.send(&m);
    }

    pub fn back(&self) {
        for action in [0u8, 1u8] {
            self.send(&[MSG_BACK_OR_SCREEN_ON, action]);
        }
    }

    pub fn set_screen_power(&self, on: bool) {
        self.send(&[MSG_SET_DISPLAY_POWER, on as u8]);
    }

    pub fn stop(&self) {
        self.shared.alive.store(false, Ordering::SeqCst);
        for s in &self.sockets {
            let _ = s.shutdown(Shutdown::Both);
        }
        let _ = self.server.lock().unwrap().kill();
        let _ = self.adb.run_opts(
            &["forward", "--remove", &format!("tcp:{}", self.port)],
            false,
            Duration::from_secs(5),
            true,
        );
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The server needs a moment to start listening; with adb forward the TCP
/// connect succeeds anyway, so we wait for the dummy byte.
fn connect_first(addr: &SocketAddr, child: &mut Child) -> Result<TcpStream, String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            return Err("The server on the phone exited early (see codmpc.log).".into());
        }
        if let Ok(mut s) = TcpStream::connect_timeout(addr, Duration::from_secs(2)) {
            s.set_read_timeout(Some(Duration::from_secs(2))).ok();
            let mut b = [1u8; 1];
            if s.read_exact(&mut b).is_ok() && b[0] == 0 {
                s.set_read_timeout(None).ok();
                s.set_nodelay(true).ok();
                return Ok(s);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("Timed out waiting for the phone.".into())
}

fn video_loop(mut sock: TcpStream, sh: Arc<Shared>, codec: &str, hw: bool) {
    let result = (|| -> Result<(), String> {
        let mut decoder = Decoder::new(codec, hw)?;
        *sh.decoder_kind.lock().unwrap() = decoder.kind;
        let mut config: Vec<u8> = Vec::new();
        let mut last_config: Vec<u8> = Vec::new();
        let mut errors = 0;
        let mut header = [0u8; 12];
        let mut payload: Vec<u8> = Vec::new();
        while sh.is_alive() {
            sock.read_exact(&mut header).map_err(|e| format!("video: {e}"))?;
            if header[0] & 0x80 != 0 {
                // session packet: the encoded size (changes when the phone rotates)
                let (w, h) = (be32(&header[4..8]), be32(&header[8..12]));
                *sh.video_size.lock().unwrap() = (w, h);
                log!("Video size {w}x{h}");
                continue;
            }
            let pts_flags = u64::from_be_bytes(header[0..8].try_into().unwrap());
            let size = be32(&header[8..12]) as usize;
            payload.resize(size, 0);
            sock.read_exact(&mut payload).map_err(|e| format!("video: {e}"))?;
            let t_recv = Instant::now();
            if pts_flags & (1 << 62) != 0 {
                // config packet (SPS/PPS): goes in front of the next frame
                config = payload.clone();
                last_config = payload.clone();
                continue;
            }
            let data: Vec<u8>;
            let pkt: &[u8] = if config.is_empty() {
                &payload
            } else {
                data = [config.as_slice(), payload.as_slice()].concat();
                config.clear();
                &data
            };
            let res = decoder.decode(
                pkt,
                t_recv,
                || sh.recycle.lock().unwrap().pop().unwrap_or_else(Frame::empty),
                |f| {
                    let old = sh.slot.lock().unwrap().replace(f);
                    if let Some(old) = old {
                        // the window hadn't shown it yet: showing the newest keeps delay low
                        sh.skipped.fetch_add(1, Ordering::Relaxed);
                        sh.give_back(old);
                    }
                    sh.decoded.fetch_add(1, Ordering::Relaxed);
                    (sh.wake)();
                },
            );
            match res {
                Ok(()) => errors = 0,
                Err(e) => {
                    errors += 1;
                    log!("Decode error: {e}");
                    if decoder.kind != "software" && errors >= 3 {
                        log!("GPU decoding failed; switching to CPU decoding");
                        decoder = Decoder::new(codec, false)?;
                        *sh.decoder_kind.lock().unwrap() = decoder.kind;
                        config = last_config.clone();
                        errors = 0;
                    }
                }
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => sh.fail("stopped".into()),
        Err(e) => sh.fail(e),
    }
}

fn audio_loop(mut sock: TcpStream, sh: Arc<Shared>, on_audio: Option<Box<dyn Fn(&[u8]) + Send>>) {
    let res = (|| -> std::io::Result<()> {
        let codec = be32(&read_exact(&mut sock, 4)?);
        if codec == 0 || codec == 1 {
            *sh.audio_status.lock().unwrap() = "unavailable";
            log!("The phone could not capture sound (needs Android 11+, and on Android 11 \
                  the phone must be unlocked when the app starts). Sound stays on the phone.");
            return Ok(());
        }
        if codec != CODEC_RAW_AUDIO {
            log!("Unexpected audio codec 0x{codec:08x}, no PC sound");
            return Ok(());
        }
        *sh.audio_status.lock().unwrap() = "on";
        let mut header = [0u8; 12];
        let mut pcm = Vec::new();
        while sh.is_alive() {
            sock.read_exact(&mut header)?;
            let pts_flags = u64::from_be_bytes(header[0..8].try_into().unwrap());
            pcm.resize(be32(&header[8..12]) as usize, 0);
            sock.read_exact(&mut pcm)?;
            if pts_flags & (1 << 62) != 0 {
                continue; // config packet, nothing for raw audio
            }
            if let Some(cb) = on_audio.as_ref() {
                cb(&pcm);
            }
        }
        Ok(())
    })();
    if let Err(e) = res {
        if sh.is_alive() {
            log!("Sound stopped: {e}");
        }
        *sh.audio_status.lock().unwrap() = "stopped";
    }
}
