use crate::app::App;
use crate::tracks::{Edit, Item, Tracks};
use crate::widgets::{group, page, switch};
use adw::prelude::*;
use gtk::{gio, glib};
use kinescope_core::engine::{self, Sound};
use kinescope_core::settings::Track;

pub fn build(app: &App) -> gtk::Widget {
    let mixing = group("Mixing");
    mixing.add(&switch(app, "Keep Tracks Separate", "Each source can be edited on its own", |s| !s.merge_tracks, |s, on| s.merge_tracks = !on));
    let mic = group("");
    mic.add(&switch(app, "Mute Microphones", "Records silence instead, also while it is running", |s| s.mic_muted, |s, on| s.mic_muted = on));
    page(&[tracks(app).upcast_ref(), mic.upcast_ref(), mixing.upcast_ref()]).upcast()
}

fn tracks(app: &App) -> adw::PreferencesGroup {
    let group = group("Tracks");
    group.set_description(Some("Files keep this order and these names. Drag a track to move it."));
    let add =
        gtk::Button::builder().child(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label("Add Track").build()).css_classes(["flat"]).build();
    let a = app.clone();
    add.connect_clicked(move |_| choose(&a));
    group.set_header_suffix(Some(&add));
    let empty = adw::ActionRow::builder().title("No Sound").subtitle("Only the picture is recorded").visible(false).build();
    group.add(&empty);
    let a = app.clone();
    let list = Tracks::new(&group, true, move |edit| match edit {
        Edit::Switch(i, on) => a.change(|s| s.tracks[i].on = on),
        Edit::Rename(i, name) => a.change(|s| s.tracks[i].name = name),
        Edit::Volume(i, volume) => a.change(|s| s.tracks[i].volume = volume),
        Edit::Move(from, to) => a.change(|s| {
            let t = s.tracks.remove(from);
            s.tracks.insert(to, t);
        }),
        Edit::Remove(i) => remove(&a, i),
    });
    app.watch(move |app| {
        let s = app.settings();
        let mut number = 0;
        let items = s.tracks.iter().map(|t| {
            number += u32::from(t.on);
            let about = t.sources.iter().map(|s| describe(s)).collect::<Vec<_>>().join(", ");
            Item {
                name: t.name.clone(),
                about: if t.on && !s.merge_tracks { format!("Track {number} · {about}") } else { about },
                on: t.on,
                volume: Some(t.volume),
            }
        });
        list.show(items.collect());
        empty.set_visible(s.tracks.is_empty());
    });
    group
}

fn remove(app: &App, i: usize) {
    let Some(t) = app.settings().tracks.get(i).cloned() else { return };
    app.change(|s| drop(s.tracks.remove(i)));
    let toast = adw::Toast::builder().title(glib::markup_escape_text(&format!("“{}” removed", t.name))).button_label("Undo").build();
    let a = app.clone();
    toast.connect_button_clicked(move |_| a.change(|s| s.tracks.insert(i.min(s.tracks.len()), t.clone())));
    app.toasts.add_toast(toast);
}

/// The engine's name for a source, for people.
fn describe(source: &str) -> String {
    match source.split_once(':') {
        _ if source == "default_output" => "Everything that is heard".into(),
        _ if source == "default_input" => "The default microphone".into(),
        Some(("app", name)) => format!("Only {name}"),
        Some(("app-inverse", name)) => format!("Everything except {name}"),
        Some(("device", name)) => name.into(),
        _ => source.into(),
    }
}

fn choose(app: &App) {
    let list = adw::PreferencesPage::new();
    let bar = adw::ToolbarView::new();
    bar.add_top_bar(&adw::HeaderBar::new());
    bar.set_content(Some(&list));
    let dialog = adw::Dialog::builder().title("Add Track").content_width(460).content_height(540).child(&bar).build();
    let (a, d) = (app.clone(), dialog.clone());
    glib::spawn_future_local(async move {
        let sounds = gio::spawn_blocking(|| engine::find().map(|e| engine::sounds(&e)).unwrap_or_default()).await.unwrap_or_default();
        let have: Vec<String> = a.settings().tracks.into_iter().flat_map(|t| t.sources).collect();
        let section = |title: &str, about: &str, options: Vec<(String, String, String)>| {
            let options: Vec<_> = options.into_iter().filter(|(_, _, source)| !have.contains(source)).collect();
            if options.is_empty() {
                return;
            }
            let g = adw::PreferencesGroup::builder().title(title).description(about).build();
            for (name, label, source) in options {
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(&label)).activatable(true).build();
                row.add_suffix(&gtk::Image::from_icon_name("list-add-symbolic"));
                let (a, d) = (a.clone(), d.clone());
                row.connect_activated(move |_| {
                    a.change(|s| s.tracks.push(Track::new(&name, &source)));
                    d.close();
                });
                g.add(&row);
            }
            list.add(&g);
        };
        let mut devices = vec![
            ("Desktop".to_owned(), "Everything That Is Heard".to_owned(), "default_output".to_owned()),
            ("Microphone".to_owned(), "Default Microphone".to_owned(), "default_input".to_owned()),
        ];
        let mut only = Vec::new();
        let mut except = Vec::new();
        for s in sounds {
            match s {
                Sound::Device { id, name } if !id.starts_with("default_") => devices.push((name.clone(), name, format!("device:{id}"))),
                Sound::Device { .. } => {}
                Sound::App(name) => {
                    only.push((name.clone(), name.clone(), format!("app:{name}")));
                    except.push((format!("Without {name}"), name.clone(), format!("app-inverse:{name}")));
                }
            }
        }
        section("Devices", "", devices);
        section("One App", "Apps that are making sound right now", only);
        section("Everything Except", "", except);
    });
    dialog.present(Some(&app.window));
}
