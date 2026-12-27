use crate::app::App;
use crate::widgets::page;
use adw::prelude::*;
use kinescope_core::settings::Overlay;

pub fn build(app: &App) -> gtk::Widget {
    page(&[styles(app).upcast_ref()]).upcast()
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
