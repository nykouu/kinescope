use crate::app::App;
use crate::record_page::{connect_replay_switch, length};
use crate::widgets::{group, page, row, switch, Choice};
use adw::prelude::*;
use kinescope_core::format::Video;
use kinescope_core::settings::{Quality, Settings, Storage};

const LENGTHS: [u32; 9] = [15, 30, 60, 120, 300, 600, 900, 1200, 1800];

pub fn build(app: &App) -> gtk::Widget {
    page(&[size(app).upcast_ref(), behavior(app).upcast_ref(), sleep(app).upcast_ref()]).upcast()
}

fn size(app: &App) -> gtk::Box {
    let card = gtk::Box::builder().css_classes(["card", "k-card"]).orientation(gtk::Orientation::Vertical).spacing(12).build();
    let top = gtk::Box::builder().spacing(12).build();
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).hexpand(true).build();
    let title = gtk::Label::builder().css_classes(["title-2"]).xalign(0.0).build();
    let note = gtk::Label::builder().css_classes(["dim-label"]).xalign(0.0).wrap(true).build();
    let on = gtk::Switch::builder().valign(gtk::Align::Center).build();
    on.update_property(&[gtk::accessible::Property::Label("Instant Replay")]);
    connect_replay_switch(app, &on);
    text.append(&title);
    text.append(&note);
    top.append(&text);
    top.append(&on);
    card.append(&top);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, (LENGTHS.len() - 1) as f64, 1.0);
    scale.set_round_digits(0);
    scale.update_property(&[gtk::accessible::Property::Label("Length")]);
    (0..LENGTHS.len()).for_each(|i| scale.add_mark(i as f64, gtk::PositionType::Bottom, None));
    let a = app.clone();
    scale.connect_value_changed(move |s| {
        let seconds = LENGTHS[s.value().round() as usize];
        a.change(|s| s.replay.seconds = seconds);
    });
    card.append(&scale);
    app.watch(move |app| {
        let s = app.settings();
        title.set_label(&capital(&length(s.replay.seconds)));
        let place = if s.replay.storage == Storage::Memory { "memory" } else { "disk space" };
        note.set_label(&format!("Roughly {} of {place}, more when a lot moves", megabytes(&s)));
        // A length from the settings file may be in between. The slider then shows the nearest one.
        let nearest = (0..LENGTHS.len()).min_by_key(|i| LENGTHS[*i].abs_diff(s.replay.seconds)).unwrap_or(0);
        scale.set_value(nearest as f64);
    });
    card
}

fn capital(text: &str) -> String {
    text.split(' ').map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ")
}

/// Only a hint: the engine aims for a quality, so the size depends on the picture.
fn megabytes(s: &Settings) -> String {
    let quality = match s.quality {
        Quality::Medium => 15.0,
        Quality::High => 25.0,
        Quality::VeryHigh => 40.0,
        Quality::Ultra => 65.0,
    };
    let mbit = quality * if s.format.video == Video::H264 { 1.5 } else { 1.0 } * (f64::from(s.fps) / 60.0).sqrt();
    let mb = mbit * f64::from(s.replay.seconds) / 8.0;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else {
        format!("{:.0} MB", (mb / 10.0).ceil() * 10.0)
    }
}

fn behavior(app: &App) -> adw::PreferencesGroup {
    let group = group("Behavior");
    let a = app.clone();
    let place = Choice::new(&[(Storage::Memory, "Memory"), (Storage::Disk, "Disk")], move |v| a.change(|s| s.replay.storage = v));
    let r = row("Keep Replay In", "", &place.widget);
    group.add(&r);
    app.watch(move |app| {
        let storage = app.settings().replay.storage;
        place.set(storage);
        r.set_subtitle(if storage == Storage::Memory { "Fastest, and easy on drives" } else { "Good for long replays, but wears SSDs" });
    });
    group.add(&switch(app, "Clear After Saving", "Avoids clips that overlap", |s| s.replay.clear_after_saving, |s, on| s.replay.clear_after_saving = on));
    group.add(&switch(
        app,
        "Suspend While Others Record",
        "When OBS or another recorder records or streams. It starts over afterwards",
        |s| s.replay.yields,
        |s, on| s.replay.yields = on,
    ));
    let sharing = switch(
        app,
        "Also While Sharing the Screen",
        "In apps such as Discord, or in a browser",
        |s| s.replay.yields_to_sharing,
        |s, on| s.replay.yields_to_sharing = on,
    );
    group.add(&sharing);
    app.watch(move |app| sharing.set_sensitive(app.settings().replay.yields));
    group
}

fn sleep(app: &App) -> adw::PreferencesGroup {
    let group = group("When the Computer Sleeps");
    group.add(&switch(
        app,
        "Resume After Waking",
        "Replay starts again, and recordings continue in a new file",
        |s| s.sleep.resume,
        |s, on| s.sleep.resume = on,
    ));
    group.add(&switch(app, "Save Replay Before Sleeping", "", |s| s.sleep.save_replay_first, |s, on| s.sleep.save_replay_first = on));
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(capital(&length(120)), "2 Minutes");
        assert_eq!(length(60), "1 minute");
        assert_eq!(length(90), "90 seconds");
        let mut s = Settings::default();
        assert_eq!(megabytes(&s), "570 MB");
        s.replay.seconds = 1800;
        assert_eq!(megabytes(&s), "8.4 GB");
    }
}
