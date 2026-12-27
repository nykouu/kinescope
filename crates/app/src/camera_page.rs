//! The webcam: which one, how it looks, and where it goes. With a preview, where it can be put in its place.

use crate::app::App;
use crate::widgets::{group, page, row, switch};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kinescope_core::camera::{self, Device, Reader};
use kinescope_core::engine;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

pub fn build(app: &App) -> gtk::Widget {
    let what = group("");
    what.add(&switch(app, "Use the Camera", "On top of the screen, in the finished video", |s| s.camera.on, |s, on| s.camera.on = on));
    let show = gtk::Button::builder().label("Show").valign(gtk::Align::Center).build();
    let a = app.clone();
    show.connect_clicked(move |_| a.change(|s| s.camera.hidden = false));
    let hidden = row("Hidden for Now", "It was hidden in the overlay or with a command", &show);
    what.add(&hidden);

    let look = group("");
    look.add(&devices(app));
    look.add(&switch(app, "Remove the Background", "Leaves only you. This computer does it by itself", |s| s.camera.cut_out, |s, on| s.camera.cut_out = on));
    look.add(&switch(app, "Mirror", "", |s| s.camera.mirror, |s, on| s.camera.mirror = on));
    look.add(&size(app));

    let places = group("Use It In");
    let recordings = switch(app, "Recordings", "", |s| s.camera.in_recordings, |s, on| s.camera.in_recordings = on);
    let replays = switch(app, "Instant Replay", "", |s| s.camera.in_replays, |s, on| s.camera.in_replays = on);
    places.add(&recordings);
    places.add(&replays);
    places.add(&switch(app, "Streams", "", |s| s.camera.in_streams, |s, on| s.camera.in_streams = on));

    let preview = preview(app);
    let page = page(&[what.upcast_ref(), preview.upcast_ref(), look.upcast_ref(), places.upcast_ref()]);
    app.watch(move |app| {
        let s = app.settings();
        hidden.set_visible(s.camera.on && s.camera.hidden);
        [preview.upcast_ref::<gtk::Widget>(), look.upcast_ref(), places.upcast_ref()].iter().for_each(|w| w.set_visible(s.camera.on));
        let hdr = "Not with HDR, which is switched on for videos";
        recordings.set_subtitle(if s.format.hdr { hdr } else { "" });
        replays.set_subtitle(if s.format.hdr { hdr } else { "The camera stays on as long as replay does" });
    });
    page.upcast()
}

fn devices(app: &App) -> adw::ComboRow {
    let names = gtk::StringList::new(&["The First One"]);
    let list = adw::ComboRow::builder().title("Camera").model(&names).build();
    let found: Rc<RefCell<Vec<Device>>> = Rc::default();
    let show = {
        let (list, found) = (list.clone(), found.clone());
        move |app: &App| {
            let chosen = app.settings().camera.device;
            let found = found.borrow();
            let i = chosen.as_ref().map(|c| found.iter().position(|d| d.id == *c));
            list.set_selected(match i {
                None => 0,
                Some(Some(i)) => i as u32 + 1,
                // Not connected right now
                Some(None) => gtk::INVALID_LIST_POSITION,
            });
            list.set_subtitle(match i {
                Some(None) => "The chosen one is not connected",
                _ if found.is_empty() => "None was found",
                _ => "",
            });
        }
    };
    let (a, f) = (app.clone(), found.clone());
    list.connect_selected_notify(move |l| {
        if a.is_updating() || l.selected() == gtk::INVALID_LIST_POSITION {
            return;
        }
        let new = l.selected().checked_sub(1).and_then(|i| f.borrow().get(i as usize).map(|d| d.id.clone()));
        a.change(|s| s.camera.device = new);
    });
    app.watch(show.clone());
    // One may have been plugged in since.
    let a = app.clone();
    list.connect_map(move |_| {
        let (app, names, found, show) = (a.clone(), names.clone(), found.clone(), show.clone());
        glib::spawn_future_local(async move {
            let all = gio::spawn_blocking(|| engine::find().map(|e| camera::devices(&e)).unwrap_or_default()).await.unwrap_or_default();
            app.quietly(|| {
                if *found.borrow() != all {
                    let new: Vec<&str> = all.iter().map(|d| d.name.as_str()).collect();
                    names.splice(1, names.n_items() - 1, &new);
                    found.replace(all);
                }
                show(&app);
            });
        });
    });
    list
}

fn size(app: &App) -> adw::ActionRow {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 10.0, 100.0, 5.0);
    scale.set_width_request(200);
    scale.set_valign(gtk::Align::Center);
    scale.update_property(&[gtk::accessible::Property::Label("Size")]);
    let line = row("Size", "", &scale);
    let a = app.clone();
    scale.connect_value_changed(move |s| {
        let size = s.value().round() as u32;
        a.change(|s| s.camera.size = size);
    });
    let l = line.clone();
    app.watch(move |app| {
        let size = app.settings().camera.size;
        scale.set_value(size.into());
        l.set_subtitle(&format!("{size} % of the height"));
    });
    line
}

/// Where the picture goes, and how large it is, on a screen of this size
fn place(screen: (f64, f64), picture: (f64, f64), c: &camera::Camera) -> (f64, f64, f64, f64) {
    let by = (screen.1 * f64::from(c.size) / 100.0 / picture.1).min(screen.0 / picture.0);
    let (w, h) = (picture.0 * by, picture.1 * by);
    ((screen.0 - w) * f64::from(c.x) / 1000.0, (screen.1 - h) * f64::from(c.y) / 1000.0, w, h)
}

/// A small screen with the camera on it. It only runs while somebody can see this.
fn preview(app: &App) -> gtk::Box {
    let screen = gtk::Box::builder().css_classes(["k-screen"]).build();
    let stage = gtk::Overlay::builder().child(&screen).overflow(gtk::Overflow::Hidden).css_classes(["k-stage"]).build();
    let picture = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Fill).visible(false).build();
    picture.set_cursor_from_name(Some("grab"));
    picture.set_alternative_text(Some("What the camera sees"));
    let note = gtk::Label::builder()
        .css_classes(["k-note"])
        .wrap(true)
        .justify(gtk::Justification::Center)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .margin_start(18)
        .margin_end(18)
        .build();
    stage.add_overlay(&note);
    stage.add_overlay(&picture);
    let frame = gtk::AspectFrame::builder().ratio(16.0 / 9.0).obey_child(false).child(&stage).height_request(270).build();
    let hint = gtk::Label::builder().label("Drag it to its place").css_classes(["caption", "dim-label"]).build();
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    all.append(&frame);
    all.append(&hint);

    let size: Rc<Cell<(f64, f64)>> = Rc::new(Cell::new((16.0, 9.0)));
    let room = |w: &gtk::Overlay| (f64::from(w.width()), f64::from(w.height()));
    let (a, s, p) = (app.clone(), size.clone(), picture.clone());
    stage.connect_get_child_position(move |stage, child| {
        (child == p.upcast_ref::<gtk::Widget>()).then(|| {
            let (x, y, w, h) = place(room(stage), s.get(), &a.settings().camera);
            gdk::Rectangle::new(x.round() as i32, y.round() as i32, (w.round() as i32).max(1), (h.round() as i32).max(1))
        })
    });
    let st = stage.clone();
    app.watch(move |_| st.queue_allocate());

    let drag = gtk::GestureDrag::new();
    let from = Rc::new(Cell::new((0.0, 0.0)));
    let (a, s, f, st) = (app.clone(), size.clone(), from.clone(), stage.clone());
    drag.connect_drag_begin(move |g, x, y| {
        let (left, top, w, h) = place(room(&st), s.get(), &a.settings().camera);
        if x < left || y < top || x > left + w || y > top + h {
            g.set_state(gtk::EventSequenceState::Denied);
        }
        f.set((left, top));
    });
    let (a, s, st) = (app.clone(), size.clone(), stage.clone());
    drag.connect_drag_update(move |_, dx, dy| {
        let screen = room(&st);
        let (_, _, w, h) = place(screen, s.get(), &a.settings().camera);
        // Close to an edge or the middle it goes right there.
        let part = |at: f64, free: f64| -> Option<u32> {
            let at = at.clamp(0.0, free);
            let near = [0.0, free / 2.0, free].into_iter().find(|p| (at - p).abs() < 8.0).unwrap_or(at);
            (free >= 1.0).then(|| (near / free * 1000.0).round() as u32)
        };
        let (x, y) = (part(from.get().0 + dx, screen.0 - w), part(from.get().1 + dy, screen.1 - h));
        a.change(|s| (s.camera.x, s.camera.y) = (x.unwrap_or(s.camera.x), y.unwrap_or(s.camera.y)));
    });
    stage.add_controller(drag);

    let turn = Rc::new(Cell::new(0u32));
    let (a, t) = (app.clone(), turn.clone());
    all.connect_map(move |_| {
        t.set(t.get() + 1);
        let mine = t.get();
        note.set_label("Starting the camera");
        note.set_visible(true);
        picture.set_visible(false);
        hint.set_opacity(0.0);
        // Asks for the camera again and again, so that it ends when this window is gone, whatever happens.
        let (app, now, n) = (a.clone(), t.clone(), note.clone());
        let shown = Rc::new(Cell::new(false));
        let has_shown = shown.clone();
        glib::spawn_future_local(async move {
            while now.get() == mine {
                let problem = match app.client() {
                    Some(c) => c.look_at_camera().await.unwrap_or_else(|e| e),
                    None => "The background service is not running".into(),
                };
                if !has_shown.get() {
                    n.set_label(if problem.is_empty() { "Starting the camera" } else { &problem });
                }
                glib::timeout_future(Duration::from_millis(1500)).await;
            }
        });
        let (now, size, picture, stage, note, hint) = (t.clone(), size.clone(), picture.clone(), stage.clone(), note.clone(), hint.clone());
        let mut reader = Reader::default();
        let path = camera::frames_path();
        let mut last = std::time::Instant::now();
        glib::timeout_add_local(Duration::from_millis(33), move || {
            if now.get() != mine {
                return glib::ControlFlow::Break;
            }
            if let Some(p) = reader.next(&path) {
                last = std::time::Instant::now();
                let new = (f64::from(p.width), f64::from(p.height));
                let (w, h, row) = (p.width as i32, p.height as i32, p.width as usize * 4);
                let texture = gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(p.data), row);
                picture.set_paintable(Some(&texture));
                if size.replace(new) != new {
                    stage.queue_allocate();
                }
            }
            let there = picture.paintable().is_some() && last.elapsed() < Duration::from_secs(2);
            if shown.replace(there) != there {
                picture.set_visible(there);
                note.set_visible(!there);
                hint.set_opacity(if there { 1.0 } else { 0.0 });
            }
            glib::ControlFlow::Continue
        });
    });
    all.connect_unmap(move |_| turn.set(turn.get() + 1));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        let c = |size, x, y| camera::Camera { size, x, y, ..Default::default() };
        assert_eq!(place((1600.0, 900.0), (1280.0, 720.0), &c(50, 1000, 0)), (800.0, 0.0, 800.0, 450.0));
        assert_eq!(place((1600.0, 900.0), (640.0, 480.0), &c(100, 500, 1000)), (200.0, 0.0, 1200.0, 900.0));
        // Never wider than the screen
        assert_eq!(place((900.0, 1600.0), (1280.0, 720.0), &c(100, 0, 1000)), (0.0, 1093.75, 900.0, 506.25));
    }
}
