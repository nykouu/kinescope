//! Keeps one engine running: starts it, stops it, and gets it going again after sleep or a crash.

use crate::sound::Sound;
use kinescope_core::engine::{self, Adjust, Role};
use kinescope_core::settings::{runtime_dir, Settings, Source};
use kinescope_core::{camera, clips, control, games, names, stream};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch};

/// How long to wait before trying again. After a wake the desktop, the display and the driver need a moment.
const RETRIES: [u64; 8] = [1, 1, 2, 3, 5, 10, 20, 30];
/// A crash after this long is a new problem, not the same one again.
const STEADY: Duration = Duration::from_secs(60);
/// How often to look which game is running during a recording.
const LOOK: Duration = Duration::from_secs(10);
const STOP_PATIENCE: Duration = Duration::from_secs(60);

pub type Reply<T> = oneshot::Sender<Result<T, String>>;

pub enum Order {
    Start(Reply<String>),
    Stop(Reply<String>),
    Pause(bool, Reply<()>),
    /// The last seconds, or everything with 0.
    Save(u32, Reply<String>),
    /// Uses new settings now, if it is running.
    Restart,
    /// Uses new volumes, without starting again.
    Volume,
    /// Keeps it from running for now, and says why. None: it may run.
    Hold(Option<String>),
    /// Only passes on a problem that has nothing to do with this engine.
    Tell(String),
    /// The settings or the screen changed, so what didn't fit before may fit now.
    Reconsider,
    /// The computer is about to sleep. Answered once the file is safe.
    Sleep(oneshot::Sender<()>),
    Wake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    Starting,
    On,
    Paused,
    /// Waiting for the computer to wake or for the next try.
    Waiting,
}

impl State {
    pub fn id(self) -> &'static str {
        match self {
            State::Off => "off",
            State::Starting => "starting",
            State::On => "on",
            State::Paused => "paused",
            State::Waiting => "waiting",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// Recorded time so far, without pauses: what was there before, and since when it has been counting again.
    pub before: Duration,
    pub since: Option<Instant>,
    /// What is different from the settings, and why. Usually empty.
    pub note: String,
}

impl Status {
    pub fn elapsed(&self) -> Duration {
        self.before + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }
}

pub enum Event {
    Saved(Role, PathBuf),
    Problem(Role, String),
}

#[derive(Clone)]
pub struct Job {
    orders: mpsc::UnboundedSender<Order>,
    pub status: watch::Receiver<Status>,
}

impl Job {
    pub fn new(role: Role, settings: Arc<Mutex<Settings>>, game: Arc<Mutex<Option<String>>>, events: mpsc::UnboundedSender<Event>) -> Self {
        let (orders, rx) = mpsc::unbounded_channel();
        let (status, status_rx) = watch::channel(Status { state: State::Off, before: Duration::ZERO, since: None, note: String::new() });
        let (started_tx, started_rx) = mpsc::unbounded_channel();
        let worker = Worker {
            role,
            settings,
            game,
            events,
            status,
            held: None,
            running: None,
            wanted: false,
            asleep: false,
            paused: false,
            start_sound: false,
            attempt: 0,
            retry_at: None,
            waiting: Vec::new(),
            options: Vec::new(),
            chosen: 0,
            games: HashMap::new(),
            run: Arc::default(),
            started: started_tx,
        };
        tokio::spawn(worker.run(rx, started_rx));
        Job { orders, status: status_rx }
    }

    pub fn send(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    pub fn tell(&self, problem: String) {
        self.send(Order::Tell(problem));
    }

    pub async fn ask<T>(&self, order: impl FnOnce(Reply<T>) -> Order) -> Result<T, String> {
        let (tx, rx) = oneshot::channel();
        self.send(order(tx));
        rx.await.unwrap_or_else(|_| Err("The service is shutting down".into()))
    }
}

struct Running {
    child: Child,
    begun: chrono::DateTime<chrono::Local>,
    socket: PathBuf,
    /// The file for a recording, the folder for replays.
    output: PathBuf,
    /// Set once it is recording.
    since: Option<Instant>,
    /// The engine's last error messages.
    errors: Arc<Mutex<Vec<String>>>,
}

struct Worker {
    role: Role,
    settings: Arc<Mutex<Settings>>,
    /// The game that is running, as far as anybody asked for it
    game: Arc<Mutex<Option<String>>>,
    /// Why it has to wait
    held: Option<String>,
    events: mpsc::UnboundedSender<Event>,
    status: watch::Sender<Status>,
    running: Option<Running>,
    /// Should be recording, whether or not it is right now.
    wanted: bool,
    asleep: bool,
    paused: bool,
    /// Has to be heard once it has started
    start_sound: bool,
    attempt: usize,
    retry_at: Option<tokio::time::Instant>,
    /// Who to tell once it has started.
    waiting: Vec<Reply<String>>,
    /// Ways around a picture that is too large, and how many of them have been taken. The last one is in use.
    options: Vec<Adjust>,
    chosen: usize,
    /// The games seen during this recording, and how often
    games: HashMap<String, u32>,
    /// Counts engines, so late news from an earlier one is ignored.
    run: Arc<AtomicU64>,
    started: mpsc::UnboundedSender<(u64, Result<(), control::Error>)>,
}

impl Worker {
    async fn run(mut self, mut orders: mpsc::UnboundedReceiver<Order>, mut started: mpsc::UnboundedReceiver<(u64, Result<(), control::Error>)>) {
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let retry = self.retry_at;
            let recording = self.role == Role::Recording && self.running.is_some();
            tokio::select! {
                order = orders.recv() => match order {
                    Some(order) => self.obey(order).await,
                    None => break,
                },
                Some((run, result)) = started.recv() => {
                    // When it is gone instead, its exit says why.
                    if run == self.run.load(Relaxed) && result.is_ok() { self.has_started().await }
                }
                _ = look.tick(), if recording => self.look_for_games(),
                code = exited(&mut self.running) => self.has_exited(code),
                _ = async { tokio::time::sleep_until(retry.expect("only polled when set")).await }, if retry.is_some() => {
                    self.retry_at = None;
                    if self.wanted && !self.asleep && self.held.is_none() && self.running.is_none() { self.launch() }
                }
            }
        }
        self.wanted = false;
        let _ = self.finish().await;
    }

    async fn obey(&mut self, order: Order) {
        match order {
            Order::Start(reply) => {
                if let Some(r) = self.running.as_ref().filter(|r| r.since.is_some()) {
                    let _ = reply.send(Ok(r.output.display().to_string()));
                    return;
                }
                if let Some(why) = self.held.clone() {
                    self.wanted = true;
                    self.show(State::Waiting);
                    self.status.send_modify(|s| s.note = why);
                    let _ = reply.send(Ok(String::new()));
                    return;
                }
                self.waiting.push(reply);
                if self.running.is_none() {
                    if !self.wanted {
                        self.set_clock(Duration::ZERO, false);
                    }
                    self.wanted = true;
                    self.attempt = 0;
                    if self.asleep {
                        self.show(State::Waiting);
                    } else {
                        self.sound_before_start().await;
                        self.launch();
                    }
                }
            }
            Order::Stop(reply) => {
                self.wanted = false;
                self.retry_at = None;
                self.paused = false;
                self.refuse_waiting("It was stopped before it started");
                let result = self.finish().await;
                self.set_clock(Duration::ZERO, false);
                self.show(State::Off);
                if result.as_ref().is_ok_and(|path| !path.is_empty()) {
                    self.sound(Sound::Stop);
                }
                let _ = reply.send(result);
            }
            Order::Pause(pause, reply) => {
                let _ = reply.send(self.pause(pause).await);
            }
            Order::Save(seconds, reply) => {
                let result = self.save(seconds).await;
                if result.is_ok() {
                    self.sound(Sound::Saved);
                }
                let _ = reply.send(result);
            }
            Order::Tell(why) => self.problem(why),
            Order::Reconsider => self.fit_as_chosen(),
            Order::Volume => {
                if self.running.as_ref().is_some_and(|r| r.since.is_some()) {
                    let volumes = engine::volumes(&self.settings.lock().unwrap());
                    if let Err(e) = self.call("set-volumes", json!(volumes), Duration::from_secs(5)).await {
                        eprintln!("{}: the volume stays as it is: {e}", self.role.id());
                        // An engine without this can only start again, which would cut a recording in two.
                        if self.role == Role::Recording {
                            self.problem("The volume changes with the next recording. A new engine can do it right away: engine/build.sh builds it".into());
                        } else {
                            let _ = self.finish().await;
                            self.launch();
                        }
                    }
                }
            }
            Order::Hold(why) => {
                if self.held == why {
                    return;
                }
                self.held = why.clone();
                match why {
                    Some(why) if self.wanted => {
                        self.retry_at = None;
                        self.refuse_waiting(&why);
                        let _ = self.finish().await;
                        self.show(State::Waiting);
                        self.status.send_modify(|s| s.note = why);
                    }
                    None if self.wanted => {
                        self.status.send_modify(|s| s.note.clear());
                        self.attempt = 0;
                        if !self.asleep {
                            self.launch();
                        }
                    }
                    _ => {}
                }
            }
            Order::Restart => {
                self.fit_as_chosen();
                if self.running.is_some() {
                    let _ = self.finish().await;
                    self.attempt = 0;
                    self.launch();
                } else if self.retry_at.is_some() {
                    self.attempt = 0;
                    self.retry_at = Some(tokio::time::Instant::now());
                }
            }
            Order::Sleep(done) => {
                self.asleep = true;
                self.retry_at = None;
                if self.wanted && self.role == Role::Stream {
                    // Nobody expects to be on air again after waking.
                    self.refuse_waiting("The computer went to sleep");
                    let _ = self.finish().await;
                    self.wanted = false;
                    self.set_clock(Duration::ZERO, false);
                    self.show(State::Off);
                    self.problem("The stream ended because the computer went to sleep".into());
                }
                if self.wanted {
                    self.before_sleep().await;
                    self.show(State::Waiting);
                }
                let _ = done.send(());
            }
            Order::Wake => {
                self.asleep = false;
                if !self.wanted {
                    return;
                }
                if self.held.is_some() {
                    self.show(State::Waiting);
                } else if self.settings.lock().unwrap().sleep.resume {
                    self.attempt = 0;
                    self.retry_later();
                } else {
                    self.wanted = false;
                    self.paused = false;
                    self.refuse_waiting("The computer went to sleep");
                    self.set_clock(Duration::ZERO, false);
                    self.show(State::Off);
                }
            }
        }
    }

    /// The start of a recording is heard before it begins, or it would be in it. Unless the desktop has yet to ask for the
    /// screen: then nobody knows when it begins, or whether it does.
    async fn sound_before_start(&mut self) {
        if self.role != Role::Recording || !self.settings.lock().unwrap().sounds {
            return;
        }
        let asks = matches!(self.settings.lock().unwrap().source, Source::Ask) && !self.role.token().exists();
        if asks {
            self.start_sound = true;
        } else {
            self.show(State::Starting);
            Sound::Start.play().await;
        }
    }

    fn sound(&self, sound: Sound) {
        if self.settings.lock().unwrap().sounds {
            tokio::spawn(sound.play());
        }
    }

    async fn before_sleep(&mut self) {
        let save = self.role == Role::Replay && self.settings.lock().unwrap().sleep.save_replay_first;
        if save && self.running.as_ref().is_some_and(|r| r.since.is_some()) {
            if let Err(e) = self.save(0).await {
                self.problem(format!("The replay could not be saved before sleep: {e}"));
            }
        }
        if let Err(e) = self.finish().await {
            self.problem(e);
        }
    }

    fn launch(&mut self) {
        self.retry_at = None;
        self.show(State::Starting);
        match self.spawn() {
            Ok(running) => {
                let run = self.run.fetch_add(1, Relaxed) + 1;
                let (current, socket, tell) = (self.run.clone(), running.socket.clone(), self.started.clone());
                self.running = Some(running);
                tokio::spawn(async move {
                    let result = loop {
                        let s = socket.clone();
                        match tokio::task::spawn_blocking(move || control::wait_until_started(&s)).await {
                            // Not listening yet
                            Ok(Err(control::Error::Gone)) if current.load(Relaxed) == run => tokio::time::sleep(Duration::from_millis(50)).await,
                            Ok(result) => break result,
                            Err(_) => break Err(control::Error::Gone),
                        }
                    };
                    let _ = tell.send((run, result));
                });
            }
            Err(e) => self.give_up(e),
        }
    }

    fn spawn(&self) -> Result<Running, String> {
        let game = self.game.lock().unwrap().clone();
        let mut settings = self.settings.lock().unwrap().clone().for_game(game.as_deref());
        let program = engine::find().ok_or("The recording engine is missing. engine/build.sh builds it")?;
        if !engine::has_our_controls(&program) {
            if self.role == Role::Stream {
                return Err("Streaming needs the newest version of Kinescope's own engine. engine/build.sh builds it".into());
            }
            // It would take a volume for a device. Muted has to stay muted, though.
            let muted = settings.mic_muted;
            settings.tracks.iter_mut().for_each(|t| t.on = t.on && !(muted && t.is_microphone()));
            settings = engine::at_full_volume(settings);
        }
        let address = if self.role == Role::Stream { settings.stream.address()? } else { String::new() };
        if self.role != Role::Stream && settings.format.audio.needs_our_engine() && !engine::has_our_formats(&program) {
            return Err(format!(
                "{} can't record {} audio. Kinescope's own engine can: engine/build.sh builds it",
                program.display(),
                settings.format.audio.label()
            ));
        }
        if settings.has_camera(self.role) && !camera::has_frames(&program) {
            settings.camera.on = false;
            self.problem("Going on without the camera. That needs the newest version of Kinescope's own engine: engine/build.sh builds it".into());
        }
        // An older engine would take a name for a device.
        if settings.tracks.iter().any(|t| t.on) && !engine::has_our_formats(&program) {
            settings.tracks.iter_mut().for_each(|t| t.name.clear());
        }
        let folder = if self.role == Role::Recording { settings.recordings() } else { settings.replays() };
        if self.role != Role::Stream {
            std::fs::create_dir_all(&folder).map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
        }
        let now = chrono::Local::now();
        let output = match self.role {
            Role::Recording => names::recording(&folder, now, settings.format.container.id()),
            Role::Stream => settings.stream.site.label().into(),
            _ => folder,
        };
        let run = runtime_dir();
        std::fs::create_dir_all(&run).map_err(|e| format!("Could not create {}: {e}", run.display()))?;
        if let Some(dir) = self.role.token().parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        let socket = run.join(format!("{}.socket", self.role.id()));
        let _ = std::fs::remove_file(&socket);
        let mut child = Command::new(&program)
            .args(engine::arguments(&settings, self.role, self.adjust(), &output, &socket))
            .env("GSR_OUTPUT", address)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", program.display()))?;
        let errors = Arc::new(Mutex::new(Vec::new()));
        let mut lines = BufReader::new(child.stderr.take().expect("piped above")).lines();
        let (keep, role, site) = (errors.clone(), self.role.id(), settings.stream.site);
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let line = if role == "stream" { stream::without_key(&line, site) } else { line };
                eprintln!("{role}: {line}");
                if let Some(e) = line.strip_prefix("gsr error: ") {
                    let mut keep = keep.lock().unwrap();
                    keep.push(e.to_owned());
                    let extra = keep.len().saturating_sub(3);
                    keep.drain(..extra);
                }
            }
        });
        Ok(Running { child, begun: now, socket, output, since: None, errors })
    }

    async fn has_started(&mut self) {
        let Some(r) = self.running.as_mut() else { return };
        r.since = Some(Instant::now());
        let output = r.output.display().to_string();
        if std::mem::take(&mut self.start_sound) {
            self.sound(Sound::Start);
        }
        // It was paused when the computer went to sleep, so it stays paused.
        if self.paused {
            let _ = self.call("set-paused", json!(true), Duration::from_secs(5)).await;
        }
        let before = self.status.borrow().before;
        self.set_clock(before, !self.paused);
        self.show(if self.paused { State::Paused } else { State::On });
        for w in self.waiting.drain(..) {
            let _ = w.send(Ok(output.clone()));
        }
    }

    /// Only for engines that end by themselves. `finish` handles the ones that were told to.
    fn has_exited(&mut self, code: Option<i32>) {
        let Some(r) = self.running.take() else { return };
        self.run.fetch_add(1, Relaxed);
        let why = r.errors.lock().unwrap().last().cloned().unwrap_or_else(|| match code {
            Some(c) => format!("the engine stopped with code {c}"),
            None => "the engine crashed".into(),
        });
        let ran = r.since.map(|s| s.elapsed());
        self.stop_clock();
        if ran.is_none() && self.role == Role::Recording && !has_content(&r.output) {
            let _ = std::fs::remove_file(&r.output);
        }
        if ran.is_none() && self.wanted && self.adapt(code, &why) {
            return self.launch();
        }
        // What was recorded so far may well be playable, so it isn't thrown away.
        if ran.is_some() && self.role == Role::Recording && has_content(&r.output) {
            let path = self.file_away(r.output, r.begun);
            let _ = self.events.send(Event::Saved(self.role, path));
        }
        if code == Some(engine::CANCELLED) {
            return self.give_up("No screen was chosen".into());
        }
        if ran.is_some_and(|t| t > STEADY) {
            self.attempt = 0;
        }
        // Somebody is waiting for the first start: better to say what's wrong than to keep trying.
        if !self.wanted || !self.waiting.is_empty() || self.attempt >= RETRIES.len() {
            return self.give_up(why);
        }
        if ran.is_some() {
            let what = if self.role == Role::Stream { "The stream" } else { "Recording" };
            self.problem(format!("{what} was interrupted and is starting again: {why}"));
        }
        self.retry_later();
    }

    fn adjust(&self) -> Option<Adjust> {
        self.chosen.checked_sub(1).map(|i| self.options[i])
    }

    /// Finds the next way around a picture that is too large. False: that's not the problem, or nothing is left.
    fn adapt(&mut self, code: Option<i32>, why: &str) -> bool {
        let format = self.settings.lock().unwrap().format;
        match code {
            Some(engine::TOO_LARGE) if self.options.is_empty() => {
                let Some(limit) = engine::size_limit(why) else { return false };
                self.options = Adjust::options(&format, limit);
            }
            Some(engine::TOO_LARGE | engine::NO_SUCH_FORMAT) if !self.options.is_empty() => {}
            _ => return false,
        }
        if self.chosen == self.options.len() {
            return false;
        }
        self.chosen += 1;
        let note = self.adjust().map(|a| a.note(&format)).unwrap_or_default();
        self.status.send_modify(|s| s.note = note);
        true
    }

    fn fit_as_chosen(&mut self) {
        self.options.clear();
        self.chosen = 0;
        if self.held.is_none() {
            self.status.send_modify(|s| s.note.clear());
        }
    }

    fn retry_later(&mut self) {
        let wait = Duration::from_secs(RETRIES[self.attempt.min(RETRIES.len() - 1)]);
        self.attempt += 1;
        self.retry_at = Some(tokio::time::Instant::now() + wait);
        self.show(State::Waiting);
    }

    fn give_up(&mut self, why: String) {
        self.wanted = false;
        self.paused = false;
        self.retry_at = None;
        self.set_clock(Duration::ZERO, false);
        self.show(State::Off);
        if self.waiting.is_empty() {
            self.problem(why);
        } else {
            self.refuse_waiting(&why);
        }
    }

    /// Ends the engine and waits until its file is complete. Gives the path of a recording.
    async fn finish(&mut self) -> Result<String, String> {
        let Some(mut r) = self.running.take() else { return Ok(String::new()) };
        self.stop_clock();
        self.run.fetch_add(1, Relaxed);
        let had_started = r.since.is_some();
        // Before it has started nobody answers on the socket, and there is nothing to save.
        let patience = if had_started { STOP_PATIENCE } else { Duration::from_secs(3) };
        if let Some(pid) = r.child.id() {
            // The same as Ctrl+C, which saves the file. The process ends when the file is complete.
            let pid = rustix::process::Pid::from_raw(pid as i32).expect("a child has a real process id");
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
        }
        let ended = tokio::time::timeout(patience, r.child.wait()).await;
        if ended.is_err() {
            let _ = r.child.kill().await;
        }
        let _ = std::fs::remove_file(&r.socket);
        if self.role != Role::Recording || !had_started {
            return Ok(String::new());
        }
        let path = r.output.display().to_string();
        if !has_content(&r.output) {
            return Err(format!("{path} was not saved{}", r.errors.lock().unwrap().last().map(|e| format!(": {e}")).unwrap_or_default()));
        }
        let output = self.file_away(r.output, r.begun);
        let path = output.display().to_string();
        let _ = self.events.send(Event::Saved(self.role, output));
        if ended.is_err() {
            return Err(format!("{path} took too long to finish and may be damaged"));
        }
        Ok(path)
    }

    async fn pause(&mut self, pause: bool) -> Result<(), String> {
        if self.running.as_ref().is_none_or(|r| r.since.is_none()) {
            return Err("Nothing is being recorded".into());
        }
        if pause != self.paused {
            self.call("set-paused", json!(pause), Duration::from_secs(5)).await?;
            self.paused = pause;
            self.stop_clock();
            let before = self.status.borrow().before;
            self.set_clock(before, !pause);
            self.show(if pause { State::Paused } else { State::On });
        }
        Ok(())
    }

    async fn save(&mut self, seconds: u32) -> Result<String, String> {
        if self.running.as_ref().is_none_or(|r| r.since.is_none()) {
            return Err(match &self.held {
                Some(why) if self.wanted => format!("Instant Replay is not running: {why}"),
                _ => "Instant Replay is not running".into(),
            });
        }
        let data = if seconds == 0 { Value::Null } else { json!({ "seconds": seconds }) };
        let path = self.call("save-replay", data, STOP_PATIENCE).await?.ok_or("The engine did not say where the replay is")?;
        let output = self.file_away(path.into(), chrono::Local::now());
        let path = output.display().to_string();
        let _ = self.events.send(Event::Saved(self.role, output));
        Ok(path)
    }

    fn look_for_games(&mut self) {
        if self.settings.lock().unwrap().files_by_game() {
            if let Some(game) = games::running() {
                *self.games.entry(game).or_default() += 1;
            }
        }
    }

    /// Gives a finished clip its name, and puts it into the folder of its game: the one that was there most of the time.
    fn file_away(&mut self, file: PathBuf, begun: chrono::DateTime<chrono::Local>) -> PathBuf {
        if self.games.is_empty() {
            self.look_for_games();
        }
        let game = std::mem::take(&mut self.games).into_iter().max_by_key(|(_, n)| *n).map(|(g, _)| g);
        let settings = self.settings.lock().unwrap().clone();
        let kind = if self.role == Role::Replay { "Replay" } else { "Recording" };
        clips::file_away(&settings, &file, kind, game.as_deref(), begun).unwrap_or_else(|e| {
            eprintln!("{} stays where it is: {e}", file.display());
            file.clone()
        })
    }

    async fn call(&self, name: &'static str, data: Value, patience: Duration) -> Result<Option<String>, String> {
        let Some(socket) = self.running.as_ref().map(|r| r.socket.clone()) else { return Err("Nothing is being recorded".into()) };
        let result = tokio::task::spawn_blocking(move || control::call(&socket, name, data, Some(patience))).await;
        result.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }

    fn set_clock(&mut self, before: Duration, counting: bool) {
        self.status.send_modify(|s| (s.before, s.since) = (before, counting.then(Instant::now)));
    }

    fn stop_clock(&mut self) {
        self.status.send_modify(|s| (s.before, s.since) = (s.elapsed(), None));
    }

    fn show(&mut self, state: State) {
        self.status.send_modify(|s| s.state = state);
    }

    fn problem(&self, why: String) {
        let _ = self.events.send(Event::Problem(self.role, why));
    }

    fn refuse_waiting(&mut self, why: &str) {
        self.start_sound = false;
        for w in self.waiting.drain(..) {
            let _ = w.send(Err(why.into()));
        }
    }
}

/// Exit code of the engine, None if a signal ended it. Never returns while there is no engine.
async fn exited(running: &mut Option<Running>) -> Option<i32> {
    match running {
        Some(r) => r.child.wait().await.ok().and_then(|s| s.code()),
        None => std::future::pending().await,
    }
}

fn has_content(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|m| m.len() > 0)
}
