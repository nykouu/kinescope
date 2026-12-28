//! Short sounds for those who can't see that a recording starts or ends, because a game covers the screen.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::ptr::null;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub enum Sound {
    Start,
    Stop,
    Saved,
}

/// Longer than any of them. Without a sound server nothing waits.
const PATIENCE: Duration = Duration::from_millis(900);

impl Sound {
    /// 16 bit samples, one channel, 48000 a second. sounds/make.py makes them.
    fn samples(self) -> &'static [u8] {
        let file: &[u8] = match self {
            Sound::Start => include_bytes!("../sounds/start.wav"),
            Sound::Stop => include_bytes!("../sounds/stop.wav"),
            Sound::Saved => include_bytes!("../sounds/saved.wav"),
        };
        &file[44..]
    }

    /// Returns when it has been heard, or when that takes too long.
    pub async fn play(self) {
        // For tests, which are silent
        if let Some(file) = std::env::var_os("KINESCOPE_SOUNDS") {
            use std::io::Write;
            let file = std::fs::OpenOptions::new().append(true).create(true).open(file);
            let _ = file.and_then(|mut f| writeln!(f, "{self:?}"));
            return;
        }
        let (tx, done) = tokio::sync::oneshot::channel();
        // A thread of its own: a sound server that hangs may not keep the service from ending.
        std::thread::spawn(move || {
            if let Err(e) = play(self.samples()) {
                eprintln!("sound: {e}");
            }
            let _ = tx.send(());
        });
        let _ = tokio::time::timeout(PATIENCE, done).await;
    }
}

/// pa_sample_spec
#[repr(C)]
struct Format {
    kind: c_int,
    rate: u32,
    channels: u8,
}

/// pa_buffer_attr. The largest number leaves the choice to the server.
#[repr(C)]
struct Buffer {
    longest: u32,
    target: u32,
    before_start: u32,
    least_request: u32,
    fragment: u32,
}

const S16LE: c_int = 3;
const PLAYBACK: c_int = 1;

// The engine needs this library too, and PipeWire understands it.
#[link(name = "pulse-simple")]
#[link(name = "pulse")]
extern "C" {
    #[allow(clippy::too_many_arguments)]
    fn pa_simple_new(
        server: *const c_char,
        name: *const c_char,
        direction: c_int,
        device: *const c_char,
        stream: *const c_char,
        format: *const Format,
        channels: *const c_void,
        buffer: *const Buffer,
        error: *mut c_int,
    ) -> *mut c_void;
    fn pa_simple_write(s: *mut c_void, data: *const c_void, bytes: usize, error: *mut c_int) -> c_int;
    fn pa_simple_drain(s: *mut c_void, error: *mut c_int) -> c_int;
    fn pa_simple_free(s: *mut c_void);
    fn pa_strerror(error: c_int) -> *const c_char;
}

fn play(samples: &[u8]) -> Result<(), String> {
    let format = Format { kind: S16LE, rate: 48000, channels: 1 };
    // 40 ms. By default it can be seconds, and a recording waits for its sound.
    let buffer = Buffer { longest: u32::MAX, target: 3840, before_start: u32::MAX, least_request: u32::MAX, fragment: u32::MAX };
    let mut error = 0;
    // SAFETY: as the library's documentation wants it. Every pointer is valid during its call, `s` is used only until it is
    // freed and only here, and the text of an error lives forever.
    unsafe {
        let s =
            pa_simple_new(null(), c"Kinescope".as_ptr(), PLAYBACK, null(), c"Kinescope".as_ptr(), &raw const format, null(), &raw const buffer, &raw mut error);
        if s.is_null() {
            return Err(CStr::from_ptr(pa_strerror(error)).to_string_lossy().into_owned());
        }
        let fine = pa_simple_write(s, samples.as_ptr().cast(), samples.len(), &raw mut error) >= 0 && pa_simple_drain(s, &raw mut error) >= 0;
        pa_simple_free(s);
        fine.then_some(()).ok_or_else(|| CStr::from_ptr(pa_strerror(error)).to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_as_expected() {
        for (s, file) in [
            (Sound::Start, include_bytes!("../sounds/start.wav").as_slice()),
            (Sound::Stop, include_bytes!("../sounds/stop.wav")),
            (Sound::Saved, include_bytes!("../sounds/saved.wav")),
        ] {
            assert_eq!((&file[..4], &file[36..40]), (b"RIFF".as_slice(), b"data".as_slice()));
            assert_eq!((&file[22..24], &file[24..28], &file[34..36]), ([1, 0].as_slice(), 48000u32.to_le_bytes().as_slice(), [16, 0].as_slice()));
            let long = Duration::from_secs_f64(s.samples().len() as f64 / 96000.0);
            assert!(long * 3 / 2 < PATIENCE, "{s:?} takes {long:?}");
        }
    }

    /// With SOUND_TEST=1 and a sound server
    #[test]
    fn plays() {
        if std::env::var_os("SOUND_TEST").is_none() {
            return;
        }
        for s in [Sound::Start, Sound::Stop, Sound::Saved] {
            let start = std::time::Instant::now();
            play(s.samples()).unwrap();
            eprintln!("{s:?} took {:?}", start.elapsed());
        }
    }
}
