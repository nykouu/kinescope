//! Keys that work in the windows, and the window that lists them.

use crate::app::App;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

/// Something that can be done with keys
pub struct Key {
    /// Its name in the settings
    pub id: &'static str,
    pub title: &'static str,
    /// As GTK writes them, separated by spaces
    pub usual: &'static str,
    /// What it does. Empty: the editor handles it itself
    action: &'static str,
}

const fn key(id: &'static str, title: &'static str, usual: &'static str, action: &'static str) -> Key {
    Key { id, title, usual, action }
}

pub static GROUPS: [(&str, &[Key]); 3] = [
    (
        "Capture",
        &[
            key("record", "Start or Stop Recording", "<Control>r", "win.record"),
            key("pause", "Pause or Resume", "<Control>p", "win.pause"),
            key("save-replay", "Save Replay", "<Control>s", "win.save-replay"),
        ],
    ),
    (
        "Window",
        &[
            key("gallery", "Gallery", "<Alt>1", "win.tab::gallery"),
            key("record-tab", "Record", "<Alt>2", "win.tab::record"),
            key("stream-tab", "Stream", "<Alt>3", "win.tab::stream"),
            key("settings", "Settings", "<Alt>4 <Control>comma", "win.tab::settings"),
            key("search", "Search Clips", "<Control>f", "win.search"),
            key("undo-trash", "Bring Back Deleted Clips", "<Control>z", "win.undo-trash"),
            key("shortcuts", "Show Shortcuts", "<Control>question", "app.shortcuts"),
            key("close", "Close the Window, Recording Goes On", "<Control>w <Control>q", "window.close"),
        ],
    ),
    (
        "Trim Editor",
        &[
            key("play", "Play or Pause", "space", ""),
            key("back", "Back by a Second", "Left", ""),
            key("forward", "Forward by a Second", "Right", ""),
            key("frame-back", "Back by a Picture", "comma", ""),
            key("frame-forward", "Forward by a Picture", "period", ""),
            key("split", "Split the Selected Lane", "s", ""),
            key("remove", "Remove a Part, or Bring It Back", "Delete BackSpace", ""),
            key("undo", "Undo", "<Control>z", ""),
            key("redo", "Redo", "<Control><Shift>z", ""),
            key("zoom-in", "Timeline: Look Closer", "plus equal KP_Add", ""),
            key("zoom-out", "Timeline: Show More Time", "minus KP_Subtract", ""),
            key("picture-in", "Preview: Zoom In", "<Control>plus <Control>equal <Control>KP_Add", ""),
            key("picture-out", "Preview: Zoom Out", "<Control>minus <Control>KP_Subtract", ""),
            key("picture-whole", "Preview: Show the Whole Picture", "<Control>0 <Control>KP_0", ""),
            key("start", "Start Here", "i", ""),
            key("end", "End Here", "o", ""),
            key("export", "Save as New Clip", "<Control>s", ""),
        ],
    ),
];

thread_local! {
    /// What was changed in the settings
    static CHANGED: RefCell<BTreeMap<String, String>> = RefCell::default();
    static PAUSED: Cell<bool> = const { Cell::new(false) };
}

fn all() -> impl Iterator<Item = &'static Key> {
    GROUPS.iter().flat_map(|(_, keys)| keys.iter())
}

fn now(key: &Key) -> String {
    CHANGED.with_borrow(|c| c.get(key.id).cloned()).unwrap_or_else(|| key.usual.into())
}

/// Without the variants that are only there for other keyboards
pub fn shown(keys: &str) -> String {
    keys.split_whitespace().filter(|k| !k.contains("KP_") && !k.ends_with("equal")).collect::<Vec<_>>().join(" ")
}

/// A name for a button, with the keys that do the same
pub fn hint(name: &str, id: &str) -> String {
    let keys = all().find(|k| k.id == id).map(now).unwrap_or_default();
    match keys.split_whitespace().next().and_then(gtk::accelerator_parse) {
        Some((value, modifiers)) => format!("{name} ({})", gtk::accelerator_get_label(value, modifiers)),
        None => name.into(),
    }
}

/// What the editor should do now. The names are those in the list.
pub fn in_editor(event: &gdk::KeyEvent) -> Option<&'static str> {
    let fits = |k: &str| gtk::accelerator_parse(k).is_some_and(|(value, modifiers)| event.matches(value, modifiers) == gdk::KeyMatch::Exact);
    GROUPS[2].1.iter().find(|k| now(k).split_whitespace().any(fits)).map(|k| k.id)
}

/// Where it works: in the main window, and in the editor
fn windows(key: &Key) -> (bool, bool) {
    (!key.action.is_empty(), !key.action.starts_with("win."))
}

/// What else has these keys, in the same window, and which ones it has besides them
pub fn users(keys: &str, but: &Key) -> Vec<(&'static Key, String)> {
    let wanted = gtk::accelerator_parse(keys);
    let same = |k: &str| gtk::accelerator_parse(k) == wanted;
    let (main, editor) = windows(but);
    let meets = |k: &Key| (main && windows(k).0) || (editor && windows(k).1);
    let mut found = Vec::new();
    for k in all().filter(|k| k.id != but.id && meets(k)) {
        let has = now(k);
        if has.split_whitespace().any(same) {
            found.push((k, has.split_whitespace().filter(|k| !same(k)).collect::<Vec<_>>().join(" ")));
        }
    }
    found
}

/// Why these keys can't be used
pub fn problem(key: &Key, value: gdk::Key, modifiers: gdk::ModifierType) -> Option<&'static str> {
    use gdk::{Key as K, ModifierType as M};
    let command = modifiers.intersects(M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK | M::META_MASK);
    if value == K::F10 && modifiers.is_empty() {
        return Some("F10 opens the menu");
    }
    if !command && matches!(value, K::Tab | K::ISO_Left_Tab | K::Escape | K::Return | K::KP_Enter) {
        return Some("This key is needed to get around in the window");
    }
    if !windows(key).0 {
        return None;
    }
    let function = value.name().is_some_and(|n| n.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok()));
    if !command && !function {
        return Some("Add Ctrl or Alt, or it would get in the way of typing");
    }
    if modifiers == M::CONTROL_MASK && matches!(value, K::a | K::c | K::v | K::x | K::z) {
        return Some("This is for working with text");
    }
    None
}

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
    use_keys();
}

/// While somebody chooses other keys, none of them do anything.
pub fn pause(on: bool) {
    PAUSED.set(on);
    use_keys();
}

fn use_keys() {
    let Some(app) = gio::Application::default().and_downcast::<gtk::Application>() else { return };
    for key in all().filter(|k| !k.action.is_empty()) {
        let keys = if PAUSED.get() { String::new() } else { now(key) };
        // One that can't be read, maybe from a changed file, would be a warning.
        let good: Vec<&str> = keys.split_whitespace().filter(|k| gtk::accelerator_parse(*k).is_some()).collect();
        app.set_accels_for_action(key.action, &good);
    }
}

/// For the main window
pub fn actions(app: &App) {
    app.watch(|app| {
        let keys = app.settings().keys;
        if CHANGED.with_borrow(|c| *c != keys) {
            CHANGED.set(keys);
            use_keys();
        }
    });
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
            let one = |title: &str, keys: &str| object("GtkShortcutsShortcut", &[("title", title), ("accelerator", keys)], "");
            let mut all: String = keys.iter().map(|k| (k.title, shown(&now(k)))).filter(|(_, keys)| !keys.is_empty()).map(|(t, k)| one(t, &k)).collect();
            if *title == "Window" {
                all += &one("Main Menu", "F10");
            }
            object("GtkShortcutsGroup", &[("title", title)], &all)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_keys_can_be_read() {
        let mut names: Vec<_> = all().map(|k| k.id).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
        for k in all() {
            assert!(!shown(k.usual).is_empty(), "{}", k.id);
        }
    }
}
