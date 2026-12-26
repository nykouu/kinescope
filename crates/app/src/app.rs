//! What all pages share: the settings, the service, and telling each other about changes.

use crate::client::Client;
use gtk::glib;
use kinescope_core::settings::Settings;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

type Watcher = Box<dyn Fn(&App)>;
type Navigate = Rc<dyn Fn(&str, &str)>;

pub struct State {
    client: RefCell<Option<Client>>,
    settings: RefCell<Settings>,
    watchers: RefCell<Vec<Watcher>>,
    /// Set while the pages are being updated, so that isn't taken for somebody changing something.
    updating: Cell<bool>,
    sending: Cell<u32>,
    /// How many clips have been saved while the window was open
    pub saves: Cell<u32>,
    /// How often a stream key was changed
    pub keys: Cell<u32>,
    /// The gallery's
    pub search: RefCell<Option<gtk::SearchEntry>>,
    /// Opens a tab, and a page of the settings
    pub navigate: RefCell<Option<Navigate>>,
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
}

#[derive(Clone)]
pub struct App(Rc<State>);

impl std::ops::Deref for App {
    type Target = State;
    fn deref(&self) -> &State {
        &self.0
    }
}

impl App {
    pub fn new(window: adw::ApplicationWindow, toasts: adw::ToastOverlay) -> Self {
        App(Rc::new(State {
            client: RefCell::default(),
            settings: RefCell::default(),
            watchers: RefCell::default(),
            updating: Cell::new(false),
            sending: Cell::new(0),
            saves: Cell::new(0),
            keys: Cell::new(0),
            search: RefCell::default(),
            navigate: RefCell::default(),
            window,
            toasts,
        }))
    }

    pub fn connect(&self, client: Client) {
        let app = self.clone();
        client.on_change(move || app.update());
        *self.client.borrow_mut() = Some(client);
        self.update();
    }

    pub fn client(&self) -> Option<Client> {
        self.client.borrow().clone().filter(Client::is_there)
    }

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// off, starting, on, paused or waiting
    pub fn recording(&self) -> String {
        self.client().map(|c| c.property("Recording")).unwrap_or_default()
    }

    pub fn replay(&self) -> String {
        self.client().map(|c| c.property("Replay")).unwrap_or_default()
    }

    pub fn stream(&self) -> String {
        self.client().map(|c| c.property("Stream")).unwrap_or_default()
    }

    /// Calls `f` now and whenever the settings or the service change.
    pub fn watch(&self, f: impl Fn(&App) + 'static) {
        self.updating.set(true);
        f(self);
        self.updating.set(false);
        self.watchers.borrow_mut().push(Box::new(f));
    }

    fn update(&self) {
        // Changes of our own that are still on their way must not be undone by an answer to an older one.
        if self.sending.get() == 0 {
            if let Some(s) = self.client().and_then(|c| Settings::parse(&c.property("Settings")).ok()) {
                *self.settings.borrow_mut() = s;
            }
        }
        self.refresh();
    }

    pub fn refresh(&self) {
        let before = self.updating.replace(true);
        self.watchers.borrow().iter().for_each(|f| f(self));
        self.updating.set(before);
    }

    /// Changes the settings, unless it is only the page being updated.
    pub fn change(&self, f: impl FnOnce(&mut Settings)) {
        if self.updating.get() {
            return;
        }
        let mut new = self.settings();
        f(&mut new);
        let new = new.checked();
        if new == *self.settings.borrow() {
            return;
        }
        *self.settings.borrow_mut() = new;
        self.refresh();
        // A slider makes many changes in a row. Only the last one counts.
        self.sending.set(self.sending.get() + 1);
        let app = self.clone();
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(300)).await;
            if app.sending.get() == 1 {
                let json = app.settings().to_json();
                if let Some(client) = app.client() {
                    if let Err(e) = client.apply_settings(&json).await {
                        app.toast(&e);
                    }
                }
            }
            app.sending.set(app.sending.get() - 1);
        });
    }

    /// Changes a page without it being taken for somebody changing a setting.
    pub fn quietly(&self, f: impl FnOnce()) {
        let before = self.updating.replace(true);
        f();
        self.updating.set(before);
    }

    pub fn is_updating(&self) -> bool {
        self.updating.get()
    }

    /// Does something with the service, and shows what went wrong.
    pub fn run<F: std::future::Future<Output = Result<(), String>> + 'static>(&self, f: impl FnOnce(Client) -> F + 'static) {
        let app = self.clone();
        glib::spawn_future_local(async move {
            let result = match app.client() {
                Some(client) => f(client).await,
                None => Err("The background service is not running".into()),
            };
            if let Err(e) = result {
                app.toast(&e);
            }
            // A switch that couldn't be switched goes back.
            app.update();
        });
    }

    /// tab: gallery, record, stream or settings. page: one of the settings, or empty.
    pub fn go(&self, tab: &str, page: &str) {
        let navigate = self.navigate.borrow().clone();
        if let Some(f) = navigate {
            f(tab, page);
        }
    }

    pub fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(6).build());
    }
}
