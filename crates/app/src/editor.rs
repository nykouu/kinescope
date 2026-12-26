//! Plays a clip and saves a part of it as a new one. The original is never changed.

use crate::app::App;
use crate::gallery_page::clock;
use crate::tracks::{Edit, Item, Tracks};
use crate::widgets::Choice;
use adw::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use kinescope_core::clips::{self, Cut, Info};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// The width of the handles at both ends of the timeline
const HANDLE: f64 = 14.0;
const FRAMES: usize = 10;
/// The shortest part that can be kept, in seconds
const SHORTEST: f64 = 0.5;

struct Track {
    /// Where it is in the file
    index: usize,
    name: String,
    on: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Start,
    End,
    Position,
}

struct State {
    window: adw::Window,
    toasts: adw::ToastOverlay,
    path: PathBuf,
    /// Where the new clip goes
    folder: PathBuf,
    info: Info,
    media: gtk::MediaFile,
    picture: gtk::Picture,
    /// This computer can't play the format, so single pictures are shown.
    still: Cell<bool>,
    fetching: Cell<bool>,
    /// Where to go once the jump that is under way is over
    next: Cell<Option<f64>>,
    position: Cell<f64>,
    start: Cell<f64>,
    end: Cell<f64>,
    exact: Cell<bool>,
    mix: Cell<bool>,
    /// The most the file may have, in megabytes
    limit: Cell<Option<u64>>,
    tracks: RefCell<Vec<Track>>,
    /// Plays next to the silent picture, unless that has the right sound by itself.
    sound: RefCell<Option<gtk::MediaFile>>,
    sound_file: RefCell<Option<PathBuf>>,
    mixing: RefCell<Option<gio::Subprocess>>,
    /// Counts changes of the tracks, and starts of playing
    sound_turn: Cell<u32>,
    play_turn: Cell<u32>,
    strip: gtk::DrawingArea,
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
    let title = path.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ");
    let toasts = adw::ToastOverlay::new();
    let bar = adw::ToolbarView::new();
    bar.add_top_bar(&adw::HeaderBar::new());
    let window = adw::Window::builder().title(title).default_width(1060).default_height(700).width_request(360).height_request(400).content(&toasts).build();
    window.set_application(app.window.application().as_ref());
    toasts.set_child(Some(&bar));
    window.present();
    let path = path.to_owned();
    let folder = clips::cut_folder(&app.settings(), &path);
    glib::spawn_future_local(async move {
        let p = path.clone();
        match gio::spawn_blocking(move || clips::info(&p)).await.unwrap_or_else(|_| Err("It could not be read".into())) {
            Ok(info) => bar.set_content(Some(&Editor::build(window, toasts, (path, folder), info, Box::new(saved)))),
            Err(e) => bar.set_content(Some(&adw::StatusPage::builder().title("This Clip Can’t Be Opened").description(glib::markup_escape_text(&e)).build())),
        }
    });
}

/// For the sound of clips that are being looked at
fn listen_folder() -> PathBuf {
    kinescope_core::settings::cache_dir().with_file_name("listen")
}

/// Removes what a crash may have left.
pub fn tidy() {
    let _ = std::fs::remove_dir_all(listen_folder());
}

fn tenths(t: f64) -> String {
    // Rounded down like the clock, but 2.3 may be a little less than that.
    let t = t + 0.0005;
    format!("{}.{}", clock(t), (t * 10.0) as u64 % 10)
}

impl Editor {
    fn build(window: adw::Window, toasts: adw::ToastOverlay, (path, folder): (PathBuf, PathBuf), info: Info, saved: Box<dyn Fn()>) -> gtk::Widget {
        let tracks = info.audio.iter().enumerate();
        let tracks = tracks.map(|(i, a)| Track { index: i, name: if a.name.is_empty() { format!("Track {}", i + 1) } else { a.name.clone() }, on: true });
        let button = |icon: &str, name: &str| gtk::Button::builder().icon_name(icon).tooltip_text(name).css_classes(["flat"]).build();
        let e = Editor(Rc::new(State {
            tracks: RefCell::new(tracks.collect()),
            media: gtk::MediaFile::for_filename(&path),
            picture: gtk::Picture::builder().vexpand(true).hexpand(true).css_classes(["k-video"]).build(),
            still: Cell::default(),
            fetching: Cell::default(),
            next: Cell::default(),
            position: Cell::default(),
            start: Cell::default(),
            end: Cell::new(info.seconds),
            exact: Cell::default(),
            mix: Cell::default(),
            limit: Cell::default(),
            sound: RefCell::default(),
            sound_file: RefCell::default(),
            mixing: RefCell::default(),
            sound_turn: Cell::default(),
            play_turn: Cell::default(),
            strip: gtk::DrawingArea::builder().css_classes(["k-timeline"]).content_height(60).hexpand(true).build(),
            play: button("media-playback-start-symbolic", "Play (Space)"),
            time: gtk::Label::builder().css_classes(["numeric"]).build(),
            keeping: gtk::Label::builder().css_classes(["numeric", "dim-label"]).build(),
            note: gtk::Label::builder().css_classes(["caption", "dim-label"]).wrap(true).xalign(0.0).build(),
            turn: Cell::default(),
            save: gtk::Button::builder().label("Save as New Clip").css_classes(["suggested-action", "pill"]).build(),
            progress: gtk::ProgressBar::builder().visible(false).build(),
            process: RefCell::default(),
            saving: Cell::default(),
            cancelled: Cell::default(),
            window,
            toasts,
            path,
            folder,
            info,
            saved,
        }));
        e.follow_media();
        e.keys();

        let left = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        left.append(&gtk::Frame::builder().child(&e.picture).css_classes(["k-frame"]).overflow(gtk::Overflow::Hidden).build());
        let line = gtk::Box::builder().spacing(6).build();
        line.append(&e.play);
        line.append(&e.time);
        line.append(&gtk::Box::builder().hexpand(true).build());
        let (from, to) = (button("go-first-symbolic", "Start Here (I)"), button("go-last-symbolic", "End Here (O)"));
        line.append(&from);
        line.append(&to);
        left.append(&line);
        left.append(&e.timeline());
        left.append(&e.keeping);
        let me = e.clone();
        e.play.connect_clicked(move |_| me.toggle());
        let me = e.clone();
        from.connect_clicked(move |_| me.set_start(me.position.get()));
        let me = e.clone();
        to.connect_clicked(move |_| me.set_end(me.position.get()));

        let right = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).build();
        right.append(&e.sound());
        right.append(&e.accuracy());
        let me = e.clone();
        e.save.connect_clicked(move |_| if me.saving.get() { me.cancel() } else { me.export() });
        let bottom = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        bottom.append(&e.progress);
        bottom.append(&e.save);
        right.append(&bottom);
        let side = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .min_content_height(180)
            .width_request(330)
            .child(&adw::Bin::builder().child(&right).margin_start(3).margin_end(12).margin_bottom(12).margin_top(3).build())
            .build();

        let all = gtk::Box::builder().spacing(18).margin_start(18).margin_end(6).margin_bottom(18).margin_top(6).build();
        all.append(&left);
        all.append(&side);
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 760.0, adw::LengthUnit::Sp));
        narrow.add_setter(&all, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
        e.window.add_breakpoint(narrow);

        let me = e.clone();
        e.window.connect_close_request(move |_| {
            if me.saving.get() {
                me.toast("Wait until the clip is saved, or cancel it", None);
                return glib::Propagation::Stop;
            }
            me.media.pause();
            me.media.clear();
            me.stop_mixing();
            glib::Propagation::Proceed
        });
        e.show_times();
        all.upcast()
    }

    fn toast(&self, text: &str, saved: Option<PathBuf>) {
        let toast = adw::Toast::builder().title(glib::markup_escape_text(text)).timeout(6).build();
        if let Some(path) = saved {
            toast.set_button_label(Some("Show in Files"));
            let w = self.window.downgrade();
            toast.connect_button_clicked(move |_| {
                gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).open_containing_folder(w.upgrade().as_ref(), gio::Cancellable::NONE, |_| {});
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
                me.use_stills();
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
            me.play.set_icon_name(if m.is_playing() { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
            me.play.set_tooltip_text(Some(if m.is_playing() { "Pause (Space)" } else { "Play (Space)" }));
        });
        let me = self.clone();
        self.media.connect_seeking_notify(move |m| {
            if !m.is_seeking() {
                if let Some(t) = me.next.take() {
                    m.seek((t * 1e6) as i64);
                }
            }
        });
        let me = Rc::downgrade(&self.0);
        self.strip.add_tick_callback(move |_, _| {
            let Some(me) = me.upgrade().map(Editor) else { return glib::ControlFlow::Break };
            if me.media.is_playing() && !me.media.is_seeking() {
                me.position.set((me.media.timestamp() as f64 / 1e6).min(me.info.seconds));
                if me.position.get() >= me.end.get() || me.media.is_ended() {
                    me.media.pause();
                    me.position.set(me.end.get());
                }
                me.show_times();
            }
            glib::ControlFlow::Continue
        });
    }

    fn use_stills(&self) {
        if !self.still.replace(true) {
            self.play.set_sensitive(false);
            self.play.set_tooltip_text(Some("This computer can’t play the format here, but trimming works"));
            self.go(self.position.get());
        }
    }

    fn toggle(&self) {
        if self.still.get() {
            return;
        }
        if self.media.is_playing() {
            return self.media.pause();
        }
        // From the beginning of the part, unless it is somewhere inside
        if self.position.get() < self.start.get() || self.position.get() > self.end.get() - 0.05 {
            self.go(self.start.get());
        }
        self.start();
    }

    /// Plays from the position. With a sound of its own, both have to get there first.
    fn start(&self) {
        let turn = self.play_turn.get() + 1;
        self.play_turn.set(turn);
        let Some(sound) = self.sound.borrow().clone() else { return self.media.play() };
        self.media.pause();
        // Even when it isn't playing any more: one that ran to its end only plays again after this.
        sound.pause();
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
            if me.play_turn.get() == turn && me.window.is_visible() && me.position.get() < me.end.get() - 0.05 {
                sound.play();
                me.media.play();
            }
        });
    }

    /// Mixes the tracks that are on, so that the preview sounds like the new clip.
    fn mix_sound(&self) {
        self.stop_mixing();
        let mut on: Vec<usize> = self.tracks.borrow().iter().filter(|t| t.on).map(|t| t.index).collect();
        on.sort_unstable();
        let playing = self.media.is_playing();
        // The picture's file plays its first track.
        self.media.set_muted(on != [0]);
        if on.is_empty() || on == [0] || self.still.get() {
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
        self.media.set_muted(false);
    }

    fn stop_mixing(&self) {
        self.sound_turn.set(self.sound_turn.get() + 1);
        if let Some(p) = self.mixing.take() {
            p.force_exit();
        }
        if let Some(s) = self.sound.take() {
            s.pause();
            s.clear();
        }
        if let Some(file) = self.sound_file.take() {
            let _ = std::fs::remove_file(file);
        }
    }

    async fn mix_to(&self, tracks: &[usize], to: &Path) -> Result<(), String> {
        std::fs::create_dir_all(listen_folder()).map_err(|e| e.to_string())?;
        let args = clips::listen(&self.path, tracks, to);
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
        let again = self.media.is_playing() && self.sound.borrow().is_some();
        if self.still.get() {
            self.fetch();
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
                let (path, hdr) = (me.path.clone(), me.info.hdr);
                let data = gio::spawn_blocking(move || clips::frame(&path, t, 720, hdr)).await;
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
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if key == gdk::Key::s && modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                if !me.saving.get() {
                    me.export();
                }
                return glib::Propagation::Stop;
            }
            if modifiers.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) || me.window.visible_dialog().is_some() {
                return glib::Propagation::Proceed;
            }
            let now = me.position.get();
            match key {
                gdk::Key::space => me.toggle(),
                gdk::Key::Left => me.go(now - 1.0),
                gdk::Key::Right => me.go(now + 1.0),
                gdk::Key::comma => me.go(now - 1.0 / me.info.fps),
                gdk::Key::period => me.go(now + 1.0 / me.info.fps),
                gdk::Key::i => me.set_start(now),
                gdk::Key::o => me.set_end(now),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
    }

    // The part to keep

    fn set_start(&self, t: f64) {
        self.start.set(t.clamp(0.0, (self.end.get() - SHORTEST).max(0.0)));
        self.show_times();
        self.explain();
    }

    fn set_end(&self, t: f64) {
        self.end.set(t.clamp((self.start.get() + SHORTEST).min(self.info.seconds), self.info.seconds));
        self.show_times();
        if self.limit.get().is_some() {
            self.explain();
        }
    }

    fn show_times(&self) {
        self.time.set_label(&format!("{} / {}", tenths(self.position.get()), tenths(self.info.seconds)));
        let (a, b) = (self.start.get(), self.end.get());
        self.keeping.set_label(&format!("Keeping {} to {} ({:.1} s)", tenths(a), tenths(b), b - a));
        self.strip.queue_draw();
    }

    fn timeline(&self) -> gtk::Overlay {
        let frames = gtk::Box::builder().homogeneous(true).margin_start(HANDLE as i32).margin_end(HANDLE as i32).overflow(gtk::Overflow::Hidden).build();
        let pictures: Vec<_> =
            (0..FRAMES).map(|_| gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).height_request(60).width_request(8).build()).collect();
        pictures.iter().for_each(|p| frames.append(p));
        let (path, seconds, hdr) = (self.path.clone(), self.info.seconds, self.info.hdr);
        glib::spawn_future_local(async move {
            for (i, p) in pictures.iter().enumerate() {
                let path = path.clone();
                let at = seconds * (i as f64 + 0.5) / FRAMES as f64;
                let data = gio::spawn_blocking(move || clips::frame(&path, at, 120, hdr)).await;
                if p.root().is_none() && i > 0 {
                    return;
                }
                if let Some(texture) = data.ok().and_then(Result::ok).and_then(|d| gdk::Texture::from_bytes(&glib::Bytes::from_owned(d)).ok()) {
                    p.set_paintable(Some(&texture));
                }
            }
        });
        let me = Rc::downgrade(&self.0);
        self.strip.set_draw_func(move |area, cr, w, h| {
            if let Some(me) = me.upgrade() {
                Editor(me).draw(area, cr, w.into(), h.into());
            }
        });
        let drag = gtk::GestureDrag::new();
        let grabbed = Rc::new(Cell::new((Grab::Position, 0.0)));
        let (me, g) = (self.clone(), grabbed.clone());
        drag.connect_drag_begin(move |_, x, _| {
            let (a, b) = (me.x(me.start.get()), me.x(me.end.get()));
            // How far it is held from the real place, so it doesn't jump
            let (what, off) = if (a - HANDLE - 2.0..=a + 3.0).contains(&x) {
                (Grab::Start, a - x)
            } else if (b - 3.0..=b + HANDLE + 2.0).contains(&x) {
                (Grab::End, b - x)
            } else {
                (Grab::Position, 0.0)
            };
            g.set((what, off));
            me.media.pause();
            if what == Grab::Position {
                me.go(me.at(x));
            }
        });
        let me = self.clone();
        drag.connect_drag_update(move |d, dx, _| {
            let Some((x, _)) = d.start_point() else { return };
            let (what, off) = grabbed.get();
            let t = me.at(x + dx + off);
            match what {
                Grab::Start => {
                    me.set_start(t);
                    me.go(me.start.get());
                }
                Grab::End => {
                    me.set_end(t);
                    me.go(me.end.get());
                }
                Grab::Position => me.go(t),
            }
        });
        self.strip.add_controller(drag);
        self.strip.set_tooltip_text(Some("Drag the ends to trim. Arrow keys move by a second, comma and period by a picture."));
        let all = gtk::Overlay::builder().child(&frames).build();
        all.add_overlay(&self.strip);
        all
    }

    fn x(&self, t: f64) -> f64 {
        HANDLE + t / self.info.seconds * (f64::from(self.strip.width()) - 2.0 * HANDLE)
    }

    fn at(&self, x: f64) -> f64 {
        ((x - HANDLE) / (f64::from(self.strip.width()) - 2.0 * HANDLE).max(1.0)).clamp(0.0, 1.0) * self.info.seconds
    }

    fn draw(&self, area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64) {
        let (a, b, now) = (self.x(self.start.get()), self.x(self.end.get()), self.x(self.position.get()));
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.62);
        cr.rectangle(HANDLE, 0.0, (a - HANDLE).max(0.0), h);
        cr.rectangle(b, 0.0, (w - HANDLE - b).max(0.0), h);
        let _ = cr.fill();
        // The frame around the part that stays, with thick ends to hold on to
        let c = area.color();
        cr.set_source_rgb(c.red().into(), c.green().into(), c.blue().into());
        let (l, r, k) = (a - HANDLE, b + HANDLE, 9.0);
        cr.new_sub_path();
        use std::f64::consts::{FRAC_PI_2, PI};
        cr.arc(l + k, k, k, PI, PI + FRAC_PI_2);
        cr.arc(r - k, k, k, -FRAC_PI_2, 0.0);
        cr.arc(r - k, h - k, k, 0.0, FRAC_PI_2);
        cr.arc(l + k, h - k, k, FRAC_PI_2, PI);
        cr.close_path();
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.rectangle(a, 3.0, b - a, h - 6.0);
        let _ = cr.fill();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        for x in [a - HANDLE / 2.0, b + HANDLE / 2.0] {
            cr.rectangle(x - 1.5, h / 2.0 - 8.0, 3.0, 16.0);
        }
        let _ = cr.fill();
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
        cr.rectangle(now - 2.0, 0.0, 4.0, h);
        let _ = cr.fill();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.rectangle(now - 1.0, 0.0, 2.0, h);
        let _ = cr.fill();
    }

    // What to save

    fn sound(&self) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder().title("Audio Tracks").build();
        if self.info.audio.is_empty() {
            group.add(&adw::ActionRow::builder().title("No Sound").subtitle("This clip has only a picture").build());
            return group;
        }
        let mix = adw::SwitchRow::builder().title("Mix Into One Track").subtitle("For places that only play the first one").build();
        let list: Rc<RefCell<Option<Tracks>>> = Rc::default();
        let (me, l, m) = (self.clone(), list.clone(), mix.clone());
        let show = Rc::new(move || {
            let tracks = me.tracks.borrow();
            let several = tracks.iter().filter(|t| t.on).count() > 1;
            m.set_sensitive(several);
            let mut number = 0;
            let items = tracks.iter().map(|t| {
                number += u32::from(t.on);
                let codec = me.info.audio[t.index]
                    .codec
                    .to_uppercase()
                    .replace("PCM_S24LE", "PCM 24-bit")
                    .replace("PCM_S16LE", "PCM 16-bit")
                    .replace("AC3", "AC-3")
                    .replace("OPUS", "Opus");
                let place = if t.on && !(several && me.mix.get()) { format!("Track {number} · {codec}") } else { codec };
                Item { name: t.name.clone(), about: place, on: t.on, volume: None }
            });
            let items = items.collect();
            drop(tracks);
            if let Some(l) = l.borrow().as_ref() {
                l.show(items);
            }
        });
        let (me, m2, s) = (self.clone(), self.clone(), show.clone());
        *list.borrow_mut() = Some(Tracks::new(&group, false, move |edit| {
            let changed = matches!(edit, Edit::Switch(..));
            {
                let mut t = me.tracks.borrow_mut();
                match edit {
                    Edit::Switch(i, on) => t[i].on = on,
                    Edit::Rename(i, name) => t[i].name = name,
                    Edit::Move(from, to) => {
                        let track = t.remove(from);
                        t.insert(to, track);
                    }
                    Edit::Remove(_) | Edit::Volume(..) => {}
                }
            }
            s();
            if changed {
                m2.mix_sound();
            }
        }));
        show();
        if self.info.audio.len() > 1 {
            self.mix_sound();
        }
        let me = self.clone();
        mix.connect_active_notify(move |m| {
            me.mix.set(m.is_active());
            show();
        });
        let all = adw::PreferencesGroup::new();
        all.add(&group);
        let more = adw::PreferencesGroup::builder().margin_top(12).build();
        more.add(&mix);
        all.add(&more);
        more.set_visible(self.info.audio.len() > 1);
        all
    }

    fn accuracy(&self) -> gtk::Box {
        let me = self.clone();
        let choice = Choice::new(&[(false, "Fast"), (true, "Exact")], move |exact| {
            me.exact.set(exact);
            me.explain();
        });
        choice.widget.set_homogeneous(true);
        choice.widget.update_property(&[gtk::accessible::Property::Label("How to cut")]);
        choice.set(false);
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        column.append(&gtk::Label::builder().label("Cut").css_classes(["heading"]).xalign(0.0).build());
        column.append(&choice.widget);
        const SIZES: [Option<u64>; 5] = [None, Some(10), Some(20), Some(50), Some(100)];
        let size = gtk::DropDown::from_strings(&["Any Size", "At Most 10 MB", "At Most 20 MB", "At Most 50 MB", "At Most 100 MB"]);
        size.set_tooltip_text(Some("For chats and sites that limit the size of files"));
        let (me, w) = (self.clone(), choice.widget.clone());
        size.connect_selected_notify(move |d| {
            me.limit.set(SIZES.get(d.selected() as usize).copied().flatten());
            // It is always exact, as the picture is encoded again anyway.
            w.set_sensitive(me.limit.get().is_none());
            me.explain();
        });
        column.append(&size);
        column.append(&self.note);
        column
    }

    /// Says what the way of cutting means for this start.
    fn explain(&self) {
        self.turn.set(self.turn.get() + 1);
        if let Some(mb) = self.limit.get() {
            let cut =
                Cut { start: self.start.get(), end: self.end.get(), exact: true, tracks: vec![(0, String::new())], mix: true, limit: Some(mb * 1_000_000) };
            return self.note.set_label(&match cut.fit(&self.info, 1.0) {
                Ok(f) => {
                    let sound = if self.info.audio.len() > 1 { ", with the tracks mixed into one" } else { "" };
                    format!("An MP4 with a height of {} pixels at {:.0} fps{sound}. A shorter part looks better.", f.height, f.fps)
                }
                Err(e) => format!("{e}."),
            });
        }
        if self.exact.get() {
            return self.note.set_label("Starts exactly there. Takes longer, because the picture is encoded again.");
        }
        const FAST: &str = "Done at once, without any loss of quality.";
        if self.start.get() <= 0.0 {
            return self.note.set_label(FAST);
        }
        let (me, turn, at) = (self.clone(), self.turn.get(), self.start.get());
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(250)).await;
            if me.turn.get() != turn {
                return;
            }
            let (path, info) = (me.path.clone(), me.info.clone());
            if let Ok(Ok(key)) = gio::spawn_blocking(move || clips::key_frame(&path, &info, at)).await {
                if me.turn.get() == turn {
                    let early = at - key;
                    me.note.set_label(&if early < 0.05 { FAST.into() } else { format!("{FAST} Starts {early:.1} s earlier, at {}.", tenths(key)) });
                }
            }
        });
    }

    fn cancel(&self) {
        self.cancelled.set(true);
        if let Some(p) = self.process.borrow().as_ref() {
            p.force_exit();
        }
    }

    fn export(&self) {
        self.media.pause();
        self.saving.set(true);
        self.cancelled.set(false);
        self.save.set_label("Cancel");
        self.save.remove_css_class("suggested-action");
        self.progress.set_fraction(0.0);
        self.progress.set_visible(true);
        let me = self.clone();
        glib::spawn_future_local(async move {
            let result = me.cut().await;
            me.saving.set(false);
            me.process.replace(None);
            me.save.set_label("Save as New Clip");
            me.save.add_css_class("suggested-action");
            me.progress.set_visible(false);
            match result {
                Ok(path) => {
                    me.toast(&format!("Saved “{}”", path.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ")), Some(path));
                    (me.saved)();
                }
                Err(_) if me.cancelled.get() => me.toast("Cancelled", None),
                Err(e) => me.toast(&format!("The clip could not be saved: {e}"), None),
            }
        });
    }

    async fn cut(&self) -> Result<PathBuf, String> {
        let mut cut = Cut {
            start: self.start.get(),
            end: self.end.get(),
            exact: self.exact.get(),
            tracks: self.tracks.borrow().iter().filter(|t| t.on).map(|t| (t.index, t.name.clone())).collect(),
            mix: self.mix.get(),
            limit: self.limit.get().map(|mb| mb * 1_000_000),
        };
        if !cut.exact && cut.limit.is_none() {
            let (path, info, at) = (self.path.clone(), self.info.clone(), cut.start);
            cut.start = gio::spawn_blocking(move || clips::key_frame(&path, &info, at)).await.map_err(|_| "stopped")??;
        }
        std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        let (to, hidden) = clips::cut_names(&self.path, &self.folder, cut.limit.is_some());
        let mut result = Err(String::new());
        // The size of a small one only shows at the end. If it is too large, the next try aims lower.
        for room in [1.0, 0.85, 0.7] {
            let ways = match cut.limit {
                None => cut.ways(&self.path, &self.info, &hidden),
                Some(_) => cut.small_ways(&self.path, &self.info, &hidden, &cut.fit(&self.info, room)?),
            };
            for way in ways {
                result = self.ffmpeg(&way, cut.end - cut.start).await;
                if result.is_ok() || self.cancelled.get() {
                    break;
                }
            }
            let size = std::fs::metadata(&hidden).map_or(0, |m| m.len());
            if result.is_err() || cut.limit.is_none_or(|l| size <= l) {
                break;
            }
            result = Err("It stayed larger than that. Choose a shorter part".into());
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
