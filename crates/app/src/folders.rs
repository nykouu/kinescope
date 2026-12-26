//! Where clips are saved.

use crate::app::App;
use crate::widgets::{group, page, row, switch, Choice};
use adw::prelude::*;
use gtk::{gio, glib};
use kinescope_core::settings::{Picture, Settings};
use std::path::PathBuf;

pub fn dialog(app: &App) {
    let folders = group("");
    folders.add(&folder(app, "Recordings", Settings::recordings, |s, p| s.recordings_folder = p));
    folders.add(&folder(app, "Replays", Settings::replays, |s, p| s.replays_folder = p));
    folders.add(&folder(app, "Screenshots", Settings::screenshots, |s, p| s.screenshots_folder = p));
    let a = app.clone();
    let picture = Choice::new(&[(Picture::Png, "PNG"), (Picture::Jpg, "JPEG")], move |v| a.change(|s| s.picture = v));
    folders.add(&row("Screenshots As", "", &picture.widget));
    app.watch(move |app| picture.set(app.settings().picture));
    let games = group("");
    games.add(&switch(
        app,
        "A Folder for Each Game",
        "New clips go there by themselves, for games from Steam, Lutris and Heroic",
        |s| s.game_folders,
        |s, on| s.game_folders = on,
    ));
    let bar = adw::ToolbarView::new();
    bar.add_top_bar(&adw::HeaderBar::new());
    bar.set_content(Some(&page(&[folders.upcast_ref(), games.upcast_ref()])));
    adw::Dialog::builder().title("Folders").content_width(520).content_height(500).child(&bar).build().present(Some(&app.window));
}

fn folder(app: &App, title: &str, get: fn(&Settings) -> PathBuf, set: fn(&mut Settings, Option<PathBuf>)) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle_selectable(true).build();
    let open = gtk::Button::builder().icon_name("folder-open-symbolic").tooltip_text("Open Folder").valign(gtk::Align::Center).css_classes(["flat"]).build();
    let change = gtk::Button::builder().label("Change…").valign(gtk::Align::Center).build();
    row.add_suffix(&open);
    row.add_suffix(&change);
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
        let path = get(&app.settings());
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
