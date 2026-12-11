"""Plays the phone's game sound on the PC (raw 48 kHz 16-bit stereo PCM
from the scrcpy server), keeping only a small buffer so it stays in sync."""

import threading

from device import log

RATE = 48000
CHANNELS = 2
FRAME_BYTES = CHANNELS * 2              # 16-bit stereo
BYTES_PER_MS = RATE * FRAME_BYTES // 1000


class AudioPlayer:
    def __init__(self, buffer_ms=50):
        import sounddevice as sd   # imported here so the app still runs without it
        self.target = buffer_ms * BYTES_PER_MS
        self.max = max(self.target * 3, 120 * BYTES_PER_MS)
        self.buf = bytearray()
        self.lock = threading.Lock()
        self.priming = True
        self.stream = sd.RawOutputStream(samplerate=RATE, channels=CHANNELS, dtype="int16",
                                         latency="low", callback=self._callback)
        self.stream.start()
        log(f"PC audio on: {sd.query_devices(kind='output')['name']}")

    def push(self, pcm):
        with self.lock:
            self.buf += pcm
            if len(self.buf) > self.max:
                # we fell behind (PC hiccup, Wi-Fi burst): drop the oldest
                # sound so it doesn't lag behind the picture
                cut = len(self.buf) - self.target
                cut -= cut % FRAME_BYTES
                del self.buf[:cut]

    def _callback(self, outdata, frames, time_info, status):
        need = frames * FRAME_BYTES
        with self.lock:
            if self.priming and len(self.buf) >= self.target:
                self.priming = False
            if self.priming or len(self.buf) < need:
                self.priming = True          # underrun: wait to refill a little
                outdata[:] = b"\0" * need
                return
            chunk = bytes(self.buf[:need])
            del self.buf[:need]
        outdata[:] = chunk

    def close(self):
        try:
            self.stream.stop()
            self.stream.close()
        except Exception:
            pass
