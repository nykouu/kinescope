//! What the app, the overlay and the command line talk to.

use crate::camera::Camera;
use crate::job::{Event, Job, Order, State, Status};
use crate::screenshot;
use kinescope_core::engine::{self, Role};
use kinescope_core::programs;
use kinescope_core::settings::{Replay, Settings};
use kinescope_core::stream::{self, Site};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};
use zbus::fdo::Error;
use zbus::object_server::{InterfaceRef, SignalEmitter};

pub const NAME: &str = "io.github.nykouu.Kinescope.Service";
pub const PATH: &str = "/io/github/nykouu/Kinescope/Service";

pub struct Service {
    pub recording: Job,
    pub replay: Job,
    pub stream: Job,
    pub events: mpsc::UnboundedSender<Event>,
    /// The game that is running, if any setting depends on it
    pub game: Arc<Mutex<Option<String>>>,
    /// Asks for a new look at the games
    pub again: Arc<tokio::sync::Notify>,
    pub webcam: Camera,
    /// Only one screenshot at a time
    pub camera: tokio::sync::Mutex<()>,
    pub settings: Arc<Mutex<Settings>>,
    pub quit: Arc<tokio::sync::Notify>,
    /// Follows the setting
    pub shortcuts_on: watch::Sender<bool>,
    /// Follows what the tray icon needs to know: whether it is wanted, and whether the microphone is muted
    pub tray: watch::Sender<(bool, bool)>,
    /// The keys the desktop gave them, as JSON. Empty: not set up
    pub shortcuts: Mutex<String>,
    /// Keys that the user gave our commands in the desktop's own settings
    pub commands: Mutex<BTreeMap<String, String>>,
    /// They have to be set up again.
    pub keys_changed: Arc<tokio::sync::Notify>,
    pub configure: crate::shortcuts::Configure,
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
        let tray = (settings.tray, settings.mic_muted);
        self.tray.send_if_modified(|t| std::mem::replace(t, tray) != tray);
        self.webcam.changed.notify_one();
        settings.save(&Settings::path()).map_err(|e| failed(format!("The settings could not be saved: {e}")))
    }

    /// Uses new settings wherever something is running.
    fn apply(&self, new: Settings) -> Result<(), Error> {
        let old = self.settings.lock().unwrap().clone();
        let game = self.game.lock().unwrap().clone();
        let replay =
            |s: &Settings| engine::arguments(&engine::at_full_volume(s.clone().for_game(game.as_deref())), Role::Replay, None, &s.replays(), Path::new(""));
        let restart = replay(&new) != replay(&old);
        let volume = engine::volumes(&new) != engine::volumes(&old);
        self.change(|s| *s = new)?;
        self.recording.send(Order::Reconsider);
        if restart {
            self.replay.send(Order::Restart);
        }
        if volume {
            // Only with the same tracks as before do the new volumes fit.
            let tracks = |s: &Settings| s.tracks.iter().filter(|t| t.on).map(|t| t.sources.clone()).collect::<Vec<_>>();
            let new = self.settings.lock().unwrap().clone();
            if tracks(&new) == tracks(&old) {
                [&self.recording, &self.stream].into_iter().chain((!restart).then_some(&self.replay)).for_each(|j| j.send(Order::Volume));
            }
        }
        self.again.notify_one();
        Ok(())
    }

    async fn shoot(&self) -> Result<String, String> {
        let _one = self.camera.lock().await;
        let settings = self.settings.lock().unwrap().clone();
        let path = screenshot::take(settings).await?;
        let _ = self.events.send(Event::Saved(Role::Screenshot, path.clone()));
        Ok(path.display().to_string())
    }

    fn job(&self, kind: &str) -> &Job {
        match kind {
            "replay" => &self.replay,
            "stream" => &self.stream,
            _ => &self.recording,
        }
    }

    pub async fn set_shortcuts(&self, me: &InterfaceRef<Service>, keys: String) {
        *self.shortcuts.lock().unwrap() = keys;
        let _ = self.shortcuts_changed(me.signal_emitter()).await;
    }

    pub async fn set_commands(&self, me: &InterfaceRef<Service>, keys: BTreeMap<String, String>) {
        if *self.commands.lock().unwrap() != keys {
            *self.commands.lock().unwrap() = keys;
            let _ = self.shortcuts_changed(me.signal_emitter()).await;
        }
    }

    /// Somebody pressed a shortcut, or chose something in the tray. Nobody waits for an answer, so problems are shown another way.
    pub async fn press(&self, me: &InterfaceRef<Service>, id: &str) {
        let recording = self.recording.status.borrow().state;
        let result = match id {
            "overlay" => overlay(),
            "quit" => {
                self.quit.notify_one();
                Ok(())
            }
            "record" if recording == State::Off => self.recording.ask(Order::Start).await.map(drop),
            "record" => self.recording.ask(Order::Stop).await.map(drop),
            "pause" => self.recording.ask(|r| Order::Pause(recording != State::Paused, r)).await,
            "save" => self.replay.ask(|r| Order::Save(0, r)).await.map(drop),
            "replay" => {
                let on = self.replay.status.borrow().state == State::Off;
                let result = self.set_replay(on).await.map_err(|e| e.to_string());
                let _ = self.settings_changed(me.signal_emitter()).await;
                result
            }
            "stream" if self.stream.status.borrow().state == State::Off => self.stream.ask(Order::Start).await.map(drop),
            "stream" => self.stream.ask(Order::Stop).await.map(drop),
            "screenshot" => self.shoot().await.map(drop),
            "mic" => {
                let mut new = self.settings.lock().unwrap().clone();
                new.mic_muted = !new.mic_muted;
                let result = self.apply(new).map_err(|e| e.to_string());
                let _ = self.settings_changed(me.signal_emitter()).await;
                result
            }
            _ => Ok(()),
        };
        if let Err(e) = result {
            self.recording.tell(e);
        }
    }
}

fn seconds(status: &Status) -> u64 {
    if status.state == State::Off {
        0
    } else {
        status.elapsed().as_secs()
    }
}

/// Opens the overlay, or closes the one that is open: it only runs once.
fn overlay() -> Result<(), String> {
    let mut child = tokio::process::Command::from(programs::command("kinescope-overlay")).spawn().map_err(|e| format!("Could not open the overlay: {e}"))?;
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

    /// Returns once it is on air, with the name of the site.
    async fn start_stream(&self) -> Result<String, Error> {
        self.stream.ask(Order::Start).await.map_err(failed)
    }

    async fn stop_stream(&self) -> Result<(), Error> {
        self.stream.ask(Order::Stop).await.map(drop).map_err(failed)
    }

    /// site: twitch, youtube or custom. An empty key removes it. Keys can't be read back, only whether there is one.
    fn set_stream_key(&self, site: &str, key: &str) -> Result<(), Error> {
        let site = Site::from_id(site).ok_or_else(|| Error::InvalidArgs("There is twitch, youtube and custom".into()))?;
        stream::set_key(site, key).map_err(|e| failed(format!("The key could not be saved: {e}")))
    }

    fn has_stream_key(&self, site: &str) -> bool {
        Site::from_id(site).and_then(stream::key).is_some()
    }

    /// Returns the path of the picture.
    async fn take_screenshot(&self) -> Result<String, Error> {
        self.shoot().await.map_err(failed)
    }

    /// Records silence instead of the microphones, or the microphones again.
    async fn set_mic_muted(&self, muted: bool, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) -> Result<(), Error> {
        let mut new = self.settings.lock().unwrap().clone();
        new.mic_muted = muted;
        self.apply(new)?;
        Ok(self.settings_changed(&emitter).await?)
    }

    /// Takes the camera out of the picture, or puts it back.
    async fn set_camera_hidden(&self, hidden: bool, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) -> Result<(), Error> {
        self.change(|s| s.camera.hidden = hidden)?;
        Ok(self.settings_changed(&emitter).await?)
    }

    /// Runs the camera for a few seconds, so that it can be seen in the settings. Whoever wants to see more calls this again.
    /// Returns what is wrong with it, or nothing.
    fn look_at_camera(&self) -> String {
        self.webcam.look()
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
        // Its switch goes through SetReplay.
        let on = old.replay.on;
        self.apply(Settings { replay: Replay { on, ..new.replay.clone() }, ..new })?;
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
        let (given, commands) = (self.shortcuts.lock().unwrap().clone(), self.commands.lock().unwrap());
        if commands.is_empty() {
            return given;
        }
        // These were chosen by hand, so they are the ones to show.
        let mut all: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&given).unwrap_or_default();
        all.extend(commands.iter().map(|(id, keys)| (id.clone(), keys.clone().into())));
        serde_json::Value::Object(all).to_string()
    }

    /// Opens the desktop's dialog to change the keys. False: it has none, or shortcuts aren't set up.
    async fn configure_shortcuts(&self) -> bool {
        if self.shortcuts.lock().unwrap().is_empty() {
            return false;
        }
        let (tell, answer) = tokio::sync::oneshot::channel();
        self.configure.0.try_send(tell).is_ok() && answer.await.unwrap_or(false)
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
        seconds(&self.recording.status.borrow())
    }

    /// Seconds on air.
    fn stream_elapsed(&self) -> u64 {
        seconds(&self.stream.status.borrow())
    }

    /// off, starting, on or waiting (to try again).
    #[zbus(property)]
    fn stream(&self) -> &'static str {
        self.stream.status.borrow().state.id()
    }

    /// What is different from the settings and why, such as another video format for a very wide picture. Usually empty.
    fn note(&self, kind: &str) -> String {
        self.job(kind).status.borrow().note.clone()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    /// kind: recording, replay or screenshot.
    #[zbus(signal)]
    pub async fn clip_saved(emitter: &SignalEmitter<'_>, path: &str, kind: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn problem(emitter: &SignalEmitter<'_>, kind: &str, message: &str) -> zbus::Result<()>;
}
