//! The overlay: a few big buttons above whatever is on the screen. Starting it again closes it.

mod client;
mod select;

use adw::prelude::*;
use client::{Client, Signal};
use gtk::{gdk, glib};
use kinescope_core::settings::{Overlay, Settings};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const ID: &str = "io.github.nykouu.Kinescope.Overlay";
/// It stays ready for a while, so it opens at once the next time.
const LINGER: Duration = Duration::from_secs(300);

fn main() -> glib::ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--select-area") => return select::run(),
        Some("--version") => {
            println!("kinescope-overlay {}", env!("CARGO_PKG_VERSION"));
            return glib::ExitCode::SUCCESS;
        }
        _ => {}
    }
    let app = adw::Application::builder().application_id(ID).build();
    app.connect_startup(|_| look());
    let overlay: Rc<RefCell<Option<View>>> = Rc::default();
    app.connect_activate(move |app| {
        let known = overlay.borrow().clone();
        match known {
            Some(view) if view.window.is_visible() => view.hide(),
            Some(view) if view.is_current() => view.show(),
            _ => {
                if let Some(old) = known {
                    old.window.destroy();
                }
                let (app, overlay) = (app.clone(), overlay.clone());
                // Nothing else keeps it running until there is a window.
                let hold = app.hold();
                glib::spawn_future_local(async move {
                    match Client::connect().await {
                        Ok(client) => {
                            let view = View::new(&app, client);
                            view.show();
                            *overlay.borrow_mut() = Some(view);
                        }
                        Err(e) => eprintln!("{e}"),
                    }
                    drop(hold);
                });
            }
        }
    });
    app.run()
}

/// The colours and icons.
fn look() {
    // Dark on every desktop, as it lies on top of games and videos.
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    gtk::gio::resources_register_include!("kinescope.gresource").expect("built in");
    let display = gdk::Display::default().expect("a display");
    gtk::IconTheme::for_display(&display).add_resource_path("/io/github/nykouu/Kinescope/icons");
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("overlay.css"));
    gtk::style_context_add_provider_for_display(&gdk::Display::default().expect("a display"), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

#[derive(Clone)]
struct View {
    window: gtk::ApplicationWindow,
    client: Client,
    style: Overlay,
    shown: Rc<Cell<u32>>,
    message: gtk::Label,
}

fn settings(client: &Client) -> Settings {
    Settings::parse(&client.property("Settings")).unwrap_or_default()
}

impl View {
    fn new(app: &adw::Application, client: Client) -> Self {
        let style = settings(&client).overlay;
        let window = gtk::ApplicationWindow::builder().application(app).title("Kinescope Overlay").decorated(false).css_classes(["k-overlay"]).build();
        let message = gtk::Label::builder().css_classes(["error"]).wrap(true).visible(false).build();
        let view = View { window: window.clone(), client, style, shown: Rc::default(), message };
        let above = place(&window, style);
        let content = match style {
            Overlay::Panel => view.panel(),
            Overlay::Strip => view.strip(),
        };
        window.set_child(Some(&content));
        if above && style == Overlay::Panel {
            window.add_css_class("k-dim");
            // A click next to the panel closes it.
            let click = gtk::GestureClick::new();
            let v = view.clone();
            click.connect_released(move |g, _, x, y| {
                let hit = g.widget().and_then(|w| w.pick(x, y, gtk::PickFlags::DEFAULT));
                if hit.is_none_or(|w| w == *v.window.upcast_ref::<gtk::Widget>()) {
                    v.hide();
                }
            });
            window.add_controller(click);
        }
        let keys = gtk::EventControllerKey::new();
        let v = view.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                v.hide();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let v = view.clone();
        view.client.on_signal(move |s| {
            if let Signal::Problem { message } = s {
                v.say(&message);
            }
        });
        view
    }

    fn is_current(&self) -> bool {
        self.client.is_there() && settings(&self.client).overlay == self.style
    }

    fn show(&self) {
        self.shown.set(self.shown.get() + 1);
        self.message.set_visible(false);
        self.window.present();
    }

    fn hide(&self) {
        self.window.set_visible(false);
        let (me, turn) = (self.clone(), self.shown.get());
        glib::timeout_add_local_once(LINGER, move || {
            if me.shown.get() == turn && !me.window.is_visible() {
                me.window.destroy();
            }
        });
    }

    fn say(&self, text: &str) {
        self.message.set_label(text);
        self.message.set_visible(true);
        // Something went wrong after it was closed: it comes back to say so.
        if !self.window.is_visible() {
            self.shown.set(self.shown.get() + 1);
            self.window.present();
        }
    }

    fn run<F: std::future::Future<Output = Result<(), String>> + 'static>(&self, f: impl FnOnce(Client) -> F + 'static) {
        let me = self.clone();
        self.message.set_visible(false);
        glib::spawn_future_local(async move {
            if let Err(e) = f(me.client.clone()).await {
                me.say(&e);
            }
        });
    }

    fn record(&self) {
        if self.client.property("Recording") == "off" {
            // It shouldn't be in the recording.
            if self.style == Overlay::Panel {
                self.hide();
            }
            self.run(|c| async move { c.start_recording().await });
        } else {
            self.run(|c| async move { c.stop_recording().await });
        }
    }

    fn pause(&self) {
        let pause = self.client.property("Recording") != "paused";
        self.run(move |c| async move { c.set_paused(pause).await });
    }

    fn save(&self, seconds: u32) {
        if self.style == Overlay::Panel {
            self.hide();
        }
        self.run(move |c| async move { c.save_replay(seconds).await });
    }

    /// Calls `f` now and with every change, and every half a second with the time while it is visible and recording.
    fn watch(&self, f: impl Fn(&Client) + Clone + 'static, time: impl Fn(u64) + 'static) {
        let client = self.client.clone();
        f(&client);
        let (g, c) = (f.clone(), client.clone());
        client.on_change(move || g(&c));
        let window = self.window.downgrade();
        glib::spawn_future_local(async move {
            while let Some(w) = window.upgrade() {
                if w.is_visible() && matches!(client.property("Recording").as_str(), "on" | "paused") {
                    if let Ok(t) = client.elapsed().await {
                        time(t);
                    }
                }
                drop(w);
                glib::timeout_future(Duration::from_millis(500)).await;
            }
        });
    }

    fn open_window(&self) {
        self.hide();
        if let Err(e) = kinescope_core::programs::command("kinescope").arg("--settings").spawn() {
            self.say(&format!("Could not open the window: {e}"));
        }
    }

    fn icon_button(&self, icon: &str, name: &str, f: fn(&View)) -> gtk::Button {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(name).css_classes(["flat", "circular"]).valign(gtk::Align::Center).build();
        let v = self.clone();
        b.connect_clicked(move |_| f(&v));
        b
    }

    fn panel(&self) -> gtk::Widget {
        let column = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .width_request(640)
            .css_classes(["k-panel"])
            .build();
        let head = gtk::Box::builder().spacing(6).build();
        head.append(&gtk::Label::builder().label("Kinescope").css_classes(["title-4"]).xalign(0.0).hexpand(true).build());
        head.append(&self.icon_button("emblem-system-symbolic", "All Settings", View::open_window));
        head.append(&self.icon_button("window-close-symbolic", "Close", View::hide));
        column.append(&head);
        column.append(&self.message);

        let tiles = gtk::Box::builder().spacing(12).homogeneous(true).build();
        let record = Tile::new("media-record-symbolic");
        let pause = Tile::new("media-playback-pause-symbolic");
        let save = Tile::new("document-open-recent-symbolic");
        for (tile, act) in [(&record, View::record as fn(&View)), (&pause, View::pause), (&save, |v| v.save(0))] {
            let v = self.clone();
            tile.button.connect_clicked(move |_| act(&v));
            tiles.append(&tile.button);
        }
        column.append(&tiles);
        let (more, show_more) = self.more();
        column.append(&more);

        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        let replay = adw::ActionRow::builder().title("Instant Replay").build();
        let switch = gtk::Switch::builder().valign(gtk::Align::Center).build();
        switch.update_property(&[gtk::accessible::Property::Label("Instant Replay")]);
        replay.add_suffix(&switch);
        list.append(&replay);
        let last = adw::ActionRow::builder().title("Save Only the Last").build();
        let parts = gtk::Box::builder().css_classes(["linked"]).valign(gtk::Align::Center).build();
        let mut shorter = Vec::new();
        for (seconds, label) in [(15, "15 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")] {
            let b = gtk::Button::with_label(label);
            let v = self.clone();
            b.connect_clicked(move |_| v.save(seconds));
            parts.append(&b);
            shorter.push((seconds, b));
        }
        last.add_suffix(&parts);
        list.append(&last);
        column.append(&list);

        let updating = Rc::new(Cell::new(false));
        let (v, u) = (self.clone(), updating.clone());
        switch.connect_active_notify(move |s| {
            if !u.get() {
                let on = s.is_active();
                v.run(move |c| async move { c.set_replay(on).await });
            }
        });
        let title = record.title.clone();
        let time = record.note.clone();
        self.watch(
            move |c| {
                show_more(c);
                let (rec, rep, s) = (c.property("Recording"), c.property("Replay"), settings(c));
                let keys: serde_json::Value = serde_json::from_str(&c.property("Shortcuts")).unwrap_or_default();
                let key = |id: &str| keys[id].as_str().unwrap_or_default().to_owned();
                let going = matches!(rec.as_str(), "on" | "paused");
                title.set_label(if rec == "off" { "Record" } else { "Stop Recording" });
                if !going {
                    record.note.set_label(match rec.as_str() {
                        "off" => "Ready",
                        "starting" => "Waiting for a screen",
                        _ => "Starting again soon",
                    });
                }
                record.set(going, true, &key("record"));
                pause.title.set_label(if rec == "paused" { "Resume" } else { "Pause" });
                pause.note.set_label(if rec == "paused" {
                    "Paused"
                } else if going {
                    "In the same file"
                } else {
                    "Not recording"
                });
                pause.set(false, going, &key("pause"));
                save.title.set_label("Save Replay");
                let on = rep == "on";
                save.note.set_label(&match rep.as_str() {
                    "on" => format!("Last {} ready", length(s.replay.seconds)),
                    "off" | "" => "Instant Replay is off".into(),
                    _ => "Instant Replay is waiting".to_owned(),
                });
                save.set(false, on, &key("save"));
                updating.set(true);
                switch.set_active(rep != "off");
                updating.set(false);
                replay.set_subtitle(&format!("Keeps the last {}", length(s.replay.seconds)));
                shorter.iter().for_each(|(seconds, b)| b.set_sensitive(on && *seconds < s.replay.seconds));
            },
            move |t| time.set_label(&clock(t)),
        );
        column.upcast()
    }

    /// Things that need no explanation. The function shows how they are.
    fn more(&self) -> (gtk::Box, impl Fn(&Client) + Clone + 'static) {
        let line = gtk::Box::builder().spacing(12).homogeneous(true).build();
        let button = |icon: &str, f: fn(&View)| {
            let content = adw::ButtonContent::builder().icon_name(icon).build();
            let b = gtk::Button::builder().child(&content).css_classes(["k-more"]).build();
            let v = self.clone();
            b.connect_clicked(move |_| f(&v));
            line.append(&b);
            (b, content)
        };
        let (_, shot) = button("camera-photo-symbolic", View::shoot);
        let (mic, mic_text) = button("audio-input-microphone-symbolic", View::mute);
        let (camera, camera_text) = button("camera-web-symbolic", View::hide_camera);
        let (live, live_text) = button("kinescope-stream-symbolic", View::stream);
        shot.set_label("Screenshot");
        let show = move |c: &Client| {
            let muted = settings(c).mic_muted;
            mic_text.set_label(if muted { "Microphone Muted" } else { "Mute Microphone" });
            mic_text.set_icon_name(if muted { "microphone-disabled-symbolic" } else { "audio-input-microphone-symbolic" });
            let webcam = settings(c).camera;
            camera.set_visible(webcam.on);
            camera_text.set_label(if webcam.hidden { "Camera Hidden" } else { "Hide Camera" });
            let state = c.property("Stream");
            live_text.set_label(match state.as_str() {
                "" | "off" => "Go Live",
                "starting" => "Connecting",
                "on" => "End Stream",
                _ => "Reconnecting",
            });
            for (b, on) in [(&mic, muted), (&camera, webcam.hidden), (&live, !matches!(state.as_str(), "" | "off"))] {
                if on {
                    b.add_css_class("k-active")
                } else {
                    b.remove_css_class("k-active")
                }
            }
        };
        (line, show)
    }

    fn shoot(&self) {
        self.hide();
        self.run(|c| async move {
            // Until it is really gone from the screen
            glib::timeout_future(Duration::from_millis(250)).await;
            c.take_screenshot().await
        });
    }

    fn mute(&self) {
        let mute = !settings(&self.client).mic_muted;
        self.run(move |c| async move { c.set_mic_muted(mute).await });
    }

    fn hide_camera(&self) {
        let hide = !settings(&self.client).camera.hidden;
        self.run(move |c| async move { c.set_camera_hidden(hide).await });
    }

    fn stream(&self) {
        if self.client.property("Stream") == "off" {
            // The desktop may ask for a screen, and this would be in front.
            if self.style == Overlay::Panel {
                self.hide();
            }
            self.run(|c| async move { c.start_stream().await });
        } else {
            self.run(|c| async move { c.stop_stream().await });
        }
    }

    fn strip(&self) -> gtk::Widget {
        let bar = gtk::Box::builder().spacing(6).css_classes(["k-panel", "k-strip"]).halign(gtk::Align::Center).build();
        let time = gtk::Label::builder().css_classes(["heading", "numeric", "k-time"]).build();
        let button = |label: &str, f: fn(&View)| {
            let b = gtk::Button::with_label(label);
            let v = self.clone();
            b.connect_clicked(move |_| f(&v));
            bar.append(&b);
            b
        };
        bar.append(&time);
        let record = button("Record", View::record);
        let pause = button("Pause", View::pause);
        let save = button("Save Replay", |v| v.save(0));
        let live = gtk::Label::builder().label("LIVE").css_classes(["caption-heading", "k-live"]).valign(gtk::Align::Center).build();
        bar.prepend(&live);
        let mic = self.icon_button("audio-input-microphone-symbolic", "Mute Microphone", View::mute);
        bar.append(&mic);
        let camera = self.icon_button("camera-web-symbolic", "Hide Camera", View::hide_camera);
        bar.append(&camera);
        bar.append(&self.icon_button("camera-photo-symbolic", "Screenshot", View::shoot));
        bar.append(&self.message);
        bar.append(&self.icon_button("emblem-system-symbolic", "All Settings", View::open_window));
        bar.append(&self.icon_button("window-close-symbolic", "Close", View::hide));
        let t = time.clone();
        self.watch(
            move |c| {
                let rec = c.property("Recording");
                let going = matches!(rec.as_str(), "on" | "paused");
                time.set_visible(going);
                if rec == "on" {
                    time.add_css_class("k-on")
                } else {
                    time.remove_css_class("k-on")
                }
                record.set_label(if rec == "off" { "Record" } else { "Stop" });
                pause.set_visible(going);
                pause.set_label(if rec == "paused" { "Resume" } else { "Pause" });
                save.set_sensitive(c.property("Replay") == "on");
                live.set_visible(c.property("Stream") == "on");
                let muted = settings(c).mic_muted;
                mic.set_icon_name(if muted { "microphone-disabled-symbolic" } else { "audio-input-microphone-symbolic" });
                mic.set_tooltip_text(Some(if muted { "Unmute Microphone" } else { "Mute Microphone" }));
                let webcam = settings(c).camera;
                camera.set_visible(webcam.on);
                camera.set_icon_name(if webcam.hidden { "camera-disabled-symbolic" } else { "camera-web-symbolic" });
                camera.set_tooltip_text(Some(if webcam.hidden { "Show Camera" } else { "Hide Camera" }));
            },
            move |s| t.set_label(&clock(s)),
        );
        bar.upcast()
    }
}

/// A big button with an icon, its keys, and what it does
#[derive(Clone)]
struct Tile {
    button: gtk::Button,
    title: gtk::Label,
    note: gtk::Label,
    keys: gtk::Label,
}

impl Tile {
    fn new(icon: &str) -> Self {
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
        let top = gtk::Box::builder().margin_bottom(15).build();
        top.append(&gtk::Image::builder().icon_name(icon).pixel_size(32).hexpand(true).halign(gtk::Align::Start).build());
        let keys = gtk::Label::builder().css_classes(["caption-heading", "k-keys"]).valign(gtk::Align::Start).build();
        top.append(&keys);
        let title = gtk::Label::builder().css_classes(["title-4"]).xalign(0.0).build();
        let note = gtk::Label::builder().css_classes(["caption", "numeric", "dim-label"]).xalign(0.0).build();
        column.append(&top);
        column.append(&title);
        column.append(&note);
        let button = gtk::Button::builder().child(&column).css_classes(["card", "k-tile"]).build();
        Tile { button, title, note, keys }
    }

    fn set(&self, active: bool, possible: bool, keys: &str) {
        if active {
            self.button.add_css_class("k-active")
        } else {
            self.button.remove_css_class("k-active")
        }
        self.button.set_sensitive(possible);
        self.keys.set_visible(!keys.is_empty());
        self.keys.set_label(keys);
    }
}

/// Covers a display completely, panels included.
#[cfg(feature = "layer-shell")]
fn cover(window: &gtk::ApplicationWindow, monitor: &gdk::Monitor) {
    use gtk4_layer_shell::{Edge, LayerShell};
    if place(window, Overlay::Panel) {
        window.set_monitor(Some(monitor));
        window.set_anchor(Edge::Top, true);
    } else {
        window.fullscreen_on_monitor(monitor);
    }
}

#[cfg(not(feature = "layer-shell"))]
fn cover(window: &gtk::ApplicationWindow, monitor: &gdk::Monitor) {
    window.fullscreen_on_monitor(monitor);
}

/// Above everything else where the desktop allows it. Otherwise it is an ordinary window.
#[cfg(feature = "layer-shell")]
fn place(window: &gtk::ApplicationWindow, style: Overlay) -> bool {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    // It complains when asked on X11.
    let wayland = gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkWaylandDisplay");
    if !wayland || !gtk4_layer_shell::is_supported() {
        return false;
    }
    window.init_layer_shell();
    window.set_namespace(Some("kinescope"));
    window.set_layer(Layer::Overlay);
    // Over panels as well
    window.set_exclusive_zone(-1);
    window.set_anchor(Edge::Top, true);
    match style {
        Overlay::Panel => {
            [Edge::Bottom, Edge::Left, Edge::Right].into_iter().for_each(|e| window.set_anchor(e, true));
            window.set_keyboard_mode(KeyboardMode::Exclusive);
        }
        // The game keeps the keyboard until somebody clicks on the strip.
        Overlay::Strip => {
            window.set_margin(Edge::Top, 0);
            window.set_keyboard_mode(KeyboardMode::OnDemand);
        }
    }
    true
}

#[cfg(not(feature = "layer-shell"))]
fn place(_: &gtk::ApplicationWindow, _: Overlay) -> bool {
    false
}

fn clock(t: u64) -> String {
    format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}

fn length(seconds: u32) -> String {
    match seconds {
        60 => "minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}
