//! Runs the camera as long as something needs it, and not a moment longer.

mod cutout;
pub mod helper;
mod person;

use crate::job::{Job, State};
use helper::Wish;
use kinescope_core::camera::{self, Device};
use kinescope_core::engine::{self, Role};
use kinescope_core::programs;
use kinescope_core::settings::Settings;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Notify;

/// How long somebody who wants to see the camera is believed to be there. They ask again before that.
const LOOKING: Duration = Duration::from_secs(4);
const TRY_AGAIN: Duration = Duration::from_secs(5);

/// What the rest of the service sees of it
#[derive(Clone, Default)]
pub struct Camera {
    /// Something may have changed.
    pub changed: Arc<Notify>,
    /// Until when somebody looks at it in the settings
    looked_at: Arc<Mutex<Option<Instant>>>,
    /// What is wrong with it. Usually empty
    problem: Arc<Mutex<String>>,
}

impl Camera {
    /// Somebody looks at it right now. Gives what is wrong with it.
    pub fn look(&self) -> String {
        let before = self.looked_at.lock().unwrap().replace(Instant::now() + LOOKING);
        if before.is_none_or(|t| t < Instant::now()) {
            self.changed.notify_one();
        }
        self.problem()
    }

    fn problem(&self) -> String {
        let mut problem = self.problem.lock().unwrap();
        // Pictures again: whatever was wrong is over.
        if camera::frames_path().exists() {
            problem.clear();
        }
        problem.clone()
    }

    fn seconds_left(&self) -> Option<Duration> {
        self.looked_at.lock().unwrap().and_then(|t| t.checked_duration_since(Instant::now()))
    }
}

struct Helper {
    child: Child,
    input: ChildStdin,
    told: Wish,
    /// The last thing it said
    said: tokio::task::JoinHandle<String>,
}

/// Never returns. `tell` gets problems that somebody who is recording should know about.
pub async fn run(camera: Camera, settings: Arc<Mutex<Settings>>, jobs: [Job; 3], tell: impl Fn(String)) {
    let mut states = jobs.each_ref().map(|j| j.status.clone());
    let mut helper: Option<Helper> = None;
    let mut told = String::new();
    let mut wait_until: Option<Instant> = None;
    loop {
        let wanted = {
            let s = settings.lock().unwrap().camera.clone();
            let used = [(Role::Recording, s.in_recordings), (Role::Replay, s.in_replays), (Role::Stream, s.in_streams)]
                .into_iter()
                .zip(&states)
                .any(|((_, wanted), state)| wanted && matches!(state.borrow().state, State::Starting | State::On | State::Paused));
            // Whoever looks at it in the settings wants to see it before using it.
            ((s.on && !s.hidden && used) || camera.seconds_left().is_some()).then_some(s)
        };
        let recording = wanted.as_ref().is_some_and(|_| camera.seconds_left().is_none());
        match (&wanted, &mut helper) {
            (None, running) => {
                if let Some(h) = running.take() {
                    end(h).await;
                }
                wait_until = None;
                told.clear();
                camera.problem.lock().unwrap().clear();
            }
            (Some(s), Some(h)) => {
                if s.device.as_ref().is_some_and(|d| *d != h.told.device.id) {
                    end(helper.take().expect("it is there")).await;
                    continue;
                }
                let wish = wish(s, h.told.device.clone());
                if wish != h.told && say(&mut h.input, &wish).await {
                    h.told = wish;
                }
            }
            (Some(s), None) if wait_until.is_none_or(|t| t <= Instant::now()) => {
                let s = s.clone();
                let chosen = s.device.clone();
                let found = tokio::task::spawn_blocking(move || {
                    let all = engine::find().map(|e| camera::devices(&e)).unwrap_or_default();
                    camera::device(&all, chosen.as_deref()).ok_or(if all.is_empty() { "There is no camera" } else { "The chosen camera is not connected" })
                });
                let started = match found.await.unwrap_or(Err("There is no camera")) {
                    Ok(device) => start(wish(&s, device)).await,
                    Err(e) => Err(e.to_owned()),
                };
                match started {
                    Ok(h) => helper = Some(h),
                    Err(e) => {
                        *camera.problem.lock().unwrap() = e;
                        wait_until = Some(Instant::now() + TRY_AGAIN);
                    }
                }
            }
            (Some(_), None) => {}
        }
        let problem = camera.problem();
        if recording && !problem.is_empty() && problem != told {
            // Once, not with every try
            tell(format!("Going on without the camera. {problem}"));
            told = problem;
        }

        let [a, b, c] = &mut states;
        let pause = [camera.seconds_left(), wait_until.and_then(|t| t.checked_duration_since(Instant::now()))].into_iter().flatten().min();
        tokio::select! {
            _ = camera.changed.notified() => {}
            Ok(()) = a.changed() => {}
            Ok(()) = b.changed() => {}
            Ok(()) = c.changed() => {}
            _ = async { tokio::time::sleep(pause.expect("only polled when set") + Duration::from_millis(20)).await }, if pause.is_some() => {}
            _ = async { helper.as_mut().expect("only polled when set").child.wait().await }, if helper.is_some() => {
                let h = helper.take().expect("it was there");
                // Killed, it left them behind.
                let _ = std::fs::remove_file(camera::frames_path());
                let why = tokio::time::timeout(Duration::from_secs(1), h.said).await.ok().and_then(Result::ok).unwrap_or_default();
                eprintln!("camera: {why}");
                *camera.problem.lock().unwrap() = if why.is_empty() { "The camera stopped".into() } else { why };
                // It works again when it was only for a moment, such as after waking.
                wait_until = Some(Instant::now() + TRY_AGAIN);
            }
        }
    }
}

fn wish(s: &camera::Camera, device: Device) -> Wish {
    Wish { device, cut_out: s.cut_out, mirror: s.mirror, size: s.size, x: s.x, y: s.y }
}

async fn start(wish: Wish) -> Result<Helper, String> {
    let mut command: Command = programs::command("kinescope-service").into();
    let mut child = command
        .arg("--camera")
        .arg(camera::frames_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("The camera could not be started: {e}"))?;
    let mut lines = BufReader::new(child.stderr.take().expect("piped")).lines();
    let said = tokio::spawn(async move {
        let mut last = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            last = line;
        }
        last
    });
    let mut input = child.stdin.take().expect("piped");
    say(&mut input, &wish).await;
    Ok(Helper { child, input, told: wish, said })
}

async fn say(input: &mut ChildStdin, wish: &Wish) -> bool {
    let line = serde_json::to_string(wish).expect("always valid JSON") + "\n";
    input.write_all(line.as_bytes()).await.is_ok() && input.flush().await.is_ok()
}

async fn end(mut h: Helper) {
    // Nothing more to read tells it to end.
    drop(h.input);
    if tokio::time::timeout(Duration::from_secs(2), h.child.wait()).await.is_err() {
        let _ = h.child.kill().await;
        let _ = std::fs::remove_file(camera::frames_path());
    }
}
