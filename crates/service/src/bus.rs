//! What the app, the overlay and the command line talk to.

use crate::job::{Job, Order, State};
use kinescope_core::autostart;
use kinescope_core::engine::{self, Role};
use kinescope_core::settings::{Replay, Settings};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use zbus::fdo::Error;
use zbus::object_server::{InterfaceRef, SignalEmitter};

pub const NAME: &str = "io.github.nykouu.Kinescope.Service";
pub const PATH: &str = "/io/github/nykouu/Kinescope/Service";

pub struct Service {
    pub recording: Job,
    pub replay: Job,
    pub settings: Arc<Mutex<Settings>>,
    pub quit: Arc<tokio::sync::Notify>,
    /// Follows the setting
    pub shortcuts_on: watch::Sender<bool>,
    /// The keys the desktop gave them, as JSON. Empty: not set up
    pub shortcuts: Mutex<String>,
    /// The window is open and in front
    pub watched: AtomicBool,
}

fn failed(e: impl ToString) -> Error {
    Error::Failed(e.to_string())
}

impl Service {
    fn change(&self, edit: impl FnOnce(&mut Settings)) -> Result<(), Error> {
        let mut settings = self.settings.lock().unwrap();
        edit(&mut settings);
        self.shortcuts_on.send_if_modified(|on| std::mem::replace(on, settings.shortcuts) != settings.shortcuts);
        settings.save(&Settings::path()).map_err(|e| failed(format!("The settings could not be saved: {e}")))
    }

    pub async fn set_shortcuts(&self, me: &InterfaceRef<Service>, keys: String) {
        *self.shortcuts.lock().unwrap() = keys;
        let _ = self.shortcuts_changed(me.signal_emitter()).await;
    }

    /// Somebody pressed a shortcut. Nobody waits for an answer, so problems are shown another way.
    pub async fn press(&self, id: &str) {
        let recording = self.recording.status.borrow().state;
        let result = match id {
            "overlay" => overlay(),
            "record" if recording == State::Off => self.recording.ask(Order::Start).await.map(drop),
            "record" => self.recording.ask(Order::Stop).await.map(drop),
            "pause" => self.recording.ask(|r| Order::Pause(recording != State::Paused, r)).await,
            "save" => self.replay.ask(|r| Order::Save(0, r)).await.map(drop),
            _ => Ok(()),
        };
        if let Err(e) = result {
            self.recording.tell(e);
        }
    }
}

/// Opens the overlay, or closes the one that is open: it only runs once.
fn overlay() -> Result<(), String> {
    let program = autostart::service().with_file_name("kinescope-overlay");
    let mut child = tokio::process::Command::new(&program).spawn().map_err(|e| format!("Could not start {}: {e}", program.display()))?;
    tokio::spawn(async move { child.wait().await });
    Ok(())
}

#[zbus::interface(name = "io.github.nykouu.Kinescope.Service1")]
impl Service {
    /// Returns once it is recording, with the path of the file.
    async fn start_recording(&self) -> Result<String, Error> {
        self.recording.ask(Order::Start).await.map_err(failed)
    }

    /// Returns once the file is complete, with its path. Empty if nothing was recorded.
    async fn stop_recording(&self) -> Result<String, Error> {
        self.recording.ask(Order::Stop).await.map_err(failed)
    }

    async fn set_paused(&self, paused: bool) -> Result<(), Error> {
        self.recording.ask(|r| Order::Pause(paused, r)).await.map_err(failed)
    }

    /// Also decides whether Instant Replay starts with the service from now on.
    async fn set_replay(&self, on: bool) -> Result<(), Error> {
        if on {
            self.replay.ask(Order::Start).await.map_err(failed)?;
        } else {
            self.replay.ask(Order::Stop).await.map_err(failed)?;
        }
        self.change(|s| s.replay.on = on)
    }

    /// Saves the last seconds, or everything with 0. Returns the path.
    async fn save_replay(&self, seconds: u32) -> Result<String, Error> {
        self.replay.ask(|r| Order::Save(seconds, r)).await.map_err(failed)
    }

    /// Forgets the screen, so the desktop asks again.
    fn choose_screen(&self) {
        engine::forget_screen();
        self.recording.send(Order::Reconsider);
        self.replay.send(Order::Restart);
    }

    #[zbus(property)]
    fn settings(&self) -> String {
        self.settings.lock().unwrap().to_json()
    }

    /// Takes effect right away for Instant Replay and with the next recording.
    async fn apply_settings(&self, json: &str, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) -> Result<(), Error> {
        let new = Settings::parse(json).map_err(|e| Error::InvalidArgs(e.to_string()))?;
        let old = self.settings.lock().unwrap().clone();
        if new == old {
            return Ok(());
        }
        let engine = |s: &Settings| engine::arguments(s, Role::Replay, None, &s.replays(), Path::new(""));
        let restart = engine(&new) != engine(&old);
        // Its switch goes through SetReplay.
        self.change(|s| *s = Settings { replay: Replay { on: s.replay.on, ..new.replay.clone() }, ..new.clone() })?;
        self.recording.send(Order::Reconsider);
        if restart {
            self.replay.send(Order::Restart);
        }
        Ok(self.settings_changed(&emitter).await?)
    }

    /// Opens or closes the overlay.
    fn toggle_overlay(&self) -> Result<(), Error> {
        overlay().map_err(failed)
    }

    /// The window says whether somebody is looking at it. If so, there are no notifications.
    fn set_watched(&self, watched: bool) {
        self.watched.store(watched, Relaxed);
    }

    /// The keys of the shortcuts, as JSON: {"save": "Alt+F10"}. Empty while they aren't set up.
    #[zbus(property)]
    fn shortcuts(&self) -> String {
        self.shortcuts.lock().unwrap().clone()
    }

    fn quit(&self) {
        self.quit.notify_one();
    }

    /// off, starting, on, paused or waiting (for the computer to wake, or to try again).
    #[zbus(property)]
    fn recording(&self) -> &'static str {
        self.recording.status.borrow().state.id()
    }

    #[zbus(property)]
    fn replay(&self) -> &'static str {
        self.replay.status.borrow().state.id()
    }

    /// Seconds recorded, without pauses.
    fn elapsed(&self) -> u64 {
        let status = self.recording.status.borrow();
        if status.state == State::Off {
            0
        } else {
            status.elapsed().as_secs()
        }
    }

    /// What is different from the settings and why, such as another video format for a very wide picture. Usually empty.
    fn note(&self, kind: &str) -> String {
        let job = if kind == "replay" { &self.replay } else { &self.recording };
        job.status.borrow().note.clone()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    /// kind: recording or replay.
    #[zbus(signal)]
    pub async fn clip_saved(emitter: &SignalEmitter<'_>, path: &str, kind: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn problem(emitter: &SignalEmitter<'_>, kind: &str, message: &str) -> zbus::Result<()>;
}
