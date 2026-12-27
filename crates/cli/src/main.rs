//! Control Kinescope from a terminal or a keyboard shortcut.

mod doctor;

use kinescope_core::format::Preset;
use kinescope_core::settings::{Settings, Source};
use kinescope_core::{autostart, engine, format};
use std::io::IsTerminal;
use std::process::ExitCode;
use zbus::blocking::Connection;

const HELP: &str = "\
Usage: kinescope-cli <command>

  record [start|stop|toggle]   Record the screen. Without a word: toggle
  pause [on|off|toggle]        Pause the recording
  replay [on|off|toggle]       Keep the last minutes ready to save
  save [seconds]               Save the replay, or only its last seconds
  screenshot                   Take a picture of the screen
  mic [on|off|toggle]          Mute or unmute the microphone
  camera [on|off|toggle]       Show or hide the camera in the recording
  volume <track> <percent>     Change the volume of a track, by name or number
  stream [start|stop|toggle]   Go live, or stop
  stream key <site>            Save the key for twitch, youtube or custom. It is asked for
  overlay                      Open or close the overlay
  tray [on|off]                Show an icon in the tray
  status                       What is going on

  format [preset]              Show or choose: everyday, editing, small, archive
  displays                     The displays that can be recorded by name
  source <display|ask>         Record a display by name, or let the desktop ask once
  choose-screen                Let the desktop ask again
  settings                     All settings, as JSON
  settings set < file          Replace them

  login [on|off]               Start at login, so replay and shortcuts are always there
  doctor                       Check whether everything needed is there
  quit                         Stop the background service";

#[zbus::proxy(
    interface = "io.github.nykouu.Kinescope.Service1",
    default_service = "io.github.nykouu.Kinescope.Service",
    default_path = "/io/github/nykouu/Kinescope/Service",
    gen_async = false
)]
trait Service {
    fn start_recording(&self) -> zbus::Result<String>;
    fn stop_recording(&self) -> zbus::Result<String>;
    fn set_paused(&self, paused: bool) -> zbus::Result<()>;
    fn set_replay(&self, on: bool) -> zbus::Result<()>;
    fn save_replay(&self, seconds: u32) -> zbus::Result<String>;
    fn choose_screen(&self) -> zbus::Result<()>;
    fn start_stream(&self) -> zbus::Result<String>;
    fn stop_stream(&self) -> zbus::Result<()>;
    fn set_stream_key(&self, site: &str, key: &str) -> zbus::Result<()>;
    fn stream_elapsed(&self) -> zbus::Result<u64>;
    fn take_screenshot(&self) -> zbus::Result<String>;
    fn set_mic_muted(&self, muted: bool) -> zbus::Result<()>;
    fn set_camera_hidden(&self, hidden: bool) -> zbus::Result<()>;
    fn apply_settings(&self, json: &str) -> zbus::Result<()>;
    fn elapsed(&self) -> zbus::Result<u64>;
    fn note(&self, kind: &str) -> zbus::Result<String>;
    fn toggle_overlay(&self) -> zbus::Result<()>;
    fn quit(&self) -> zbus::Result<()>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn settings(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn recording(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn replay(&self) -> zbus::Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn stream(&self) -> zbus::Result<String>;
}

fn main() -> ExitCode {
    // Ends quietly when the output isn't wanted any more, as with | head. Rust would call that an error.
    // SAFETY: nothing else runs yet.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[&str]) -> Result<(), String> {
    match args {
        [] | ["help" | "--help" | "-h"] => {
            println!("{HELP}");
            return Ok(());
        }
        ["--version"] => {
            println!("kinescope-cli {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        ["doctor"] => return doctor::run(),
        ["login", rest @ ..] => {
            match rest {
                [] => {}
                ["on"] => autostart::set(true).map_err(|e| e.to_string())?,
                ["off"] => autostart::set(false).map_err(|e| e.to_string())?,
                _ => return Err(HELP.into()),
            }
            println!("Starting at login is {}", if autostart::is_on() { "on" } else { "off" });
            return Ok(());
        }
        ["displays"] => {
            let engine = engine::find().ok_or("The recording engine is missing. engine/build.sh builds it")?;
            let displays = engine::displays(&engine);
            if displays.is_empty() {
                return Err("No displays found".into());
            }
            displays.iter().for_each(|(name, size)| println!("{name}  {size}"));
            return Ok(());
        }
        _ => {}
    }
    let bus = Connection::session().map_err(|e| format!("No connection to the session bus: {e}"))?;
    let service = ServiceProxy::new(&bus).map_err(say)?;
    let on = |state: String| state != "off";
    let show_note = |kind: &str| -> Result<(), String> {
        let note = service.note(kind).map_err(say)?;
        if !note.is_empty() {
            println!("{note}");
        }
        Ok(())
    };
    let edit = |change: &dyn Fn(&mut Settings)| -> Result<(), String> {
        let mut s = Settings::parse(&service.settings().map_err(say)?).map_err(|e| e.to_string())?;
        change(&mut s);
        service.apply_settings(&s.to_json()).map_err(say)
    };
    match args {
        ["record", rest @ ..] => {
            let start = match rest {
                ["start"] => true,
                ["stop"] => false,
                [] | ["toggle"] => !on(service.recording().map_err(say)?),
                _ => return Err(HELP.into()),
            };
            if start {
                println!("Recording to {}", service.start_recording().map_err(say)?);
                show_note("recording")?;
            } else {
                let path = service.stop_recording().map_err(say)?;
                println!("{}", if path.is_empty() { "Nothing was being recorded".into() } else { format!("Saved {path}") });
            }
        }
        ["pause", rest @ ..] => {
            let pause = match rest {
                ["on"] => true,
                ["off"] => false,
                [] | ["toggle"] => service.recording().map_err(say)? != "paused",
                _ => return Err(HELP.into()),
            };
            service.set_paused(pause).map_err(say)?;
            println!("{}", if pause { "Paused" } else { "Recording" });
        }
        ["replay", rest @ ..] => {
            let start = match rest {
                ["on"] => true,
                ["off"] => false,
                [] | ["toggle"] => !on(service.replay().map_err(say)?),
                _ => return Err(HELP.into()),
            };
            service.set_replay(start).map_err(say)?;
            println!("Instant Replay is {}", if start { "on" } else { "off" });
            if start {
                show_note("replay")?;
            }
        }
        ["save", rest @ ..] => {
            let seconds = match rest {
                [] => 0,
                [n] => n.parse().ok().filter(|n| *n > 0).ok_or("How many seconds? For example: kinescope-cli save 30")?,
                _ => return Err(HELP.into()),
            };
            println!("Saved {}", service.save_replay(seconds).map_err(say)?);
        }
        ["screenshot"] => println!("Saved {}", service.take_screenshot().map_err(say)?),
        ["mic", rest @ ..] => {
            let s = Settings::parse(&service.settings().map_err(say)?).map_err(|e| e.to_string())?;
            let mute = match rest {
                ["on"] => false,
                ["off"] => true,
                [] | ["toggle"] => !s.mic_muted,
                _ => return Err(HELP.into()),
            };
            service.set_mic_muted(mute).map_err(say)?;
            println!("The microphone is {}", if mute { "muted" } else { "on" });
        }
        ["camera", rest @ ..] => {
            let s = Settings::parse(&service.settings().map_err(say)?).map_err(|e| e.to_string())?;
            if !s.camera.on {
                return Err("No camera is set up. Kinescope's settings have a page for it".into());
            }
            let show = match rest {
                ["on"] => true,
                ["off"] => false,
                [] | ["toggle"] => s.camera.hidden,
                _ => return Err(HELP.into()),
            };
            service.set_camera_hidden(!show).map_err(say)?;
            println!("The camera is {}", if show { "shown" } else { "hidden" });
        }
        ["volume", track, percent] => {
            let volume = percent.trim_end_matches('%').parse::<u32>().ok().filter(|v| *v <= 200).ok_or("The volume goes from 0 to 200 percent")?;
            let s = Settings::parse(&service.settings().map_err(say)?).map_err(|e| e.to_string())?;
            let number = track.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|n| *n < s.tracks.len());
            let i = s.tracks.iter().position(|t| t.name.eq_ignore_ascii_case(track)).or(number).ok_or("There is no such track")?;
            edit(&|s| s.tracks[i].volume = volume)?;
            println!("{}: {volume} %", s.tracks[i].name);
        }
        ["stream", "key", site] => {
            // Not as an argument, or it would stay in the shell's history.
            if std::io::stdin().is_terminal() {
                eprint!("Paste the key and press Enter: ");
            }
            let mut key = String::new();
            std::io::stdin().read_line(&mut key).map_err(|e| e.to_string())?;
            service.set_stream_key(site, key.trim()).map_err(say)?;
            println!("{}", if key.trim().is_empty() { "The key is removed" } else { "The key is saved" });
        }
        ["stream", rest @ ..] => {
            let start = match rest {
                ["start"] => true,
                ["stop"] => false,
                [] | ["toggle"] => !on(service.stream().map_err(say)?),
                _ => return Err(HELP.into()),
            };
            if start {
                println!("Live on {}", service.start_stream().map_err(say)?);
            } else {
                service.stop_stream().map_err(say)?;
                println!("The stream has ended");
            }
        }
        ["status"] => {
            let time = |state: &str, t: u64| if state == "off" { String::new() } else { format!(", {}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) };
            let state = service.recording().map_err(say)?;
            println!("Recording: {state}{}", time(&state, service.elapsed().map_err(say)?));
            println!("Instant Replay: {}", service.replay().map_err(say)?);
            let state = service.stream().map_err(say)?;
            println!("Stream: {state}{}", time(&state, service.stream_elapsed().map_err(say)?));
        }
        ["format"] => {
            let s = Settings::parse(&service.settings().map_err(say)?).map_err(|e| e.to_string())?;
            println!("{}: {}", s.format.preset().map_or("Custom", |p| p.label()), s.format.summary());
            for (target, result) in s.format.works_with() {
                println!("  {} {}{}", if result.is_ok() { "✓" } else { "✗" }, target.label(), result.err().map(|e| format!(": {e}")).unwrap_or_default());
            }
        }
        ["format", id] => {
            let preset = Preset::ALL.iter().find(|p| p.id() == *id).ok_or("There is everyday, editing, small and archive")?;
            edit(&|s| s.format = format::Format { ten_bit: false, ..preset.format() })?;
            println!("{}: {}", preset.label(), preset.format().summary());
        }
        ["source", name] => {
            edit(&|s| s.source = if *name == "ask" { Source::Ask } else { Source::Display { name: name.to_string() } })?;
            println!("{}", if *name == "ask" { "The desktop asks once".into() } else { format!("Recording {name}") });
        }
        ["choose-screen"] => {
            service.choose_screen().map_err(say)?;
            println!("The desktop asks again with the next recording");
        }
        ["settings"] => print!("{}", service.settings().map_err(say)?),
        ["settings", "set"] => {
            let text = std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?;
            service.apply_settings(&text).map_err(say)?;
        }
        ["tray", rest @ ..] => {
            match rest {
                [] => {}
                ["on"] => edit(&|s| s.tray = true)?,
                ["off"] => edit(&|s| s.tray = false)?,
                _ => return Err(HELP.into()),
            }
            let s = Settings::parse(&service.settings().map_err(say)?).map_err(|e| e.to_string())?;
            println!("The tray icon is {}", if s.tray { "on" } else { "off" });
        }
        ["overlay"] => service.toggle_overlay().map_err(say)?,
        ["quit"] => service.quit().map_err(say)?,
        _ => return Err(HELP.into()),
    }
    Ok(())
}

/// The part of a D-Bus error that's meant for people.
fn say(e: zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(name, _, _) if name.ends_with("ServiceUnknown") => {
            "Kinescope's service is not running. Start it with kinescope-service".into()
        }
        zbus::Error::MethodError(_, Some(text), _) => text,
        zbus::Error::FDO(e) => match *e {
            zbus::fdo::Error::ServiceUnknown(_) => "Kinescope's service is not running. Start it with kinescope-service".into(),
            zbus::fdo::Error::Failed(text) => text,
            other => other.to_string(),
        },
        other => other.to_string(),
    }
}
