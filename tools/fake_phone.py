"""A fake phone for testing CODM PC without a real device.

Plays the part of `adb` and of the scrcpy v5.0.1 server: streams an H.264
file as the phone screen (plus silent raw audio) and writes every control
message the app sends (touches, back, screen power) to a log.

    tools/fake_phone.py install <app_dir> <video.h264>   # puts a fake adb in <app_dir>/bin
Make the test video with:
    ffmpeg -f lavfi -i testsrc2=size=1600x720:rate=60 -t 6 -c:v libx264 -bf 0 \
        -x264-params slices=1 video.h264
"""
import os, socket, stat, struct, sys, threading, time

HERE = os.path.abspath(__file__)


def nal_units(data):
    i, n = 0, len(data)
    starts = []
    while True:
        j = data.find(b"\x00\x00\x01", i)
        if j < 0:
            break
        s = j - 1 if j > 0 and data[j - 1] == 0 else j
        starts.append((s, j + 3))
        i = j + 3
    for k, (s, body) in enumerate(starts):
        end = starts[k + 1][0] if k + 1 < len(starts) else n
        yield data[s:end], data[body] & 0x1F


def access_units(data):
    """(is_config, bytes) packets: SPS+PPS as config, one frame per packet."""
    config, pending = b"", b""
    for nal, t in nal_units(data):
        if t in (7, 8):
            config += nal
        elif t in (1, 5):
            if config:
                yield True, config
                config = b""
            yield False, pending + nal
            pending = b""
        else:
            pending += nal


def run_server(args):
    opts = dict(a.split("=", 1) for a in args if "=" in a)
    video_path = os.environ["FAKE_VIDEO"]
    log_path = os.environ["FAKE_LOG"]
    w, h = int(os.environ.get("FAKE_W", "1600")), int(os.environ.get("FAKE_H", "720"))
    audio = opts.get("audio") == "true"
    port = 27199
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", port))
    srv.listen(4)
    print("fake server listening, options:", opts, flush=True)
    video, _ = srv.accept()
    video.sendall(b"\0")
    a = srv.accept()[0] if audio else None
    control, _ = srv.accept()
    video.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    log = open(log_path, "a", buffering=1)

    def control_reader():
        buf = b""
        while True:
            d = control.recv(4096)
            if not d:
                return
            buf += d
            while buf:
                t = buf[0]
                if t == 2 and len(buf) >= 32:
                    _, action, pid, x, y, sw, sh, pr, _, _ = struct.unpack(">BBqiiHHHii", buf[:32])
                    log.write(f"{time.time():.4f} touch {action} {pid} {x} {y} {sw}x{sh}\n")
                    buf = buf[32:]
                elif t in (4, 10) and len(buf) >= 2:
                    log.write(f"{time.time():.4f} msg {t} {buf[1]}\n")
                    buf = buf[2:]
                elif t in (12, 13, 14):
                    log.write(f"{time.time():.4f} uhid {t} {buf[:16].hex()}\n")
                    buf = b""
                else:
                    if t not in (2, 4, 10):
                        log.write(f"{time.time():.4f} unknown {buf[:8].hex()}\n")
                        buf = b""
                    break

    threading.Thread(target=control_reader, daemon=True).start()

    def audio_writer():
        a.sendall(struct.pack(">I", 0x00726177))
        pcm = bytes(1920)            # 10 ms of 48 kHz stereo silence
        pts = 0
        while True:
            a.sendall(struct.pack(">QI", pts, len(pcm)) + pcm)
            pts += 10000
            time.sleep(0.01)

    if a:
        threading.Thread(target=audio_writer, daemon=True).start()

    video.sendall(b"Fake Phone".ljust(64, b"\0") + struct.pack(">I", 0x68323634))
    video.sendall(struct.pack(">BBBBII", 0x80, 0, 0, 0, w, h))
    packets = list(access_units(open(video_path, "rb").read()))
    pts, t0, n = 0, time.perf_counter(), 0
    while True:
        for is_config, data in packets:
            flags = (1 << 62) if is_config else pts
            video.sendall(struct.pack(">QI", flags, len(data)) + data)
            if not is_config:
                n += 1
                pts += 16666
                delay = t0 + n / 60 - time.perf_counter()
                if delay > 0:
                    time.sleep(delay)


def fake_adb(argv):
    args = argv[1:]
    if args[:1] == ["-s"]:
        args = args[2:]
    if args[:1] == ["devices"]:
        print("List of devices attached\nFAKE123\tdevice product:fake model:Fake_Phone device:fake\n")
    elif args[:1] == ["shell"] and "app_process" in args:
        run_server(args)
    elif args[:1] == ["shell"]:
        print("  mCurrentFocus=Window{1 u0 com.garena.game.codm/com.unity.MainActivity}")
    # push, forward, connect...: nothing to do


def install(app_dir, video):
    tools = os.path.join(app_dir, "bin", "platform-tools")
    os.makedirs(tools, exist_ok=True)
    adb = os.path.join(tools, "adb")
    with open(adb, "w") as f:
        f.write(f"#!/bin/sh\nexport FAKE_VIDEO='{os.path.abspath(video)}'\n"
                f"export FAKE_LOG='{os.path.abspath(os.path.join(app_dir, 'fake_control.log'))}'\n"
                f"exec python3 -u '{HERE}' adb \"$@\"\n")
    os.chmod(adb, os.stat(adb).st_mode | stat.S_IEXEC)
    open(os.path.join(app_dir, "bin", "scrcpy-server-v5.0.1"), "wb").close()
    print("fake adb installed at", adb)


if __name__ == "__main__":
    if sys.argv[1] == "install":
        install(sys.argv[2], sys.argv[3])
    elif sys.argv[1] == "adb":
        fake_adb(sys.argv[1:])
