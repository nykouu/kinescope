use crate::app::App;
use crate::widgets::{group, page, switch};
use adw::prelude::*;
use kinescope_core::autostart;
use kinescope_core::settings::Overlay;

const SHORTCUTS: [(&str, &str, &str); 6] = [
    ("overlay", "Open the Overlay", "overlay"),
    ("record", "Start or Stop Recording", "record"),
    ("pause", "Pause Recording", "pause"),
    ("save", "Save the Replay", "save"),
    ("screenshot", "Take a Screenshot", "screenshot"),
    ("mic", "Mute the Microphone", "mic"),
];

pub fn build(app: &App) -> gtk::Widget {
    page(&[styles(app).upcast_ref(), shortcuts(app).upcast_ref(), background(app).upcast_ref()]).upcast()
}

fn styles(app: &App) -> gtk::Box {
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    let line = gtk::Box::builder().spacing(18).homogeneous(true).build();
    let mut buttons = Vec::new();
    for (style, name, class) in
        [(Overlay::Panel, "Panel, closes when recording starts", "k-mini-panel"), (Overlay::Strip, "Strip, stays and is recorded too", "k-mini-strip")]
    {
        let shape = gtk::Box::builder()
            .css_classes(["k-mini", class])
            .halign(gtk::Align::Center)
            .valign(if style == Overlay::Panel { gtk::Align::Center } else { gtk::Align::Start })
            .build();
        let screen = gtk::Box::builder().css_classes(["k-screen"]).height_request(120).build();
        shape.set_hexpand(true);
        screen.append(&shape);
        let b = gtk::ToggleButton::builder().child(&screen).css_classes(["flat", "k-style"]).tooltip_text(name).build();
        let (a, s) = (app.clone(), style);
        b.connect_clicked(move |b| {
            b.set_active(true);
            a.change(|x| x.overlay = s);
        });
        let cell = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        cell.append(&b);
        cell.append(&gtk::Label::builder().label(name).wrap(true).justify(gtk::Justification::Center).build());
        line.append(&cell);
        buttons.push((style, b));
    }
    column.append(&line);
    let open = gtk::Button::builder().label("Open Overlay").halign(gtk::Align::Center).css_classes(["pill"]).build();
    let a = app.clone();
    open.connect_clicked(move |_| a.run(|c| async move { c.toggle_overlay().await }));
    column.append(&open);
    app.watch(move |app| {
        let now = app.settings().overlay;
        buttons.iter().for_each(|(s, b)| b.set_active(*s == now));
    });
    column
}

fn shortcuts(app: &App) -> adw::PreferencesGroup {
    let group = group("Shortcuts");
    group.add(&switch(app, "Use Shortcuts in Every App", "The desktop may ask for permission", |s| s.shortcuts, |s, on| s.shortcuts = on));
    let mut rows = Vec::new();
    for (id, title, command) in SHORTCUTS {
        let row = adw::ActionRow::builder().title(title).build();
        let keys = gtk::Label::builder().css_classes(["caption-heading", "k-keys"]).valign(gtk::Align::Center).build();
        let copy = gtk::Button::builder().icon_name("edit-copy-symbolic").tooltip_text("Copy Command").css_classes(["flat"]).valign(gtk::Align::Center).build();
        row.add_suffix(&keys);
        row.add_suffix(&copy);
        // The full path, as desktops often don't look in ~/.local/bin.
        let text = format!("{} {command}", autostart::service().with_file_name("kinescope-cli").display());
        let a = app.clone();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&text);
            a.toast("Command copied");
        });
        group.add(&row);
        rows.push((id, row, keys));
    }
    group.set_description(Some("To change the keys, open the desktop’s shortcut settings. Desktops without this can run the commands instead."));
    app.watch(move |app| {
        let text = app.client().map(|c| c.property("Shortcuts")).unwrap_or_default();
        let keys: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        for (id, row, label) in &rows {
            let key = keys[*id].as_str().unwrap_or_default();
            label.set_visible(!key.is_empty());
            label.set_label(key);
            row.set_subtitle(if text.is_empty() || !key.is_empty() { "" } else { "No keys set in the desktop" });
        }
    });
    group
}

fn background(app: &App) -> adw::PreferencesGroup {
    let group = group("In the Background");
    let login = adw::SwitchRow::builder().title("Start at Login").subtitle("So replay and shortcuts are always there").active(autostart::is_on()).build();
    let a = app.clone();
    login.connect_active_notify(move |row| {
        if let Err(e) = autostart::set(row.is_active(), &autostart::service()) {
            a.toast(&format!("That could not be changed: {e}"));
        }
    });
    group.add(&login);
    group.add(&switch(app, "Tray Icon", "With a red dot while recording, streaming or keeping a replay", |s| s.tray, |s, on| s.tray = on));
    group.add(&switch(app, "Notifications", "When a clip is saved or something goes wrong", |s| s.notifications, |s, on| s.notifications = on));
    group
}
