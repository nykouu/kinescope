use crate::app::App;
use crate::record_page;
use crate::widgets::{group, page, row, switch, Choice};
use adw::prelude::*;
use kinescope_core::format::{Audio, Container, Preset, Video};
use kinescope_core::settings::{Quality, Source};

pub fn build(app: &App) -> gtk::Widget {
    page(&[record_page::screen(app).upcast_ref(), presets(app).upcast_ref(), works_with(app).upcast_ref(), file(app).upcast_ref(), quality(app).upcast_ref()])
        .upcast()
}

fn presets(app: &App) -> gtk::FlowBox {
    let grid = flow(12, 12);
    let mut buttons = Vec::new();
    for p in Preset::ALL {
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        text.append(&gtk::Label::builder().label(p.label()).css_classes(["heading"]).xalign(0.0).build());
        let about = match p {
            Preset::Everyday => "Plays almost anywhere",
            Preset::Editing => "For video editors",
            Preset::Small => "For uploads and chats",
            Preset::Archive => "Best quality to keep",
        };
        text.append(
            &gtk::Label::builder()
                .label(about)
                .max_width_chars(11)
                .css_classes(["caption", "dim-label"])
                .xalign(0.0)
                .yalign(0.0)
                .wrap(true)
                .vexpand(true)
                .build(),
        );
        let b = gtk::ToggleButton::builder().child(&text).css_classes(["card", "k-preset"]).build();
        let (a, p) = (app.clone(), *p);
        // A click on the chosen one leaves it chosen.
        b.connect_clicked(move |b| {
            b.set_active(true);
            a.change(|s| s.format = p.format());
        });
        b.set_size_request(120, -1);
        add(&grid, &b);
        buttons.push((p, b));
    }
    app.watch(move |app| {
        let now = app.settings().format.preset();
        buttons.iter().for_each(|(p, b)| b.set_active(Some(*p) == now));
    });
    grid
}

/// Side by side where there is room, below each other where there isn't
fn flow(columns: u32, rows: u32) -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .column_spacing(columns)
        .row_spacing(rows)
        .max_children_per_line(4)
        .build()
}

fn add(flow: &gtk::FlowBox, child: &impl IsA<gtk::Widget>) {
    // Otherwise the box around it takes the keyboard focus as well.
    flow.insert(&gtk::FlowBoxChild::builder().child(child).focusable(false).build(), -1);
}

fn works_with(app: &App) -> adw::PreferencesGroup {
    let group = group("Works With");
    let grid = flow(24, 12);
    grid.set_css_classes(&["card", "k-card"]);
    grid.set_max_children_per_line(2);
    let mut cells = Vec::new();
    for (target, _) in app.settings().format.works_with() {
        let icon = gtk::Image::builder().valign(gtk::Align::Start).margin_top(2).build();
        let why = gtk::Label::builder().css_classes(["caption", "dim-label"]).xalign(0.0).wrap(true).build();
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
        text.append(&gtk::Label::builder().label(target.label()).xalign(0.0).build());
        text.append(&why);
        let cell = gtk::Box::builder().spacing(12).build();
        cell.append(&icon);
        cell.append(&text);
        cell.set_size_request(200, -1);
        add(&grid, &cell);
        cells.push((icon, why));
    }
    group.add(&grid);
    app.watch(move |app| {
        for ((icon, why), (_, result)) in cells.iter().zip(app.settings().format.works_with()) {
            let ok = result.is_ok();
            icon.set_icon_name(Some(if ok { "object-select-symbolic" } else { "dialog-warning-symbolic" }));
            icon.set_css_classes(&[if ok { "success" } else { "warning" }]);
            why.set_label(result.err().unwrap_or("Should work as it is"));
        }
    });
    group
}

fn options<T: Copy>(all: &[T], label: fn(T) -> &'static str) -> Vec<(T, &'static str)> {
    all.iter().map(|v| (*v, label(*v))).collect()
}

fn file(app: &App) -> adw::PreferencesGroup {
    let group = group("File");
    let a = app.clone();
    let container = Choice::new(&options(Container::ALL, Container::label), move |v| a.change(|s| s.format.container = v));
    let a = app.clone();
    let video = Choice::new(&options(Video::ALL, Video::label), move |v| a.change(|s| s.format.video = v));
    group.add(&row("Container", "", &container.widget));
    group.add(&row("Video", "", &video.widget));
    let audio = adw::ComboRow::builder().title("Audio").build();
    group.add(&audio);
    // Only what fits the container is in the list.
    let a = app.clone();
    audio.connect_selected_notify(move |row| {
        let i = row.selected() as usize;
        a.change(|s| {
            if let Some(v) = s.format.container.audio().get(i) {
                s.format.audio = *v;
            }
        });
    });
    app.watch(move |app| {
        let f = app.settings().format;
        container.set(f.container);
        video.set(f.video);
        video.allow(|v| f.container.video().contains(&v), &format!("Not available in {}", f.container.label()));
        let list = f.container.audio();
        if audio.model().map(|m| m.n_items()) != Some(list.len() as u32) {
            let labels: Vec<_> = list.iter().map(|a: &Audio| a.label()).collect();
            audio.set_model(Some(&gtk::StringList::new(&labels)));
        }
        audio.set_selected(list.iter().position(|a| *a == f.audio).unwrap_or(0) as u32);
    });
    group
}

fn quality(app: &App) -> adw::PreferencesGroup {
    let group = group("Quality");
    const LEVELS: [(Quality, &str); 4] = [(Quality::Medium, "Medium"), (Quality::High, "High"), (Quality::VeryHigh, "Very High"), (Quality::Ultra, "Ultra")];
    let picture = adw::ComboRow::builder().title("Picture").model(&gtk::StringList::new(&LEVELS.map(|l| l.1))).build();
    let a = app.clone();
    picture.connect_selected_notify(move |row| {
        if let Some((q, _)) = LEVELS.get(row.selected() as usize) {
            a.change(|s| s.quality = *q);
        }
    });
    let a = app.clone();
    let rate = gtk::SpinButton::builder().adjustment(&gtk::Adjustment::new(60.0, 1.0, 500.0, 1.0, 30.0, 0.0)).valign(gtk::Align::Center).build();
    rate.connect_value_changed(move |r| {
        let v = r.value_as_int() as u32;
        a.change(|s| s.fps = v);
    });
    group.add(&picture);
    group.add(&row("Frame Rate", "Frames per second", &rate));
    app.watch(move |app| {
        let s = app.settings();
        picture.set_selected(LEVELS.iter().position(|(q, _)| *q == s.quality).unwrap_or(0) as u32);
        rate.set_value(s.fps.into());
    });
    let ten = switch(app, "10-Bit Color", "Smoother gradients, needs HEVC or AV1", |s| s.format.ten_bit, |s, on| s.format.ten_bit = on);
    let t = ten.clone();
    app.watch(move |app| t.set_sensitive(app.settings().format.video.has_ten_bit()));
    group.add(&ten);
    let hdr = switch(app, "HDR", "", |s| s.format.hdr, |s, on| s.format.hdr = on);
    let h = hdr.clone();
    app.watch(move |app| {
        let s = app.settings();
        // What the desktop passes on has none.
        let (named, video) = (s.source != Source::Ask, s.format.video.has_ten_bit());
        h.set_sensitive(named && video);
        h.set_subtitle(match (named, video) {
            (false, _) => "Choose a display by name or an area above to use it",
            (_, false) => "Needs HEVC or AV1",
            _ => "Bright highlights, for an HDR display",
        });
    });
    group.add(&hdr);
    group.add(&switch(app, "Constant Frame Rate", "For editors that lose sync, costs more in heavy games", |s| s.constant_rate, |s, on| s.constant_rate = on));
    group.add(&switch(app, "Show the Pointer", "", |s| s.cursor, |s, on| s.cursor = on));
    group
}
