//! The program that reads the camera: `kinescope-service --camera FILE`. The service starts it when something needs the camera,
//! tells it over its standard input what to do, and ends it by closing that. A process of its own, so that the camera is free
//! again whatever happens.

use super::cutout::Cutout;
use kinescope_core::camera::{Device, Place, Writer};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

/// A line of JSON
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wish {
    pub device: Device,
    pub cut_out: bool,
    pub mirror: bool,
    pub size: u32,
    pub x: u32,
    pub y: u32,
}

/// Ends with an error message in the last line, if it isn't told to end.
pub fn run(file: &Path) -> Result<(), String> {
    let mut lines = std::io::BufReader::new(std::io::stdin()).lines();
    let mut read = move || lines.next()?.ok().and_then(|l| serde_json::from_str::<Wish>(&l).ok());
    let first = read().ok_or("Nobody said which camera to use")?;
    let device = first.device.clone();
    let mut source = open(&device)?;
    let mut pictures = source.stdout.take().expect("piped");
    let errors = source.stderr.take().expect("piped");
    let last = Arc::new(Mutex::new(String::new()));
    let l = last.clone();
    let listener = std::thread::spawn(move || {
        for line in std::io::BufReader::new(errors).lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()) {
            *l.lock().unwrap() = line;
        }
    });
    let wish = Arc::new(Mutex::new(first));
    let source = Arc::new(Mutex::new((source, false)));
    let (w, s) = (wish.clone(), source.clone());
    std::thread::spawn(move || {
        while let Some(new) = read() {
            *w.lock().unwrap() = new;
        }
        let mut s = s.lock().unwrap();
        s.1 = true;
        let _ = s.0.kill();
    });

    let (width, height) = (device.width as usize, device.height as usize);
    let mut writer = None;
    let mut picture = vec![0; width * height * 4];
    let mut cutout: Option<Cutout> = None;
    while pictures.read_exact(&mut picture).is_ok() {
        let wish = wish.lock().unwrap().clone();
        if wish.mirror {
            picture.chunks_exact_mut(width * 4).for_each(mirror);
        }
        if wish.cut_out {
            cutout.get_or_insert_with(Cutout::new).apply(&mut picture, width, height);
        } else {
            cutout = None;
        }
        // Only now, as whoever sees the file expects pictures in it
        if writer.is_none() {
            writer = Some(Writer::new(file, device.width, device.height).map_err(|e| format!("The pictures can't be shared: {e}"))?);
        }
        let place = Place { size: wish.size, x: wish.x, y: wish.y };
        writer.as_mut().expect("just made").write(&picture, place, now()).map_err(|e| format!("The pictures can't be shared: {e}"))?;
    }
    drop(writer);
    let told = {
        let mut s = source.lock().unwrap();
        let _ = s.0.kill();
        let _ = s.0.wait();
        s.1
    };
    if told {
        return Ok(());
    }
    let _ = listener.join();
    let why = last.lock().unwrap().clone();
    Err(explain(&why, &device.name))
}

/// Milliseconds of the clock that the engine looks at too
fn now() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

/// FFmpeg gets the pictures from the camera, as it knows how to unpack them.
fn open(d: &Device) -> Result<Child, String> {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin"]);
    match std::env::var("KINESCOPE_CAMERA_INPUT") {
        // For tests, on computers without a camera
        Ok(input) => {
            c.args(input.split_whitespace());
        }
        Err(_) => {
            c.args(["-fflags", "nobuffer", "-flags", "low_delay", "-f", "v4l2", "-input_format", if d.mjpeg { "mjpeg" } else { "yuyv422" }]);
            c.args(["-framerate", &d.fps.to_string(), "-video_size", &format!("{}x{}", d.width, d.height), "-i"]).arg(&d.path);
        }
    }
    c.args(["-an", "-vf", &format!("scale={}:{}", d.width, d.height), "-fps_mode", "passthrough", "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "The camera needs FFmpeg, which is missing".into(),
        _ => format!("FFmpeg could not be started: {e}"),
    })
}

fn mirror(row: &mut [u8]) {
    let (pixels, _) = row.as_chunks_mut::<4>();
    pixels.reverse();
}

fn explain(error: &str, name: &str) -> String {
    let what = if error.contains("busy") {
        "is used by another app"
    } else if error.contains("Permission denied") {
        "may not be used by this account"
    } else if error.contains("No such") || error.is_empty() {
        "is not there any more"
    } else {
        return format!("The camera {name} does not work: {error}");
    };
    format!("The camera {name} {what}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_around() {
        let mut row = [1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3];
        mirror(&mut row);
        assert_eq!(row, [3, 3, 3, 3, 2, 2, 2, 2, 1, 1, 1, 1]);
    }

    #[test]
    fn explains() {
        assert_eq!(explain("[in#0 @ 0x55] Error opening input: Device or resource busy", "C920"), "The camera C920 is used by another app");
        assert_eq!(explain("", "C920"), "The camera C920 is not there any more");
    }
}
