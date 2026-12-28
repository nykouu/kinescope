//! The editor's timeline: a lane for the picture and one for each audio track, over the time of the whole clip.

use crate::gallery_page::clock;
use adw::prelude::*;
use gtk::{cairo, gdk, gio, glib, pango};
use kinescope_core::clips::{self, Info};
use kinescope_core::cut::{self, Edit, Lane};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

/// The width of the handles at both ends
const HANDLE: f64 = 14.0;
const RULER: f64 = 20.0;
const PICTURE: f64 = 56.0;
const SOUND: f64 = 38.0;
const GAP: f64 = 4.0;
/// How close to an edge counts as on it
const NEAR: f64 = 5.0;
/// The least time that can fill the whole width, in seconds
const CLOSEST: f64 = 2.0;
/// The shortest part that can be kept, in seconds
const SHORTEST: f64 = 0.5;

/// A lane: the picture, or a track by its place in the list
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Picture,
    Sound(usize),
}

pub enum Happened {
    /// Something is about to change, so this is what undoing goes back to.
    Begin,
    /// It has changed, and may go on changing.
    Changed,
    /// The hand has let go.
    Done,
    /// Go there
    Seek(f64),
    Selected,
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Start,
    End,
    /// The end of a piece
    Edge(Place, usize),
    Position,
}

pub struct State {
    pub widget: gtk::Box,
    area: gtk::DrawingArea,
    /// Only the line that shows the position, so that not everything is drawn again while playing
    line: gtk::DrawingArea,
    scroll: gtk::Adjustment,
    bar: gtk::Scrollbar,
    /// How many seconds are visible
    span: Cell<f64>,
    path: RefCell<PathBuf>,
    info: Info,
    pub edit: Rc<RefCell<Edit>>,
    pub position: Cell<f64>,
    /// The lane and a moment inside the piece
    pub selected: Cell<Option<(Place, f64)>>,
    /// By the track's place in the file
    waves: RefCell<HashMap<usize, Vec<f32>>>,
    /// By the time in milliseconds
    frames: RefCell<HashMap<i64, cairo::ImageSurface>>,
    fetching: Cell<bool>,
    alive: Arc<AtomicBool>,
    happened: Box<dyn Fn(Happened)>,
}

#[derive(Clone)]
pub struct Timeline(Rc<State>);

impl std::ops::Deref for Timeline {
    type Target = State;
    fn deref(&self) -> &State {
        &self.0
    }
}

impl Timeline {
    pub fn new(path: PathBuf, info: Info, edit: Rc<RefCell<Edit>>, happened: impl Fn(Happened) + 'static) -> Self {
        let height = RULER + PICTURE + (SOUND + GAP) * info.audio.len() as f64;
        let area = gtk::DrawingArea::builder().css_classes(["k-timeline"]).content_height(height as i32).hexpand(true).build();
        area.update_property(&[gtk::accessible::Property::Label("Timeline")]);
        let line = gtk::DrawingArea::builder().can_target(false).build();
        let all = gtk::Overlay::builder().child(&area).build();
        all.add_overlay(&line);
        let scroll = gtk::Adjustment::new(0.0, 0.0, info.seconds, 1.0, 1.0, info.seconds);
        let bar = gtk::Scrollbar::builder().adjustment(&scroll).visible(false).build();
        let widget = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(3).build();
        widget.append(&all);
        widget.append(&bar);
        let t = Timeline(Rc::new(State {
            widget,
            area,
            line,
            scroll,
            bar,
            span: Cell::new(info.seconds),
            path: RefCell::new(path),
            info,
            edit,
            position: Cell::default(),
            selected: Cell::default(),
            waves: RefCell::default(),
            frames: RefCell::default(),
            fetching: Cell::default(),
            alive: Arc::new(AtomicBool::new(true)),
            happened: Box::new(happened),
        }));
        let me = Rc::downgrade(&t.0);
        t.area.set_draw_func(move |_, cr, w, h| {
            if let Some(me) = me.upgrade() {
                Timeline(me).draw(cr, w.into(), h.into());
            }
        });
        let me = Rc::downgrade(&t.0);
        t.line.set_draw_func(move |_, cr, _, h| {
            if let Some(me) = me.upgrade() {
                Timeline(me).draw_line(cr, h.into());
            }
        });
        let me = Rc::downgrade(&t.0);
        t.scroll.connect_value_changed(move |_| {
            if let Some(me) = me.upgrade().map(Timeline) {
                me.redraw();
                me.fetch_frames();
            }
        });
        let me = Rc::downgrade(&t.0);
        t.area.connect_resize(move |_, _, _| {
            if let Some(me) = me.upgrade().map(Timeline) {
                me.fetch_frames();
            }
        });
        t.pointer();
        t.fetch_waves();
        t
    }

    /// Nothing more has to be read.
    pub fn close(&self) {
        self.alive.store(false, Relaxed);
    }

    pub fn redraw(&self) {
        self.area.queue_draw();
        self.line.queue_draw();
    }

    /// The clip has another name now.
    pub fn moved(&self, path: PathBuf) {
        self.path.replace(path);
    }

    pub fn show_position(&self, t: f64) {
        self.position.set(t);
        // Follows it out of the visible part
        let (from, span) = (self.scroll.value(), self.span.get());
        if span < self.info.seconds && !(from..=from + span).contains(&t) {
            self.scroll.set_value(t - span * 0.1);
        }
        self.line.queue_draw();
    }

    /// The piece that is selected, as its lane and place in it
    pub fn piece(&self) -> Option<(Place, usize)> {
        let (place, t) = self.selected.get()?;
        let edit = self.edit.borrow();
        Some((place, lane(&edit, place)?.at(t)))
    }

    /// Shows more or less time. `at`: the moment that stays where it is.
    pub fn zoom(&self, factor: f64, at: f64) {
        let whole = self.info.seconds;
        let (from, old) = (self.scroll.value(), self.span.get());
        let span = (old * factor).clamp(CLOSEST.min(whole), whole);
        self.span.set(span);
        self.scroll.configure((at - (at - from) * span / old).clamp(0.0, whole - span), 0.0, whole, span / 10.0, span * 0.9, span);
        self.bar.set_visible(span < whole);
        self.redraw();
        self.fetch_frames();
    }

    // Places

    fn x(&self, t: f64) -> f64 {
        HANDLE + (t - self.scroll.value()) / self.span.get() * self.width()
    }

    fn time(&self, x: f64) -> f64 {
        (self.scroll.value() + (x - HANDLE) / self.width() * self.span.get()).clamp(0.0, self.info.seconds)
    }

    fn width(&self) -> f64 {
        (f64::from(self.area.width()) - 2.0 * HANDLE).max(1.0)
    }

    fn place(&self, y: f64) -> Option<Place> {
        if y < RULER {
            return None;
        }
        if y < RULER + PICTURE + GAP / 2.0 {
            return Some(Place::Picture);
        }
        let i = ((y - RULER - PICTURE - GAP / 2.0) / (SOUND + GAP)) as usize;
        (i < self.info.audio.len()).then_some(Place::Sound(i))
    }

    fn grab(&self, x: f64, y: f64) -> Grab {
        let edit = self.edit.borrow();
        let Some(place) = self.place(y) else { return Grab::Position };
        let (a, b) = (self.x(edit.start), self.x(edit.end));
        if place == Place::Picture {
            if (a - HANDLE - 2.0..=a + 3.0).contains(&x) {
                return Grab::Start;
            }
            if (b - 3.0..=b + HANDLE + 2.0).contains(&x) {
                return Grab::End;
            }
        }
        let Some(lane) = lane(&edit, place) else { return Grab::Position };
        let edge = lane.0[..lane.0.len() - 1].iter().position(|p| (self.x(p.to) - x).abs() <= NEAR);
        edge.map_or(Grab::Position, |i| Grab::Edge(place, i))
    }

    fn pointer(&self) {
        let drag = gtk::GestureDrag::new();
        // What is held, how far from its real place, and whether it has moved
        let held = Rc::new(Cell::new((Grab::Position, 0.0, false)));
        let (me, h) = (self.clone(), held.clone());
        drag.connect_drag_begin(move |_, x, y| {
            let grab = me.grab(x, y);
            let real = {
                let edit = me.edit.borrow();
                match grab {
                    Grab::Start => me.x(edit.start),
                    Grab::End => me.x(edit.end),
                    Grab::Edge(place, i) => lane(&edit, place).map_or(x, |l| me.x(l.0[i].to)),
                    Grab::Position => x,
                }
            };
            h.set((grab, real - x, false));
            if grab == Grab::Position {
                let t = me.time(x);
                if let Some(place) = me.place(y) {
                    me.selected.set(Some((place, t)));
                    (me.happened)(Happened::Selected);
                    me.redraw();
                }
                (me.happened)(Happened::Seek(t));
            }
        });
        let (me, h) = (self.clone(), held.clone());
        drag.connect_drag_update(move |d, dx, _| {
            let Some((x, _)) = d.start_point() else { return };
            let (grab, off, moved) = h.get();
            let t = me.time(x + dx + off);
            if grab == Grab::Position {
                return (me.happened)(Happened::Seek(t));
            }
            if !moved {
                if dx.abs() < 2.0 {
                    return;
                }
                (me.happened)(Happened::Begin);
                h.set((grab, off, true));
            }
            let to = {
                let mut edit = me.edit.borrow_mut();
                match grab {
                    Grab::Start => set_start(&mut edit, t),
                    Grab::End => set_end(&mut edit, t, me.info.seconds),
                    Grab::Edge(place, i) => match lane_mut(&mut edit, place) {
                        Some(l) => {
                            l.move_end(i, t);
                            l.0[i].to
                        }
                        None => t,
                    },
                    Grab::Position => t,
                }
            };
            me.redraw();
            (me.happened)(Happened::Changed);
            (me.happened)(Happened::Seek(to));
        });
        let me = self.clone();
        drag.connect_drag_end(move |_, _, _| {
            if held.get().2 {
                (me.happened)(Happened::Done);
            }
        });
        self.area.add_controller(drag);

        let motion = gtk::EventControllerMotion::new();
        let (me, at) = (self.clone(), Rc::new(Cell::new(0.0)));
        let a = at.clone();
        motion.connect_motion(move |_, x, y| {
            a.set(x);
            me.area.set_cursor_from_name((me.grab(x, y) != Grab::Position).then_some("ew-resize"));
        });
        self.area.add_controller(motion);

        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let me = self.clone();
        wheel.connect_scroll(move |c, dx, dy| {
            if c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                me.zoom(1.25f64.powf(dy), me.time(at.get()));
                return glib::Propagation::Stop;
            }
            let by = if dx != 0.0 { dx } else { dy };
            if me.span.get() >= me.info.seconds {
                return glib::Propagation::Proceed;
            }
            me.scroll.set_value(me.scroll.value() + by * me.span.get() / 12.0);
            glib::Propagation::Stop
        });
        self.area.add_controller(wheel);
    }

    // Reading

    fn fetch_waves(&self) {
        // Enough for a close look, but not more than somebody can see in a long recording
        let count = (self.info.seconds * 60.0).clamp(500.0, 200_000.0) as usize;
        let (me, path, seconds) = (Rc::downgrade(&self.0), self.path.borrow().clone(), self.info.seconds);
        let (tracks, alive) = (self.info.audio.len(), self.alive.clone());
        glib::spawn_future_local(async move {
            for track in 0..tracks {
                let (path, go_on) = (path.clone(), alive.clone());
                let wave = gio::spawn_blocking(move || cut::waveform(&path, track, seconds, count, || go_on.load(Relaxed))).await;
                let (Ok(wave), Some(me)) = (wave, me.upgrade()) else { return };
                me.waves.borrow_mut().insert(track, wave);
                me.area.queue_draw();
            }
        });
    }

    /// The width of one small picture, and the time it covers. The time only changes in steps, so pictures can be used again.
    fn tile(&self) -> (f64, f64) {
        let shape = f64::from(self.info.width) / f64::from(self.info.height);
        let least = PICTURE * shape.clamp(0.4, 2.5) / self.width() * self.span.get();
        let mut step = self.info.seconds / 8.0;
        while step / 2.0 >= least {
            step /= 2.0;
        }
        (step / self.span.get() * self.width(), step)
    }

    fn wanted(&self) -> Vec<f64> {
        let (_, step) = self.tile();
        let (from, to) = (self.scroll.value(), self.scroll.value() + self.span.get());
        let first = (from / step) as i64;
        (first..).map(|i| i as f64 * step).take_while(|t| *t < to.min(self.info.seconds)).map(|t| t + step / 2.0).collect()
    }

    fn fetch_frames(&self) {
        if self.area.width() == 0 || self.fetching.replace(true) {
            return;
        }
        let me = Rc::downgrade(&self.0);
        let (path, hdr, last) = (self.path.borrow().clone(), self.info.hdr, self.info.seconds - 1.0 / self.info.fps);
        glib::spawn_future_local(async move {
            // Zooming asks for a lot of them in passing.
            glib::timeout_future(Duration::from_millis(120)).await;
            loop {
                let Some(t) = me.upgrade().map(Timeline).filter(|m| m.alive.load(Relaxed)) else { return };
                let next = t.wanted().into_iter().find(|w| !t.frames.borrow().contains_key(&key(*w)));
                let Some(at) = next else { return t.fetching.set(false) };
                drop(t);
                let path = path.clone();
                let data = gio::spawn_blocking(move || clips::frame(&path, at.min(last).max(0.0), 2 * PICTURE as u32, hdr)).await;
                let Some(t) = me.upgrade().map(Timeline) else { return };
                let picture = data.ok().and_then(Result::ok).and_then(|d| surface(&d));
                // An empty one, so it isn't tried forever
                let picture = picture.or_else(|| cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok());
                let Some(picture) = picture else { return t.fetching.set(false) };
                t.frames.borrow_mut().insert(key(at), picture);
                t.area.queue_draw();
            }
        });
    }

    // Drawing

    fn draw(&self, cr: &cairo::Context, w: f64, h: f64) {
        let edit = self.edit.borrow();
        let style = self.area.color();
        let text = self.widget.color();
        let accent = |a: f64| cr.set_source_rgba(style.red().into(), style.green().into(), style.blue().into(), a);
        let ink = |a: f64| cr.set_source_rgba(text.red().into(), text.green().into(), text.blue().into(), a);
        let (left, right) = (self.x(0.0).max(0.0), self.x(self.info.seconds).min(w));
        self.draw_ruler(cr, w, &ink);

        // The picture
        let top = RULER;
        let _ = cr.save();
        rounded(cr, left, top, right - left, PICTURE, 6.0);
        cr.clip();
        ink(0.12);
        let _ = cr.paint();
        let (tile, step) = self.tile();
        for t in self.wanted() {
            let frames = self.frames.borrow();
            // Until it is there, the nearest one that is
            let found = frames.get(&key(t)).or_else(|| frames.iter().min_by_key(|(k, _)| (*k - key(t)).abs()).map(|(_, f)| f));
            if let Some(f) = found {
                let x = self.x(t - step / 2.0);
                let _ = cr.save();
                cr.rectangle(x, top, tile + 0.5, PICTURE);
                cr.clip();
                let scale = (tile / f64::from(f.width())).max(PICTURE / f64::from(f.height()));
                cr.translate(x + (tile - f64::from(f.width()) * scale) / 2.0, top + (PICTURE - f64::from(f.height()) * scale) / 2.0);
                cr.scale(scale, scale);
                let _ = cr.set_source_surface(f, 0.0, 0.0);
                let _ = cr.paint();
                let _ = cr.restore();
            }
        }
        let _ = cr.restore();

        for (i, track) in edit.tracks.iter().enumerate() {
            let top = lane_top(Place::Sound(i));
            let _ = cr.save();
            rounded(cr, left, top, right - left, SOUND, 6.0);
            cr.clip();
            accent(if track.on { 0.16 } else { 0.06 });
            let _ = cr.paint();
            if let Some(wave) = self.waves.borrow().get(&track.index) {
                let middle = top + SOUND / 2.0;
                let per = self.info.seconds / wave.len() as f64;
                let mut x = left.max(0.0).floor();
                while x < right {
                    let (a, b) = (self.time(x), self.time(x + 1.0));
                    let from = ((a / per) as usize).min(wave.len() - 1);
                    let to = ((b / per).ceil() as usize).clamp(from + 1, wave.len());
                    let level = f64::from(track.lane.0[track.lane.at(a)].level * track.volume) / 10_000.0;
                    let loud = f64::from(wave[from..to].iter().fold(0f32, |a, b| a.max(*b)));
                    // Quiet voices should still be visible.
                    let high = ((loud * level).min(1.0).sqrt() * (SOUND / 2.0 - 3.0)).max(0.5);
                    cr.rectangle(x, middle - high, 1.0, 2.0 * high);
                    x += 1.0;
                }
                accent(if track.on { 0.85 } else { 0.25 });
                let _ = cr.fill();
            }
            // Parts that aren't as loud as the rest
            for p in track.lane.0.iter().filter(|p| p.level != 100) {
                let (a, b) = (self.x(p.from), self.x(p.to));
                if p.level == 0 {
                    ink(0.10);
                    cr.rectangle(a, top, b - a, SOUND);
                    let _ = cr.fill();
                }
                let say = if p.level == 0 { "Muted".into() } else { format!("{} %", p.level) };
                if b - a > 66.0 {
                    self.tag(cr, &say, a.max(left) + 5.0, top + SOUND - 19.0, 80.0);
                }
            }
            self.edges(cr, &track.lane, top, SOUND);
            self.tag(cr, &track.name, left + 4.0, top + 3.0, (right - left - 16.0).min(220.0));
            let _ = cr.restore();
        }

        // What won't be in the new clip is dark, over everything
        let kept = edit.kept();
        let mut from = 0.0;
        for (a, b) in kept.iter().copied().chain([(self.info.seconds, self.info.seconds)]) {
            if a > from {
                let (x, to) = (self.x(from).max(left), self.x(a).min(right));
                if to > x {
                    cr.set_source_rgba(0.0, 0.0, 0.0, 0.62);
                    cr.rectangle(x, RULER, to - x, PICTURE);
                    let _ = cr.fill();
                    // The sound is on the window's color.
                    let back = if text.red() > 0.5 { 0.12 } else { 0.97 };
                    cr.set_source_rgba(back, back, back, 0.72);
                    cr.rectangle(x, RULER + PICTURE, to - x, h - RULER - PICTURE);
                    let _ = cr.fill();
                }
            }
            from = b;
        }
        self.edges(cr, &edit.picture, RULER, PICTURE);
        self.frame(cr, &edit, &accent);

        if let Some((place, i)) = self.piece_in(&edit) {
            if let Some(p) = lane(&edit, place).map(|l| l.0[i]) {
                let height = if place == Place::Picture { PICTURE } else { SOUND };
                let (a, b) = (self.x(p.from).max(left), self.x(p.to).min(right));
                let whole = lane(&edit, place).is_some_and(|l| l.0.len() == 1);
                // The frame around the picture says enough when there is only one piece.
                if b > a && !(whole && place == Place::Picture) {
                    rounded(cr, a + 1.0, lane_top(place) + 1.0, b - a - 2.0, height - 2.0, 5.0);
                    cr.set_line_width(4.0);
                    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
                    let _ = cr.stroke_preserve();
                    cr.set_line_width(2.0);
                    if place == Place::Picture {
                        cr.set_source_rgb(1.0, 1.0, 1.0)
                    } else {
                        accent(1.0)
                    }
                    let _ = cr.stroke();
                }
            }
        }
    }

    fn piece_in(&self, edit: &Edit) -> Option<(Place, usize)> {
        let (place, t) = self.selected.get()?;
        Some((place, lane(edit, place)?.at(t)))
    }

    /// Where pieces meet
    fn edges(&self, cr: &cairo::Context, lane: &Lane, top: f64, height: f64) {
        for p in &lane.0[..lane.0.len() - 1] {
            let x = self.x(p.to).round();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
            cr.rectangle(x - 2.0, top, 4.0, height);
            let _ = cr.fill();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.rectangle(x - 1.0, top, 2.0, height);
            let _ = cr.fill();
        }
    }

    /// The frame around the part that stays, with thick ends to hold on to
    fn frame(&self, cr: &cairo::Context, edit: &Edit, accent: &dyn Fn(f64)) {
        let (a, b) = (self.x(edit.start), self.x(edit.end));
        let (l, r) = (a - HANDLE, b + HANDLE);
        let _ = cr.save();
        accent(1.0);
        rounded(cr, l, RULER, r - l, PICTURE, 9.0);
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.rectangle(a, RULER + 3.0, b - a, PICTURE - 6.0);
        let _ = cr.fill();
        let _ = cr.restore();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        for x in [a - HANDLE / 2.0, b + HANDLE / 2.0] {
            cr.rectangle(x - 1.5, RULER + PICTURE / 2.0 - 8.0, 3.0, 16.0);
        }
        let _ = cr.fill();
    }

    fn draw_ruler(&self, cr: &cairo::Context, w: f64, ink: &dyn Fn(f64)) {
        const STEPS: [f64; 13] = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0];
        let least = 70.0 / self.width() * self.span.get();
        let step = STEPS.into_iter().find(|s| *s >= least).unwrap_or(3600.0);
        let mut i = (self.scroll.value() / step).floor() as i64;
        loop {
            let t = i as f64 * step;
            let x = self.x(t);
            if x > w || t > self.info.seconds {
                break;
            }
            i += 1;
            if x < 0.0 {
                continue;
            }
            ink(0.35);
            cr.rectangle(x.round(), RULER - 6.0, 1.0, 5.0);
            let _ = cr.fill();
            let time = if step < 1.0 { format!("{}.{}", clock(t + 0.0005), ((t + 0.0005) * 10.0) as u64 % 10) } else { clock(t + 0.0005) };
            if x + 40.0 < w {
                self.label(cr, &time, x + 4.0, 0.0, 70.0, ink);
            }
        }
    }

    /// Text that can be read on top of a waveform
    fn tag(&self, cr: &cairo::Context, text: &str, x: f64, y: f64, width: f64) {
        let layout = self.layout(text, width - 10.0);
        let (w, h) = layout.pixel_size();
        rounded(cr, x, y, f64::from(w) + 10.0, f64::from(h) + 1.0, 5.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
        let _ = cr.fill();
        cr.move_to(x + 5.0, y);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        pangocairo::functions::show_layout(cr, &layout);
        cr.new_path();
    }

    fn layout(&self, text: &str, width: f64) -> pango::Layout {
        let layout = self.area.create_pango_layout(Some(text));
        layout.set_width((width.max(10.0) * f64::from(pango::SCALE)) as i32);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        let mut font = self.area.pango_context().font_description().unwrap_or_default();
        font.set_size(font.size() * 8 / 10);
        layout.set_font_description(Some(&font));
        layout
    }

    fn label(&self, cr: &cairo::Context, text: &str, x: f64, y: f64, width: f64, ink: &dyn Fn(f64)) {
        let layout = self.layout(text, width);
        cr.move_to(x, y);
        ink(0.8);
        pangocairo::functions::show_layout(cr, &layout);
        // Text leaves a point behind, which the next shape would be connected to.
        cr.new_path();
    }

    fn draw_line(&self, cr: &cairo::Context, h: f64) {
        let x = self.x(self.position.get());
        if x < 0.0 {
            return;
        }
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
        cr.rectangle(x - 2.0, RULER - 4.0, 4.0, h);
        let _ = cr.fill();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.rectangle(x - 1.0, RULER - 4.0, 2.0, h);
        let _ = cr.fill();
        let c = self.area.color();
        cr.set_source_rgb(c.red().into(), c.green().into(), c.blue().into());
        cr.arc(x, RULER - 6.0, 5.0, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

fn key(t: f64) -> i64 {
    (t * 1000.0).round() as i64
}

fn lane_top(place: Place) -> f64 {
    match place {
        Place::Picture => RULER,
        Place::Sound(i) => RULER + PICTURE + GAP + (SOUND + GAP) * i as f64,
    }
}

pub fn lane(edit: &Edit, place: Place) -> Option<&Lane> {
    match place {
        Place::Picture => Some(&edit.picture),
        Place::Sound(i) => edit.tracks.get(i).map(|t| &t.lane),
    }
}

pub fn lane_mut(edit: &mut Edit, place: Place) -> Option<&mut Lane> {
    match place {
        Place::Picture => Some(&mut edit.picture),
        Place::Sound(i) => edit.tracks.get_mut(i).map(|t| &mut t.lane),
    }
}

/// Gives where it really went.
pub fn set_start(edit: &mut Edit, t: f64) -> f64 {
    edit.start = t.clamp(0.0, (edit.end - SHORTEST).max(0.0));
    edit.start
}

pub fn set_end(edit: &mut Edit, t: f64, seconds: f64) -> f64 {
    edit.end = t.clamp((edit.start + SHORTEST).min(seconds), seconds);
    edit.end
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.close_path();
}

fn surface(jpeg: &[u8]) -> Option<cairo::ImageSurface> {
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from(jpeg)).ok()?;
    let (w, h) = (texture.width(), texture.height());
    let stride = cairo::Format::ARgb32.stride_for_width(w as u32).ok()?;
    let mut data = vec![0; (stride * h) as usize];
    // The same layout as cairo's
    texture.download(&mut data, stride as usize);
    cairo::ImageSurface::create_for_data(data, cairo::Format::ARgb32, w, h, stride).ok()
}
