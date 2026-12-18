"""One-click updates from the GitHub Releases of the app's repository."""

import json
import os
import subprocess
import tempfile
import urllib.request

from device import log
from version import REPO, VERSION


def _ver(tag):
    parts = []
    for p in tag.lstrip("vV").split("."):
        digits = "".join(ch for ch in p if ch.isdigit())
        parts.append(int(digits or 0))
    return tuple(parts + [0] * (3 - len(parts)))


def check():
    """Returns (version, installer_url) if a newer release exists, else None."""
    req = urllib.request.Request(
        f"https://api.github.com/repos/{REPO}/releases/latest",
        headers={"Accept": "application/vnd.github+json", "User-Agent": "codm-pc-updater"})
    with urllib.request.urlopen(req, timeout=10) as r:
        rel = json.load(r)
    tag = rel.get("tag_name", "")
    if _ver(tag) <= _ver(VERSION):
        return None
    for a in rel.get("assets", []):
        if a["name"].lower().endswith(".exe"):
            return tag.lstrip("vV"), a["browser_download_url"]
    return None


def download_and_run(url, progress=None):
    """Downloads the installer and starts it silently. The caller must quit
    right after, so the installer can replace the files."""
    path = os.path.join(tempfile.gettempdir(), "CODM-PC-Setup-update.exe")
    with urllib.request.urlopen(url, timeout=60) as r, open(path, "wb") as f:
        total = int(r.headers.get("Content-Length") or 0)
        done = 0
        while True:
            chunk = r.read(256 * 1024)
            if not chunk:
                break
            f.write(chunk)
            done += len(chunk)
            if progress and total:
                progress(done / total)
    log("Starting installer", path)
    # /S = silent; the installer restarts the app when it's done
    subprocess.Popen([path, "/S", "/UPDATE"], close_fds=True)
