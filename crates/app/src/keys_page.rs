//! Shortcuts: those that work everywhere, which the desktop decides about, and those inside the windows.

use crate::app::App;
use crate::shortcuts::{self, Key, GROUPS};
use crate::widgets::{group, page, row, switch};
use adw::prelude::*;
use gtk::{gdk, glib};
use kinescope_core::programs;
use std::cell::RefCell;
use std::rc::Rc;

const EVERYWHERE: [(&str, &str, &str); 6] = [
    ("overlay", "Open the Overlay", "overlay"),
    ("record", "Start or Stop Recording", "record"),
    ("pause", "Pause Recording", "pause"),
    ("save", "Save the Replay", "save"),
    ("screenshot", "Take a Screenshot", "screenshot"),
    ("mic", "Mute the Microphone", "mic"),
];

pub fn build(app: &App) -> gtk::Widget {
    let mut all: Vec<gtk::Widget> = vec![everywhere(app).upcast()];
    all.extend(GROUPS.iter().map(|(title, keys)| inside(app, title, keys).upcast()));
    let reset = gtk::Button::builder().label("Reset All").halign(gtk::Align::Center).css_classes(["pill"]).build();
    let a = app.clone();
    reset.connect_clicked(move |_| a.change(|s| s.keys.clear()));
    let r = reset.clone();
    app.watch(move |app| r.set_sensitive(!app.settings().keys.is_empty()));
    all.push(reset.upcast());
    page(&all.iter().collect::<Vec<_>>()).upcast()
}

fn desktop() -> String {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase()
}

/// The place where the desktop's shortcuts are, for those that can't be asked to show it.
fn open_desktop_settings() -> bool {
    let command: &[&str] = match desktop() {
        d if d.contains("kde") => &["systemsettings", "kcm_keys"],
        d if d.contains("gnome") => &["gnome-control-center", "keyboard"],
        d if d.contains("pleamar") => {
            let Some(file) = kinescope_core::pleamar::keys_file().filter(|f| f.exists()) else { return false };
            return programs::system("xdg-open").arg(file).spawn().is_ok();
        }
        _ => return false,
    };
    programs::system(command[0]).args(&command[1..]).spawn().is_ok()
}

fn everywhere(app: &App) -> adw::PreferencesGroup {
    let group = group("In Every App");
    group.add(&switch(app, "Use These Shortcuts", "The desktop may ask for permission", |s| s.shortcuts, |s, on| s.shortcuts = on));
    let mut rows = Vec::new();
    for (id, title, command) in EVERYWHERE {
        let row = adw::ActionRow::builder().title(title).build();
        let keys = gtk::Label::builder().css_classes(["caption-heading", "k-keys"]).valign(gtk::Align::Center).build();
        let copy = gtk::Button::builder().icon_name("edit-copy-symbolic").tooltip_text("Copy Command").css_classes(["flat"]).valign(gtk::Align::Center).build();
        row.add_suffix(&keys);
        row.add_suffix(&copy);
        // The full path, as desktops often don't look in ~/.local/bin.
        let text = format!("{} {command}", programs::shown("kinescope-cli"));
        let a = app.clone();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&text);
            a.toast("Command copied");
        });
        group.add(&row);
        rows.push((id, row, keys));
    }
    let change = gtk::Button::builder().label("Change…").valign(gtk::Align::Center).build();
    let how = if desktop().contains("pleamar") {
        "In pleamar’s keys.conf, with a line like “shortcut save Super+F10”"
    } else {
        "In the settings of the desktop, which decides about them"
    };
    let change_row = row("Change the Keys", how, &change);
    group.add(&change_row);
    let a = app.clone();
    change.connect_clicked(move |_| {
        a.run(|c| async move {
            if c.configure_shortcuts().await? || open_desktop_settings() {
                return Ok(());
            }
            Err("Open the settings of the desktop to change these".into())
        });
    });
    group.set_description(Some("They also work while a game is in front. Desktops without this can run the commands instead."));
    app.watch(move |app| {
        let text = app.client().map(|c| c.property("Shortcuts")).unwrap_or_default();
        let keys: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        change_row.set_visible(!text.is_empty());
        for (id, row, label) in &rows {
            let key = keys[*id].as_str().unwrap_or_default();
            label.set_visible(!key.is_empty());
            label.set_label(key);
            row.set_subtitle(if text.is_empty() || !key.is_empty() { "" } else { "No keys set in the desktop" });
        }
    });
    group
}

/// Shortcuts that can be changed here
fn inside(app: &App, title: &str, keys: &'static [Key]) -> adw::PreferencesGroup {
    let group = group(title);
    group.set_description(Some(if title == "Trim Editor" {
        "These work in the editor. Click one to change it."
    } else {
        "These work in Kinescope’s window. Click one to change it."
    }));
    for key in keys {
        let row = adw::ActionRow::builder().title(key.title).activatable(true).tooltip_text("Change").build();
        let label = gtk::ShortcutLabel::builder().disabled_text("None").valign(gtk::Align::Center).build();
        let reset = gtk::Button::builder().icon_name("edit-undo-symbolic").tooltip_text("Reset").css_classes(["flat"]).valign(gtk::Align::Center).build();
        row.add_suffix(&label);
        row.add_suffix(&reset);
        group.add(&row);
        let a = app.clone();
        row.connect_activated(move |_| ask(&a, key));
        let a = app.clone();
        reset.connect_clicked(move |_| set(&a, key, key.usual));
        app.watch(move |app| {
            let keys = app.settings().keys;
            reset.set_visible(keys.contains_key(key.id));
            label.set_accelerator(&shortcuts::shown(keys.get(key.id).map_or(key.usual, String::as_str)));
        });
    }
    group
}

/// Gives it these keys, and takes them from what has had them.
fn set(app: &App, key: &'static Key, new: &str) {
    app.change(|s| {
        let mut put = |key: &Key, new: &str| {
            if new == key.usual {
                s.keys.remove(key.id);
            } else {
                s.keys.insert(key.id.into(), new.into());
            }
        };
        for (other, rest) in new.split_whitespace().flat_map(|n| shortcuts::users(n, key)) {
            put(other, &rest);
        }
        put(key, new);
    });
}

/// Waits for the new keys.
fn ask(app: &App, key: &'static Key) {
    let label = gtk::ShortcutLabel::builder().halign(gtk::Align::Center).disabled_text("Press the new keys").css_classes(["title-2"]).build();
    let note = gtk::Label::builder().height_request(40).wrap(true).justify(gtk::Justification::Center).css_classes(["dim-label"]).build();
    let none = gtk::Button::builder().label("No Shortcut").build();
    let done = gtk::Button::builder().label("Set").css_classes(["suggested-action"]).sensitive(false).build();
    let buttons = gtk::Box::builder().spacing(12).homogeneous(true).build();
    // They must not take the keys that are being pressed.
    for b in [&none, &done] {
        b.set_focus_on_click(false);
        b.set_can_focus(false);
        buttons.append(b);
    }
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).margin_start(24).margin_end(24).margin_bottom(24).margin_top(6).build();
    all.set_focusable(true);
    [label.upcast_ref::<gtk::Widget>(), note.upcast_ref(), buttons.upcast_ref()].into_iter().for_each(|w| all.append(w));
    note.set_label("Escape cancels");
    let view = adw::ToolbarView::builder().content(&all).build();
    view.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder().title(key.title).child(&view).content_width(380).focus_widget(&all).build();

    let chosen: Rc<RefCell<Option<String>>> = Rc::default();
    let controller = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let (d, c, l, n, b) = (dialog.clone(), chosen.clone(), label.clone(), note.clone(), done.clone());
    controller.connect_key_pressed(move |controller, pressed, _, _| {
        let Some((value, modifiers)) = controller.current_event().and_then(|e| e.downcast::<gdk::KeyEvent>().ok()).and_then(|e| e.match_()) else {
            // Only Ctrl, Alt or the like so far
            return glib::Propagation::Stop;
        };
        if modifiers.is_empty() {
            match pressed {
                gdk::Key::Escape => {
                    d.close();
                    return glib::Propagation::Stop;
                }
                gdk::Key::Return | gdk::Key::KP_Enter if b.is_sensitive() => {
                    b.emit_clicked();
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        if !gtk::accelerator_valid(value, modifiers) {
            return glib::Propagation::Stop;
        }
        let name = gtk::accelerator_name(value, modifiers);
        l.set_accelerator(&name);
        let problem = shortcuts::problem(key, value, modifiers);
        b.set_sensitive(problem.is_none());
        n.set_label(&problem.map(str::to_owned).unwrap_or_else(|| match shortcuts::users(&name, key).first() {
            Some((other, _)) => format!("This is “{}” now, which loses it", other.title),
            None => "Enter sets it, Escape cancels".into(),
        }));
        c.replace(Some(name.into()));
        glib::Propagation::Stop
    });
    dialog.add_controller(controller);
    let (a, d) = (app.clone(), dialog.clone());
    done.connect_clicked(move |_| {
        if let Some(new) = chosen.take() {
            set(&a, key, &new);
        }
        d.close();
    });
    let (a, d) = (app.clone(), dialog.clone());
    none.connect_clicked(move |_| {
        set(&a, key, "");
        d.close();
    });
    // Or pressing the keys would do what they are for now.
    shortcuts::pause(true);
    dialog.connect_closed(|_| shortcuts::pause(false));
    dialog.present(Some(&app.window));
}
