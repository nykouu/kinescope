//! Small pieces that several pages use.

use crate::app::App;
use adw::prelude::*;
use kinescope_core::settings::Settings;
use std::rc::Rc;

/// A row of buttons where one is pressed.
pub struct Choice<T> {
    pub widget: gtk::Box,
    buttons: Rc<Vec<(T, gtk::ToggleButton)>>,
}

impl<T: PartialEq + Copy + 'static> Choice<T> {
    pub fn new(options: &[(T, &str)], picked: impl Fn(T) + 'static) -> Self {
        let widget = gtk::Box::builder().css_classes(["linked", "k-choice"]).valign(gtk::Align::Center).build();
        let picked = Rc::new(picked);
        let mut buttons: Vec<(T, gtk::ToggleButton)> = Vec::new();
        for (value, label) in options {
            let b = gtk::ToggleButton::with_label(label);
            b.set_group(buttons.first().map(|(_, b)| b));
            widget.append(&b);
            let (picked, value) = (picked.clone(), *value);
            b.connect_toggled(move |b| {
                if b.is_active() {
                    picked(value)
                }
            });
            buttons.push((value, b));
        }
        Choice { widget, buttons: Rc::new(buttons) }
    }

    pub fn set(&self, value: T) {
        self.buttons.iter().filter(|(v, _)| *v == value).for_each(|(_, b)| b.set_active(true));
    }

    pub fn allow(&self, allowed: impl Fn(T) -> bool, why: &str) {
        for (v, b) in self.buttons.iter() {
            let ok = allowed(*v);
            b.set_sensitive(ok);
            b.set_tooltip_text((!ok).then_some(why));
        }
    }
}

pub fn group(title: &str) -> adw::PreferencesGroup {
    adw::PreferencesGroup::builder().title(title).build()
}

pub fn row(title: &str, subtitle: &str, control: &impl IsA<gtk::Widget>) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(subtitle).build();
    row.add_suffix(control);
    row
}

/// A switch for one of the settings.
pub fn switch(
    app: &App,
    title: &str,
    subtitle: &str,
    get: impl Fn(&Settings) -> bool + 'static,
    set: impl Fn(&mut Settings, bool) + 'static,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).build();
    let (r, set, a) = (row.clone(), Rc::new(set), app.clone());
    row.connect_active_notify(move |r| {
        let on = r.is_active();
        a.change(|s| set(s, on));
    });
    app.watch(move |app| r.set_active(get(&app.settings())));
    row
}

/// The usual page: one narrow column that scrolls.
pub fn page(children: &[&gtk::Widget]) -> gtk::ScrolledWindow {
    let column =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(24).margin_bottom(24).margin_start(12).margin_end(12).build();
    children.iter().for_each(|c| column.append(*c));
    let clamp = adw::Clamp::builder().maximum_size(640).child(&column).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build()
}
