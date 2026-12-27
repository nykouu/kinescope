use crate::app::App;
use crate::client::Client;
use crate::widgets::{group, page, row};
use adw::prelude::*;
use gtk::{gio, glib};
use kinescope_core::engine;
use kinescope_core::programs;
use kinescope_core::settings::Source;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

pub fn build(app: &App) -> gtk::Widget {
    page(&[recording(app).upcast_ref(), replay(app).upcast_ref(), quick(app).upcast_ref()]).upcast()
}

pub fn card(title: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let card = gtk::Box::builder().css_classes(["card", "k-card"]).spacing(12).build();
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).valign(gtk::Align::Center).build();
    let title = gtk::Label::builder().label(title).css_classes(["title-2", "numeric"]).xalign(0.0).build();
    let note = gtk::Label::builder().css_classes(["dim-label"]).xalign(0.0).wrap(true).build();
    text.append(&title);
    text.append(&note);
    card.append(&text);
    (card, title, note)
}

pub fn button(label: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).css_classes(["pill"]).build();
    if !class.is_empty() {
        b.add_css_class(class);
    }
    b
}

fn recording(app: &App) -> gtk::Box {
    let (card, title, note) = card("Recording");
    let pause = button("Pause", "");
    let main = button("Start Recording", "suggested-action");
    card.append(&pause);
    card.append(&main);

    let a = app.clone();
    main.connect_clicked(move |_| {
        let start = a.recording() == "off";
        a.run(move |c| async move {
            if start {
                c.start_recording().await
            } else {
                c.stop_recording().await
            }
        });
    });
    let a = app.clone();
    pause.connect_clicked(move |_| {
        let pause = a.recording() != "paused";
        a.run(move |c| async move { c.set_paused(pause).await });
    });

    let last = Rc::new(RefCell::new(String::new()));
    app.watch(move |app| {
        let state = app.recording();
        if state == "off" {
            let s = app.settings();
            note.set_label(&format!("{} at {} fps", s.format.summary(), s.fps));
        }
        if *last.borrow() == state && !state.is_empty() {
            return;
        }
        let (on, paused) = (state == "on", state == "paused");
        pause.set_visible(on || paused);
        pause.set_label(if paused { "Resume" } else { "Pause" });
        main.set_sensitive(!state.is_empty());
        main.set_label(if state == "off" || state.is_empty() {
            "Start Recording"
        } else if state == "starting" {
            "Cancel"
        } else {
            "Stop"
        });
        let idle = state == "off" || state.is_empty();
        for (class, set) in [("suggested-action", idle), ("destructive-action", on || paused || state == "waiting")] {
            if set {
                main.add_css_class(class)
            } else {
                main.remove_css_class(class)
            }
        }
        if on {
            title.add_css_class("k-recording")
        } else {
            title.remove_css_class("k-recording")
        }
        if idle || state == "starting" {
            title.set_label("Recording");
        }
        match state.as_str() {
            // The format is there already.
            "off" => {}
            "starting" => note.set_label("Waiting for a screen to be chosen"),
            "on" => note.set_label("Recording"),
            "paused" => note.set_label("Paused"),
            "waiting" => note.set_label("Interrupted, starting again soon"),
            _ => note.set_label("The background service is not running"),
        }
        *last.borrow_mut() = state;
        // Follows the time until the state changes.
        if on || paused {
            let (app, title, note, last) = (app.clone(), title.clone(), note.clone(), last.clone());
            let mine = last.borrow().clone();
            glib::spawn_future_local(async move {
                if let Some(text) = match app.client() {
                    Some(c) => c.note("recording").await.ok(),
                    None => None,
                }
                .filter(|t| !t.is_empty())
                {
                    if mine == "on" {
                        note.set_label(&text)
                    }
                }
                while *last.borrow() == mine {
                    let Some(client) = app.client() else { break };
                    if let Ok(t) = client.elapsed().await {
                        if *last.borrow() == mine {
                            title.set_label(&format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60));
                        }
                    }
                    glib::timeout_future(Duration::from_millis(500)).await;
                }
            });
        }
    });
    card
}

fn replay(app: &App) -> gtk::Box {
    let (card, title, note) = card("Instant Replay");
    title.set_css_classes(&["title-4"]);
    let save = button("Save Replay", "");
    save.remove_css_class("pill");
    let switch = gtk::Switch::builder().valign(gtk::Align::Center).build();
    switch.update_property(&[gtk::accessible::Property::Label("Instant Replay")]);
    card.append(&save);
    card.append(&switch);
    let a = app.clone();
    save.connect_clicked(move |_| a.run(|c| async move { c.save_replay(0).await }));
    connect_replay_switch(app, &switch);
    app.watch(move |app| {
        let state = app.replay();
        save.set_sensitive(state == "on");
        let text = match state.as_str() {
            "on" => format!("The last {} are ready", length(app.settings().replay.seconds)),
            "starting" => "Waiting for a screen to be chosen".into(),
            // The switch stands for more than this moment.
            "waiting" if app.settings().watches_games() => "Waiting for a game, or for its next try".into(),
            "waiting" => "Interrupted, starting again soon".into(),
            _ => "Keeps the last moments, ready to save".into(),
        };
        note.set_label(&text);
        if state != "waiting" {
            return;
        }
        // The service knows why.
        let (app, note) = (app.clone(), note.clone());
        glib::spawn_future_local(async move {
            let Some(client) = app.client() else { return };
            let why = client.note("replay").await.unwrap_or_default();
            if app.replay() == "waiting" && !why.is_empty() {
                note.set_label(&format!("Waiting: {why}"));
            }
        });
    });
    card
}

/// Shows the time as long as `on` says so.
pub fn follow_time<F: std::future::Future<Output = Result<u64, String>>>(
    app: &App,
    title: &gtk::Label,
    on: impl Fn() -> bool + 'static,
    time: impl Fn(Client) -> F + 'static,
) {
    let (app, title) = (app.clone(), title.clone());
    glib::spawn_future_local(async move {
        while on() {
            let Some(client) = app.client() else { break };
            if let Ok(t) = time(client).await {
                if on() {
                    title.set_label(&format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60));
                }
            }
            glib::timeout_future(Duration::from_millis(500)).await;
        }
    });
}

fn quick(app: &App) -> adw::PreferencesGroup {
    let group = group("");
    let shot = gtk::Button::builder().label("Take").valign(gtk::Align::Center).build();
    let a = app.clone();
    shot.connect_clicked(move |_| {
        // The window shouldn't be in it.
        a.window.minimize();
        let a2 = a.clone();
        a.run(move |c| async move {
            glib::timeout_future(Duration::from_millis(400)).await;
            let result = c.take_screenshot().await;
            a2.window.present();
            result
        });
    });
    group.add(&row("Screenshot", "Of the same screen, saved to the gallery", &shot));
    group
}

/// Also used on the replay page.
pub fn connect_replay_switch(app: &App, switch: &gtk::Switch) {
    let a = app.clone();
    switch.connect_active_notify(move |s| {
        if !a.is_updating() {
            let on = s.is_active();
            a.run(move |c| async move { c.set_replay(on).await });
        }
    });
    let s = switch.clone();
    app.watch(move |app| {
        let state = app.replay();
        s.set_sensitive(!state.is_empty());
        s.set_active(!matches!(state.as_str(), "" | "off"));
    });
}

pub fn length(seconds: u32) -> String {
    match seconds {
        60 => "1 minute".into(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}

/// Lets somebody draw it on the screen. The overlay's program does that, as it can cover everything.
fn select_area(app: &App) {
    let mut command = programs::command("kinescope-overlay");
    command.arg("--select-area");
    let app = app.clone();
    app.window.minimize();
    glib::spawn_future_local(async move {
        let args: Vec<_> = std::iter::once(command.get_program()).chain(command.get_args()).collect();
        let result = async {
            let process =
                gio::Subprocess::newv(&args, gio::SubprocessFlags::STDOUT_PIPE).map_err(|e| format!("The screen could not be covered: {}", e.message()))?;
            let (out, _) = process.communicate_utf8_future(None).await.map_err(|e| e.message().to_owned())?;
            // Nothing: somebody changed their mind.
            Ok::<_, String>(out.and_then(|t| parse_area(&t)))
        };
        let result = result.await;
        app.window.present();
        match result {
            Ok(Some(source)) => app.change(|s| s.source = source),
            // Shows the old choice again.
            Ok(None) => app.refresh(),
            Err(e) => {
                app.refresh();
                app.toast(&e);
            }
        }
    });
}

fn parse_area(text: &str) -> Option<Source> {
    let mut n = text.trim().split(',').map(str::parse::<i32>);
    let mut next = || n.next()?.ok();
    let (x, y, width, height) = (next()?, next()?, next()?, next()?);
    Some(Source::Area { x, y, width: width.try_into().ok()?, height: height.try_into().ok()? })
}

/// Which screen to record. For the settings.
pub fn screen(app: &App) -> adw::PreferencesGroup {
    let group = group("");

    // The displays come from the engine, which takes a moment.
    let names = gtk::StringList::new(if programs::can_name_displays() { &["Ask the Desktop Once", "An Area…"][..] } else { &["Ask the Desktop Once"] });
    let screen = adw::ComboRow::builder().title("Screen").model(&names).build();
    let again = gtk::Button::builder().icon_name("view-refresh-symbolic").css_classes(["flat"]).valign(gtk::Align::Center).tooltip_text("Choose Again").build();
    screen.add_suffix(&again);
    let ready = Rc::new(Cell::new(false));
    let (a, n, r) = (app.clone(), names.clone(), ready.clone());
    screen.connect_selected_notify(move |row| {
        if !r.get() || a.is_updating() {
            return;
        }
        let i = row.selected();
        let Some(name) = n.string(i) else { return };
        if i == 1 {
            return select_area(&a);
        }
        a.change(|s| s.source = if i == 0 { Source::Ask } else { Source::Display { name: name.split(',').next().unwrap_or_default().into() } });
    });
    let a = app.clone();
    again.connect_clicked(move |_| {
        if matches!(a.settings().source, Source::Area { .. }) {
            return select_area(&a);
        }
        a.run(|c| async move { c.choose_screen().await });
        a.toast("The desktop asks again with the next recording");
    });
    let show = {
        let (screen, names, again, ready) = (screen.clone(), names.clone(), again.clone(), ready.clone());
        move |app: &App| {
            let source = app.settings().source;
            again.set_visible(!matches!(source, Source::Display { .. }));
            screen.set_subtitle(&match &source {
                Source::Ask => "The choice is remembered".to_owned(),
                Source::Display { .. } => "Recorded without asking".into(),
                Source::Area { x, y, width, height } => format!("{width} × {height} pixels, at {x}, {y}"),
            });
            if !ready.get() {
                return;
            }
            let wanted = match &source {
                Source::Display { name } => (2..names.n_items())
                    .find(|i| names.string(*i).is_some_and(|t| t.split(',').next() == Some(name.as_str())))
                    .unwrap_or(gtk::INVALID_LIST_POSITION),
                Source::Ask => 0,
                Source::Area { .. } => 1,
            };
            screen.set_selected(wanted);
        }
    };
    app.watch(show);
    let a = app.clone();
    glib::spawn_future_local(async move {
        let displays = gtk::gio::spawn_blocking(|| engine::find().filter(|_| programs::can_name_displays()).map(|e| engine::displays(&e)).unwrap_or_default())
            .await
            .unwrap_or_default();
        a.quietly(|| displays.iter().for_each(|(name, size)| names.append(&format!("{name}, {}", size.replace('x', "×")))));
        ready.set(true);
        a.refresh();
    });
    group.add(&screen);

    group
}
