//! The preview, which can be looked at more closely. That changes nothing about the clip.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const MOST: f64 = 16.0;

/// Which part of the picture is shown. Without zoom, all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    zoom: f64,
    /// What is in the middle, from 0 to 1
    x: f64,
    y: f64,
}

const WHOLE: Look = Look { zoom: 1.0, x: 0.5, y: 0.5 };

/// Where the picture is inside the widget: its corner, and how large a pixel is
type Place = (f64, f64, f64);

impl Look {
    fn place(self, (width, height): (f64, f64), (w, h): (f64, f64)) -> Place {
        let scale = (w / width).min(h / height) * self.zoom;
        // No empty space at a side as long as there is picture for it
        let corner = |middle: f64, long: f64, room: f64| if long <= room { (room - long) / 2.0 } else { (room / 2.0 - middle * long).clamp(room - long, 0.0) };
        (corner(self.x, width * scale, w), corner(self.y, height * scale, h), scale)
    }

    /// The one that has the corner there, or as close as it can be
    fn with_corner(self, size: (f64, f64), room: (f64, f64), (left, top): (f64, f64)) -> Look {
        let scale = self.place(size, room).2;
        let middle = |corner: f64, long: f64, room: f64| (room / 2.0 - corner) / long;
        let new = Look { x: middle(left, size.0 * scale, room.0), y: middle(top, size.1 * scale, room.1), ..self };
        let (left, top, _) = new.place(size, room);
        Look { x: middle(left, size.0 * scale, room.0), y: middle(top, size.1 * scale, room.1), ..self }
    }

    /// Closer or farther. What is at this point stays there.
    fn zoomed(self, size: (f64, f64), room: (f64, f64), zoom: f64, (x, y): (f64, f64)) -> Look {
        let zoom = if zoom < 1.01 { 1.0 } else { zoom.min(MOST) };
        if zoom == 1.0 {
            return WHOLE;
        }
        let (left, top, _) = self.place(size, room);
        let by = zoom / self.zoom;
        Look { zoom, ..self }.with_corner(size, room, (x - (x - left) * by, y - (y - top) * by))
    }
}

mod imp {
    use super::*;

    /// Shows its child larger than it is.
    #[derive(Default)]
    pub struct Lens {
        pub child: RefCell<Option<gtk::Widget>>,
        pub look: Cell<Option<Look>>,
        pub size: Cell<(f64, f64)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Lens {
        const NAME: &'static str = "KinescopeLens";
        type Type = super::Lens;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Lens {
        fn dispose(&self) {
            if let Some(c) = self.child.take() {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for Lens {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            self.child.borrow().as_ref().map_or((0, 0, -1, -1), |c| c.measure(orientation, for_size))
        }

        fn size_allocate(&self, w: i32, h: i32, baseline: i32) {
            let Some(child) = self.child.borrow().clone() else { return };
            let look = self.look.get().unwrap_or(WHOLE);
            let transform = (look.zoom > 1.0).then(|| {
                let (size, room) = (self.size.get(), (f64::from(w), f64::from(h)));
                let ((left, top, _), (was_left, was_top, _)) = (look.place(size, room), WHOLE.place(size, room));
                // The child has its own empty space around the picture.
                let to = graphene::Point::new((left - was_left * look.zoom) as f32, (top - was_top * look.zoom) as f32);
                gsk::Transform::new().translate(&to).scale(look.zoom as f32, look.zoom as f32)
            });
            child.allocate(w, h, baseline, transform);
        }
    }
}

glib::wrapper! {
    pub struct Lens(ObjectSubclass<imp::Lens>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

pub struct Inner {
    /// The picture, with what lies on top of it
    pub widget: gtk::Overlay,
    lens: Lens,
    whole: gtk::Button,
    size: (f64, f64),
    look: Cell<Look>,
    changed: RefCell<Vec<Box<dyn Fn()>>>,
}

#[derive(Clone)]
pub struct View(Rc<Inner>);

impl std::ops::Deref for View {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl View {
    /// `size`: that of the picture, in pixels
    pub fn new(picture: &impl IsA<gtk::Widget>, size: (f64, f64)) -> View {
        let lens: Lens = glib::Object::builder().property("overflow", gtk::Overflow::Hidden).property("hexpand", true).property("vexpand", true).build();
        picture.as_ref().set_parent(&lens);
        lens.imp().child.replace(Some(picture.as_ref().clone()));
        lens.imp().size.set(size);
        let whole = gtk::Button::builder()
            .css_classes(["osd", "k-zoom", "numeric"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .focus_on_click(false)
            .visible(false)
            .build();
        let widget = gtk::Overlay::builder().child(&lens).build();
        let view = View(Rc::new(Inner { widget, lens, whole, size, look: Cell::new(WHOLE), changed: RefCell::default() }));
        let me = Rc::downgrade(&view.0);
        view.whole.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                View(me).show_all();
            }
        });
        view.follow_hands();
        view
    }

    /// Puts something on top. Call `finish` after the last one.
    pub fn add(&self, w: &impl IsA<gtk::Widget>) {
        self.widget.add_overlay(w);
    }

    pub fn finish(&self) {
        self.widget.add_overlay(&self.whole);
    }

    pub fn button(&self) -> &gtk::Button {
        &self.whole
    }

    pub fn watch(&self, f: impl Fn() + 'static) {
        self.changed.borrow_mut().push(Box::new(f));
    }

    /// A function that says where the picture is
    pub fn placed(&self) -> impl Fn() -> Place + Clone + 'static {
        let me = Rc::downgrade(&self.0);
        move || me.upgrade().map_or((0.0, 0.0, 1.0), |me| me.look.get().place(me.size, View(me).room()))
    }

    pub fn is_whole(&self) -> bool {
        self.look.get() == WHOLE
    }

    pub fn show_all(&self) {
        self.set(WHOLE);
    }

    /// Closer to the middle, or farther away
    pub fn zoom(&self, by: f64) {
        let (w, h) = self.room();
        self.zoom_at(self.look.get().zoom * by, (w / 2.0, h / 2.0));
    }

    fn zoom_at(&self, zoom: f64, at: (f64, f64)) {
        self.set(self.look.get().zoomed(self.size, self.room(), zoom, at));
    }

    fn room(&self) -> (f64, f64) {
        (f64::from(self.lens.width()).max(1.0), f64::from(self.lens.height()).max(1.0))
    }

    fn move_to(&self, corner: (f64, f64)) {
        if !self.is_whole() {
            self.set(self.look.get().with_corner(self.size, self.room(), corner));
        }
    }

    fn set(&self, look: Look) {
        if self.look.replace(look) == look {
            return;
        }
        self.lens.imp().look.set(Some(look));
        self.lens.queue_allocate();
        self.whole.set_label(&format!("{:.0} %", look.zoom * 100.0));
        self.whole.set_visible(look != WHOLE);
        self.widget.set_cursor_from_name((look != WHOLE).then_some("grab"));
        self.changed.borrow().iter().for_each(|f| f());
    }

    fn follow_hands(&self) {
        // The widget owns these, so they must not own it.
        let weak = Rc::downgrade(&self.0);
        let me = move || weak.upgrade().map(View);

        let at = Rc::new(Cell::new((0.0, 0.0)));
        let motion = gtk::EventControllerMotion::new();
        let a = at.clone();
        motion.connect_motion(move |_, x, y| a.set((x, y)));
        self.widget.add_controller(motion);

        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let m = me.clone();
        wheel.connect_scroll(move |c, dx, dy| {
            let Some(me) = m() else { return glib::Propagation::Proceed };
            let control = c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
            if c.unit() == gdk::ScrollUnit::Wheel {
                me.zoom_at(me.look.get().zoom * 1.25f64.powf(-dy), at.get());
            } else if control {
                me.zoom_at(me.look.get().zoom * 1.01f64.powf(-dy), at.get());
            } else {
                // Fingers on a touchpad move it, and pinching zooms.
                let (left, top, _) = me.placed()();
                me.move_to((left - dx, top - dy));
            }
            glib::Propagation::Stop
        });
        self.widget.add_controller(wheel);

        let drag = gtk::GestureDrag::builder().button(0).build();
        let from = Rc::new(Cell::new((0.0, 0.0)));
        let (m, f) = (me.clone(), from.clone());
        drag.connect_drag_begin(move |g, _, _| {
            let Some(me) = m().filter(|me| !me.is_whole() && matches!(g.current_button(), 0..=2)) else {
                g.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            let (left, top, _) = me.placed()();
            f.set((left, top));
            me.widget.set_cursor_from_name(Some("grabbing"));
        });
        let m = me.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(me) = m() {
                me.move_to((from.get().0 + dx, from.get().1 + dy));
            }
        });
        let m = me.clone();
        drag.connect_end(move |_, _| {
            if let Some(me) = m() {
                me.widget.set_cursor_from_name((!me.is_whole()).then_some("grab"));
            }
        });
        self.widget.add_controller(drag);

        let click = gtk::GestureClick::new();
        let m = me.clone();
        click.connect_pressed(move |_, times, x, y| {
            if let Some(me) = m().filter(|_| times == 2) {
                if me.is_whole() {
                    me.zoom_at(2.0, (x, y));
                } else {
                    me.show_all();
                }
            }
        });
        self.widget.add_controller(click);

        let pinch = gtk::GestureZoom::new();
        let start = Rc::new(Cell::new(1.0));
        let (m, s) = (me.clone(), start.clone());
        pinch.connect_begin(move |_, _| s.set(m().map_or(1.0, |me| me.look.get().zoom)));
        pinch.connect_scale_changed(move |g, by| {
            if let (Some(me), Some(at)) = (me(), g.bounding_box_center()) {
                me.zoom_at(start.get() * by, at);
            }
        });
        self.widget.add_controller(pinch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (1920.0, 1080.0);
    const ROOM: (f64, f64) = (960.0, 700.0);

    #[test]
    fn whole() {
        assert_eq!(WHOLE.place(SIZE, ROOM), (0.0, 80.0, 0.5));
    }

    #[test]
    fn stays_under_the_pointer() {
        let at = (300.0, 350.0);
        let pixel = |l: Look| {
            let (left, top, scale) = l.place(SIZE, ROOM);
            ((at.0 - left) / scale, (at.1 - top) / scale)
        };
        let mut look = WHOLE;
        for _ in 0..8 {
            let new = look.zoomed(SIZE, ROOM, look.zoom * 1.25, at);
            let (a, b) = (pixel(look), pixel(new));
            assert!((a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6, "{a:?} {b:?}");
            look = new;
        }
        assert_eq!(look.zoomed(SIZE, ROOM, 99.0, at).zoom, MOST);
        assert_eq!(look.zoomed(SIZE, ROOM, 0.5, at), WHOLE);
    }

    #[test]
    fn stops_at_the_sides() {
        let look = WHOLE.zoomed(SIZE, ROOM, 4.0, (480.0, 350.0));
        for corner in [(9999.0, 9999.0), (-9999.0, -9999.0), (9999.0, -9999.0)] {
            let moved = look.with_corner(SIZE, ROOM, corner);
            let (left, top, scale) = moved.place(SIZE, ROOM);
            assert!(left <= 0.0 && top <= 0.0 && left + SIZE.0 * scale >= ROOM.0 - 1e-6 && top + SIZE.1 * scale >= ROOM.1 - 1e-6);
            // Coming back does not have to make up for having gone too far.
            let back = moved.with_corner(SIZE, ROOM, (left - 10.0, top));
            assert_eq!(back.zoom, 4.0);
            assert!((0.0..=1.0).contains(&back.x));
        }
    }
}
