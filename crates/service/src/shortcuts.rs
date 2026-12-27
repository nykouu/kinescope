//! Shortcuts that work in every app, set up through the desktop.

use crate::bus::Service;
use futures_util::StreamExt;
use kinescope_core::pleamar;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use zbus::object_server::InterfaceRef;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const DESKTOP: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const APP: &str = "io.github.nykouu.Kinescope";

const MISSING: &str = "This desktop can't set up shortcuts for apps. Add them in its settings instead, with the commands on the Shortcuts page";
const RESTARTED: &str = "The desktop restarted";
const AGAIN: &str = "The keys have changed";

type Dict<'a> = HashMap<&'a str, Value<'a>>;
/// Asks for the desktop's own dialog to change the keys. The answer: whether it could be opened
pub type Configure = Arc<(mpsc::Sender<oneshot::Sender<bool>>, tokio::sync::Mutex<mpsc::Receiver<oneshot::Sender<bool>>>)>;
type Answer = HashMap<String, OwnedValue>;

/// The name of each shortcut, what people see, and the keys to suggest. The desktop and its user have the last word.
pub const ALL: [(&str, &str, &str); 6] = [
    ("overlay", "Open the overlay", "ALT+z"),
    ("record", "Start or stop recording", "ALT+F9"),
    ("pause", "Pause recording", "ALT+F8"),
    ("save", "Save the replay", "ALT+F10"),
    ("screenshot", "Take a screenshot", "ALT+F7"),
    ("mic", "Mute or unmute the microphone", "ALT+F6"),
];

#[zbus::proxy(
    interface = "org.freedesktop.portal.GlobalShortcuts",
    default_service = "org.freedesktop.portal.Desktop",
    default_path = "/org/freedesktop/portal/desktop",
    gen_blocking = false
)]
trait Portal {
    fn create_session(&self, options: Dict<'_>) -> zbus::Result<OwnedObjectPath>;
    fn bind_shortcuts(&self, session: &ObjectPath<'_>, shortcuts: &[(&str, Dict<'_>)], parent: &str, options: Dict<'_>) -> zbus::Result<OwnedObjectPath>;
    fn configure_shortcuts(&self, session: &ObjectPath<'_>, parent: &str, options: Dict<'_>) -> zbus::Result<()>;
    #[zbus(property, name = "version")]
    fn version(&self) -> zbus::Result<u32>;
    #[zbus(signal)]
    fn activated(&self, session: ObjectPath<'_>, id: &str, time: u64, options: Answer) -> zbus::Result<()>;
    #[zbus(signal)]
    fn shortcuts_changed(&self, session: ObjectPath<'_>, shortcuts: Vec<(String, Answer)>) -> zbus::Result<()>;
}

/// Follows the switch in the settings. Never returns.
pub async fn watch(mut on: watch::Receiver<bool>, service: InterfaceRef<Service>) {
    // Right after the login, the desktop may not be ready yet.
    let mut patience = 5;
    loop {
        if *on.borrow_and_update() {
            let result = tokio::select! {
                r = async {
                    loop {
                        match listen(&service).await {
                            Err(e) if e == MISSING && patience > 0 => patience -= 1,
                            Err(e) if e == RESTARTED => patience = 5,
                            Err(e) if e == AGAIN => continue,
                            other => return other,
                        }
                        service.get().await.set_shortcuts(&service, String::new()).await;
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                } => r,
                // Switched off: the connection goes away, and the shortcuts with it.
                _ = on.wait_for(|on| !on) => Ok(()),
            };
            service.get().await.set_shortcuts(&service, String::new()).await;
            if let Err(e) = result {
                eprintln!("shortcuts: {e}");
                service.get().await.recording.tell(e);
            }
        }
        patience = 0;
        if on.changed().await.is_err() {
            return;
        }
    }
}

async fn listen(service: &InterfaceRef<Service>) -> Result<(), String> {
    let missing = |_| MISSING.to_owned();
    // A connection of its own, because the desktop takes the name of the app from it.
    let bus = zbus::Connection::session().await.map_err(|e| e.to_string())?;
    // Newer desktops want to be told who is asking. Older ones find out by themselves.
    let _ = bus.call_method(Some(DESKTOP), PATH, Some("org.freedesktop.host.portal.Registry"), "Register", &(APP, Dict::new())).await;
    let portal = PortalProxy::new(&bus).await.map_err(missing)?;
    let mut pressed = portal.receive_activated().await.map_err(missing)?;
    let mut changed = portal.receive_shortcuts_changed().await.map_err(missing)?;
    // Its shortcuts go away with it.
    let mut owner = portal.inner().receive_owner_changed().await.map_err(missing)?;

    let answer = request(&bus, |token| {
        let portal = &portal;
        async move { portal.create_session(Dict::from([("handle_token", token.into()), ("session_handle_token", "kinescope".into())])).await }
    })
    .await
    .map_err(|e| e.unwrap_or_else(|| MISSING.into()))?;
    let session =
        answer.get("session_handle").and_then(|v| v.downcast_ref::<&str>().ok()).ok_or("The desktop did not open a session for shortcuts")?.to_owned();
    let session = ObjectPath::try_from(session).map_err(|e| e.to_string())?;

    let wanted: Vec<(&str, Dict)> =
        ALL.iter().map(|(id, about, keys)| (*id, Dict::from([("description", (*about).into()), ("preferred_trigger", (*keys).into())]))).collect();
    let answer = request(&bus, |token| {
        let (portal, session, wanted) = (&portal, &session, &wanted);
        async move { portal.bind_shortcuts(session, wanted, "", Dict::from([("handle_token", token.into())])).await }
    })
    .await
    .map_err(|e| e.unwrap_or_else(|| MISSING.into()))?;
    let bound = answer.get("shortcuts").and_then(|v| Vec::<(String, Answer)>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default();
    service.get().await.set_shortcuts(service, describe(&bound)).await;
    let (configure, keys_changed) = {
        let service = service.get().await;
        (service.configure.clone(), service.keys_changed.clone())
    };

    loop {
        tokio::select! {
            _ = keys_changed.notified() => return Err(AGAIN.into()),
            Some(signal) = pressed.next() => {
                if let Ok(a) = signal.args() {
                    let (service, id) = (service.clone(), a.id.to_owned());
                    tokio::spawn(async move { service.get().await.press(&service, &id).await });
                }
            }
            Some(signal) = changed.next() => {
                if let Ok(a) = signal.args() {
                    service.get().await.set_shortcuts(service, describe(&a.shortcuts)).await;
                }
            }
            Some(answer) = asked(&configure) => {
                // Only newer desktops can show their settings for this.
                let can = portal.version().await.is_ok_and(|v| v >= 2) && !is_pleamar(&bus).await;
                let shown = can && portal.configure_shortcuts(&session, "", Dict::new()).await.is_ok();
                let _ = answer.send(shown);
            }
            Some(None) = owner.next() => return Err(RESTARTED.into()),
            else => return Err("The desktop stopped listening for shortcuts".into()),
        }
    }
}

/// pleamar-wm says yes to showing its settings for this, but has none.
async fn is_pleamar(bus: &zbus::Connection) -> bool {
    let name = "org.freedesktop.impl.portal.desktop.pleamar";
    match zbus::fdo::DBusProxy::new(bus).await {
        Ok(d) => d.name_has_owner(name.try_into().expect("a name")).await.unwrap_or(false),
        Err(_) => false,
    }
}

/// On pleamar-wm the keys are in a file. It looks there only when an app sets up its shortcuts, and tells nobody about changes.
pub async fn follow_pleamar(service: InterfaceRef<Service>) {
    let Some(file) = pleamar::keys_file() else { return };
    let Ok(bus) = zbus::Connection::session().await else { return };
    let (mut seen, mut before) = (None, None);
    loop {
        let stamp = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        if stamp.is_some() && stamp != seen && is_pleamar(&bus).await {
            seen = stamp;
            // Empty: put away for a moment, while its settings wait for new keys.
            if let Some(text) = std::fs::read_to_string(&file).ok().filter(|t| !t.trim().is_empty()) {
                let keys = pleamar::read(&text);
                service.get().await.set_commands(&service, keys.commands).await;
                if before.replace(keys.shortcuts.clone()).is_some_and(|b| b != keys.shortcuts) {
                    // It looks at the file no more than once a second.
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    service.get().await.keys_changed.notify_waiters();
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn asked(configure: &Configure) -> Option<oneshot::Sender<bool>> {
    configure.1.lock().await.recv().await
}

/// {"save": "Alt+F10"}. Shortcuts without keys are left out.
fn describe(bound: &[(String, Answer)]) -> String {
    let keys = |a: &Answer| a.get("trigger_description").and_then(|v| v.downcast_ref::<&str>().ok().map(pleamar::tidy)).filter(|k| !k.is_empty());
    let map: serde_json::Map<String, serde_json::Value> = bound.iter().filter_map(|(id, a)| Some((id.clone(), keys(a)?.into()))).collect();
    serde_json::Value::Object(map).to_string()
}

/// Asks the desktop for something and waits for its answer, which comes as a signal. An empty error: there is nobody to ask.
async fn request<F: std::future::Future<Output = zbus::Result<OwnedObjectPath>>>(
    bus: &zbus::Connection,
    ask: impl FnOnce(String) -> F,
) -> Result<Answer, Option<String>> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let token = format!("kinescope{}", COUNT.fetch_add(1, Relaxed));
    let me = bus.unique_name().ok_or(None)?.trim_start_matches(':').replace('.', "_");
    // Listening before asking, or a quick answer would be missed.
    let path = format!("{PATH}/request/{me}/{token}");
    let proxy = zbus::Proxy::new(bus, DESKTOP, path, "org.freedesktop.portal.Request").await.map_err(|e| Some(e.to_string()))?;
    let mut answers = proxy.receive_signal("Response").await.map_err(|_| None)?;
    ask(token).await.map_err(|_| None)?;
    let answer = answers.next().await.ok_or_else(|| Some("The desktop did not answer".to_owned()))?;
    let (code, results): (u32, Answer) = answer.body().deserialize().map_err(|e| Some(e.to_string()))?;
    match code {
        0 => Ok(results),
        1 => Err(Some("The shortcuts were not allowed".into())),
        _ => Err(Some("The desktop could not set up the shortcuts".into())),
    }
}
