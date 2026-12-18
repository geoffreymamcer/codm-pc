//! Where things live: the program's own folder (exe, bin\, bundled keymaps)
//! and the user's data folder (settings, keymaps, log). Data lives in
//! %APPDATA%\CODM PC on Windows so updates never touch it, the same folder
//! the Python versions used.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub fn app_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    })
}

pub fn data_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = match std::env::var_os("APPDATA") {
            Some(appdata) if cfg!(windows) => PathBuf::from(appdata).join("CODM PC"),
            _ => app_dir().to_path_buf(),
        };
        let _ = fs::create_dir_all(&dir);
        dir
    })
}

pub fn keymaps_dir() -> PathBuf {
    data_dir().join("keymaps")
}

/// First run: copy the bundled keymaps into the data folder, where edits
/// survive updates. Never overwrites a keymap the user already has.
pub fn ensure_user_keymaps() {
    let src = app_dir().join("keymaps");
    let dst = keymaps_dir();
    let _ = fs::create_dir_all(&dst);
    if src == dst {
        return;
    }
    if let Ok(entries) = fs::read_dir(&src) {
        for e in entries.flatten() {
            let target = dst.join(e.file_name());
            if !target.exists() {
                let _ = fs::copy(e.path(), target);
            }
        }
    }
}

static LOG: Mutex<Option<File>> = Mutex::new(None);
static LOG_LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn log_line(line: &str) {
    eprintln!("[codmpc] {line}");
    {
        let mut lines = LOG_LINES.lock().unwrap();
        lines.push(line.to_string());
        if lines.len() > 200 {
            lines.remove(0);
        }
    }
    let mut f = LOG.lock().unwrap();
    if f.is_none() {
        *f = File::create(data_dir().join("codmpc.log")).ok();
    }
    if let Some(f) = f.as_mut() {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
        let _ = writeln!(f, "{h:02}:{m:02}:{s:02} UTC {line}");
        let _ = f.flush();
    }
}

/// The last log lines (for the home screen).
pub fn recent_logs(n: usize) -> Vec<String> {
    let lines = LOG_LINES.lock().unwrap();
    let keep: Vec<String> = lines.iter().filter(|l| !l.starts_with("[phone]")).cloned().collect();
    keep[keep.len().saturating_sub(n)..].to_vec()
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::paths::log_line(&format!($($arg)*)) };
}
