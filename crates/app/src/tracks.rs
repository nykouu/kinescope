//! A list of audio tracks that can be switched, moved and renamed.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub about: String,
    pub on: bool,
    /// In percent. None: it can't be changed here
    pub volume: Option<u32>,
    /// Whether the apps it leaves out can be chosen
    pub apps: bool,
}

pub enum Edit {
    Switch(usize, bool),
    Volume(usize, u32),
    Move(usize, usize),
    Rename(usize, String),
    Remove(usize),
    Apps(usize),
}

type Volume = Option<(gtk::MenuButton, gtk::Scale)>;
type Changed = Rc<dyn Fn(Edit)>;

#[derive(Clone)]
pub struct Tracks {
    pub group: adw::PreferencesGroup,
    items: Rc<RefCell<Vec<Item>>>,
    rows: Rc<RefCell<Vec<adw::SwitchRow>>>,
    /// The buttons and sliders of those that have a volume
    volumes: Rc<RefCell<Vec<Volume>>>,
    /// The track that was just moved keeps the focus.
    moved: Rc<Cell<Option<usize>>>,
    showing: Rc<Cell<bool>>,
    removable: bool,
    changed: Changed,
}

impl Tracks {
    pub fn new(group: &adw::PreferencesGroup, removable: bool, changed: impl Fn(Edit) + 'static) -> Self {
        let (items, rows, volumes, moved, showing) = Default::default();
        Tracks { group: group.clone(), items, rows, volumes, moved, showing, removable, changed: Rc::new(changed) }
    }

    pub fn show(&self, items: Vec<Item>) {
        // After a flick of a switch the rows stay, so the focus does too.
        let same = self.items.borrow().len() == items.len() && self.items.borrow().iter().zip(&items).all(|(a, b)| a.name == b.name && a.apps == b.apps);
        self.showing.set(true);
        if !same {
            self.rows.borrow_mut().drain(..).for_each(|r| self.group.remove(&r));
            self.volumes.borrow_mut().clear();
            let rows: Vec<_> = (0..items.len()).map(|i| self.row(i, items.len(), &items[i])).collect();
            rows.iter().for_each(|r| self.group.add(r));
            if let Some(row) = self.moved.take().and_then(|i| rows.get(i)) {
                row.grab_focus();
            }
            *self.rows.borrow_mut() = rows;
        }
        for (row, item) in self.rows.borrow().iter().zip(&items) {
            row.set_active(item.on);
            row.set_subtitle(&glib::markup_escape_text(&item.about));
        }
        for (v, item) in self.volumes.borrow().iter().zip(&items) {
            if let (Some((button, scale)), Some(volume)) = (v, item.volume) {
                button.set_label(&format!("{volume} %"));
                scale.set_value(volume.into());
            }
        }
        *self.items.borrow_mut() = items;
        self.showing.set(false);
    }

    fn row(&self, i: usize, count: usize, item: &Item) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder().title(glib::markup_escape_text(&item.name)).build();
        let handle = gtk::Image::builder().icon_name("list-drag-handle-symbolic").css_classes(["dim-label"]).build();
        handle.set_cursor_from_name(Some("grab"));
        row.add_prefix(&handle);

        let menu = gio::Menu::new();
        menu.append(Some("Rename…"), Some("track.rename"));
        if item.apps {
            menu.append(Some("Choose Apps…"), Some("track.apps"));
        }
        let order = gio::Menu::new();
        order.append(Some("Move Up"), Some("track.up"));
        order.append(Some("Move Down"), Some("track.down"));
        menu.append_section(None, &order);
        if self.removable {
            let end = gio::Menu::new();
            end.append(Some("Remove"), Some("track.remove"));
            menu.append_section(None, &end);
        }
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text("Track Options")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .menu_model(&menu)
            .build();
        let volume = item.volume.map(|_| self.volume(i));
        if let Some((button, _)) = &volume {
            row.add_suffix(button);
        }
        row.add_suffix(&more);
        self.volumes.borrow_mut().push(volume);

        let me = self.clone();
        let go = Rc::new(move |from: usize, to: usize| {
            if from != to && from.max(to) < count {
                me.moved.set(Some(to));
                (me.changed)(Edit::Move(from, to));
            }
        });
        let actions = gio::SimpleActionGroup::new();
        let action = |name: &str, possible: bool, f: Rc<dyn Fn()>| {
            let action = gio::SimpleAction::new(name, None);
            action.set_enabled(possible);
            // A little later, because this may take away the row whose menu is still open.
            action.connect_activate(move |_, _| {
                let f = f.clone();
                glib::idle_add_local_once(move || f());
            });
            actions.add_action(&action);
        };
        let me = self.clone();
        action("rename", true, Rc::new(move || me.rename(i)));
        let g = go.clone();
        action("up", i > 0, Rc::new(move || g(i, i - 1)));
        let g = go.clone();
        action("down", i + 1 < count, Rc::new(move || g(i, i + 1)));
        let me = self.clone();
        action("remove", self.removable, Rc::new(move || (me.changed)(Edit::Remove(i))));
        let me = self.clone();
        action("apps", item.apps, Rc::new(move || (me.changed)(Edit::Apps(i))));
        row.insert_action_group("track", Some(&actions));

        let drag = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
        drag.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&(i as u32).to_value())));
        let r = row.downgrade();
        drag.connect_drag_begin(move |_, drag| {
            let (Some(r), Ok(icon)) = (r.upgrade(), gtk::DragIcon::for_drag(drag).downcast::<gtk::DragIcon>()) else { return };
            let picture = gtk::Picture::builder().paintable(&gtk::WidgetPaintable::new(Some(&r)).current_image()).css_classes(["k-drag"]).build();
            icon.set_child(Some(&picture));
            drag.set_hotspot(12, r.height() / 2);
        });
        handle.add_controller(drag);
        let drop = gtk::DropTarget::new(glib::Type::U32, gdk::DragAction::MOVE);
        drop.connect_drop(move |_, value, _, _| {
            let Ok(from) = value.get::<u32>() else { return false };
            let go = go.clone();
            glib::idle_add_local_once(move || go(from as usize, i));
            true
        });
        row.add_controller(drop);

        let me = self.clone();
        row.connect_active_notify(move |r| {
            if !me.showing.get() {
                (me.changed)(Edit::Switch(i, r.is_active()));
            }
        });
        row
    }

    fn volume(&self, i: usize) -> (gtk::MenuButton, gtk::Scale) {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 200.0, 5.0);
        scale.set_width_request(220);
        scale.add_mark(100.0, gtk::PositionType::Bottom, Some("100 %"));
        scale.update_property(&[gtk::accessible::Property::Label("Volume")]);
        let me = self.clone();
        scale.connect_value_changed(move |s| {
            if !me.showing.get() {
                (me.changed)(Edit::Volume(i, s.value().round() as u32));
            }
        });
        let popover = gtk::Popover::builder().child(&scale).build();
        let button = gtk::MenuButton::builder().popover(&popover).tooltip_text("Volume").css_classes(["flat", "numeric"]).valign(gtk::Align::Center).build();
        (button, scale)
    }

    fn rename(&self, i: usize) {
        let Some(name) = self.items.borrow().get(i).map(|t| t.name.clone()) else { return };
        let changed = self.changed.clone();
        ask_name(&self.group, "Rename Track", "Rename", &name, move |name| changed(Edit::Rename(i, name)));
    }
}

/// Asks for a name. `done` gets it unless it is empty or somebody cancels.
pub fn ask_name(parent: &impl IsA<gtk::Widget>, heading: &str, yes: &str, name: &str, done: impl Fn(String) + 'static) -> gtk::Entry {
    let entry = gtk::Entry::builder().text(name).max_length(100).activates_default(true).build();
    entry.update_property(&[gtk::accessible::Property::Label("Name")]);
    let dialog = adw::AlertDialog::builder().heading(heading).extra_child(&entry).default_response("yes").close_response("cancel").build();
    dialog.add_responses(&[("cancel", "Cancel"), ("yes", yes)]);
    dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("yes", !name.is_empty());
    let d = dialog.downgrade();
    entry.connect_changed(move |e| {
        if let Some(d) = d.upgrade() {
            d.set_response_enabled("yes", !e.text().trim().is_empty());
        }
    });
    let e = entry.downgrade();
    dialog.connect_response(Some("yes"), move |_, _| {
        if let Some(e) = e.upgrade() {
            done(e.text().trim().to_owned());
        }
    });
    dialog.present(Some(parent));
    entry.grab_focus();
    entry
}
