//! Looks for the usual reasons why recording fails.

use kinescope_core::camera;
use kinescope_core::engine::{self, Nvidia};
use std::env;
use std::process::Command;
use zbus::blocking::{Connection, Proxy};

enum Mark {
    Good,
    Note,
    Bad,
}

pub fn run() -> Result<(), String> {
    let mut problems = 0;
    let mut say = |mark: Mark, text: String| {
        problems += matches!(mark, Mark::Bad) as u32;
        println!(
            "{} {text}",
            match mark {
                Mark::Good => "✓",
                Mark::Note => "•",
                Mark::Bad => "✗",
            }
        );
    };

    let var = |n: &str| env::var(n).unwrap_or_default();
    say(Mark::Note, format!("Desktop: {} ({})", or(&var("XDG_CURRENT_DESKTOP"), "unknown"), or(&var("XDG_SESSION_TYPE"), "unknown session type")));

    match engine::find() {
        None => say(Mark::Bad, "The recording engine is missing. engine/build.sh builds it".into()),
        Some(program) => {
            let version = engine::ask(&program, "--version").unwrap_or_default();
            say(Mark::Good, format!("Engine {} at {}", version.trim(), program.display()));
            if engine::has_our_formats(&program) {
                say(Mark::Good, "The engine has PCM, FLAC and AC-3".into());
                if engine::has_our_controls(&program) {
                    say(Mark::Good, "The engine can stream and change the volume while it runs".into());
                } else {
                    say(Mark::Bad, "This engine is too old for streaming and track volumes. engine/build.sh builds a new one".into());
                }
            } else {
                say(Mark::Bad, "This engine has no PCM, FLAC or AC-3, which the Editing and Archive presets need. engine/build.sh builds one that does".into());
            }
            if !camera::has_frames(&program) {
                say(Mark::Note, "This engine is too old for the camera. engine/build.sh builds a new one".into());
            }
            for c in camera::devices(&program) {
                say(Mark::Note, format!("Camera {}, {} × {} at {} fps", c.name, c.width, c.height, c.fps));
            }
            let displays = engine::displays(&program);
            if displays.is_empty() {
                say(Mark::Bad, "The engine finds no displays".into());
            }
            displays.iter().for_each(|(name, size)| say(Mark::Note, format!("Display {name}, {size}")));
            let info = engine::ask(&program, "--info").unwrap_or_default();
            let section = |name: &str| {
                info.split(&format!("section={name}"))
                    .nth(1)
                    .unwrap_or_default()
                    .split("section=")
                    .next()
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let codecs = section("video_codecs");
            if codecs.is_empty() {
                say(Mark::Bad, "The graphics card offers no video formats, or its driver isn't working".into());
            } else {
                say(Mark::Good, format!("Video formats: {codecs}"));
            }
        }
    }

    let there = |program: &str| Command::new(program).arg("-version").output().is_ok_and(|o| o.status.success());
    if there("ffmpeg") && there("ffprobe") {
        say(Mark::Good, "FFmpeg is there for the gallery and trimming".into());
    } else {
        say(Mark::Bad, "The gallery and trimming need the programs ffmpeg and ffprobe. Install FFmpeg".into());
    }

    match engine::nvidia_sleep() {
        None => {}
        Some(Nvidia::Keeps) => say(Mark::Good, "The NVIDIA driver keeps video memory during sleep".into()),
        Some(Nvidia::Drops { driver, setting, services }) => {
            let mut text = format!("The NVIDIA driver {driver} drops video memory during sleep, which can break recording after waking.\n  Put this line in a new file, /etc/modprobe.d/kinescope-nvidia.conf:\n  options nvidia {setting}\n");
            if services {
                text += "  Then run: sudo systemctl enable nvidia-suspend nvidia-hibernate nvidia-resume\n";
            }
            text += "  Then rebuild the initramfs (Arch: sudo mkinitcpio -P) and restart";
            say(Mark::Bad, text);
        }
    }

    match portal() {
        Ok((version, types)) if types & 1 != 0 => {
            say(Mark::Good, format!("The desktop can share displays{}", if types & 2 != 0 { " and windows" } else { "" }));
            if version >= 4 {
                say(Mark::Good, "The desktop can remember the chosen screen".into());
            } else {
                say(Mark::Bad, format!("This desktop's screen sharing (version {version}) can't remember a choice. Record a display by name instead: kinescope-cli source <display>"));
            }
        }
        Ok(_) => say(Mark::Bad, "The desktop offers no displays to share. Record one by name instead: kinescope-cli source <display>".into()),
        Err(e) => say(Mark::Bad, format!("The desktop has no screen sharing ({e}). Record a display by name instead: kinescope-cli source <display>")),
    }

    match login() {
        Ok(ms) => say(Mark::Good, format!("Sleep can be delayed, for up to {:.0} seconds", ms as f64 / 1e6)),
        Err(e) => say(Mark::Bad, format!("Sleep can't be noticed ({e}), so recordings won't resume after waking")),
    }

    println!();
    match problems {
        0 => {
            println!("Everything needed is there");
            Ok(())
        }
        1 => Err("1 problem".into()),
        n => Err(format!("{n} problems")),
    }
}

fn portal() -> zbus::Result<(u32, u32)> {
    let bus = Connection::session()?;
    let p = Proxy::new(&bus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.ScreenCast")?;
    Ok((p.get_property("version")?, p.get_property("AvailableSourceTypes")?))
}

fn login() -> zbus::Result<u64> {
    let bus = Connection::system()?;
    Proxy::new(&bus, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")?.get_property("InhibitDelayMaxUSec")
}

fn or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.is_empty() {
        fallback
    } else {
        text
    }
}
