use crate::app::App;
use crate::record_page::{button, card, follow_time};
use crate::widgets::{group, page, row, Choice};
use adw::prelude::*;
use gtk::glib;
use kinescope_core::stream::{Site, Stream};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub fn build(app: &App) -> gtk::Widget {
    page(&[live(app).upcast_ref(), missing(app).upcast_ref()]).upcast()
}

pub fn settings(app: &App) -> gtk::Widget {
    page(&[place(app).upcast_ref(), quality(app).upcast_ref()]).upcast()
}

/// Says what has to be set up first, if anything.
fn missing(app: &App) -> adw::PreferencesGroup {
    let group = group("");
    let row = adw::ActionRow::builder().title("Set Up Streaming First").activatable(true).build();
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let a = app.clone();
    row.connect_activated(move |_| a.go("settings", "Streaming"));
    group.add(&row);
    group.set_visible(false);
    let g = group.clone();
    let check = move |app: &App| {
        let (app, g, row) = (app.clone(), g.clone(), row.clone());
        glib::spawn_future_local(async move {
            let Some(client) = app.client() else { return };
            let s = app.settings().stream;
            let what = match s.site {
                Site::Custom if s.server.is_empty() => Some("The address of your server is missing".to_owned()),
                Site::Custom => None,
                site if client.has_stream_key(site.id()).await => None,
                site => Some(format!("The stream key from {} is missing", site.label())),
            };
            g.set_visible(what.is_some());
            row.set_subtitle(&what.unwrap_or_default());
        });
    };
    let (a, c) = (app.clone(), check.clone());
    group.connect_map(move |_| c(&a));
    // It is hidden most of the time, and then isn't mapped.
    let last = RefCell::new(None);
    app.watch(move |app| {
        let s = app.settings().stream;
        let now = Some((s.site, s.server, app.client().is_some(), app.keys.get()));
        if last.replace(now.clone()) != now {
            check(app);
        }
    });
    group
}

fn live(app: &App) -> gtk::Box {
    let (card, title, note) = card("Stream");
    let main = button("Go Live", "suggested-action");
    card.append(&main);
    let a = app.clone();
    main.connect_clicked(move |_| {
        let start = a.stream() == "off";
        a.run(move |c| async move {
            if start {
                c.start_stream().await
            } else {
                c.stop_stream().await
            }
        });
    });
    let last = Rc::new(RefCell::new(None));
    app.watch(move |app| {
        let state = app.stream();
        let site = app.settings().stream.site;
        note.set_label(&match state.as_str() {
            "off" => {
                let s = app.settings().stream;
                let size = if s.height == 0 { "original size".into() } else { format!("{}p", s.height) };
                format!("{}, {size} at {} fps, {} kbit/s", if site == Site::Custom { "Your server" } else { site.label() }, s.fps, s.bitrate)
            }
            "starting" => "Connecting, or waiting for a screen to be chosen".into(),
            "on" => format!("Live on {}", if site == Site::Custom { "your server" } else { site.label() }),
            "waiting" => "The connection was lost, trying again".into(),
            _ => "The background service is not running".into(),
        });
        if last.borrow().as_ref() == Some(&state) {
            return;
        }
        let idle = matches!(state.as_str(), "" | "off");
        main.set_sensitive(!state.is_empty());
        main.set_label(match state.as_str() {
            "" | "off" => "Go Live",
            "starting" => "Cancel",
            _ => "End Stream",
        });
        main.set_css_classes(&["pill", if idle { "suggested-action" } else { "destructive-action" }]);
        title.set_css_classes(if state == "on" { &["title-2", "numeric", "k-recording"] } else { &["title-2", "numeric"] });
        if state != "on" {
            title.set_label("Stream");
        }
        *last.borrow_mut() = Some(state.clone());
        if state == "on" {
            let l = last.clone();
            follow_time(app, &title, move || l.borrow().as_deref() == Some("on"), |c| async move { c.stream_elapsed().await });
        }
    });
    card
}

fn place(app: &App) -> adw::PreferencesGroup {
    let group = group("Where To");
    let a = app.clone();
    let site = Choice::new(&Site::ALL.map(|s| (s, s.label())), move |v| {
        a.change(|s| {
            if s.stream.site != v {
                s.stream.site = v;
                s.stream.bitrate = Stream::suggested(s.stream.height, s.stream.fps, v);
            }
        })
    });
    group.add(&row("Site", "", &site.widget));

    let server = adw::EntryRow::builder().title("Server, starting with rtmp:// or rtmps://").show_apply_button(true).build();
    let a = app.clone();
    server.connect_apply(move |e| {
        let text = e.text().trim().to_owned();
        a.change(|s| s.stream.server = text);
    });
    group.add(&server);

    let key = adw::PasswordEntryRow::builder().title("Stream Key").show_apply_button(true).build();
    let forget = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove Key").css_classes(["flat"]).valign(gtk::Align::Center).build();
    key.add_suffix(&forget);
    group.add(&key);
    let hint = gtk::Label::builder().css_classes(["caption", "dim-label"]).wrap(true).xalign(0.0).margin_top(9).margin_start(3).build();
    group.add(&hint);

    let now = Rc::new(Cell::new(None));
    let check = {
        let (key, forget) = (key.clone(), forget.clone());
        move |app: &App, site: Site| {
            let (app, key, forget) = (app.clone(), key.clone(), forget.clone());
            glib::spawn_future_local(async move {
                let Some(client) = app.client() else { return };
                let there = client.has_stream_key(site.id()).await;
                key.set_title(if there { "Stream Key (Saved, Enter Another to Replace It)" } else { "Stream Key" });
                forget.set_visible(there);
            });
        }
    };
    let (a, c) = (app.clone(), check.clone());
    key.connect_apply(move |e| {
        let (text, site) = (e.text().to_string(), a.settings().stream.site);
        if text.trim().is_empty() {
            return;
        }
        e.set_text("");
        let (a2, c) = (a.clone(), c.clone());
        a.run(move |client| async move {
            client.set_stream_key(site.id(), &text).await?;
            a2.toast("The stream key is saved");
            c(&a2, site);
            a2.keys.set(a2.keys.get() + 1);
            a2.refresh();
            Ok(())
        });
    });
    let (a, c) = (app.clone(), check.clone());
    forget.connect_clicked(move |_| {
        let site = a.settings().stream.site;
        let (a2, c) = (a.clone(), c.clone());
        a.run(move |client| async move {
            client.set_stream_key(site.id(), "").await?;
            c(&a2, site);
            a2.keys.set(a2.keys.get() + 1);
            a2.refresh();
            Ok(())
        });
    });
    app.watch(move |app| {
        let s = app.settings().stream;
        site.set(s.site);
        server.set_visible(s.site == Site::Custom);
        if s.site == Site::Custom && !server.has_focus() && server.text() != s.server {
            server.set_text(&s.server);
        }
        hint.set_label(match s.site {
            Site::Twitch => "The key is in Twitch’s Creator Dashboard, under Settings and Stream.",
            Site::YouTube => "The key is in YouTube Studio, under Create and Go Live. YouTube takes a day to allow the first stream.",
            Site::Custom => "Leave the key empty if your server doesn’t need one.",
        });
        let there = app.client().is_some();
        if now.replace(Some((s.site, there))) != Some((s.site, there)) {
            check(app, s.site);
        }
    });
    group
}

fn quality(app: &App) -> adw::PreferencesGroup {
    let group = group("Quality");
    group.set_description(Some("All audio tracks that are switched on are mixed into one."));
    let edit = |app: &App, f: fn(&mut Stream, u32)| {
        let a = app.clone();
        move |v: u32| {
            a.change(|s| {
                let before = (s.stream.height, s.stream.fps);
                f(&mut s.stream, v);
                if before != (s.stream.height, s.stream.fps) {
                    s.stream.bitrate = Stream::suggested(s.stream.height, s.stream.fps, s.stream.site);
                }
            })
        }
    };
    const HEIGHTS: [u32; 4] = [720, 1080, 1440, 0];
    let height = adw::ComboRow::builder().title("Size").subtitle("Larger pictures are scaled down").build();
    height.set_model(Some(&gtk::StringList::new(&["720p", "1080p", "1440p", "Original"])));
    let set = edit(app, |s, v| s.height = v);
    height.connect_selected_notify(move |r| {
        if let Some(h) = HEIGHTS.get(r.selected() as usize) {
            set(*h);
        }
    });
    group.add(&height);
    let fps = Choice::new(&[(30, "30"), (60, "60")], edit(app, |s, v| s.fps = v));
    group.add(&row("Frames per Second", "", &fps.widget));
    let bitrate = adw::SpinRow::with_range(500.0, 60000.0, 500.0);
    bitrate.set_title("Bitrate");
    let a = app.clone();
    bitrate.connect_value_notify(move |b| {
        let v = b.value() as u32;
        a.change(|s| s.stream.bitrate = v);
    });
    group.add(&bitrate);
    app.watch(move |app| {
        let s = app.settings().stream;
        height.set_selected(HEIGHTS.iter().position(|h| *h == s.height).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
        fps.set(s.fps);
        bitrate.set_value(s.bitrate.into());
        let suits = Stream::suggested(s.height, s.fps, s.site);
        bitrate.set_subtitle(&format!("In kbit/s. {suits} suits this size"));
    });
    group
}
