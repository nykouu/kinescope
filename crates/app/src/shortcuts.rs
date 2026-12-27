//! Keys that work in the windows, and the window that lists them.

use crate::app::App;
use adw::prelude::*;
use gtk::{gio, glib};

/// Title, keys as GTK writes them, and what they do. Without the last one the editor handles them itself.
type Keys = &'static [(&'static str, &'static str, &'static str)];
const GROUPS: [(&str, Keys); 3] = [
    (
        "Capture",
        &[
            ("Start or Stop Recording", "<Control>r", "win.record"),
            ("Pause or Resume", "<Control>p", "win.pause"),
            ("Save Replay", "<Control>s", "win.save-replay"),
        ],
    ),
    (
        "Window",
        &[
            ("Gallery", "<Alt>1", "win.tab::gallery"),
            ("Record", "<Alt>2", "win.tab::record"),
            ("Stream", "<Alt>3", "win.tab::stream"),
            ("Settings", "<Alt>4 <Control>comma", "win.tab::settings"),
            ("Search Clips", "<Control>f", "win.search"),
            ("Main Menu", "F10", ""),
            ("Keyboard Shortcuts", "<Control>question", "app.shortcuts"),
            ("Close the Window, Recording Goes On", "<Control>w <Control>q", "window.close"),
        ],
    ),
    (
        "Trim Editor",
        &[
            ("Play or Pause", "space", ""),
            ("Back or Forward by a Second", "Left Right", ""),
            ("Back or Forward by a Picture", "comma period", ""),
            ("Split the Selected Lane", "s", ""),
            ("Remove a Part, or Bring It Back", "Delete", ""),
            ("Undo", "<Control>z", ""),
            ("Redo", "<Control><Shift>z", ""),
            ("Zoom", "plus minus", ""),
            ("Start Here", "i", ""),
            ("End Here", "o", ""),
            ("Save as New Clip", "<Control>s", ""),
        ],
    ),
];

/// For all windows
pub fn set_up(app: &adw::Application) {
    let list = gio::SimpleAction::new("shortcuts", None);
    let a = app.downgrade();
    list.connect_activate(move |_, _| {
        if let Some(app) = a.upgrade() {
            show(app.active_window().as_ref());
        }
    });
    app.add_action(&list);
    for (_, keys, action) in GROUPS.iter().flat_map(|(_, k)| *k).filter(|(_, _, action)| !action.is_empty()) {
        app.set_accels_for_action(action, &keys.split(' ').collect::<Vec<_>>());
    }
}

/// For the main window
pub fn actions(app: &App) {
    let add = |name: &str, f: fn(&App)| {
        let (act, a) = (gio::SimpleAction::new(name, None), app.clone());
        act.connect_activate(move |_, _| f(&a));
        app.window.add_action(&act);
    };
    add("record", |a| {
        let start = a.recording() == "off";
        a.run(move |c| async move {
            if start {
                c.start_recording().await
            } else {
                c.stop_recording().await
            }
        });
    });
    add("pause", |a| match a.recording().as_str() {
        "on" => a.run(|c| async move { c.set_paused(true).await }),
        "paused" => a.run(|c| async move { c.set_paused(false).await }),
        _ => a.toast("Nothing is being recorded"),
    });
    add("save-replay", |a| a.run(|c| async move { c.save_replay(0).await }));
    add("search", |a| {
        a.go("gallery", "");
        if let Some(entry) = a.search.borrow().as_ref() {
            entry.grab_focus();
        }
    });
    let (tab, a) = (gio::SimpleAction::new("tab", Some(glib::VariantTy::STRING)), app.clone());
    tab.connect_activate(move |_, name| a.go(name.and_then(|n| n.str()).unwrap_or_default(), ""));
    app.window.add_action(&tab);
}

fn show(parent: Option<&gtk::Window>) {
    let groups: String = GROUPS
        .iter()
        .map(|(title, keys)| {
            let keys: String = keys.iter().map(|(title, keys, _)| object("GtkShortcutsShortcut", &[("title", title), ("accelerator", keys)], "")).collect();
            object("GtkShortcutsGroup", &[("title", title)], &keys)
        })
        .collect();
    let section = object("GtkShortcutsSection", &[("section-name", "all"), ("max-height", "12")], &groups);
    let xml =
        format!("<interface><object class='GtkShortcutsWindow' id='window'><property name='modal'>1</property><child>{section}</child></object></interface>");
    let window: gtk::Window = gtk::Builder::from_string(&xml).object("window").expect("built above");
    window.set_transient_for(parent);
    window.present();
}

fn object(class: &str, properties: &[(&str, &str)], children: &str) -> String {
    let properties: String = properties.iter().map(|(n, v)| format!("<property name='{n}'>{}</property>", glib::markup_escape_text(v))).collect();
    let object = format!("<object class='{class}'>{properties}{children}</object>");
    // The section is put into its window above.
    if class == "GtkShortcutsSection" {
        object
    } else {
        format!("<child>{object}</child>")
    }
}
