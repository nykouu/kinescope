//! Control Kinescope from a terminal or a keyboard shortcut.

mod doctor;

use kinescope_core::format::Preset;
use kinescope_core::settings::{Settings, Source};
use kinescope_core::{autostart, engine, format};
use std::process::ExitCode;
use zbus::blocking::Connection;

const HELP: &str = "\
Usage: kinescope-cli <command>

  record [start|stop|toggle]   Record the screen. Without a word: toggle
  pause [on|off|toggle]        Pause the recording
  replay [on|off|toggle]       Keep the last minutes ready to save
  save [seconds]               Save the replay, or only its last seconds
  overlay                      Open or close the overlay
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
}

fn main() -> ExitCode {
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
                ["on"] => autostart::set(true, &autostart::service()).map_err(|e| e.to_string())?,
                ["off"] => autostart::set(false, &autostart::service()).map_err(|e| e.to_string())?,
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
        ["status"] => {
            let state = service.recording().map_err(say)?;
            let t = service.elapsed().map_err(say)?;
            let time = if state == "off" { String::new() } else { format!(", {}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) };
            println!("Recording: {state}{time}");
            println!("Instant Replay: {}", service.replay().map_err(say)?);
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
