//! Cuts real files. Skipped where FFmpeg isn't installed.

use kinescope_core::clips::{self, Cut, Info};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Ten seconds with a key frame every two, and tones of 300, 600 and 1200 Hz as tracks.
fn sample(dir: &Path, name: &str, video: &str, audio: &str) -> Option<PathBuf> {
    let path = dir.join(name);
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=10"]);
    for f in [300, 600, 1200] {
        c.args(["-f", "lavfi", "-i", &format!("sine=f={f}:r=48000:d=10")]);
    }
    c.args(["-map", "0", "-map", "1", "-map", "2", "-map", "3", "-c:v", video, "-bf", "0", "-g", "60", "-pix_fmt", "yuv420p", "-c:a", audio]);
    // Both, like the engine
    for key in ["title", "handler_name"] {
        c.args(["-metadata:s:a:0", &format!("{key}=Desktop"), "-metadata:s:a:1", &format!("{key}=Mic")]);
    }
    if audio == "pcm_s24le" {
        c.args(["-bits_per_raw_sample:a", "24"]);
    }
    c.env("SVT_LOG", "1").arg(&path);
    match c.status() {
        Ok(s) => {
            assert!(s.success(), "{name}");
            Some(path)
        }
        Err(_) => None,
    }
}

fn cut(from: &Path, info: &Info, cut: &Cut) -> (PathBuf, Info) {
    let (to, hidden) = clips::cut_names(from, from.parent().unwrap(), cut.limit.is_some());
    let ways = if cut.limit.is_some() { cut.small_ways(from, info, &hidden, &cut.fit(info, 1.0).unwrap()) } else { cut.ways(from, info, &hidden) };
    let done = ways.iter().any(|args| {
        let out = Command::new("ffmpeg").args(args).output().unwrap();
        if !out.status.success() {
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
        }
        out.status.success()
    });
    assert!(done, "{from:?} {cut:?}");
    std::fs::rename(hidden, &to).unwrap();
    let info = clips::info(&to).unwrap();
    (to, info)
}

/// One second out of the middle of a track.
fn samples(path: &Path, track: usize) -> Vec<f32> {
    let map = format!("0:a:{track}");
    let out = Command::new("ffmpeg").args(["-v", "error", "-ss", "1", "-i"]).arg(path).args(["-t", "1", "-map", &map, "-ac", "1", "-f", "f32le", "-"]).output();
    out.unwrap().stdout.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn pitch(path: &Path, track: usize) -> f64 {
    let samples = samples(path, track);
    samples.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64 * 48000.0 / samples.len() as f64
}

/// How much the first track jumps from one sample to the next. Tones hardly do, noise does.
fn jumps(path: &Path) -> f32 {
    samples(path, 0).windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

fn near(a: f64, b: f64, by: f64) {
    assert!((a - b).abs() <= by, "{a} is not {b}");
}

#[test]
fn cuts() {
    let dir = std::env::temp_dir().join(format!("kinescope-cut-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The odd name could be taken for a pattern or an address.
    let kinds = [
        ("a%03d: b.mp4", "libx264", "aac"),
        ("b.mkv", "libx264", "flac"),
        ("c.mp4", "libsvtav1", "pcm_s24le"),
        ("d.mov", "libx265", "ac3"),
        ("e.webm", "libvpx-vp9", "libopus"),
    ];
    for (name, video, audio) in kinds {
        let Some(from) = sample(&dir, name, video, audio) else {
            eprintln!("FFmpeg is missing, so nothing was tested");
            return;
        };
        let info = clips::info(&from).unwrap();
        near(info.seconds, 10.0, 0.1);
        assert_eq!(info.audio.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Desktop", "Mic", ""], "{name}");
        assert!(clips::frame(&from, 5.0, 90, false).unwrap().starts_with(&[0xff, 0xd8]));

        let key = clips::key_frame(&from, &info, 5.0).unwrap();
        near(key, 4.0, 0.05);
        let tracks = vec![(2, "Voice: Zoë = 1".to_owned()), (0, "Game".to_owned())];
        let (path, fast) = cut(&from, &info, &Cut { start: key, end: 8.0, exact: false, tracks: tracks.clone(), mix: false, limit: None });
        near(fast.seconds, 4.0, 0.2);
        assert_eq!(fast.video, info.video);
        assert_eq!(fast.audio.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Voice: Zoë = 1", "Game"], "{name}");
        near(pitch(&path, 0), 1200.0, 5.0);
        near(pitch(&path, 1), 300.0, 5.0);
        assert!(path.file_name().unwrap().to_str().unwrap().contains(" trimmed."));

        let (_, exact) = cut(&from, &info, &Cut { start: 5.0, end: 8.0, exact: true, tracks: tracks.clone(), mix: false, limit: None });
        near(exact.seconds, 3.0, 0.2);
        assert_eq!((exact.video.as_str(), exact.audio.len()), (info.video.as_str(), 2));

        let (mixed_path, mixed) = cut(&from, &info, &Cut { start: key, end: 8.0, exact: false, tracks, mix: true, limit: None });
        assert_eq!(mixed.audio.len(), 1);
        assert!(jumps(&mixed_path) < 0.05, "{name} is noise");
        assert_eq!((mixed.audio[0].codec.as_str(), mixed.audio[0].name.as_str()), (info.audio[0].codec.as_str(), "Voice: Zoë = 1 + Game"));
        near(mixed.seconds, 4.0, 0.2);

        let small = Cut { start: 5.0, end: 8.0, exact: false, tracks: vec![(0, "A".into()), (1, "B".into())], mix: false, limit: Some(250_000) };
        let (path, small) = cut(&from, &info, &small);
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size < 260_000, "{name}: {size}");
        assert_eq!(
            (small.video.as_str(), small.audio.len(), small.audio[0].codec.as_str(), path.extension().unwrap().to_str()),
            ("h264", 1, "aac", Some("mp4"))
        );
        near(small.seconds, 3.0, 0.2);

        let (_, silent) = cut(&from, &info, &Cut { start: 0.0, end: 3.0, exact: false, tracks: vec![], mix: false, limit: None });
        assert!(silent.audio.is_empty());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn listening_and_hdr() {
    let dir = std::env::temp_dir().join(format!("kinescope-hdr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(from) = sample(&dir, "sound.mp4", "libx264", "aac") else { return eprintln!("FFmpeg is missing") };
    let mix = dir.join("mix.mka");
    assert!(Command::new("ffmpeg").args(clips::listen(&from, &[2], &mix)).status().unwrap().success());
    near(pitch(&mix, 0), 1200.0, 15.0);
    assert!(Command::new("ffmpeg").args(clips::listen(&from, &[0, 2], &mix)).status().unwrap().success());
    let loud = |p: &Path, t| samples(p, t).iter().map(|s| f64::from(s * s)).sum::<f64>();
    near(loud(&mix, 0) / loud(&from, 0), 2.0, 0.1);

    // White at 1000 nits, as an HDR display shows a light
    let from = dir.join("hdr.mp4");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=0x606060:s=320x180:r=30:d=4", "-c:v", "libx265", "-x265-params", "log-level=error"])
        .args(["-pix_fmt", "yuv420p10le", "-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"])
        .arg(&from)
        .status();
    assert!(made.unwrap().success());
    let info = clips::info(&from).unwrap();
    assert!(info.hdr);
    assert!(clips::frame(&from, 1.0, 90, true).unwrap().starts_with(&[0xff, 0xd8]));
    let whole = Cut { start: 1.0, end: 3.0, exact: true, tracks: vec![], mix: false, limit: None };
    assert!(cut(&from, &info, &whole).1.hdr, "stays HDR");
    assert!(!cut(&from, &info, &Cut { limit: Some(10_000_000), ..whole }).1.hdr, "ordinary colors for sharing");
    std::fs::remove_dir_all(dir).unwrap();
}
