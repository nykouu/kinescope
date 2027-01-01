//! Plays a clip, edits it, and saves the result as a new one. The original is never changed.

use crate::app::App;
use crate::crop;
use crate::files;
use crate::gallery_page::clock;
use crate::shortcuts;
use crate::timeline::{self, Happened, Place, Timeline};
use crate::tracks::{ask_name, Edit as Asked, Item, Tracks};
use crate::view::View;
use crate::widgets::{group, row, Choice};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kinescope_core::clips::{self, Info};
use kinescope_core::cut::{self, Crop, Cut, Edit, Voice};
use kinescope_core::export::{self, Export, Video};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The proportions a picture can be cropped to
const SHAPES: [(&str, Option<(u32, u32)>); 6] = [
    ("Free", None),
    ("16:9, Wide", Some((16, 9))),
    ("9:16, Upright", Some((9, 16))),
    ("1:1, Square", Some((1, 1))),
    ("4:5, Portrait", Some((4, 5))),
    ("4:3", Some((4, 3))),
];
struct State {
    app: App,
    window: adw::Window,
    toasts: adw::ToastOverlay,
    /// Changes when the clip gets another name
    path: RefCell<PathBuf>,
    /// Where the new clip goes
    folder: PathBuf,
    info: Info,
    media: gtk::MediaFile,
    picture: gtk::Picture,
    view: View,
    /// This computer can't play the format, so single pictures are shown.
    still: Cell<bool>,
    fetching: Cell<bool>,
    /// Where to go once the jump that is under way is over
    next: Cell<Option<f64>>,
    position: Cell<f64>,
    /// The player says only now and then where it is: what it said last, and when.
    clock: Cell<(i64, Instant)>,
    /// Pictures since a moment, and how often in a row they were too few
    pace: Cell<(u32, Option<Instant>, u32)>,
    /// A copy that is easier to play was needed, and the program that makes it.
    light: Cell<bool>,
    lightening: RefCell<Option<gio::Subprocess>>,
    light_file: RefCell<Option<PathBuf>>,
    /// The player is getting another file.
    swapping: Cell<bool>,
    closed: Cell<bool>,
    edit: Rc<RefCell<Edit>>,
    undo: RefCell<Vec<Edit>>,
    redo: RefCell<Vec<Edit>>,
    /// The slider that is being moved, and when it last was. All of that is one step to undo.
    sliding: Cell<Option<(&'static str, usize, Instant)>>,
    /// The options are being updated, which isn't taken for somebody changing them.
    showing: Cell<bool>,
    /// What depends on the edit
    watchers: RefCell<Vec<Box<dyn Fn()>>>,
    timeline: RefCell<Option<Timeline>>,
    exact: Cell<bool>,
    /// What the new clip becomes
    export: RefCell<Export>,
    /// The video formats that this computer can make, once that is known
    works: RefCell<Option<&'static [&'static str]>>,
    /// The name at the top, which can be changed
    name: gtk::Button,
    /// Plays next to the silent picture, unless that has the right sound by itself.
    sound: RefCell<Option<gtk::MediaFile>>,
    /// That is so.
    plain: Cell<bool>,
    /// What it was mixed from
    mixed: RefCell<Vec<Voice>>,
    sound_file: RefCell<Option<PathBuf>>,
    mixing: RefCell<Option<gio::Subprocess>>,
    /// Counts changes of the tracks, and starts of playing
    sound_turn: Cell<u32>,
    play_turn: Cell<u32>,
    /// Playing was asked for, but both aren't ready yet.
    starting: Cell<bool>,
    play: gtk::Button,
    time: gtk::Label,
    keeping: gtk::Label,
    note: gtk::Label,
    /// Counts changes, so only the last one asks for the key frame.
    turn: Cell<u32>,
    save: gtk::Button,
    progress: gtk::ProgressBar,
    process: RefCell<Option<gio::Subprocess>>,
    saving: Cell<bool>,
    cancelled: Cell<bool>,
    saved: Box<dyn Fn()>,
}

#[derive(Clone)]
struct Editor(Rc<State>);

impl std::ops::Deref for Editor {
    type Target = State;
    fn deref(&self) -> &State {
        &self.0
    }
}

pub fn open(app: &App, path: &Path, saved: impl Fn() + 'static) {
    let title = title(path);
    let toasts = adw::ToastOverlay::new();
    let bar = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    bar.add_top_bar(&header);
    let window = adw::Window::builder().title(title).default_width(1100).default_height(800).width_request(360).height_request(400).content(&toasts).build();
    window.set_application(app.window.application().as_ref());
    toasts.set_child(Some(&bar));
    window.present();
    let (path, app) = (path.to_owned(), app.clone());
    glib::spawn_future_local(async move {
        // If Kinescope was only just started for this, the settings are still on their way.
        for _ in 0..100 {
            if app.client().is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        let folder = clips::cut_folder(&app.settings(), &path);
        let p = path.clone();
        match gio::spawn_blocking(move || clips::info(&p)).await.unwrap_or_else(|_| Err("It could not be read".into())) {
            Ok(info) => bar.set_content(Some(&Editor::build(&app, (window, header, toasts), (path, folder), info, Box::new(saved)))),
            Err(e) => bar.set_content(Some(&adw::StatusPage::builder().title("This Clip Can’t Be Opened").description(glib::markup_escape_text(&e)).build())),
        }
    });
}

/// The presets that are always there, and then one's own
fn presets(app: &App) -> Vec<Export> {
    export::presets().into_iter().chain(app.settings().exports).collect()
}

/// The preset that was chosen last, or the first one if that is gone
fn last_preset(app: &App) -> Export {
    let (mut all, last) = (presets(app), app.settings().export);
    all.swap_remove(all.iter().position(|p| p.name == last).unwrap_or(0))
}

/// Its name, as people read it
fn title(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ")
}

thread_local! {
    /// The formats that were too much for this computer, with the pixels per second
    static HEAVY: RefCell<Vec<(String, f64)>> = RefCell::default();
}

fn weight(i: &Info) -> (String, f64) {
    (i.video.clone(), f64::from(i.width) * f64::from(i.height) * i.fps)
}

/// Ends it. While it is still playing, GStreamer would keep everything it has open.
fn let_go(m: &gtk::MediaFile) {
    m.pause();
    let m = m.clone();
    glib::timeout_add_local_once(Duration::from_millis(300), move || m.clear());
}

/// Says it even when nothing seems to change: PipeWire remembers for the whole app that the picture's own sound is off,
/// and turns off every new one because of it.
fn hear(m: &gtk::MediaFile, on: bool) {
    m.set_muted(on);
    m.set_muted(!on);
}

/// For the sound of clips that are being looked at
fn listen_folder() -> PathBuf {
    kinescope_core::settings::cache_dir().with_file_name("listen")
}

/// Removes what a crash may have left.
pub fn tidy() {
    let _ = std::fs::remove_dir_all(listen_folder());
}

fn button(icon: &str, name: &str) -> gtk::Button {
    gtk::Button::builder().icon_name(icon).tooltip_text(name).css_classes(["flat"]).build()
}

/// What can be heard, without the names and the order, which change nothing about that
fn heard(edit: &Edit) -> Vec<Voice> {
    let mut all = edit.heard();
    for v in &mut all {
        v.name.clear();
        if v.is_plain() {
            v.parts.clear();
        }
    }
    all.sort_by_key(|v| v.index);
    all
}

fn tenths(t: f64) -> String {
    // Rounded down like the clock, but 2.3 may be a little less than that.
    let t = t + 0.0005;
    format!("{}.{}", clock(t), (t * 10.0) as u64 % 10)
}

impl Editor {
    fn build(
        app: &App,
        (window, header, toasts): (adw::Window, adw::HeaderBar, adw::ToastOverlay),
        (path, folder): (PathBuf, PathBuf),
        info: Info,
        saved: Box<dyn Fn()>,
    ) -> gtk::Widget {
        let edit = Rc::new(RefCell::new(Edit::new(&info)));
        let picture = gtk::Picture::builder().vexpand(true).hexpand(true).css_classes(["k-video"]).build();
        let e = Editor(Rc::new(State {
            view: View::new(&picture, (f64::from(info.width & !1), f64::from(info.height & !1))),
            edit: edit.clone(),
            undo: RefCell::default(),
            redo: RefCell::default(),
            sliding: Cell::default(),
            showing: Cell::default(),
            watchers: RefCell::default(),
            timeline: RefCell::default(),
            media: gtk::MediaFile::for_filename(&path),
            picture,
            still: Cell::default(),
            fetching: Cell::default(),
            next: Cell::default(),
            position: Cell::default(),
            clock: Cell::new((0, Instant::now())),
            pace: Cell::default(),
            light: Cell::default(),
            lightening: RefCell::default(),
            light_file: RefCell::default(),
            swapping: Cell::default(),
            closed: Cell::default(),
            exact: Cell::default(),
            export: RefCell::new(last_preset(app)),
            works: RefCell::default(),
            name: gtk::Button::builder().css_classes(["flat", "k-title"]).tooltip_text("Rename").build(),
            sound: RefCell::default(),
            plain: Cell::new(true),
            mixed: RefCell::default(),
            sound_file: RefCell::default(),
            mixing: RefCell::default(),
            sound_turn: Cell::default(),
            play_turn: Cell::default(),
            starting: Cell::default(),
            play: button("media-playback-start-symbolic", &shortcuts::hint("Play", "play")),
            time: gtk::Label::builder().css_classes(["numeric"]).build(),
            keeping: gtk::Label::builder().css_classes(["numeric", "dim-label"]).ellipsize(gtk::pango::EllipsizeMode::End).hexpand(true).build(),
            note: gtk::Label::builder().css_classes(["caption", "dim-label"]).wrap(true).xalign(0.0).build(),
            turn: Cell::default(),
            save: gtk::Button::builder().label("Save as New Clip").css_classes(["suggested-action", "pill"]).build(),
            progress: gtk::ProgressBar::builder().visible(false).build(),
            process: RefCell::default(),
            saving: Cell::default(),
            cancelled: Cell::default(),
            app: app.clone(),
            window,
            toasts,
            path: RefCell::new(path),
            folder,
            info,
            saved,
        }));
        let me = Rc::downgrade(&e.0);
        let timeline = Timeline::new(e.path(), e.info.clone(), edit, move |what| {
            if let Some(me) = me.upgrade() {
                Editor(me).follow_timeline(what);
            }
        });
        *e.timeline.borrow_mut() = Some(timeline.clone());
        e.follow_media();
        e.keys();
        header.set_title_widget(Some(&e.title()));

        let (crop_group, frame) = e.cropping();
        e.view.add(&frame);
        e.view.finish();
        let (me, closer) = (Rc::downgrade(&e.0), Cell::new(false));
        e.view.watch(move || {
            frame.queue_draw();
            // Single pictures are only as large as needed.
            if let Some(me) = me.upgrade().map(Editor).filter(|me| closer.replace(!me.view.is_whole()) == me.view.is_whole() && me.still.get()) {
                me.go(me.position.get());
            }
        });
        let video = gtk::Frame::builder().child(&e.view.widget).css_classes(["k-frame"]).overflow(gtk::Overflow::Hidden).build();

        let right = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
        right.append(&e.selected_part());
        right.append(&e.sounds());
        right.append(&crop_group);
        right.append(&e.export_as());
        let options = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .min_content_height(120)
            .child(&adw::Bin::builder().child(&right).margin_start(3).margin_end(12).margin_bottom(12).margin_top(3).build())
            .build();
        let me = e.clone();
        e.save.connect_clicked(move |_| if me.saving.get() { me.cancel() } else { me.save() });
        let bottom = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(9).margin_end(12).margin_start(3).build();
        bottom.append(&e.note);
        bottom.append(&e.progress);
        bottom.append(&e.save);
        let side = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(9).width_request(350).build();
        side.append(&options);
        side.append(&bottom);

        let top = gtk::Box::builder().spacing(18).vexpand(true).build();
        top.append(&video);
        top.append(&side);
        let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(9).margin_start(18).margin_end(6).margin_bottom(18).margin_top(6).build();
        all.append(&top);
        let (tools, extra) = e.tools();
        all.append(&tools);
        timeline.widget.set_margin_end(12);
        all.append(&timeline.widget);
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 760.0, adw::LengthUnit::Sp));
        narrow.add_setter(&top, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
        narrow.add_setter(&side, "width-request", Some(&320.to_value()));
        e.window.add_breakpoint(narrow);
        // What dragging and scrolling can do as well
        let slim = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 580.0, adw::LengthUnit::Sp));
        slim.add_setter(&top, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
        slim.add_setter(&side, "width-request", Some(&320.to_value()));
        extra.iter().for_each(|w| slim.add_setter(w, "visible", Some(&false.to_value())));
        e.window.add_breakpoint(slim);

        let me = e.clone();
        e.window.connect_close_request(move |_| {
            if me.saving.get() {
                me.toast("Wait until the clip is saved, or cancel it", None);
                return glib::Propagation::Stop;
            }
            me.pause();
            me.closed.set(true);
            let_go(&me.media);
            me.stop_mixing();
            if let Some(p) = me.lightening.take() {
                p.force_exit();
            }
            if let Some(file) = me.light_file.take() {
                let _ = std::fs::remove_file(file);
            }
            if let Some(t) = me.timeline.take() {
                t.close();
            }
            me.watchers.borrow_mut().clear();
            glib::Propagation::Proceed
        });
        e.changed();
        // Another one like it was too much already.
        let (format, pixels) = weight(&e.info);
        if HEAVY.with_borrow(|h| h.iter().any(|(f, p)| *f == format && *p <= pixels)) {
            e.lighten();
        }
        all.upcast()
    }

    /// The buttons between the picture and the timeline
    fn tools(&self) -> (gtk::Box, Vec<gtk::Widget>) {
        let line = gtk::Box::builder().spacing(6).margin_end(12).build();
        let named: RefCell<Vec<(gtk::Button, &str, &str)>> = RefCell::default();
        let add = |icon: &str, name: &'static str, id: &'static str, f: fn(&Editor)| {
            let (b, me) = (button(icon, name), self.clone());
            named.borrow_mut().push((b.clone(), name, id));
            b.connect_clicked(move |_| f(&me));
            line.append(&b);
            b
        };
        let gap = || {
            let gap = gtk::Separator::builder().css_classes(["spacer"]).build();
            line.append(&gap);
            gap.upcast::<gtk::Widget>()
        };
        line.append(&self.play);
        let me = self.clone();
        self.play.connect_clicked(move |_| me.toggle());
        line.append(&self.time);
        let mut extra = vec![gap()];
        add("edit-cut-symbolic", "Split Here", "split", Editor::split);
        let remove = add("user-trash-symbolic", "Remove This Part", "remove", Editor::remove);
        extra.push(gap());
        extra.push(add("go-first-symbolic", "Start Here", "start", |e| e.trim(true)).upcast());
        extra.push(add("go-last-symbolic", "End Here", "end", |e| e.trim(false)).upcast());
        line.append(&self.keeping);
        let undo = add("edit-undo-symbolic", "Undo", "undo", |e| e.step(true));
        let redo = add("edit-redo-symbolic", "Redo", "redo", |e| e.step(false));
        extra.push(gap());
        extra.push(add("zoom-out-symbolic", "Show More Time", "zoom-out", |e| e.zoom(1.5)).upcast());
        extra.push(add("zoom-in-symbolic", "Look Closer", "zoom-in", |e| e.zoom(1.0 / 1.5)).upcast());
        let (me, named) = (self.clone(), named.take());
        self.watch(move || {
            // The keys may have been changed since.
            named.iter().for_each(|(b, name, id)| b.set_tooltip_text(Some(&shortcuts::hint(name, id))));
            me.view.button().set_tooltip_text(Some(&shortcuts::hint("Show the Whole Picture", "picture-whole")));
            undo.set_sensitive(!me.undo.borrow().is_empty());
            redo.set_sensitive(!me.redo.borrow().is_empty());
            let level = me.selected_level();
            let gone = level == Some(0);
            remove.set_icon_name(if gone { "list-add-symbolic" } else { "user-trash-symbolic" });
            remove.set_tooltip_text(Some(&shortcuts::hint(if gone { "Bring This Part Back" } else { "Remove This Part" }, "remove")));
            remove.set_sensitive(level.is_some());
        });
        (line, extra)
    }

    // Changing

    fn timeline(&self) -> Option<Timeline> {
        self.timeline.borrow().clone()
    }

    /// Calls `f` whenever something was changed.
    fn watch(&self, f: impl Fn() + 'static) {
        self.watchers.borrow_mut().push(Box::new(f));
    }

    fn remember(&self) {
        self.sliding.set(None);
        self.undo.borrow_mut().push(self.edit.borrow().clone());
        self.redo.borrow_mut().clear();
    }

    /// One step that can be undone
    fn change(&self, f: impl FnOnce(&mut Edit)) {
        if self.showing.get() {
            return;
        }
        let before = self.edit.borrow().clone();
        f(&mut self.edit.borrow_mut());
        if before != *self.edit.borrow() {
            self.sliding.set(None);
            self.undo.borrow_mut().push(before);
            self.redo.borrow_mut().clear();
            self.changed();
        }
    }

    /// The same for a slider, which makes many small changes in a row.
    fn slide(&self, what: &'static str, which: usize, f: impl FnOnce(&mut Edit)) {
        if self.showing.get() {
            return;
        }
        let same = self.sliding.get().is_some_and(|(w, i, t)| w == what && i == which && t.elapsed() < Duration::from_secs(2));
        if same {
            f(&mut self.edit.borrow_mut());
            self.changed();
        } else {
            self.change(f);
        }
        self.sliding.set(Some((what, which, Instant::now())));
    }

    fn changed(&self) {
        let before = self.showing.replace(true);
        self.watchers.borrow().iter().for_each(|f| f());
        self.showing.set(before);
        if let Some(t) = self.timeline() {
            t.redraw();
        }
        self.show_times();
        self.explain();
        let now = heard(&self.edit.borrow());
        if *self.mixed.borrow() != now {
            self.mix_sound(now);
        }
    }

    fn step(&self, back: bool) {
        let (from, to) = if back { (&self.undo, &self.redo) } else { (&self.redo, &self.undo) };
        let Some(edit) = from.borrow_mut().pop() else { return };
        to.borrow_mut().push(self.edit.replace(edit));
        self.sliding.set(None);
        self.changed();
    }

    fn follow_timeline(&self, what: Happened) {
        match what {
            Happened::Begin => {
                self.pause();
                self.remember();
            }
            Happened::Changed => self.show_times(),
            Happened::Done | Happened::Selected => self.changed(),
            // Goes on playing from there. While an edge is being dragged, it has stopped at the beginning.
            Happened::Seek(t) => self.go(t),
        }
    }

    fn selected_level(&self) -> Option<u32> {
        let (place, i) = self.timeline()?.piece()?;
        Some(timeline::lane(&self.edit.borrow(), place)?.0[i].level)
    }

    /// Splits the lane that is selected.
    fn split(&self) {
        let Some(line) = self.timeline() else { return };
        let (place, t) = (line.selected.get().map_or(Place::Picture, |s| s.0), self.position.get());
        let mut done = false;
        self.change(|e| done = timeline::lane_mut(e, place).is_some_and(|l| l.split(t)));
        if done {
            line.selected.set(Some((place, t)));
            self.changed();
        } else {
            self.toast("There is a cut already, or not enough room for one", None);
        }
    }

    /// Takes the selected part out, or brings it back. Of a track it only becomes silent.
    fn remove(&self) {
        let Some((place, i)) = self.timeline().and_then(|t| t.piece()) else {
            return self.toast("Select a part in the timeline first", None);
        };
        let level = if self.selected_level() == Some(0) { 100 } else { 0 };
        if place == Place::Picture && level == 0 {
            let mut left = self.edit.borrow().clone();
            left.picture.0[i].level = 0;
            if left.kept().is_empty() {
                let one = left.picture.0.len() == 1;
                return self.toast(if one { "Split the clip first, then remove a part" } else { "Something has to stay" }, None);
            }
        }
        self.change(|e| {
            if let Some(l) = timeline::lane_mut(e, place) {
                l.0[i].level = level;
            }
        });
    }

    fn trim(&self, start: bool) {
        let (t, seconds) = (self.position.get(), self.info.seconds);
        self.change(|e| {
            if start {
                timeline::set_start(e, t);
            } else {
                timeline::set_end(e, t, seconds);
            }
        });
    }

    fn zoom(&self, factor: f64) {
        if let Some(t) = self.timeline() {
            t.zoom(factor, self.position.get());
        }
    }

    fn toast(&self, text: &str, saved: Option<PathBuf>) {
        let toast = adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(6).build();
        if let Some(path) = saved {
            toast.set_button_label(Some("Show in Files"));
            let w = self.window.downgrade();
            toast.connect_button_clicked(move |_| {
                files::show(&path, w.upgrade().as_ref());
            });
        }
        self.toasts.add_toast(toast);
    }

    // Playing

    fn follow_media(&self) {
        self.picture.set_paintable(Some(&self.media));
        let me = self.clone();
        self.media.connect_error_notify(move |m| {
            if let Some(e) = m.error() {
                eprintln!("editor: {e}");
                if !me.swapping.get() {
                    me.use_stills();
                }
            }
        });
        let me = self.clone();
        self.media.connect_prepared_notify(move |m| {
            if m.is_prepared() && !m.has_video() {
                me.use_stills();
            }
        });
        let me = self.clone();
        self.media.connect_playing_notify(move |m| {
            if let Some(s) = me.sound.borrow().as_ref().filter(|_| !m.is_playing()) {
                s.pause();
            }
            me.begin_clock();
            me.show_playing(m.is_playing() || me.starting.get());
        });
        let me = Rc::downgrade(&self.0);
        self.media.connect_invalidate_contents(move |_| {
            if let Some(me) = me.upgrade() {
                let (n, since, slow) = me.pace.get();
                me.pace.set((n + 1, since, slow));
            }
        });
        let me = self.clone();
        self.media.connect_seeking_notify(move |m| {
            me.begin_clock();
            if !m.is_seeking() {
                if let Some(t) = me.next.take() {
                    m.seek((t * 1e6) as i64);
                }
            }
        });
        let me = Rc::downgrade(&self.0);
        self.picture.add_tick_callback(move |_, _| {
            let Some(me) = me.upgrade().map(Editor) else { return glib::ControlFlow::Break };
            if me.media.is_playing() && !me.media.is_seeking() {
                me.position.set(me.moment());
                me.keep_pace();
                let now = me.position.get();
                let (end, on) = {
                    let edit = me.edit.borrow();
                    // The picture may begin a little before the moment it was asked for.
                    let on = edit.skip(now + 0.06).and_then(|_| edit.skip(now));
                    (edit.kept().last().map_or(0.0, |k| k.1), on)
                };
                if now >= end || me.media.is_ended() {
                    me.media.pause();
                    me.position.set(end);
                } else if let Some(t) = on {
                    me.go(t);
                }
                me.show_times();
            }
            glib::ControlFlow::Continue
        });
    }

    fn begin_clock(&self) {
        self.clock.set((self.media.timestamp(), Instant::now()));
        let slow = self.pace.get().2;
        self.pace.set((0, None, slow));
    }

    /// Where it is while playing. The player tells only ten times a second, which looks jerky.
    fn moment(&self) -> f64 {
        let said = self.media.timestamp();
        if said != self.clock.get().0 {
            self.clock.set((said, Instant::now()));
        }
        let since = self.clock.get().1.elapsed().as_secs_f64().min(0.25);
        let (now, before) = (said as f64 / 1e6 + since, self.position.get());
        // Not back and forth, only because it was told a little late
        if (now..now + 0.15).contains(&before) { before } else { now }.min(self.info.seconds)
    }

    /// Notices when there are clearly fewer pictures than the clip has.
    fn keep_pace(&self) {
        let (pictures, since, slow) = self.pace.get();
        let Some(start) = since else { return self.pace.set((0, Some(Instant::now()), slow)) };
        let time = start.elapsed().as_secs_f64();
        if self.light.get() || time < 1.0 {
            return;
        }
        let slow = if f64::from(pictures) < self.info.fps * time * 0.8 { slow + 1 } else { 0 };
        self.pace.set((0, Some(Instant::now()), slow));
        if slow >= 2 {
            HEAVY.with_borrow_mut(|h| h.push(weight(&self.info)));
            self.lighten();
        }
    }

    /// Goes on with a copy that is easier to play, once that is made. Only for looking: the new clip is made of the original.
    fn lighten(&self) {
        if self.light.replace(true) || self.still.get() {
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            let to = listen_folder().join(format!("{}.mkv", glib::uuid_string_random()));
            let _ = std::fs::create_dir_all(listen_folder());
            me.light_file.replace(Some(to.clone()));
            for args in cut::lighter(&me.path(), &me.info, &to) {
                // The picture that is playing goes first.
                let mut all: Vec<&std::ffi::OsStr> = vec!["nice".as_ref(), "ffmpeg".as_ref()];
                all.extend(args.iter().map(|a| a.as_os_str()));
                let Ok(process) = gio::Subprocess::newv(&all, gio::SubprocessFlags::STDERR_SILENCE) else { return };
                me.lightening.replace(Some(process.clone()));
                let done = process.wait_check_future().await.is_ok();
                me.lightening.take();
                if me.closed.get() {
                    let _ = std::fs::remove_file(&to);
                    return;
                }
                if done {
                    return me.swap(&to).await;
                }
            }
            eprintln!("editor: no copy that is easier to play could be made");
        });
    }

    async fn swap(&self, file: &Path) {
        let playing = self.media.is_playing() || self.starting.get();
        self.pause();
        // The last picture stays meanwhile, instead of black.
        self.picture.set_paintable(Some(&self.media.current_image()));
        self.swapping.set(true);
        for file in [file.to_owned(), self.path()] {
            self.media.set_filename(Some(&file));
            for _ in 0..500 {
                if self.media.is_prepared() || self.media.error().is_some() || self.closed.get() {
                    break;
                }
                glib::timeout_future(Duration::from_millis(10)).await;
            }
            if self.media.is_prepared() || self.closed.get() {
                break;
            }
        }
        self.swapping.set(false);
        if self.closed.get() {
            return self.media.clear();
        }
        if !self.media.is_prepared() {
            return self.use_stills();
        }
        self.media.set_muted(!self.plain.get());
        self.go(self.position.get());
        for _ in 0..100 {
            if !self.media.is_seeking() {
                break;
            }
            glib::timeout_future(Duration::from_millis(10)).await;
        }
        self.picture.set_paintable(Some(&self.media));
        if playing {
            self.start();
        }
    }

    fn use_stills(&self) {
        if !self.still.replace(true) {
            self.play.set_sensitive(false);
            self.play.set_tooltip_text(Some("This computer can’t play the format here, but trimming works"));
            self.go(self.position.get());
        }
    }

    fn toggle(&self) {
        if self.still.get() || self.swapping.get() {
            return;
        }
        if self.media.is_playing() || self.starting.get() {
            return self.pause();
        }
        // From the beginning, unless it is somewhere inside
        let (now, kept) = (self.position.get(), self.edit.borrow().kept());
        let (Some(first), Some(last)) = (kept.first(), kept.last()) else { return };
        let skip = self.edit.borrow().skip(now);
        if now > last.1 - 0.05 {
            self.go(first.0);
        } else if let Some(t) = skip {
            self.go(t);
        }
        self.start();
    }

    fn pause(&self) {
        self.play_turn.set(self.play_turn.get() + 1);
        self.starting.set(false);
        self.media.pause();
        self.show_playing(false);
    }

    fn show_playing(&self, on: bool) {
        self.play.set_icon_name(if on { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        self.play.set_tooltip_text(Some(&shortcuts::hint(if on { "Pause" } else { "Play" }, "play")));
    }

    /// Plays from the position. With a sound of its own, both have to get there first.
    fn start(&self) {
        let turn = self.play_turn.get() + 1;
        self.play_turn.set(turn);
        let plain = self.plain.get();
        let Some(sound) = self.sound.borrow().clone() else {
            hear(&self.media, plain);
            return self.media.play();
        };
        self.media.pause();
        // Even when it isn't playing any more: one that ran to its end only plays again after this.
        sound.pause();
        self.starting.set(true);
        self.show_playing(true);
        let me = self.clone();
        glib::spawn_future_local(async move {
            let ready = |m: &gtk::MediaFile| m.is_prepared() && !m.is_seeking();
            for _ in 0..200 {
                if ready(&me.media) && ready(&sound) {
                    break;
                }
                glib::timeout_future(Duration::from_millis(10)).await;
            }
            sound.seek((me.position.get() * 1e6) as i64);
            for _ in 0..200 {
                if ready(&sound) {
                    break;
                }
                glib::timeout_future(Duration::from_millis(10)).await;
            }
            if me.play_turn.get() != turn {
                return;
            }
            me.starting.set(false);
            if me.window.is_visible() && me.position.get() < me.edit.borrow().kept().last().map_or(0.0, |k| k.1) - 0.05 {
                hear(&me.media, plain);
                hear(&sound, true);
                sound.play();
                me.media.play();
            } else {
                me.show_playing(false);
            }
        });
    }

    /// Mixes the tracks that are on, so that the preview sounds like the new clip.
    fn mix_sound(&self, on: Vec<Voice>) {
        self.stop_mixing();
        self.mixed.replace(on.clone());
        let playing = self.media.is_playing() || self.starting.get();
        // The picture's file plays its first track.
        let plain = matches!(on.as_slice(), [v] if v.index == 0 && v.is_plain());
        self.plain.set(plain);
        self.media.set_muted(!plain);
        if on.is_empty() || plain || self.still.get() {
            return;
        }
        let (me, turn) = (self.clone(), self.sound_turn.get());
        glib::spawn_future_local(async move {
            // Several switches in a row are one change.
            glib::timeout_future(Duration::from_millis(200)).await;
            if me.sound_turn.get() != turn {
                return;
            }
            let to = listen_folder().join(format!("{}-{turn}.mka", glib::uuid_string_random()));
            let done = me.mix_to(&on, &to).await;
            if me.sound_turn.get() == turn {
                match done {
                    Ok(()) => {
                        let sound = gtk::MediaFile::for_filename(&to);
                        let m = me.clone();
                        // Loads when it is asked for the first time.
                        sound.connect_error_notify(move |s| {
                            if s.error().is_some() {
                                m.first_track_only();
                            }
                        });
                        let _ = sound.is_prepared();
                        for _ in 0..200 {
                            if sound.is_prepared() || sound.error().is_some() {
                                break;
                            }
                            glib::timeout_future(Duration::from_millis(10)).await;
                        }
                        if me.sound_turn.get() == turn && sound.error().is_none() {
                            me.sound.replace(Some(sound));
                            if playing || me.media.is_playing() {
                                me.start();
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("editor: {e}");
                        me.first_track_only();
                    }
                }
            }
            if me.sound_turn.get() == turn && me.sound.borrow().is_some() {
                me.sound_file.replace(Some(to));
            } else {
                let _ = std::fs::remove_file(to);
            }
        });
    }

    fn first_track_only(&self) {
        self.sound.replace(None);
        self.plain.set(true);
        self.media.set_muted(false);
    }

    fn stop_mixing(&self) {
        self.sound_turn.set(self.sound_turn.get() + 1);
        if let Some(p) = self.mixing.take() {
            p.force_exit();
        }
        if let Some(s) = self.sound.take() {
            let_go(&s);
        }
        if let Some(file) = self.sound_file.take() {
            let _ = std::fs::remove_file(file);
        }
    }

    async fn mix_to(&self, tracks: &[Voice], to: &Path) -> Result<(), String> {
        std::fs::create_dir_all(listen_folder()).map_err(|e| e.to_string())?;
        let args = cut::listen(&self.path(), tracks, to);
        let mut all: Vec<&std::ffi::OsStr> = vec!["ffmpeg".as_ref()];
        all.extend(args.iter().map(|a| a.as_os_str()));
        let process = gio::Subprocess::newv(&all, gio::SubprocessFlags::NONE).map_err(|_| "FFmpeg is missing".to_owned())?;
        self.mixing.replace(Some(process.clone()));
        process.wait_check_future().await.map_err(|e| e.to_string())
    }

    fn go(&self, to: f64) {
        let to = to.clamp(0.0, self.info.seconds);
        self.position.set(to);
        self.show_times();
        // Not the very end, where there is no picture any more
        let to = to.min(self.info.seconds - 1.0 / self.info.fps).max(0.0);
        self.next.set(Some(to));
        let again = (self.media.is_playing() || self.starting.get()) && self.sound.borrow().is_some();
        if self.still.get() {
            self.fetch();
        } else if self.swapping.get() {
            // It goes there afterwards.
            self.next.set(None);
        } else if !self.media.is_seeking() {
            self.next.set(None);
            self.media.seek((to * 1e6) as i64);
        }
        if again {
            self.start();
        }
    }

    fn fetch(&self) {
        if self.fetching.replace(true) {
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            while let Some(t) = me.next.take() {
                let (path, hdr) = (me.path(), me.info.hdr);
                let height = if me.view.is_whole() { 720 } else { me.info.height.clamp(720, 2160) & !1 };
                let data = gio::spawn_blocking(move || clips::frame(&path, t, height, hdr)).await;
                if let Some(texture) = data.ok().and_then(Result::ok).and_then(|d| gdk::Texture::from_bytes(&glib::Bytes::from_owned(d)).ok()) {
                    me.picture.set_paintable(Some(&texture));
                }
            }
            me.fetching.set(false);
        });
    }

    fn keys(&self) {
        let keys = gtk::EventControllerKey::new();
        let me = self.clone();
        keys.connect_key_pressed(move |controller, _, _, _| {
            let event = controller.current_event().and_then(|e| e.downcast::<gdk::KeyEvent>().ok());
            let Some(what) = event.and_then(|e| shortcuts::in_editor(&e)).filter(|_| me.window.visible_dialog().is_none()) else {
                return glib::Propagation::Proceed;
            };
            let now = me.position.get();
            match what {
                "play" => me.toggle(),
                "back" => me.go(now - 1.0),
                "forward" => me.go(now + 1.0),
                "frame-back" => me.go(now - 1.0 / me.info.fps),
                "frame-forward" => me.go(now + 1.0 / me.info.fps),
                "start" => me.trim(true),
                "end" => me.trim(false),
                "split" => me.split(),
                "remove" => me.remove(),
                "undo" => me.step(true),
                "redo" => me.step(false),
                "zoom-in" => me.zoom(1.0 / 1.5),
                "zoom-out" => me.zoom(1.5),
                "picture-in" => me.view.zoom(1.25),
                "picture-out" => me.view.zoom(1.0 / 1.25),
                "picture-whole" => me.view.show_all(),
                "export" if !me.saving.get() && me.save.is_sensitive() => me.save(),
                _ => {}
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
    }

    fn show_times(&self) {
        self.time.set_label(&format!("{} / {}", tenths(self.position.get()), tenths(self.info.seconds)));
        let (parts, length) = {
            let edit = self.edit.borrow();
            (edit.kept().len(), edit.length())
        };
        self.keeping.set_label(&match parts {
            1 => format!("New clip: {}", tenths(length)),
            n => format!("New clip: {} from {n} parts", tenths(length)),
        });
        if let Some(t) = self.timeline() {
            t.show_position(self.position.get());
        }
    }

    // The options at the side

    /// The volume of the part of a track that is selected
    fn selected_part(&self) -> adw::PreferencesGroup {
        let group = group("Selected Part");
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 200.0, 5.0);
        scale.set_width_request(150);
        scale.set_valign(gtk::Align::Center);
        scale.add_mark(100.0, gtk::PositionType::Bottom, None);
        scale.update_property(&[gtk::accessible::Property::Label("Volume of This Part")]);
        let volume = row("Volume", "", &scale);
        group.add(&volume);
        let me = self.clone();
        scale.connect_value_changed(move |s| {
            let level = s.value().round() as u32;
            if let Some((place @ Place::Sound(n), i)) = me.timeline().and_then(|t| t.piece()) {
                me.slide("part", n * 1000 + i, |e| {
                    if let Some(l) = timeline::lane_mut(e, place) {
                        l.0[i].level = level;
                    }
                });
            }
        });
        let (me, g) = (self.clone(), group.clone());
        self.watch(move || {
            let part = me.timeline().and_then(|t| t.piece());
            let found = match part {
                Some((Place::Sound(n), i)) => me.edit.borrow().tracks.get(n).map(|t| (t.name.clone(), t.lane.0[i], t.lane.0.len())),
                _ => None,
            };
            // With one part only, it is the volume of the track.
            g.set_visible(found.as_ref().is_some_and(|f| f.2 > 1));
            if let Some((name, piece, _)) = found {
                g.set_description(Some(&format!("{}, {} to {}", glib::markup_escape_text(&name), tenths(piece.from), tenths(piece.to))));
                volume.set_subtitle(&format!("{} %", piece.level));
                scale.set_value(piece.level.into());
            }
        });
        group
    }

    fn sounds(&self) -> gtk::Box {
        let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        let list = group("Audio Tracks");
        all.append(&list);
        if self.info.audio.is_empty() {
            list.add(&adw::ActionRow::builder().title("No Sound").subtitle("This clip has only a picture").build());
            return all;
        }
        let me = self.clone();
        let tracks = Tracks::new(&list, false, move |asked| match asked {
            Asked::Switch(i, on) => me.change(|e| e.tracks[i].on = on),
            Asked::Rename(i, name) => me.change(|e| e.tracks[i].name = name),
            Asked::Volume(i, volume) => me.slide("track", i, |e| e.tracks[i].volume = volume),
            Asked::Move(from, to) => {
                // The lanes move as well, and with them what is selected.
                if let Some(t) = me.timeline() {
                    t.selected.set(None);
                }
                me.change(|e| {
                    let track = e.tracks.remove(from);
                    e.tracks.insert(to, track);
                });
            }
            Asked::Remove(_) | Asked::Apps(_) => {}
        });
        let more = group("");
        let mix = adw::SwitchRow::builder().title("Mix Into One Track").subtitle("Most places only play the first one").build();
        more.add(&mix);
        more.set_visible(self.info.audio.len() > 1);
        all.append(&more);
        let me = self.clone();
        mix.connect_active_notify(move |m| {
            let on = m.is_active();
            me.change(|e| e.mix = on);
        });
        let me = self.clone();
        self.watch(move || {
            let edit = me.edit.borrow().clone();
            let several = edit.tracks.iter().filter(|t| t.on).count() > 1;
            // For a limited size they are mixed anyway.
            mix.set_sensitive(several && me.export.borrow().size == 0);
            mix.set_active(edit.mix);
            let mut number = 0;
            let items = edit.tracks.iter().map(|t| {
                number += u32::from(t.on);
                let codec = me.info.audio[t.index].codec.to_uppercase();
                let codec = codec.replace("PCM_S24LE", "PCM 24-bit").replace("PCM_S16LE", "PCM 16-bit").replace("AC3", "AC-3").replace("OPUS", "Opus");
                let about = if t.on && !(several && edit.mix) { format!("Track {number} · {codec}") } else { codec };
                Item { name: t.name.clone(), about, on: t.on, volume: Some(t.volume), apps: false }
            });
            tracks.show(items.collect());
        });
        all
    }

    fn cropping(&self) -> (adw::PreferencesGroup, gtk::DrawingArea) {
        let group = group("Picture");
        let names: Vec<&str> = std::iter::once("Whole Picture").chain(SHAPES.iter().map(|s| s.0)).collect();
        let shapes = adw::ComboRow::builder().title("Crop").model(&gtk::StringList::new(&names)).build();
        group.add(&shapes);
        let shape: Rc<Cell<Option<(u32, u32)>>> = Rc::default();
        let me = Rc::downgrade(&self.0);
        let area = crop::overlay(&self.info, self.edit.clone(), self.view.placed(), shape.clone(), move |after| {
            let Some(me) = me.upgrade().map(Editor) else { return };
            if after {
                me.changed();
            } else {
                me.remember();
            }
        });
        let me = self.clone();
        let chosen = Rc::new(Cell::new(0));
        let (s, c) = (shape.clone(), chosen.clone());
        shapes.connect_selected_notify(move |r| {
            if me.showing.get() {
                return;
            }
            let i = r.selected() as usize;
            c.set(i);
            s.set(i.checked_sub(1).and_then(|i| SHAPES[i].1));
            let new = match (i, s.get()) {
                (0, _) => None,
                (_, Some((a, b))) => Some(Crop::with_shape(&me.info, a, b)),
                // Smaller than everything, so that there is something to hold on to
                _ => Some(me.edit.borrow().crop.unwrap_or_else(|| {
                    let (w, h) = (me.info.width, me.info.height);
                    Crop { x: w / 20 * 2, y: h / 20 * 2, width: (w / 10 * 8) & !1, height: (h / 10 * 8) & !1 }
                })),
            };
            me.change(|e| e.crop = new);
            // Or the frame may be somewhere outside.
            me.view.show_all();
        });
        let (me, a) = (self.clone(), area.clone());
        self.watch(move || {
            let crop = me.edit.borrow().crop;
            // Undoing may bring back one with other proportions.
            let fits = |i: usize| match (crop, i.checked_sub(1).map(|i| SHAPES[i].1)) {
                (None, shape) => shape.is_none(),
                (Some(_), None) => false,
                (Some(_), Some(None)) => true,
                (Some(c), Some(Some((a, b)))) => (f64::from(c.width) / f64::from(c.height) * f64::from(b) / f64::from(a) - 1.0).abs() < 0.05,
            };
            if !fits(chosen.get()) {
                // Free last, as everything fits that.
                let other = [0].into_iter().chain(2..=SHAPES.len()).find(|i| fits(*i)).unwrap_or(1);
                chosen.set(other);
                shape.set(other.checked_sub(1).and_then(|i| SHAPES[i].1));
            }
            shapes.set_selected(chosen.get() as u32);
            let (w, h) = crop.map_or((me.info.width, me.info.height), |c| (c.width, c.height));
            shapes.set_subtitle(&format!("{w} × {h} pixels"));
            a.set_visible(crop.is_some());
            a.queue_draw();
        });
        (group, area)
    }

    /// The preset, everything it consists of, and presets of one's own
    fn export_as(&self) -> adw::PreferencesGroup {
        let group = group("New Clip");
        let preset = adw::ComboRow::builder().title("Preset").build();
        let options = adw::ExpanderRow::builder().title("Options").build();
        let me = self.clone();
        let choice = Choice::new(&[(false, "Fast"), (true, "Exact")], move |exact| {
            me.exact.set(exact);
            me.explain();
        });
        choice.widget.update_property(&[gtk::accessible::Property::Label("How to cut")]);
        choice.set(false);
        let how = row("Cut", "", &choice.widget);
        group.add(&preset);
        group.add(&options);
        group.add(&how);

        let size = adw::SpinRow::builder().title("Size at Most").adjustment(&gtk::Adjustment::new(0.0, 0.0, 100_000.0, 1.0, 10.0, 0.0)).build();
        size.connect_output(|r| {
            let mb = r.value() as u32;
            r.set_text(&if mb == 0 { "Any".into() } else { format!("{mb} MB") });
            true
        });
        size.connect_input(|r| {
            let text = r.text();
            let number: String = text.trim().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            Some(Ok(number.parse().unwrap_or(0.0)))
        });
        options.add_row(&size);
        let me = self.clone();
        size.connect_value_notify(move |r| {
            let mb = r.value() as u32;
            me.export(|e| e.size = mb);
        });
        // A row for each of the others: shows it, and changes it
        type Show = Box<dyn Fn(&Export)>;
        let mut shows: Vec<Show> = Vec::new();
        fn add<T: Copy + PartialEq + 'static>(
            me: &Editor,
            to: &adw::ExpanderRow,
            title: &str,
            all: &'static [(T, &'static str)],
            get: fn(&Export) -> T,
            set: fn(&mut Export, T),
        ) -> (adw::ComboRow, Show) {
            let names: Vec<&str> = all.iter().map(|a| a.1).collect();
            let row = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&names)).build();
            to.add_row(&row);
            let me = me.clone();
            row.connect_selected_notify(move |r| {
                if let Some((v, _)) = all.get(r.selected() as usize) {
                    me.export(|e| set(e, *v));
                }
            });
            let r = row.clone();
            (row, Box::new(move |e| r.set_selected(all.iter().position(|a| a.0 == get(e)).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32))))
        }
        let (video, show) = add(self, &options, "Video", &export::VIDEOS, |e| e.video, |e, v| e.video = v);
        shows.push(show);
        shows.push(add(self, &options, "Audio", &export::AUDIOS, |e| e.audio, |e, v| e.audio = v).1);
        let (detail, show) = add(self, &options, "Quality", &export::DETAILS, |e| e.detail, |e, v| e.detail = v);
        shows.push(show);
        shows.push(add(self, &options, "Resolution", &export::HEIGHTS, |e| e.height, |e, v| e.height = v).1);
        shows.push(add(self, &options, "Frame Rate", &export::RATES, |e| e.fps, |e, v| e.fps = v).1);
        shows.push(add(self, &options, "File Type", &export::FILES, |e| e.file, |e, v| e.file = v).1);

        let keep = gtk::Button::builder().label("Save as Preset…").build();
        let remove = gtk::Button::builder().label("Delete Preset").build();
        let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::End).margin_top(9).build();
        buttons.append(&remove);
        buttons.append(&keep);
        group.add(&buttons);
        let me = self.clone();
        keep.connect_clicked(move |_| me.keep_preset());
        let me = self.clone();
        remove.connect_clicked(move |_| {
            let name = me.export.borrow().name.clone();
            me.app.change(|s| s.exports.retain(|e| e.name != name));
            me.export.borrow_mut().name.clear();
            me.toast(&format!("The preset “{name}” is deleted"), None);
            me.changed();
        });

        let me = self.clone();
        preset.connect_selected_notify(move |r| {
            if me.showing.get() {
                return;
            }
            if let Some(p) = me.presets().get(r.selected() as usize) {
                *me.export.borrow_mut() = p.clone();
                me.app.change(|s| s.export = p.name.clone());
                me.changed();
            }
        });
        let me = self.clone();
        let named: RefCell<Vec<String>> = RefCell::default();
        self.watch(move || {
            let export = me.export.borrow().clone();
            let presets = me.presets();
            // The one that was chosen, unless something else was changed since
            let fits = |p: &&Export| p.does_the_same(&export);
            let found = presets.iter().position(|p| p.name == export.name && fits(&p)).or_else(|| presets.iter().position(|p| fits(&p)));
            let mut names: Vec<String> = presets.iter().map(|p| p.name.clone()).collect();
            if found.is_none() {
                names.push("Custom".into());
            }
            if *named.borrow() != names {
                preset.set_model(Some(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())));
                named.replace(names);
            }
            preset.set_selected(found.unwrap_or(presets.len()) as u32);
            options.set_subtitle(&glib::markup_escape_text(&export.summary()));
            size.set_value(export.size.into());
            shows.iter().for_each(|f| f(&export));
            // With a limit, that decides.
            detail.set_sensitive(export.size == 0);
            detail.set_subtitle(if export.size == 0 { "" } else { "As good as the size allows" });
            let missing = me.works.borrow().as_ref().is_some_and(|w| !export.codecs(&me.info).iter().any(|c| w.contains(c)));
            video.set_subtitle(if missing && export.video != Video::Same { "Not possible on this computer" } else { "" });
            let own = found.is_some_and(|i| i >= export::presets().len());
            keep.set_visible(found.is_none());
            remove.set_visible(own);
            buttons.set_visible(found.is_none() || own);
            let copy = me.edit.borrow().cut(false, &export).copies(&me.info);
            how.set_sensitive(copy);
            how.set_subtitle(if copy { "" } else { "Exact, because of the changes" });
        });
        // Which formats this computer can make
        let me = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(works) = gio::spawn_blocking(export::available).await {
                me.works.replace(Some(works));
                me.changed();
            }
        });
        group
    }

    /// The presets that are always there, and then one's own
    fn presets(&self) -> Vec<Export> {
        presets(&self.app)
    }

    /// Changes something about the new file.
    fn export(&self, f: impl FnOnce(&mut Export)) {
        if self.showing.get() {
            return;
        }
        f(&mut self.export.borrow_mut());
        self.changed();
    }

    fn keep_preset(&self) {
        // To change one of one's own, it gets the same name again.
        let own = |name: &str| self.app.settings().exports.iter().any(|e| e.name == name);
        let name = Some(self.export.borrow().name.clone()).filter(|n| own(n)).unwrap_or_default();
        let me = self.clone();
        ask_name(&self.window, "Save as Preset", "Save", &name, move |name| {
            if export::presets().iter().any(|p| p.name == name) {
                return me.toast("That name belongs to a preset that is always there", None);
            }
            let new = Export { name: name.clone(), ..me.export.borrow().clone() }.checked();
            *me.export.borrow_mut() = new.clone();
            me.app.change(|s| {
                s.export = new.name.clone();
                match s.exports.iter_mut().find(|e| e.name == new.name) {
                    Some(e) => *e = new,
                    None => s.exports.push(new),
                }
            });
            me.changed();
        });
    }

    /// The new clip as it is now. `exact` only matters where there is a choice.
    fn wanted(&self) -> Cut {
        self.edit.borrow().cut(self.exact.get(), &self.export.borrow())
    }

    /// Says what saving will do.
    fn explain(&self) {
        self.turn.set(self.turn.get() + 1);
        let cut = self.wanted();
        let start = cut.parts.first().map_or(0.0, |p| p.0);
        let about = self.about(&cut);
        self.save.set_sensitive(about.is_ok() || self.saving.get());
        match about {
            Ok(None) => {}
            Ok(Some(text)) => return self.note.set_label(&text),
            Err(e) => return self.note.set_label(&format!("{e}.")),
        }
        let fast = if cut.mix && cut.tracks.len() > 1 {
            "Done at once. The picture stays as it is, and the tracks are mixed into one."
        } else {
            "Done at once, without any loss of quality."
        };
        if start <= 0.0 {
            return self.note.set_label(fast);
        }
        let (me, turn, at) = (self.clone(), self.turn.get(), start);
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(250)).await;
            if me.turn.get() != turn {
                return;
            }
            let (path, info) = (me.path(), me.info.clone());
            if let Ok(Ok(key)) = gio::spawn_blocking(move || cut::key_frame(&path, &info, at)).await {
                if me.turn.get() == turn {
                    let early = at - key;
                    me.note.set_label(&if early < 0.05 { fast.into() } else { format!("{fast} Starts {early:.1} s earlier, at {}.", tenths(key)) });
                }
            }
        });
    }

    /// What the new clip will be like. None: the same as the old one, only shorter
    fn about(&self, cut: &Cut) -> Result<Option<String>, String> {
        let info = &self.info;
        let file = cut.extension(info, &self.path())?.to_uppercase();
        if cut.copies(info) {
            return Ok(None);
        }
        let codecs = cut.export.codecs(info);
        // The first one that works, or that fits: that is how saving does it too.
        let can: Vec<_> = codecs.iter().copied().filter(|c| *c == "vp9" || self.works.borrow().as_ref().is_none_or(|w| w.contains(c))).collect();
        let Some(mut codec) = can.first().copied() else {
            return Err(format!("This computer can’t make {}. FFmpeg has no encoder for it here", export::label(codecs[0])));
        };
        let (width, height, fps) = if cut.limit.is_some() {
            let fits = can.iter().find_map(|c| cut.fit(info, c, 1.0).ok().map(|f| (*c, f)));
            let (c, f) = fits.map_or_else(|| cut.fit(info, codec, 1.0).map(|f| (codec, f)), Ok)?;
            codec = c;
            (f.width, f.height, f.fps)
        } else {
            cut.picture(info)
        };
        let sound = match cut.tracks.first().and_then(|t| info.audio.get(t.index)) {
            Some(a) => format!(" and {}", export::label(cut.export.sound(a, cut.limit.is_some()).0)),
            None => String::new(),
        };
        let mixed = if cut.limit.is_some() && cut.tracks.len() > 1 { ", with the tracks mixed into one" } else { "" };
        let (most_w, most_h, most_fps) = cut.picture(info);
        let less = cut.limit.is_some() && (width.min(height) < most_w.min(most_h).min(1080) || fps < most_fps.min(60.0));
        let hint = if less { " Keeping less makes it sharper." } else { " This takes a while." };
        Ok(Some(format!("{file} with {}{sound}, {width} × {height} pixels at {fps:.0} fps{mixed}.{hint}", export::label(codec))))
    }

    fn path(&self) -> PathBuf {
        self.path.borrow().clone()
    }

    /// The name of the clip at the top of the window. A click changes it.
    fn title(&self) -> gtk::Stack {
        let label = gtk::Label::builder().label(title(&self.path())).css_classes(["title"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let pencil = gtk::Image::builder().icon_name("document-edit-symbolic").css_classes(["dim-label"]).pixel_size(12).build();
        let inside = gtk::Box::builder().spacing(6).build();
        inside.append(&label);
        inside.append(&pencil);
        self.name.set_child(Some(&inside));
        let entry = gtk::Entry::builder().max_length(100).width_chars(32).valign(gtk::Align::Center).build();
        entry.update_property(&[gtk::accessible::Property::Label("Name of the Clip")]);
        let stack = gtk::Stack::builder().hhomogeneous(false).valign(gtk::Align::Center).build();
        stack.add_named(&self.name, Some("name"));
        stack.add_named(&entry, Some("entry"));

        let (me, s, e) = (self.clone(), stack.clone(), entry.clone());
        self.name.connect_clicked(move |_| {
            e.set_text(&title(&me.path()));
            s.set_visible_child_name("entry");
            e.grab_focus();
        });
        // Enter and clicking somewhere else keep the new name, Escape doesn't.
        let (me, s, l) = (self.clone(), stack.clone(), label);
        let done = Rc::new(move |new: Option<String>| {
            if s.visible_child_name().as_deref() != Some("entry") {
                return;
            }
            s.set_visible_child_name("name");
            // Not on the name, where the space bar would start all over instead of playing
            gtk::prelude::GtkWindowExt::set_focus(&me.window, None::<&gtk::Widget>);
            let new = new.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty() && *n != title(&me.path()));
            if let Some(new) = new {
                me.rename(&new);
                l.set_label(&title(&me.path()));
            }
        });
        let d = done.clone();
        entry.connect_activate(move |e| d(Some(e.text().into())));
        let keys = gtk::EventControllerKey::new();
        let d = done.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            d(None);
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
        // Most of the window doesn't take the focus when it is clicked.
        let press = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        let (d, e, window) = (done.clone(), entry.downgrade(), self.window.downgrade());
        press.connect_pressed(move |_, _, x, y| {
            let (Some(e), Some(w)) = (e.upgrade(), window.upgrade()) else { return };
            if e.is_mapped() && !w.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|p| p == e || p.is_ancestor(&e)) {
                d(Some(e.text().into()));
            }
        });
        self.window.add_controller(press);
        let focus = gtk::EventControllerFocus::new();
        let e = entry.downgrade();
        focus.connect_leave(move |_| {
            // Another window in front is no reason.
            if let Some(e) = e.upgrade().filter(|e| e.root().and_downcast::<gtk::Window>().is_some_and(|w| w.is_active())) {
                done(Some(e.text().into()));
            }
        });
        entry.add_controller(focus);
        stack
    }

    fn rename(&self, name: &str) {
        match clips::rename(&self.path(), name) {
            Ok(new) => {
                self.window.set_title(Some(&title(&new)));
                if let Some(t) = self.timeline() {
                    t.moved(new.clone());
                }
                self.path.replace(new);
                (self.saved)();
            }
            Err(e) => self.toast(&format!("The clip could not be renamed: {e}"), None),
        }
    }

    fn cancel(&self) {
        self.cancelled.set(true);
        if let Some(p) = self.process.borrow().as_ref() {
            p.force_exit();
        }
    }

    fn save(&self) {
        self.pause();
        self.saving.set(true);
        self.name.set_sensitive(false);
        self.cancelled.set(false);
        self.save.set_label("Cancel");
        self.save.remove_css_class("suggested-action");
        self.progress.set_fraction(0.0);
        self.progress.set_visible(true);
        let me = self.clone();
        glib::spawn_future_local(async move {
            let result = me.cut().await;
            me.saving.set(false);
            me.name.set_sensitive(true);
            me.process.replace(None);
            me.save.set_label("Save as New Clip");
            me.save.add_css_class("suggested-action");
            me.progress.set_visible(false);
            match result {
                Ok(path) => {
                    me.toast(&format!("Saved “{}”", title(&path)), Some(path));
                    (me.saved)();
                }
                Err(_) if me.cancelled.get() => me.toast("Cancelled", None),
                Err(e) => me.toast(&format!("The clip could not be saved: {e}"), None),
            }
        });
    }

    async fn cut(&self) -> Result<PathBuf, String> {
        let mut cut = self.wanted();
        let copied = cut.copies(&self.info);
        if let Some(first) = cut.parts.first_mut().filter(|_| copied) {
            let (path, info, at) = (self.path(), self.info.clone(), first.0);
            first.0 = gio::spawn_blocking(move || cut::key_frame(&path, &info, at)).await.map_err(|_| "stopped")??;
        }
        std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        let path = self.path();
        let (to, hidden) = clips::cut_names(&path, &self.folder, &cut.extension(&self.info, &path)?);
        let mut result = Err(String::new());
        // The size of a small one only shows at the end. If it is too large, the next try aims lower.
        let mut room = 1.0;
        for _ in 0..4 {
            let ways = match cut.ways(&path, &self.info, &hidden, room) {
                Ok(w) => w,
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            for way in ways {
                result = self.ffmpeg(&way, cut.length()).await;
                if result.is_ok() || self.cancelled.get() {
                    break;
                }
            }
            let size = std::fs::metadata(&hidden).map_or(0, |m| m.len());
            let Some(less) = cut.less(room, size).filter(|_| result.is_ok()) else { break };
            room = less;
            result = Err("It stayed larger than that. Keep less of it".into());
        }
        let result = result.and_then(|()| std::fs::rename(&hidden, &to).map_err(|e| e.to_string()));
        if result.is_err() {
            let _ = std::fs::remove_file(&hidden);
        }
        result.map(|()| to)
    }

    async fn ffmpeg(&self, args: &[std::ffi::OsString], seconds: f64) -> Result<(), String> {
        if self.cancelled.get() {
            return Err("cancelled".into());
        }
        let mut all: Vec<&std::ffi::OsStr> = vec!["ffmpeg".as_ref()];
        all.extend(args.iter().map(|a| a.as_os_str()));
        let launcher = gio::SubprocessLauncher::new(gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE);
        // One of the encoders talks a lot, and it isn't about errors.
        launcher.setenv("SVT_LOG", "1", true);
        let process = launcher.spawn(&all).map_err(|_| "FFmpeg is missing".to_owned())?;
        self.process.replace(Some(process.clone()));
        let lines = gio::DataInputStream::new(&process.stdout_pipe().expect("asked for"));
        let mut why = String::from("FFmpeg failed");
        while let Ok(line) = lines.read_line_utf8_future(glib::Priority::DEFAULT).await {
            let Some(line) = line else { break };
            if let Some(t) = clips::progress(&line) {
                self.progress.set_fraction((t / seconds).clamp(0.0, 1.0));
            } else if !line.split_once('=').is_some_and(|(k, _)| k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
                && !line.is_empty()
            {
                eprintln!("editor: {line}");
                why = line.into();
            }
        }
        process.wait_check_future().await.map_err(|_| why)
    }
}
