//! Records in the background, with or without a window. Other programs control it over D-Bus.

mod bus;
mod camera;
mod job;
mod notify;
mod play;
mod screenshot;
mod shortcuts;
mod sleep;
mod sound;
mod tray;
mod update;

use bus::ServiceSignals;
use job::{Event, Job, Order, State};
use kinescope_core::engine::Role;
use kinescope_core::settings::Settings;
use notify::Click;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::{mpsc, watch, Notify};

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => return println!("kinescope-service {}", env!("CARGO_PKG_VERSION")),
        Some("--camera") => {
            let file = std::env::args_os().nth(2).map(PathBuf::from);
            if let Err(e) = file.ok_or("Where to?".into()).and_then(|f| camera::helper::run(&f)) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return;
        }
        Some(_) => return println!("Records in the background. Runs until it is told to quit.\nControl it with Kinescope or kinescope-cli."),
        None => {}
    }
    find_desktop();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("threads can be started");
    let end = runtime.block_on(serve());
    drop(runtime);
    match end {
        Ok(None) => {}
        Ok(Some(new)) => {
            use std::os::unix::process::CommandExt;
            println!("Going on with the new version");
            eprintln!("The new version could not be started: {}", std::process::Command::new(new).exec());
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

/// Started by D-Bus or systemd, a program often isn't told which desktop it belongs to.
fn find_desktop() {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some() {
        return;
    }
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else { return };
    let mut sockets: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    sockets.retain(|n| n.strip_prefix("wayland-").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty()));
    sockets.sort();
    if let Some(name) = sockets.first() {
        // No other thread is running yet.
        std::env::set_var("WAYLAND_DISPLAY", name);
    }
}

/// Runs until it is told to quit. Some: an update took its place, and that should go on.
async fn serve() -> Result<Option<PathBuf>, String> {
    let (settings, damaged) = Settings::load(&Settings::path());
    if let Some(e) = damaged {
        eprintln!("{e}");
    }
    let start_replay = settings.replay.on;
    let (shortcuts_on, shortcuts_rx) = watch::channel(settings.shortcuts);
    let (tray_tx, tray_rx) = watch::channel((settings.tray, settings.mic_muted));
    let settings = Arc::new(Mutex::new(settings));
    let (tell, mut events) = mpsc::unbounded_channel();
    let game = Arc::new(Mutex::new(None));
    let job = |role| Job::new(role, settings.clone(), game.clone(), tell.clone());
    let (recording, replay, stream) = (job(Role::Recording), job(Role::Replay), job(Role::Stream));
    let (quit, again) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let mut play = play::Play { settings: settings.clone(), game: game.clone(), replay: replay.clone(), again: again.clone(), missing: 0, seen: 0 };
    // Before replay starts, as it may have to wait for a game.
    play.look().await;
    tokio::spawn(play.run());

    let webcam = camera::Camera::default();
    let service = bus::Service {
        recording: recording.clone(),
        replay: replay.clone(),
        stream: stream.clone(),
        events: tell.clone(),
        game,
        again,
        webcam: webcam.clone(),
        camera: Default::default(),
        settings: settings.clone(),
        quit: quit.clone(),
        shortcuts_on,
        tray: tray_tx,
        shortcuts: Mutex::default(),
        commands: Mutex::default(),
        keys_changed: Default::default(),
        configure: Arc::new({
            let (tx, rx) = mpsc::channel(1);
            (tx, tokio::sync::Mutex::new(rx))
        }),
        watched: Default::default(),
    };
    let bus = async { zbus::connection::Builder::session()?.serve_at(bus::PATH, service)?.build().await }
        .await
        .map_err(|e| format!("No connection to the session bus: {e}"))?;
    bus.request_name_with_flags(bus::NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into()).await.map_err(|_| "Kinescope's service is already running")?;
    let object = bus.object_server().interface::<_, bus::Service>(bus::PATH).await.map_err(|e| e.to_string())?;

    let notifier = notify::Notifier::new(bus.clone());
    tokio::spawn(shortcuts::watch(shortcuts_rx, object.clone()));
    tokio::spawn(shortcuts::follow_pleamar(object.clone()));
    tokio::spawn(tray::watch(tray_rx, [recording.status.clone(), replay.status.clone(), stream.status.clone()], object.clone()));
    let (jobs, about) = ([recording.clone(), replay.clone(), stream.clone()], tell.clone());
    tokio::spawn(camera::run(webcam, settings.clone(), jobs, move |e| drop(about.send(Event::Problem(Role::Recording, e)))));
    let asleep = [recording.clone(), replay.clone(), stream.clone()].to_vec();
    tokio::spawn(async move {
        if let Err(e) = sleep::watch(asleep).await {
            eprintln!("Sleep goes unnoticed: {e}");
        }
    });
    if start_replay {
        let (replay, object) = (replay.clone(), object.clone());
        tokio::spawn(async move {
            // At login the desktop may not be ready yet.
            let mut problem = String::new();
            for wait in [0, 2, 5, 10, 20] {
                tokio::time::sleep(Duration::from_secs(wait)).await;
                match replay.ask(Order::Start).await {
                    Ok(_) => return,
                    Err(e) => problem = e,
                }
                if replay.status.borrow().state != State::Off || problem == "No screen was chosen" {
                    break;
                }
            }
            let _ = object.problem("replay", &problem).await;
        });
    }

    let (restart, mut look, mut seen, mut told, mut new) = (Arc::new(Notify::new()), tokio::time::interval(Duration::from_secs(5)), false, false, None);
    let (mut rec, mut rep, mut live) = (recording.status.clone(), replay.status.clone(), stream.status.clone());
    let (mut term, mut int) = (signal(SignalKind::terminate()).map_err(|e| e.to_string())?, signal(SignalKind::interrupt()).map_err(|e| e.to_string())?);
    loop {
        tokio::select! {
            Ok(()) = rec.changed() => { rec.borrow_and_update(); let _ = object.get().await.recording_changed(object.signal_emitter()).await; }
            Ok(()) = rep.changed() => { rep.borrow_and_update(); let _ = object.get().await.replay_changed(object.signal_emitter()).await; }
            Ok(()) = live.changed() => { live.borrow_and_update(); let _ = object.get().await.stream_changed(object.signal_emitter()).await; }
            Some(event) = events.recv() => {
                let wanted = settings.lock().unwrap().notifications;
                let watched = object.get().await.watched.load(Relaxed);
                let notify = wanted && !notifier.is_watched(watched).await;
                match event {
                    Event::Saved(role, path) => {
                        println!("Saved {}", path.display());
                        let _ = object.clip_saved(&path.to_string_lossy(), role.id()).await;
                        if notify {
                            let title = match role {
                                Role::Replay => "Replay Saved",
                                Role::Screenshot => "Screenshot Saved",
                                _ => "Recording Saved",
                            };
                            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            notifier.show(title, &name, Some(if role == Role::Screenshot { Click::Picture(path) } else { Click::Video(path) })).await;
                        }
                    }
                    Event::Problem(role, why) => {
                        eprintln!("{}: {why}", role.id());
                        let _ = object.problem(role.id(), &why).await;
                        if notify {
                            notifier.show("Kinescope Has a Problem", &why, None).await;
                        }
                    }
                }
            },
            _ = look.tick() => {
                // Seen twice, as the files of an update may not all be there yet
                let (now, before) = (update::find(), seen);
                seen = now.is_some();
                let off = |job: &Job| job.status.borrow().state == State::Off;
                if !before || now.is_none() || !off(&recording) || !off(&stream) {
                    continue;
                }
                if off(&replay) {
                    new = now;
                    break;
                }
                // That would lose what replay has kept, so somebody has to say when.
                if settings.lock().unwrap().notifications && !std::mem::replace(&mut told, true) {
                    let text = "Click to use the new version. Instant replay starts over then.";
                    notifier.show("Kinescope Was Updated", text, Some(Click::Call(restart.clone()))).await;
                }
            }
            _ = restart.notified() => {
                new = update::find();
                if new.is_some() {
                    break;
                }
            }
            _ = quit.notified() => break,
            _ = term.recv() => break,
            _ = int.recv() => break,
        }
    }
    // Finish what is being recorded before going away.
    let _ = tokio::join!(recording.ask(Order::Stop), replay.ask(Order::Stop), stream.ask(Order::Stop));
    Ok(new)
}
