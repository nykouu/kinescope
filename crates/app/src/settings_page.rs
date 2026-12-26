//! Everything that can be set, in one place.

use crate::app::App;
use crate::widgets::{group, page, switch};
use crate::{audio_page, folders, format_page, games_page, overlay_page, replay_page, stream_page};
use adw::prelude::*;
use kinescope_core::autostart;

type Page = (&'static str, &'static str, fn(&App) -> gtk::Widget);
const PAGES: [Page; 8] = [
    ("General", "emblem-system-symbolic", general),
    ("Video", "kinescope-format-symbolic", format_page::build),
    ("Audio", "kinescope-audio-symbolic", audio_page::build),
    ("Instant Replay", "document-open-recent-symbolic", replay_page::build),
    ("Streaming", "kinescope-stream-symbolic", stream_page::settings),
    ("Games", "input-gaming-symbolic", games_page::build),
    ("Overlay", "kinescope-overlay-symbolic", overlay_page::build),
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
        if let Err(e) = autostart::set(row.is_active(), &autostart::service()) {
            a.toast(&format!("That could not be changed: {e}"));
        }
    });
    background.add(&login);
    background.add(&switch(app, "Tray Icon", "With a red dot while recording, streaming or keeping a replay", |s| s.tray, |s, on| s.tray = on));
    background.add(&switch(app, "Notifications", "When a clip is saved or something goes wrong", |s| s.notifications, |s, on| s.notifications = on));
    page(&[background.upcast_ref()]).upcast()
}
