//! Everything that can be set, in one place.

use crate::app::App;
use crate::widgets::{group, page, row, switch};
use crate::{audio_page, camera_page, folders, format_page, games_page, keys_page, overlay_page, replay_page, stream_page};
use adw::prelude::*;
use gtk::gio;
use kinescope_core::autostart;
use kinescope_core::settings::Settings;

type Page = (&'static str, &'static str, fn(&App) -> gtk::Widget);
const PAGES: [Page; 10] = [
    ("General", "emblem-system-symbolic", general),
    ("Video", "kinescope-format-symbolic", format_page::build),
    ("Audio", "kinescope-audio-symbolic", audio_page::build),
    ("Camera", "camera-web-symbolic", camera_page::build),
    ("Instant Replay", "document-open-recent-symbolic", replay_page::build),
    ("Streaming", "kinescope-stream-symbolic", stream_page::settings),
    ("Games", "input-gaming-symbolic", games_page::build),
    ("Overlay", "kinescope-overlay-symbolic", overlay_page::build),
    ("Shortcuts", "input-keyboard-symbolic", keys_page::build),
    ("Folders", "folder-symbolic", folders::build),
];

/// The pages beside a list, or one after the other in a narrow window.
#[derive(Clone)]
pub struct Pages {
    pub split: adw::NavigationSplitView,
    list: gtk::ListBox,
}

impl Pages {
    pub fn new(app: &App) -> Self {
        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(150).build();
        let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        for (title, icon, build) in PAGES {
            stack.add_named(&build(app), Some(title));
            let line = gtk::Box::builder().spacing(12).build();
            line.append(&gtk::Image::from_icon_name(icon));
            line.append(&gtk::Label::new(Some(title)));
            list.append(&line);
        }
        let side = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build();
        let content = adw::NavigationPage::new(&stack, PAGES[0].0);
        let split = adw::NavigationSplitView::builder()
            .sidebar(&adw::NavigationPage::new(&side, "Settings"))
            .content(&content)
            .min_sidebar_width(180.0)
            .max_sidebar_width(220.0)
            .build();
        list.connect_row_selected(move |_, row| {
            if let Some((title, _, _)) = row.and_then(|r| PAGES.get(r.index() as usize)) {
                stack.set_visible_child_name(title);
                content.set_title(title);
            }
        });
        // Also for the one that is already selected, when there is only room for one.
        let s = split.clone();
        list.connect_row_activated(move |_, _| s.set_show_content(true));
        list.select_row(list.row_at_index(0).as_ref());
        Pages { split, list }
    }

    pub fn show(&self, title: &str) {
        if let Some(i) = PAGES.iter().position(|(t, _, _)| *t == title) {
            self.list.select_row(self.list.row_at_index(i as i32).as_ref());
            self.split.set_show_content(true);
        }
    }

    pub fn title(&self) -> String {
        self.split.content().map(|c| c.title().into()).unwrap_or_default()
    }
}

fn general(app: &App) -> gtk::Widget {
    let background = group("In the Background");
    let login = adw::SwitchRow::builder().title("Start at Login").subtitle("So replay and shortcuts are always there").active(autostart::is_on()).build();
    let a = app.clone();
    login.connect_active_notify(move |row| {
        if let Err(e) = autostart::set(row.is_active()) {
            a.toast(&format!("That could not be changed: {e}"));
        }
    });
    background.add(&login);
    background.add(&switch(app, "Tray Icon", "With a red dot while recording, streaming or keeping a replay", |s| s.tray, |s, on| s.tray = on));
    background.add(&switch(app, "Notifications", "When a clip is saved or something goes wrong", |s| s.notifications, |s, on| s.notifications = on));
    background.add(&switch(app, "Sounds", "When a recording starts or stops, and when a replay is saved", |s| s.sounds, |s, on| s.sounds = on));
    page(&[background.upcast_ref(), backup(app).upcast_ref()]).upcast()
}

fn backup(app: &App) -> adw::PreferencesGroup {
    let group = group("Backup");
    let button = |label: &str| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    let (save, load, reset) = (button("Export…"), button("Import…"), button("Reset"));
    let file = row("Settings File", "To keep, or for another computer. Stream keys are not in it", &load);
    file.add_suffix(&save);
    group.add(&file);
    group.add(&row("Reset Settings", "Puts everything back to how it was at first", &reset));

    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Settings"));
    filter.add_suffix("json");
    let filters = gio::ListStore::from_iter([filter]);
    let a = app.clone();
    save.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title("Export Settings").initial_name("kinescope-settings.json").build();
        let app = a.clone();
        dialog.save(Some(&a.window), gio::Cancellable::NONE, move |to| {
            // Closed without choosing one
            let Some(path) = to.ok().and_then(|f| f.path()) else { return };
            app.toast(&match std::fs::write(&path, app.settings().to_json()) {
                Ok(()) => "The settings are exported".into(),
                Err(e) => format!("The settings could not be exported: {e}"),
            });
        });
    });
    let a = app.clone();
    load.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title("Import Settings").filters(&filters).build();
        let app = a.clone();
        dialog.open(Some(&a.window), gio::Cancellable::NONE, move |from| {
            let Some(path) = from.ok().and_then(|f| f.path()) else { return };
            let new = std::fs::read_to_string(&path).map_err(|e| format!("The file can’t be read: {e}")).and_then(|t| Settings::import(&t));
            match new {
                Ok((s, missing)) if missing.is_empty() => replace(&app, s, "The settings are imported"),
                Ok((s, _)) => replace(&app, s, "Imported. Folders that are not on this computer were left out"),
                Err(e) => app.toast(&e),
            }
        });
    });
    let a = app.clone();
    reset.connect_clicked(move |_| replace(&a, Settings::default(), "The settings are reset"));
    group
}

/// All settings at once, with a way back.
fn replace(app: &App, new: Settings, text: &str) {
    let old = app.settings();
    app.change(|s| *s = new);
    // Before others that may still be waiting
    let toast = adw::Toast::builder().title(text).button_label("Undo").timeout(10).priority(adw::ToastPriority::High).build();
    let a = app.clone();
    toast.connect_button_clicked(move |_| a.change(|s| *s = old.clone()));
    app.toasts.add_toast(toast);
}
