//! Where things are saved.

use crate::app::App;
use crate::widgets::{group, page, row, switch, Choice};
use adw::prelude::*;
use gtk::{gio, glib};
use kinescope_core::settings::{Picture, Settings};
use std::path::PathBuf;

type Get = fn(&Settings) -> PathBuf;
type Set = fn(&mut Settings, Option<PathBuf>);

pub fn build(app: &App) -> gtk::Widget {
    let folders = group("Save To");
    let get: [(&str, Get, Set); 4] = [
        ("Recordings", Settings::recordings, |s, p| s.recordings_folder = p),
        ("Replays", Settings::replays, |s, p| s.replays_folder = p),
        ("Trimmed Clips", Settings::trimmed, |s, p| s.trimmed_folder = p),
        ("Screenshots", Settings::screenshots, |s, p| s.screenshots_folder = p),
    ];
    get.into_iter().for_each(|(title, get, set)| folders.add(&folder(app, title, get, set)));
    let more = group("");
    more.add(&switch(
        app,
        "A Folder for Each Game",
        "New clips go there by themselves, for games from Steam, Lutris and Heroic",
        |s| s.game_folders,
        |s, on| s.game_folders = on,
    ));
    let a = app.clone();
    let picture = Choice::new(&[(Picture::Png, "PNG"), (Picture::Jpg, "JPEG")], move |v| a.change(|s| s.picture = v));
    more.add(&row("Screenshot Format", "", &picture.widget));
    app.watch(move |app| picture.set(app.settings().picture));
    page(&[folders.upcast_ref(), more.upcast_ref()]).upcast()
}

fn folder(app: &App, title: &str, get: Get, set: Set) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle_selectable(true).build();
    let open = gtk::Button::builder().icon_name("folder-open-symbolic").tooltip_text("Open Folder").valign(gtk::Align::Center).css_classes(["flat"]).build();
    let change = gtk::Button::builder().label("Change…").valign(gtk::Align::Center).build();
    let reset =
        gtk::Button::builder().icon_name("edit-undo-symbolic").tooltip_text("Use the Usual Folder").valign(gtk::Align::Center).css_classes(["flat"]).build();
    row.add_suffix(&reset);
    row.add_suffix(&open);
    row.add_suffix(&change);
    let a = app.clone();
    reset.connect_clicked(move |_| a.change(|s| set(s, None)));
    let a = app.clone();
    open.connect_clicked(move |_| open_folder(&a, get(&a.settings())));
    let (a, name) = (app.clone(), title.to_owned());
    change.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title(format!("Folder for {name}")).modal(true).build();
        dialog.set_initial_folder(Some(&gio::File::for_path(get(&a.settings()))));
        let a = a.clone();
        dialog.select_folder(Some(&a.window.clone()), gio::Cancellable::NONE, move |result| {
            if let Some(path) = result.ok().and_then(|f| f.path()) {
                a.change(|s| set(s, Some(path)));
            }
        });
    });
    let r = row.clone();
    app.watch(move |app| {
        let settings = app.settings();
        let path = get(&settings);
        let mut usual = settings;
        set(&mut usual, None);
        reset.set_visible(get(&usual) != path);
        let text = path.strip_prefix(glib::home_dir()).map(|p| format!("~/{}", p.display())).unwrap_or_else(|_| path.display().to_string());
        r.set_subtitle(&glib::markup_escape_text(&text));
    });
    row
}

pub fn open_folder(app: &App, path: PathBuf) {
    // It is only created with the first clip.
    let _ = std::fs::create_dir_all(&path);
    gtk::FileLauncher::new(Some(&gio::File::for_path(path))).launch(Some(&app.window), gio::Cancellable::NONE, |_| {});
}
