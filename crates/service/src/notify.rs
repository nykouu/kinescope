//! Tells people about saved clips and problems when they aren't looking at the window.

use crate::tray;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use zbus::zvariant::Value;

const APP: &str = "io.github.nykouu.Kinescope";

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app: &str,
        replaces: u32,
        icon: &str,
        title: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        timeout: i32,
    ) -> zbus::Result<u32>;
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action: &str) -> zbus::Result<()>;
    /// Comes right before the other one, on desktops that have it.
    #[zbus(signal)]
    fn activation_token(&self, id: u32, token: &str) -> zbus::Result<()>;
}

/// What a notification is about, for a click on it
pub enum Click {
    /// The editor can open it.
    Video(PathBuf),
    Picture(PathBuf),
    Call(Arc<tokio::sync::Notify>),
}

#[derive(Clone)]
pub struct Notifier {
    bus: zbus::Connection,
    /// What a click on each notification is for
    clicks: Arc<Mutex<HashMap<u32, Click>>>,
}

impl Notifier {
    pub fn new(bus: zbus::Connection) -> Self {
        let me = Notifier { bus, clicks: Arc::default() };
        let n = me.clone();
        tokio::spawn(async move {
            let Ok(proxy) = NotificationsProxy::new(&n.bus).await else { return };
            let Ok(mut signals) = proxy.receive_action_invoked().await else { return };
            let Ok(mut tokens) = proxy.receive_activation_token().await else { return };
            let mut token = None;
            loop {
                let signal = tokio::select! {
                    biased;
                    Some(t) = tokens.next() => {
                        token = t.args().ok().map(|a| (a.id, a.token.to_owned()));
                        continue;
                    }
                    Some(s) = signals.next() => s,
                    else => return,
                };
                let Ok(a) = signal.args() else { continue };
                let token = token.take().filter(|t| t.0 == a.id).map(|t| t.1);
                let click = n.clicks.lock().unwrap().remove(&a.id);
                let clip = match click {
                    Some(Click::Video(clip)) if a.action == "default" && tray::open(token, &["--edit".as_ref(), clip.as_os_str()]) => None,
                    Some(Click::Video(clip) | Click::Picture(clip)) => Some(clip),
                    Some(Click::Call(who)) => {
                        who.notify_one();
                        None
                    }
                    None => None,
                };
                if let Some(clip) = clip {
                    let n = n.clone();
                    tokio::spawn(async move {
                        if let Err(e) = n.show_in_files(&clip).await {
                            eprintln!("The folder could not be opened: {e}");
                        }
                    });
                }
            }
        });
        me
    }

    /// Whether somebody is looking at Kinescope's window, which shows these things itself. It said so, and is still there.
    pub async fn is_watched(&self, watched: bool) -> bool {
        let Ok(bus) = zbus::fdo::DBusProxy::new(&self.bus).await else { return false };
        watched && bus.name_has_owner(APP.try_into().expect("a valid name")).await.unwrap_or(false)
    }

    pub async fn show(&self, title: &str, body: &str, click: Option<Click>) {
        let actions: &[&str] = match click {
            Some(Click::Video(_)) => &["default", "Edit", "show", "Show in Files"],
            Some(Click::Call(_)) => &["default", "Restart", "restart", "Restart"],
            Some(Click::Picture(_)) => &["default", "Show in Files", "show", "Show in Files"],
            None => &[],
        };
        let hints = HashMap::from([("desktop-entry", APP.into())]);
        let sent = async { NotificationsProxy::new(&self.bus).await?.notify("Kinescope", 0, APP, title, body, actions, hints, -1).await }.await;
        if let (Ok(id), Some(click)) = (sent, click) {
            let mut clicks = self.clicks.lock().unwrap();
            // Nobody clicks on very old ones.
            if clicks.len() > 50 {
                clicks.clear();
            }
            clicks.insert(id, click);
        }
    }

    /// Opens the folder in the default file manager. Asking for the clip itself would go to whichever program answers
    /// for all file managers, and that is often Dolphin's background process.
    async fn show_in_files(&self, clip: &std::path::Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let folder = std::fs::File::open(clip.parent().ok_or("no folder")?)?;
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        self.bus
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.OpenURI"),
                "OpenFile",
                &("", zbus::zvariant::Fd::from(&folder), options),
            )
            .await?;
        Ok(())
    }
}
