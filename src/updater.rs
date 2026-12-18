//! One-click updates from the GitHub Releases of the app's repository, the
//! same way the Python versions did it: find the newest release's .exe,
//! download it, run it silently with /UPDATE (it reopens the app) and quit.
//! Uses Windows' own curl.exe, so the app needs no TLS library.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::adb::hidden;

pub const REPO: &str = "geoffreymamcer/codm-pc";

pub struct Release {
    pub version: String,
    pub url: String,
    pub size: u64,
}

/// "v2.0.1" / "2.0.1-beta.2" -> [2, 0, 1]
pub fn parse_version(tag: &str) -> Vec<u64> {
    let mut v: Vec<u64> = tag
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0))
        .collect();
    v.resize(3, 0);
    v
}

fn curl() -> Command {
    let exe = if cfg!(windows) {
        std::env::var_os("WINDIR")
            .map(|w| PathBuf::from(w).join("System32").join("curl.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| "curl.exe".into())
    } else {
        "curl".into()
    };
    let mut c = Command::new(exe);
    hidden(&mut c);
    c
}

/// Returns the newer release, if there is one.
pub fn check() -> Result<Option<Release>, String> {
    let out = curl()
        .args(["-sSL", "--max-time", "15", "-H", "Accept: application/vnd.github+json", "-H", "User-Agent: codm-pc-updater"])
        .arg(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let rel: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let tag = rel["tag_name"].as_str().unwrap_or("");
    if parse_version(tag) <= parse_version(crate::VERSION) {
        return Ok(None);
    }
    let asset = rel["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str().is_some_and(|n| n.to_lowercase().ends_with(".exe"))));
    Ok(asset.map(|a| Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        url: a["browser_download_url"].as_str().unwrap_or("").to_string(),
        size: a["size"].as_u64().unwrap_or(0),
    }))
}

/// Downloads the installer and starts it silently. The caller must quit
/// right after, so the installer can replace the files.
pub fn download_and_run(rel: &Release, progress: impl Fn(f32)) -> Result<(), String> {
    let path = std::env::temp_dir().join("CODM-PC-Setup-update.exe");
    let _ = std::fs::remove_file(&path);
    let mut child = curl()
        .args(["-sSL", "--fail", "--max-time", "600", "-o"])
        .arg(&path)
        .arg(&rel.url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if rel.size > 0 {
            let done = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            progress(done as f32 / rel.size as f32);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    if !status.success() {
        return Err("download failed".into());
    }
    crate::log!("Starting installer {}", path.display());
    // /S = silent; the installer reopens the app when it's done
    let mut c = Command::new(&path);
    hidden(&mut c);
    c.args(["/S", "/UPDATE"]).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_version;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.4.0"), vec![1, 4, 0]);
        assert_eq!(parse_version("2.0.0-beta.3"), vec![2, 0, 0]);
        assert!(parse_version("v2.0.0") > parse_version("1.4.0"));
        assert!(parse_version("2.0.1") > parse_version("2.0.0"));
        assert_eq!(parse_version("v2"), vec![2, 0, 0]);
    }
}
