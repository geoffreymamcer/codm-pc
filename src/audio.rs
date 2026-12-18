//! Plays the phone's game sound on the PC (raw 48 kHz 16-bit stereo PCM
//! from the scrcpy server), keeping only a small buffer so it stays in sync
//! with the picture.

use sdl3_sys::everything::*;
use std::sync::Mutex;

const RATE: i32 = 48_000;
const FRAME_BYTES: i32 = 4; // 16-bit stereo
const BYTES_PER_MS: i32 = RATE * FRAME_BYTES / 1000;

struct Stream(*mut SDL_AudioStream);
// SDL audio streams are thread-safe.
unsafe impl Send for Stream {}
unsafe impl Sync for Stream {}

pub struct AudioPlayer {
    stream: Stream,
    target: i32,
    max: i32,
    priming: Mutex<bool>,
}

impl AudioPlayer {
    /// Needs SDL initialized with the audio subsystem.
    pub fn new(buffer_ms: u32) -> Result<AudioPlayer, String> {
        let spec = SDL_AudioSpec { format: SDL_AUDIO_S16LE, channels: 2, freq: RATE };
        let stream =
            unsafe { SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec, None, std::ptr::null_mut()) };
        if stream.is_null() {
            return Err(crate::gfx::sdl_error());
        }
        let target = buffer_ms as i32 * BYTES_PER_MS;
        crate::log!("PC audio on");
        Ok(AudioPlayer {
            stream: Stream(stream),
            target,
            max: (target * 3).max(120 * BYTES_PER_MS),
            priming: Mutex::new(true),
        })
    }

    pub fn push(&self, pcm: &[u8]) {
        let s = self.stream.0;
        unsafe {
            let queued = SDL_GetAudioStreamQueued(s);
            let mut priming = self.priming.lock().unwrap();
            if queued == 0 && !*priming {
                // ran dry (Wi-Fi hiccup): build up the small buffer again
                SDL_PauseAudioStreamDevice(s);
                *priming = true;
            }
            if queued > self.max {
                // we fell behind: drop the old sound so it doesn't lag the picture
                SDL_ClearAudioStream(s);
            }
            SDL_PutAudioStreamData(s, pcm.as_ptr().cast(), pcm.len() as i32);
            if *priming && SDL_GetAudioStreamQueued(s) >= self.target {
                SDL_ResumeAudioStreamDevice(s);
                *priming = false;
            }
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        unsafe { SDL_DestroyAudioStream(self.stream.0) };
    }
}
