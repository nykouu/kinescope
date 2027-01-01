//! Cuts real files. Skipped where FFmpeg isn't installed.

use kinescope_core::clips::{self, Info};
use kinescope_core::cut::{self, Crop, Cut, Edit, Voice};
use kinescope_core::export::{self, Audio, Detail, Export, File, Video};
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

fn voices(tracks: &[(usize, &str)]) -> Vec<Voice> {
    tracks.iter().map(|(index, name)| Voice { index: *index, name: name.to_string(), parts: vec![] }).collect()
}

fn cut(from: &Path, info: &Info, cut: &Cut) -> (PathBuf, Info) {
    let (to, hidden) = clips::cut_names(from, from.parent().unwrap(), &cut.extension(info, from).unwrap());
    let mut room = Some(1.0);
    for _ in 0..4 {
        let Some(r) = room else { break };
        let done = cut.ways(from, info, &hidden, r).unwrap().iter().any(|args| {
            let out = Command::new("ffmpeg").args(args).output().unwrap();
            if !out.status.success() {
                eprintln!("{}", String::from_utf8_lossy(&out.stderr));
            }
            out.status.success()
        });
        assert!(done, "{from:?} {cut:?}");
        room = cut.less(r, std::fs::metadata(&hidden).unwrap().len());
    }
    assert_eq!(room, None, "too large: {from:?} {cut:?}");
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

        let key = cut::key_frame(&from, &info, 5.0).unwrap();
        near(key, 4.0, 0.05);
        let tracks = voices(&[(2, "Voice: Zoë = 1"), (0, "Game")]);
        let (path, fast) =
            cut(&from, &info, &Cut { parts: vec![(key, 8.0)], crop: None, exact: false, tracks: tracks.clone(), mix: false, ..Default::default() });
        near(fast.seconds, 4.0, 0.2);
        assert_eq!(fast.video, info.video);
        assert_eq!(fast.audio.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Voice: Zoë = 1", "Game"], "{name}");
        near(pitch(&path, 0), 1200.0, 5.0);
        near(pitch(&path, 1), 300.0, 5.0);
        assert!(path.file_name().unwrap().to_str().unwrap().contains(" trimmed."));

        let (_, exact) = cut(&from, &info, &Cut { parts: vec![(5.0, 8.0)], crop: None, exact: true, tracks: tracks.clone(), mix: false, ..Default::default() });
        near(exact.seconds, 3.0, 0.2);
        assert_eq!((exact.video.as_str(), exact.audio.len()), (info.video.as_str(), 2));

        let (mixed_path, mixed) = cut(&from, &info, &Cut { parts: vec![(key, 8.0)], crop: None, exact: false, tracks, mix: true, ..Default::default() });
        assert_eq!(mixed.audio.len(), 1);
        assert!(jumps(&mixed_path) < 0.05, "{name} is noise");
        assert_eq!((mixed.audio[0].codec.as_str(), mixed.audio[0].name.as_str()), (info.audio[0].codec.as_str(), "Voice: Zoë = 1 + Game"));
        near(mixed.seconds, 4.0, 0.2);

        let small = Cut {
            parts: vec![(5.0, 8.0)],
            crop: None,
            exact: true,
            tracks: voices(&[(0, "A"), (1, "B")]),
            mix: false,
            limit: Some(250_000),
            export: Export { size: 1, ..Default::default() },
        };
        let (path, small) = cut(&from, &info, &small);
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size <= 250_000, "{name}: {size}");
        // The formats of the clip, except for those that would take all of the space
        let sound = match info.audio[0].codec.as_str() {
            c @ ("opus" | "ac3") => c,
            _ => "aac",
        };
        let video = if info.video == "vp9" { "h264" } else { info.video.as_str() };
        assert_eq!(
            (small.video.as_str(), small.audio.len(), small.audio[0].codec.as_str(), path.extension().unwrap().to_str()),
            (video, 1, sound, Some("mp4")),
            "{name}"
        );
        near(small.seconds, 3.0, 0.2);

        let (_, silent) = cut(&from, &info, &Cut { parts: vec![(0.0, 3.0)], crop: None, exact: false, tracks: vec![], mix: false, ..Default::default() });
        assert!(silent.audio.is_empty());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lighter_copy() {
    let dir = std::env::temp_dir().join(format!("kinescope-lighter-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(from) = sample(&dir, "a.mp4", "libx264", "aac") else { return eprintln!("FFmpeg is missing") };
    let info = clips::info(&from).unwrap();
    let to = dir.join("light.mkv");
    let make = |i: &Info| {
        let done = cut::lighter(&from, i, &to).iter().any(|a| Command::new("ffmpeg").args(a).status().unwrap().success());
        assert!(done);
        clips::info(&to).unwrap()
    };
    let same = make(&info);
    assert_eq!((same.width, same.height, same.video.as_str(), same.audio.len()), (info.width, info.height, "h264", 1));
    near(same.seconds, info.seconds, 0.1);
    near(same.fps, info.fps, 0.5);
    // Large ones get smaller, in the same shape.
    let mut large = info.clone();
    (large.width, large.height) = (5120, 1440);
    let large = make(&large);
    assert_eq!((large.width, large.height), (2716, 764));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn other_formats() {
    let dir = std::env::temp_dir().join(format!("kinescope-formats-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(from) = sample(&dir, "a.mp4", "libx264", "aac") else { return eprintln!("FFmpeg is missing") };
    let info = clips::info(&from).unwrap();
    let mut edit = Edit::new(&info);
    edit.mix = false;
    edit.end = 2.0;
    let make = |e: &Export, exact| {
        let (path, new) = cut(&from, &info, &edit.cut(exact, e));
        near(new.seconds, 2.0, 0.2);
        let codecs = (new.video.clone(), new.audio[0].codec.clone(), path.extension().unwrap().to_str().unwrap().to_owned());
        (codecs, new)
    };
    let is = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
    let works = export::available();
    eprintln!("This computer makes {works:?}");
    assert!(!works.is_empty());

    // Discord: AV1 if there is an encoder, or else the next one. Exact, as this one would fit already.
    let discord = export::presets().into_iter().find(|p| p.size == 20).unwrap();
    assert_eq!(make(&discord, true).0, is(works[0], "opus", "mp4"));
    assert_eq!(make(&discord, false).0, is("h264", "opus", "mp4"), "small enough as it is");

    for (video, codec) in [(Video::Av1, "av1"), (Video::Hevc, "hevc"), (Video::H264, "h264")].into_iter().filter(|(_, c)| works.contains(c)) {
        for (size, detail) in [(0, Detail::High), (0, Detail::Small), (3, Detail::High)] {
            let e = Export { video, size, detail, audio: Audio::Mp3, height: 120, fps: 15, file: File::Mkv, ..Default::default() };
            let (codecs, new) = make(&e, false);
            assert_eq!(codecs, is(codec, "mp3", "mkv"));
            assert_eq!((new.width, new.height, new.fps.round()), (214, 120, 15.0));
            assert_eq!(new.audio.len(), if size == 0 { 3 } else { 1 });
        }
    }
    // Only the sound
    for (audio, codec) in [(Audio::Opus, "opus"), (Audio::Ac3, "ac3"), (Audio::Flac, "flac"), (Audio::Pcm, "pcm_s24le")] {
        assert_eq!(make(&Export { audio, ..Default::default() }, false).0, is("h264", codec, "mp4"));
    }
    assert_eq!(make(&Export { file: File::Mov, audio: Audio::Pcm, ..Default::default() }, false).0, is("h264", "pcm_s24le", "mov"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn listening_and_hdr() {
    let dir = std::env::temp_dir().join(format!("kinescope-hdr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(from) = sample(&dir, "sound.mp4", "libx264", "aac") else { return eprintln!("FFmpeg is missing") };
    let mix = dir.join("mix.mka");
    assert!(Command::new("ffmpeg").args(cut::listen(&from, &voices(&[(2, "")]), &mix)).status().unwrap().success());
    near(pitch(&mix, 0), 1200.0, 15.0);
    assert!(Command::new("ffmpeg").args(cut::listen(&from, &voices(&[(0, ""), (2, "")]), &mix)).status().unwrap().success());
    let loud = |p: &Path, t| samples(p, t).iter().map(|s| f64::from(s * s)).sum::<f64>();
    near(loud(&mix, 0) / loud(&from, 0), 2.0, 0.1);

    // (newer versions of FFmpeg take the colors from the picture, not from the options)
    const HDR: &str = "color=0x606060:s=320x180:r=30:d=4,format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc";
    let from = dir.join("hdr.mp4");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", HDR, "-c:v", "libx265", "-x265-params", "log-level=error"])
        .args(["-pix_fmt", "yuv420p10le", "-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"])
        .arg(&from)
        .status();
    assert!(made.unwrap().success());
    let info = clips::info(&from).unwrap();
    assert!(info.hdr);
    assert!(clips::frame(&from, 1.0, 90, true).unwrap().starts_with(&[0xff, 0xd8]));
    let whole = Cut { parts: vec![(1.0, 3.0)], crop: None, exact: true, tracks: vec![], mix: false, ..Default::default() };
    assert!(cut(&from, &info, &whole).1.hdr, "stays HDR");
    assert!(!cut(&from, &info, &Cut { limit: Some(10_000_000), ..whole.clone() }).1.hdr, "ordinary colors for sharing");
    let as_h264 = Cut { export: Export { video: Video::H264, ..Default::default() }, ..whole.clone() };
    assert!(!cut(&from, &info, &as_h264).1.hdr, "H.264 has no HDR");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The moments when the picture turns white, and when the sound begins
fn flashes(path: &Path) -> (Vec<f64>, Vec<f64>) {
    let read = |args: &[&str]| Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(path).args(args).output().unwrap().stdout;
    let picture = read(&["-map", "0:v", "-vf", "fps=100,scale=1:1,format=gray", "-f", "rawvideo", "-"]);
    let sound = read(&["-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]);
    let loud: Vec<bool> =
        sound.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b).abs()).collect::<Vec<_>>().chunks(480).map(|c| c.iter().any(|v| *v > 0.05)).collect();
    let white: Vec<bool> = picture.iter().map(|v| *v > 128).collect();
    let starts = |v: &[bool]| (0..v.len()).filter(|i| v[*i] && (*i == 0 || !v[i - 1])).map(|i| i as f64 / 100.0).collect();
    (starts(&white), starts(&loud))
}

#[test]
fn several_parts() {
    let dir = std::env::temp_dir().join(format!("kinescope-parts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let from = dir.join("beeps.mp4");
    // White with a beep for the first fifth of every second
    let beep = |f: u32| format!("aevalsrc='0.4*sin(2*PI*{f}*t)*lt(mod(t,1),0.2)':s=48000:d=20");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=black:s=640x360:r=60:d=20,drawbox=c=white:t=fill:enable=lt(mod(t\\,1)\\,0.2)"])
        .args(["-f", "lavfi", "-i", &beep(500), "-f", "lavfi", "-i", &beep(2000), "-map", "0", "-map", "1", "-map", "2"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&from)
        .status();
    match made {
        Ok(s) => assert!(s.success()),
        Err(_) => return eprintln!("FFmpeg is missing"),
    }
    let info = clips::info(&from).unwrap();
    let mut edit = Edit::new(&info);
    edit.mix = false;
    // Keeps 0.5 to 3.5, 7.25 to 9.25 and 15 to 19
    for t in [3.5, 7.25, 9.25, 15.0] {
        assert!(edit.picture.split(t));
    }
    (edit.picture.0[1].level, edit.picture.0[3].level) = (0, 0);
    (edit.start, edit.end) = (0.5, 19.0);
    edit.crop = Some(Crop::with_shape(&info, 9, 16));
    // The second track is silent for the last part.
    edit.tracks[1].lane.split(15.0);
    edit.tracks[1].lane.0[1].level = 0;
    for limit in [0, 20] {
        let (path, new) = cut(&from, &info, &edit.cut(false, &Export { size: limit, ..Default::default() }));
        near(new.seconds, 9.0, 0.1);
        assert_eq!((new.width, new.height, new.audio.len()), (202, 360, if limit > 0 { 1 } else { 2 }));
        let (white, loud) = flashes(&path);
        let wanted = [0.5, 1.5, 2.5, 3.75, 4.75, 5.0, 6.0, 7.0, 8.0];
        assert_eq!((white.len(), loud.len()), (wanted.len(), wanted.len()), "{white:?} {loud:?}");
        for ((w, l), t) in white.iter().zip(&loud).zip(wanted) {
            near(*w, t, 0.04);
            near(*l, t, 0.03);
        }
        if limit == 0 {
            let last = |track: &str| {
                let args = ["-map", track, "-ss", "5", "-ac", "1", "-f", "f32le", "-"];
                let out = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&path).args(args).output().unwrap().stdout;
                out.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b).abs()).fold(0.0, f32::max)
            };
            assert!(last("0:a:0") > 0.3 && last("0:a:1") < 0.02, "{} {}", last("0:a:0"), last("0:a:1"));
        }
    }

    // Only quieter: the picture stays as it is.
    let mut quiet = Edit::new(&info);
    quiet.mix = false;
    quiet.tracks[0].volume = 25;
    let (path, new) = cut(&from, &info, &quiet.cut(false, &Export::default()));
    assert_eq!((new.width, new.audio.len()), (640, 2));
    let loudest = |p: &Path| cut::waveform(p, 0, 20.0, 100, || true).into_iter().fold(0.0, f32::max);
    near(f64::from(loudest(&path) / loudest(&from)), 0.25, 0.03);
    let wave = cut::waveform(&from, 0, 20.0, 100, || true);
    assert!(wave.iter().enumerate().all(|(i, v)| (*v > 0.2) == (i % 5 == 0)), "{wave:?}");
    // It is small enough already.
    assert!(edit.cut(false, &Export::default()).ways(&from, &info, &path, 1.0).unwrap().iter().all(|w| !w.contains(&"copy".into())));
    let whole = Edit::new(&info).cut(false, &Export { size: 20, ..Default::default() });
    assert!(whole.fits_as_it_is(&info));
    assert_eq!(cut(&from, &info, &whole).1.audio.len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}
