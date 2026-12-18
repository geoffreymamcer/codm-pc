"""Talks to the phone: finds adb, starts the scrcpy server on the phone,
reads the H.264 video stream and sends multi-touch events.

Protocol written against scrcpy server v5.0.1 (the server is pinned below,
a client must always match its server version exactly).
"""

import collections
import hashlib
import io
import os
import platform
import random
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
import urllib.request
import zipfile

APP_DIR = os.path.dirname(os.path.abspath(__file__))

SERVER_VERSION = "5.0.1"
SERVER_FILE = os.path.join(APP_DIR, "bin", f"scrcpy-server-v{SERVER_VERSION}")
SERVER_URL = (f"https://github.com/Genymobile/scrcpy/releases/download/"
              f"v{SERVER_VERSION}/scrcpy-server-v{SERVER_VERSION}")
SERVER_SHA256 = "764eb6f79811d5211fe9df341120882ba9994c7a61b897d7bf3fb662e53bc536"
DEVICE_SERVER_PATH = "/data/local/tmp/codmpc-server.jar"

PLATFORM_TOOLS_URL = {
    "Windows": "https://dl.google.com/android/repository/platform-tools-latest-windows.zip",
    "Darwin": "https://dl.google.com/android/repository/platform-tools-latest-darwin.zip",
    "Linux": "https://dl.google.com/android/repository/platform-tools-latest-linux.zip",
}

# Android MotionEvent actions
ACTION_DOWN, ACTION_UP, ACTION_MOVE = 0, 1, 2

# Control message types
# codec name -> (scrcpy codec id, ffmpeg decoder)
CODECS = {"h264": (0x68323634, "h264"), "h265": (0x68323635, "hevc")}

MSG_INJECT_KEYCODE = 0
MSG_INJECT_TOUCH = 2
MSG_BACK_OR_SCREEN_ON = 4
MSG_SET_DISPLAY_POWER = 10

CREATE_NO_WINDOW = 0x08000000 if os.name == "nt" else 0


class DeviceError(Exception):
    pass


# Settings and keymaps live outside the install folder so updates keep them
if os.name == "nt" and os.environ.get("APPDATA") and os.path.isdir(os.path.join(APP_DIR, "..", "python")):
    DATA_DIR = os.path.join(os.environ["APPDATA"], "CODM PC")
else:
    DATA_DIR = APP_DIR
os.makedirs(DATA_DIR, exist_ok=True)

LOG_LINES = collections.deque(maxlen=200)
_log_file = None


def log(*a):
    global _log_file
    line = " ".join(str(x) for x in a)
    LOG_LINES.append(line)
    if sys.stdout:
        print("[codmpc]", line, flush=True)
    try:
        if _log_file is None:
            _log_file = open(os.path.join(DATA_DIR, "codmpc.log"), "w", encoding="utf-8")
        _log_file.write(time.strftime("%H:%M:%S ") + line + "\n")
        _log_file.flush()
    except OSError:
        pass


# ----------------------------------------------------------------- tools

def _download(url, what):
    log(f"Downloading {what} ...")
    with urllib.request.urlopen(url, timeout=60) as r:
        return r.read()


def ensure_server():
    if os.path.isfile(SERVER_FILE):
        return SERVER_FILE
    os.makedirs(os.path.dirname(SERVER_FILE), exist_ok=True)
    data = _download(SERVER_URL, f"scrcpy server v{SERVER_VERSION}")
    if hashlib.sha256(data).hexdigest() != SERVER_SHA256:
        raise DeviceError("Downloaded scrcpy server has the wrong checksum, not using it.")
    with open(SERVER_FILE, "wb") as f:
        f.write(data)
    return SERVER_FILE


def find_adb(configured=""):
    exe = "adb.exe" if os.name == "nt" else "adb"
    candidates = []
    if configured:
        candidates.append(configured)
        candidates.append(os.path.join(configured, exe))
    candidates.append(os.path.join(APP_DIR, "bin", "platform-tools", exe))
    for c in candidates:
        if c and os.path.isfile(c):
            return c
    on_path = shutil.which("adb")
    if on_path:
        return on_path
    url = PLATFORM_TOOLS_URL.get(platform.system())
    if not url:
        raise DeviceError("adb not found. Set \"adb\" in config.json to your adb path.")
    data = _download(url, "Android platform-tools (adb)")
    dest = os.path.join(APP_DIR, "bin")
    os.makedirs(dest, exist_ok=True)
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        z.extractall(dest)
    path = os.path.join(dest, "platform-tools", exe)
    if os.name != "nt":
        os.chmod(path, 0o755)
    return path


class Adb:
    def __init__(self, path, serial=""):
        self.path = path
        self.serial = serial

    def run(self, *args, check=True, timeout=30, serial=True):
        cmd = [self.path]
        if serial and self.serial:
            cmd += ["-s", self.serial]
        cmd += list(args)
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout,
                           creationflags=CREATE_NO_WINDOW)
        if check and p.returncode != 0:
            raise DeviceError(f"adb {' '.join(args)} failed: {(p.stderr or p.stdout).strip()}")
        return p.stdout

    def popen(self, *args):
        cmd = [self.path]
        if self.serial:
            cmd += ["-s", self.serial]
        cmd += list(args)
        return subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                text=True, creationflags=CREATE_NO_WINDOW)

    def devices(self):
        out = self.run("devices", serial=False)
        found = []
        for line in out.splitlines()[1:]:
            parts = line.split()
            if len(parts) >= 2:
                found.append((parts[0], parts[1]))
        return found

    def connect(self, addr):
        out = self.run("connect", addr, check=False, timeout=10, serial=False)
        return "connected" in out and "cannot" not in out

    def pick_device(self, preferred=""):
        """Choose which phone to use. Tries a saved Wi-Fi address if no
        phone is plugged in."""
        devs = self.devices()
        ready = [s for s, state in devs if state == "device"]
        if preferred and preferred in ready:
            self.serial = preferred
            return preferred
        if preferred and ":" in preferred:
            log(f"Trying Wi-Fi connection to {preferred} ...")
            if self.connect(preferred):
                self.serial = preferred
                return preferred
        if ready:
            self.serial = ready[0]
            return ready[0]
        unauthorized = [s for s, state in devs if state == "unauthorized"]
        if unauthorized:
            raise DeviceError("Phone found but not authorized. Unlock it and tap "
                              "'Allow' on the USB debugging prompt, then start again.")
        raise DeviceError("No phone found. Plug in USB (with USB debugging on) "
                          "or run 'Connect WiFi.bat' first.")


# ---------------------------------------------------------------- session

def _recv_exact(sock, n):
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise ConnectionError("phone closed the connection")
        buf += chunk
    return bytes(buf)


class Phone:
    """One mirroring session: video in, touches out."""

    def __init__(self, adb, max_size=0, bit_rate=16_000_000, max_fps=60,
                 port=27199, video_encoder="", codec_options="", codec="h264",
                 audio=False, phone_audio=False, on_audio=None):
        self.adb = adb
        self.max_size = max_size
        self.bit_rate = bit_rate
        self.max_fps = max_fps
        self.port = port
        self.video_encoder = video_encoder
        self.codec_options = codec_options
        self.codec = codec if codec in CODECS else "h264"
        self.audio = audio
        self.phone_audio = phone_audio
        self.on_audio = on_audio      # callback(pcm_bytes)
        self.audio_sock = None
        self.audio_status = "off"
        self.scid = random.randint(0, 0x7FFFFFFF)
        self.video_sock = None
        self.control_sock = None
        self.server_proc = None
        self.device_name = ""
        self.video_size = (0, 0)      # size the server encodes at; touches must use it
        self.latest_frame = None      # av.VideoFrame
        self.latest_rgb = None        # ((w, h), bytes) already sized for the window
        self.target_size = (0, 0)     # window video area, set by the UI
        self.scale_filter = "LANCZOS"
        self.decoded = 0
        self.skipped = 0
        self.hw_decode = "auto"
        self.decoder_kind = "software"
        self.last_config = b""
        self._frame_cv = threading.Condition()
        self.latest_times = (0.0, 0.0)
        self.rgb_times = (0.0, 0.0, 0.0)
        self.frame_id = 0
        self.alive = False
        self.error = None
        self._send_lock = threading.Lock()

    # -- start / stop
    def start(self):
        server = ensure_server()
        self.adb.run("push", server, DEVICE_SERVER_PATH, timeout=60)
        sock_name = f"scrcpy_{self.scid:08x}"
        self.adb.run("forward", f"tcp:{self.port}", f"localabstract:{sock_name}")
        args = [
            "shell", f"CLASSPATH={DEVICE_SERVER_PATH}", "app_process", "/",
            "com.genymobile.scrcpy.Server", SERVER_VERSION,
            f"scid={self.scid:08x}", "log_level=info",
            "tunnel_forward=true", f"audio={'true' if self.audio else 'false'}",
            "control=true",
            # max_size=0 is the phone's full resolution; if the encoder can't
            # do it, the server retries at 2560, 1920, 1600... by itself
            f"video_codec={self.codec}", f"max_size={self.max_size}",
            "downsize_on_error=true",
            f"video_bit_rate={self.bit_rate}",
            "clipboard_autosync=false", "stay_awake=true", "cleanup=true",
        ]
        if self.codec_options:
            args.append(f"video_codec_options={self.codec_options}")
        if self.max_fps:          # 0 = as fast as the phone's screen (60/90/120 Hz)
            args.append(f"max_fps={self.max_fps}")
        if self.audio:
            args.append("audio_codec=raw")
            if self.phone_audio:
                # Android 13+: copy the sound and keep playing it on the phone
                args += ["audio_source=playback", "audio_dup=true"]
            # default source "output" moves the sound to the PC (phone goes quiet)
        if self.video_encoder:
            args.append(f"video_encoder={self.video_encoder}")
        self.server_proc = self.adb.popen(*args)
        threading.Thread(target=self._pump_server_log, daemon=True).start()

        self.video_sock = self._connect_first()
        if self.audio:
            self.audio_sock = socket.create_connection(("127.0.0.1", self.port), timeout=5)
            self.audio_sock.settimeout(None)
        self.control_sock = socket.create_connection(("127.0.0.1", self.port), timeout=5)
        self.control_sock.settimeout(None)
        self.control_sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

        name = _recv_exact(self.video_sock, 64)
        self.device_name = name.split(b"\0", 1)[0].decode("utf-8", "replace")
        codec = struct.unpack(">I", _recv_exact(self.video_sock, 4))[0]
        if codec == 0 or codec == 1:
            raise DeviceError("The phone refused to start video capture (see log above).")
        if codec != CODECS[self.codec][0]:
            raise DeviceError(f"Unexpected video codec 0x{codec:08x}")
        self.alive = True
        threading.Thread(target=self._video_loop, daemon=True).start()
        threading.Thread(target=self._drain_control, daemon=True).start()
        if self.audio:
            threading.Thread(target=self._audio_loop, daemon=True).start()
        log(f"Connected to {self.device_name} ({self.adb.serial})")

    def _connect_first(self):
        # The server needs a moment to start listening; with adb forward the
        # TCP connect succeeds anyway, so we wait for the dummy byte.
        deadline = time.time() + 15
        while time.time() < deadline:
            if self.server_proc.poll() is not None:
                raise DeviceError("The server on the phone exited early (see log above).")
            s = None
            try:
                s = socket.create_connection(("127.0.0.1", self.port), timeout=2)
                s.settimeout(2)
                if s.recv(1) == b"\0":
                    s.settimeout(None)
                    s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                    return s
            except OSError:
                pass
            if s:
                s.close()
            time.sleep(0.1)
        raise DeviceError("Timed out waiting for the phone.")

    def _pump_server_log(self):
        p = self.server_proc
        for line in p.stdout:
            line = line.rstrip()
            if line:
                log("[phone]", line)

    def stop(self):
        self.alive = False
        for s in (self.video_sock, self.audio_sock, self.control_sock):
            try:
                if s:
                    s.close()
            except OSError:
                pass
        if self.server_proc and self.server_proc.poll() is None:
            self.server_proc.terminate()
        try:
            self.adb.run("forward", "--remove", f"tcp:{self.port}", check=False, timeout=5)
        except Exception:
            pass

    # -- video
    def _video_loop(self):
        """Reads and decodes video. Resizing runs on a second thread
        (_convert_loop), so decoding never waits for it and the two run in
        parallel (both release the GIL)."""
        import av
        threading.Thread(target=self._convert_loop, daemon=True).start()
        try:
            decoder = self._new_decoder(av, CODECS[self.codec][1], self.hw_decode)
            config = b""
            errors = 0
            while self.alive:
                header = _recv_exact(self.video_sock, 12)
                if header[0] & 0x80:                      # session packet
                    w, h = struct.unpack(">II", header[4:12])
                    self.video_size = (w, h)
                    log(f"Video size {w}x{h}")
                    continue
                pts_flags, size = struct.unpack(">QI", header)
                payload = _recv_exact(self.video_sock, size)
                t_recv = time.perf_counter()
                if pts_flags & (1 << 62):                 # config packet (SPS/PPS)
                    config = payload
                    self.last_config = payload
                    continue
                if config:
                    payload = config + payload
                    config = b""
                try:
                    frames = decoder.decode(av.Packet(payload))
                    errors = 0
                except av.error.FFmpegError as e:
                    errors += 1
                    if self.decoder_kind != "software" and errors >= 3:
                        log(f"GPU decoding failed ({e}); switching to CPU decoding")
                        decoder = self._new_decoder(av, CODECS[self.codec][1], "off")
                        config = self.last_config
                    continue
                if not frames:
                    continue
                with self._frame_cv:
                    self.latest_frame = frames[-1]
                    self.latest_times = (t_recv, time.perf_counter())
                    self.decoded += 1
                    self._frame_cv.notify()
        except Exception as e:  # noqa: BLE001
            if self.alive:
                self.error = str(e)
                log("Video stopped:", e)
            self.alive = False
            with self._frame_cv:
                self._frame_cv.notify()

    def _convert_loop(self):
        """Turns the newest decoded frame into window-sized RGB. Frames that
        arrive while it's busy are skipped: showing the newest keeps delay low."""
        done = 0
        while self.alive:
            with self._frame_cv:
                while self.alive and self.decoded == done:
                    self._frame_cv.wait(0.5)
                frame, n, times = self.latest_frame, self.decoded, self.latest_times
            if not self.alive or frame is None:
                continue
            self.skipped += max(0, n - done - 1)
            done = n
            tw, th = self.target_size
            if tw <= 0 or th <= 0:
                continue
            try:
                rgb = frame.reformat(width=tw, height=th, format="rgb24",
                                     interpolation=self.scale_filter).to_ndarray()
            except Exception as e:  # noqa: BLE001
                log("Resize failed:", e)
                continue
            self.latest_rgb = ((tw, th), rgb.tobytes())
            self.rgb_times = times + (time.perf_counter(),)   # received, decoded, resized
            self.frame_id += 1

    def _new_decoder(self, av, name, hw="auto"):
        dec = None
        self.decoder_kind = "software"
        if hw != "off" and os.name == "nt":
            from av.codec.hwaccel import HWAccel, hwdevices_available
            have = hwdevices_available()
            for kind in ("d3d11va", "dxva2"):
                if kind in have:
                    try:
                        dec = av.CodecContext.create(
                            name, "r", hwaccel=HWAccel(kind, allow_software_fallback=True))
                        self.decoder_kind = kind
                        break
                    except Exception as e:  # noqa: BLE001
                        log(f"GPU decoding ({kind}) unavailable: {e}")
        if dec is None:
            dec = av.CodecContext.create(name, "r")
            try:
                dec.thread_type = "SLICE"   # frame threading adds frames of delay
            except Exception:
                pass
        try:
            from av.codec.context import Flags
            dec.flags |= Flags.low_delay    # output each frame as soon as it's decoded
        except Exception:
            pass
        log(f"Video decoding: {self.decoder_kind}")
        return dec

    def _audio_loop(self):
        try:
            codec = struct.unpack(">I", _recv_exact(self.audio_sock, 4))[0]
            if codec in (0, 1):
                self.audio_status = "unavailable"
                log("The phone could not capture sound (needs Android 11+, and on "
                    "Android 11 the phone must be unlocked when the app starts). "
                    "Sound stays on the phone.")
                return
            if codec != 0x00726177:
                log(f"Unexpected audio codec 0x{codec:08x}, no PC sound")
                return
            self.audio_status = "on"
            while self.alive:
                pts_flags, size = struct.unpack(">QI", _recv_exact(self.audio_sock, 12))
                pcm = _recv_exact(self.audio_sock, size)
                if pts_flags & (1 << 62):           # config packet, nothing for raw
                    continue
                if self.on_audio:
                    self.on_audio(pcm)
        except Exception as e:  # noqa: BLE001
            if self.alive:
                log("Sound stopped:", e)
            self.audio_status = "stopped"

    def _drain_control(self):
        # The phone may send clipboard / other messages back; we ignore them.
        try:
            while self.alive:
                if not self.control_sock.recv(4096):
                    break
        except OSError:
            pass

    # -- control
    def _send(self, data):
        if not self.alive:
            return
        with self._send_lock:
            try:
                self.control_sock.sendall(data)
            except OSError as e:
                self.error = str(e)
                self.alive = False

    def send_raw(self, data):
        self._send(data)

    def touch(self, action, pointer_id, x, y):
        """x, y in video pixels. Ignored by the phone if the size is stale."""
        w, h = self.video_size
        if not w:
            return
        x = int(min(max(x, 0), w - 1))
        y = int(min(max(y, 0), h - 1))
        self._send(struct.pack(">BBqiiHHHii", MSG_INJECT_TOUCH, action, pointer_id,
                               x, y, w, h, 0xFFFF, 0, 0))

    def back(self):
        for action in (0, 1):
            self._send(struct.pack(">BB", MSG_BACK_OR_SCREEN_ON, action))

    def set_screen_power(self, on):
        self._send(struct.pack(">BB", MSG_SET_DISPLAY_POWER, 1 if on else 0))


# --------------------------------------------------------------- wifi

def phone_wifi_ip(adb):
    out = adb.run("shell", "ip", "-f", "inet", "addr", "show", "wlan0", check=False)
    for line in out.splitlines():
        line = line.strip()
        if line.startswith("inet "):
            return line.split()[1].split("/")[0]
    out = adb.run("shell", "ip", "route", check=False)
    for line in out.splitlines():
        if "wlan" in line and " src " in line:
            return line.split(" src ")[1].split()[0]
    return ""


def setup_wifi(adb, port=5555):
    """Phone must be on USB once. Switches adb to TCP and connects."""
    usb = [s for s, st in adb.devices() if st == "device" and ":" not in s]
    if not usb:
        raise DeviceError("Plug the phone in with USB first (USB debugging on).")
    adb.serial = usb[0]
    ip = phone_wifi_ip(adb)
    if not ip:
        raise DeviceError("Could not find the phone's Wi-Fi IP. Is Wi-Fi on?")
    adb.run("tcpip", str(port))
    time.sleep(2)
    addr = f"{ip}:{port}"
    for _ in range(5):
        if adb.connect(addr):
            return addr
        time.sleep(1)
    raise DeviceError(f"adb connect {addr} failed. Are the PC and phone on the same Wi-Fi?")
