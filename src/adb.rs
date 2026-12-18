//! Runs adb (bundled in bin\platform-tools) with no console window.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::paths::app_dir;

pub fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn find_adb(configured: &str) -> Result<PathBuf, String> {
    let exe = if cfg!(windows) { "adb.exe" } else { "adb" };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !configured.is_empty() {
        candidates.push(PathBuf::from(configured));
        candidates.push(Path::new(configured).join(exe));
    }
    candidates.push(app_dir().join("bin").join("platform-tools").join(exe));
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join(exe)));
    }
    candidates
        .into_iter()
        .find(|c| c.is_file())
        .ok_or_else(|| "adb not found. Reinstall CODM PC, or set \"adb\" in config.json.".into())
}

#[derive(Clone)]
pub struct Adb {
    pub path: PathBuf,
    pub serial: String,
}

impl Adb {
    pub fn new(path: PathBuf) -> Self {
        Adb { path, serial: String::new() }
    }

    fn command(&self, args: &[&str], with_serial: bool) -> Command {
        let mut cmd = Command::new(&self.path);
        hidden(&mut cmd);
        if with_serial && !self.serial.is_empty() {
            cmd.args(["-s", &self.serial]);
        }
        cmd.args(args);
        cmd
    }

    /// Runs adb and returns stdout. With `check`, a non-zero exit is an error.
    pub fn run_opts(&self, args: &[&str], check: bool, timeout: Duration, with_serial: bool) -> Result<String, String> {
        let mut child = self
            .command(args, with_serial)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run adb: {e}"))?;
        let mut out_pipe = child.stdout.take().unwrap();
        let mut err_pipe = child.stderr.take().unwrap();
        let out_t = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = out_pipe.read_to_string(&mut s);
            s
        });
        let err_t = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err_pipe.read_to_string(&mut s);
            s
        });
        let start = Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
                break st;
            }
            if start.elapsed() > timeout {
                let _ = child.kill();
                return Err(format!("adb {} timed out", args.join(" ")));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let out = out_t.join().unwrap_or_default();
        let err = err_t.join().unwrap_or_default();
        if check && !status.success() {
            let msg = if err.trim().is_empty() { out.trim() } else { err.trim() };
            return Err(format!("adb {} failed: {msg}", args.join(" ")));
        }
        Ok(out)
    }

    pub fn run(&self, args: &[&str]) -> Result<String, String> {
        self.run_opts(args, true, Duration::from_secs(30), true)
    }

    pub fn spawn(&self, args: &[&str]) -> Result<Child, String> {
        self.command(args, true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run adb: {e}"))
    }

    pub fn devices(&self) -> Result<Vec<(String, String)>, String> {
        let out = self.run_opts(&["devices"], true, Duration::from_secs(30), false)?;
        Ok(out
            .lines()
            .skip(1)
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                Some((it.next()?.to_string(), it.next()?.to_string()))
            })
            .collect())
    }

    pub fn connect(&self, addr: &str) -> bool {
        match self.run_opts(&["connect", addr], false, Duration::from_secs(10), false) {
            Ok(out) => out.contains("connected") && !out.contains("cannot"),
            Err(_) => false,
        }
    }

    /// Choose which phone to use. Tries a saved Wi-Fi address if no phone
    /// is plugged in.
    pub fn pick_device(&mut self, preferred: &str) -> Result<String, String> {
        let devs = self.devices()?;
        let ready: Vec<&String> = devs.iter().filter(|(_, st)| st == "device").map(|(s, _)| s).collect();
        if !preferred.is_empty() && ready.iter().any(|s| s.as_str() == preferred) {
            self.serial = preferred.to_string();
            return Ok(self.serial.clone());
        }
        if !preferred.is_empty() && preferred.contains(':') {
            crate::log!("Trying Wi-Fi connection to {preferred} ...");
            if self.connect(preferred) {
                self.serial = preferred.to_string();
                return Ok(self.serial.clone());
            }
        }
        if let Some(s) = ready.first() {
            self.serial = s.to_string();
            return Ok(self.serial.clone());
        }
        if devs.iter().any(|(_, st)| st == "unauthorized") {
            return Err("Phone found but not authorized. Unlock it and tap 'Allow' on the \
                        USB debugging prompt."
                .into());
        }
        Err("No phone found. Plug in USB (with USB debugging on), or connect over Wi-Fi.".into())
    }
}
