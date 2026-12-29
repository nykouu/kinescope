use crate::app::App;
use crate::tracks::{Edit, Item, Tracks};
use crate::widgets::{group, page, switch};
use adw::prelude::*;
use gtk::{gio, glib};
use kinescope_core::engine::{self, Sound};
use kinescope_core::settings::Track;
use std::rc::Rc;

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
        Edit::Apps(i) => choose_again(&a, i),
    });
    app.watch(move |app| {
        let s = app.settings();
        let mut number = 0;
        let items = s.tracks.iter().map(|t| {
            number += u32::from(t.on);
            let without = left_out(&t.sources);
            let about = match &without {
                Some(apps) => format!("Everything except {}", listed(apps)),
                None => t.sources.iter().map(|s| describe(s)).collect::<Vec<_>>().join(", "),
            };
            Item {
                name: t.name.clone(),
                about: if t.on && !s.merge_tracks { format!("Track {number} · {about}") } else { about },
                on: t.on,
                volume: Some(t.volume),
                apps: without.is_some(),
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

/// The apps that a track leaves out. None: it is another kind of track
fn left_out(sources: &[String]) -> Option<Vec<String>> {
    let apps: Option<Vec<_>> = sources.iter().map(|s| s.strip_prefix("app-inverse:").map(Into::into)).collect();
    apps.filter(|a| !a.is_empty())
}

/// "A, B and C"
fn listed(names: &[String]) -> String {
    match names {
        [all @ .., last] if !all.is_empty() => format!("{} and {last}", all.join(", ")),
        _ => names.concat(),
    }
}

/// The track with everything except for these apps
fn without(apps: &[String]) -> Track {
    let sources = apps.iter().map(|a| format!("app-inverse:{a}")).collect();
    Track { sources, ..Track::new(&format!("Without {}", listed(apps)), "") }
}

/// Apps to tick, and a button for when that is done
fn ticks(apps: &[String], ticked: &[String], yes: &str, done: impl Fn(Vec<String>) + 'static) -> adw::PreferencesGroup {
    let button = gtk::Button::builder().label(yes).valign(gtk::Align::Center).css_classes(["suggested-action"]).sensitive(!ticked.is_empty()).build();
    let group = adw::PreferencesGroup::builder().title("Everything Except").description("Tick the apps to leave out").header_suffix(&button).build();
    let checks: Rc<Vec<(String, gtk::CheckButton)>> = Rc::new(
        apps.iter()
            .map(|name| {
                let check = gtk::CheckButton::builder().active(ticked.contains(name)).valign(gtk::Align::Center).build();
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(name)).activatable_widget(&check).build();
                row.add_prefix(&check);
                group.add(&row);
                (name.clone(), check)
            })
            .collect(),
    );
    for (_, check) in checks.iter() {
        // Weak, or the buttons would keep each other forever
        let (all, button) = (checks.iter().map(|c| c.1.downgrade()).collect::<Vec<_>>(), button.downgrade());
        check.connect_toggled(move |_| {
            if let Some(b) = button.upgrade() {
                b.set_sensitive(all.iter().filter_map(|c| c.upgrade()).any(|c| c.is_active()));
            }
        });
    }
    button.connect_clicked(move |_| done(checks.iter().filter(|c| c.1.is_active()).map(|c| c.0.clone()).collect()));
    group
}

async fn sounds() -> Vec<Sound> {
    gio::spawn_blocking(|| engine::find().map(|e| engine::sounds(&e)).unwrap_or_default()).await.unwrap_or_default()
}

/// Changes which apps a track leaves out.
fn choose_again(app: &App, i: usize) {
    let Some(track) = app.settings().tracks.get(i).cloned() else { return };
    let Some(ticked) = left_out(&track.sources) else { return };
    let list = adw::PreferencesPage::new();
    let bar = adw::ToolbarView::new();
    bar.add_top_bar(&adw::HeaderBar::new());
    bar.set_content(Some(&list));
    let dialog = adw::Dialog::builder().title("Choose Apps").content_width(460).content_height(420).child(&bar).build();
    dialog.present(Some(&app.window));
    let a = app.clone();
    glib::spawn_future_local(async move {
        // Those that make no sound now stay in the list.
        let mut apps = ticked.clone();
        for s in sounds().await {
            match s {
                Sound::App(name) if !apps.iter().any(|a| a.eq_ignore_ascii_case(&name)) => apps.push(name),
                _ => {}
            }
        }
        let d = dialog.downgrade();
        let old = without(&ticked).name;
        list.add(&ticks(&apps, &ticked, "Apply", move |apps| {
            let new = without(&apps);
            a.change(|s| {
                // It may have been moved or removed in the meantime.
                let Some(t) = s.tracks.iter_mut().find(|t| **t == track) else { return };
                // A name of one's own stays.
                if t.name == old {
                    t.name = new.name;
                }
                t.sources = new.sources;
            });
            if let Some(d) = d.upgrade() {
                d.close();
            }
        }));
    });
}

fn choose(app: &App) {
    let list = adw::PreferencesPage::new();
    let bar = adw::ToolbarView::new();
    bar.add_top_bar(&adw::HeaderBar::new());
    bar.set_content(Some(&list));
    let dialog = adw::Dialog::builder().title("Add Track").content_width(460).content_height(540).child(&bar).build();
    let (a, d) = (app.clone(), dialog.clone());
    glib::spawn_future_local(async move {
        let sounds = sounds().await;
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
                    except.push(name);
                }
            }
        }
        section("Devices", "", devices);
        section("One App", "Apps that are making sound right now", only);
        if !except.is_empty() {
            let (a, d) = (a.clone(), d.clone());
            list.add(&ticks(&except, &[], "Add", move |apps| {
                a.change(|s| s.tracks.push(without(&apps)));
                d.close();
            }));
        }
    });
    dialog.present(Some(&app.window));
}
