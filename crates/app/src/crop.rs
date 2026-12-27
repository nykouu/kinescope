//! The frame over the preview that says what stays of the picture.

use adw::prelude::*;
use gtk::cairo;
use kinescope_core::clips::Info;
use kinescope_core::cut::{Crop, Edit};
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

/// The smallest it can get, in pixels
const LEAST: f64 = 64.0;
/// How close to a corner or side counts as on it
const NEAR: f64 = 14.0;

/// Which sides move: -1 the left or upper one, 1 the other, 0 none. Both 0: all of it
type Hold = (i32, i32);

/// `placed`: the corner of the picture inside the widget, and how large a pixel is.
/// `shape`: the proportions it keeps, if any. `changed` gets false before the first change and true after each one.
pub fn overlay(
    info: &Info,
    edit: Rc<RefCell<Edit>>,
    placed: impl Fn() -> (f64, f64, f64) + Clone + 'static,
    shape: Rc<Cell<Option<(u32, u32)>>>,
    changed: impl Fn(bool) + 'static,
) -> gtk::DrawingArea {
    let (width, height) = (f64::from(info.width & !1), f64::from(info.height & !1));
    let area = gtk::DrawingArea::builder().visible(false).build();
    area.update_property(&[gtk::accessible::Property::Label("Crop")]);
    let (e, at) = (edit.clone(), placed.clone());
    area.set_draw_func(move |_, cr, _, _| {
        let Some(c) = e.borrow().crop else { return };
        let (left, top, scale) = at();
        let (x, y) = (left + f64::from(c.x) * scale, top + f64::from(c.y) * scale);
        draw(cr, (left, top, width * scale, height * scale), (x, y, f64::from(c.width) * scale, f64::from(c.height) * scale));
    });

    let hold = {
        let (e, at) = (edit.clone(), placed.clone());
        move |x: f64, y: f64| -> Option<Hold> {
            let c = e.borrow().crop?;
            let (left, top, scale) = at();
            let (x, y) = ((x - left) / scale - f64::from(c.x), (y - top) / scale - f64::from(c.y));
            let (w, h, near) = (f64::from(c.width), f64::from(c.height), NEAR / scale);
            if x < -near || y < -near || x > w + near || y > h + near {
                return None;
            }
            let side = |v: f64, long: f64| if v < near.min(long / 4.0) { -1 } else { i32::from(v > long - near.min(long / 4.0)) };
            Some((side(x, w), side(y, h)))
        }
    };
    let motion = gtk::EventControllerMotion::new();
    let (h, a) = (hold.clone(), area.clone());
    motion.connect_motion(move |_, x, y| {
        a.set_cursor_from_name(h(x, y).map(|h| match h {
            (0, 0) => "move",
            (0, _) => "ns-resize",
            (_, 0) => "ew-resize",
            (a, b) if a == b => "nwse-resize",
            _ => "nesw-resize",
        }));
    });
    area.add_controller(motion);

    let drag = gtk::GestureDrag::new();
    let held: Rc<Cell<Option<(Hold, Crop, bool)>>> = Rc::default();
    let (d, e) = (held.clone(), edit.clone());
    drag.connect_drag_begin(move |g, x, y| {
        d.set(hold(x, y).zip(e.borrow().crop).map(|(h, c)| (h, c, false)));
        // Next to the frame, the picture underneath is what moves.
        g.set_state(if d.get().is_some() { gtk::EventSequenceState::Claimed } else { gtk::EventSequenceState::Denied });
    });
    let a = area.clone();
    drag.connect_drag_update(move |_, dx, dy| {
        let Some((hold, was, moved)) = held.get() else { return };
        if !moved {
            changed(false);
            held.set(Some((hold, was, true)));
        }
        let (_, _, scale) = placed();
        edit.borrow_mut().crop = Some(moved_crop(was, hold, (dx / scale, dy / scale), (width, height), shape.get()));
        a.queue_draw();
        changed(true);
    });
    area.add_controller(drag);
    area
}

fn moved_crop(c: Crop, hold: Hold, (dx, dy): (f64, f64), (width, height): (f64, f64), shape: Option<(u32, u32)>) -> Crop {
    let (mut x, mut y, mut w, mut h) = (f64::from(c.x), f64::from(c.y), f64::from(c.width), f64::from(c.height));
    if hold == (0, 0) {
        x = (x + dx).clamp(0.0, width - w);
        y = (y + dy).clamp(0.0, height - h);
    } else {
        // The other side stays where it is.
        let (right, bottom) = (x + w, y + h);
        let room = |side: i32, near: f64, far: f64, whole: f64| match side {
            -1 => far,
            1 => whole - near,
            _ => whole,
        };
        let (most_w, most_h) = (room(hold.0, x, right, width), room(hold.1, y, bottom, height));
        w = (w + dx * f64::from(hold.0)).clamp(LEAST.min(most_w), most_w);
        h = (h + dy * f64::from(hold.1)).clamp(LEAST.min(most_h), most_h);
        let (middle_x, middle_y) = (x + f64::from(c.width) / 2.0, y + f64::from(c.height) / 2.0);
        if let Some((a, b)) = shape {
            let ratio = f64::from(a) / f64::from(b);
            // What moves decides, and the other side follows.
            if hold.0 == 0 || (hold.1 != 0 && w / h < ratio) {
                w = h * ratio
            } else {
                h = w / ratio
            }
            let shrink = (most_w / w).min(most_h / h).min(1.0);
            (w, h) = (w * shrink, h * shrink);
        }
        x = match hold.0 {
            -1 => right - w,
            1 => x,
            _ if shape.is_some() => (middle_x - w / 2.0).clamp(0.0, width - w),
            _ => x,
        };
        y = match hold.1 {
            -1 => bottom - h,
            1 => y,
            _ if shape.is_some() => (middle_y - h / 2.0).clamp(0.0, height - h),
            _ => y,
        };
    }
    // FFmpeg needs even numbers.
    let even = |v: f64| (v / 2.0).round() as u32 * 2;
    let (w, h) = (even(w).clamp(2, width as u32), even(h).clamp(2, height as u32));
    Crop { x: even(x).min(width as u32 - w), y: even(y).min(height as u32 - h), width: w, height: h }
}

type Area = (f64, f64, f64, f64);

fn draw(cr: &cairo::Context, picture: Area, (x, y, w, h): Area) {
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    cr.rectangle(picture.0, picture.1, picture.2, picture.3);
    cr.rectangle(x, y, w, h);
    let _ = cr.fill();
    cr.set_line_width(1.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
    for i in [1.0, 2.0] {
        cr.move_to(x + w * i / 3.0, y);
        cr.line_to(x + w * i / 3.0, y + h);
        cr.move_to(x, y + h * i / 3.0);
        cr.line_to(x + w, y + h * i / 3.0);
    }
    let _ = cr.stroke();
    cr.set_line_width(2.0);
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.rectangle(x, y, w, h);
    let _ = cr.stroke();
    for (cx, cy) in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
        cr.arc(cx, cy, 6.0, 0.0, 2.0 * PI);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        let _ = cr.fill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging() {
        let c = Crop { x: 100, y: 100, width: 400, height: 200 };
        let whole = (1920.0, 1080.0);
        assert_eq!(moved_crop(c, (0, 0), (-500.0, 50.0), whole, None), Crop { x: 0, y: 150, ..c });
        assert_eq!(moved_crop(c, (1, 1), (100.0, 100.0), whole, None), Crop { width: 500, height: 300, ..c });
        assert_eq!(moved_crop(c, (-1, 0), (-50.0, 9.0), whole, None), Crop { x: 50, width: 450, ..c });
        let far = moved_crop(c, (1, 1), (9000.0, 9000.0), whole, Some((1, 1)));
        assert_eq!((far.x, far.y, far.width, far.height), (100, 100, 980, 980));
        for hold in [(-1, -1), (1, -1), (-1, 1), (0, 1), (1, 0), (0, -1)] {
            for by in [(-3000.0, -3000.0), (3000.0, 3000.0), (33.0, -71.0)] {
                for shape in [None, Some((9, 16)), Some((16, 9))] {
                    let n = moved_crop(c, hold, by, whole, shape);
                    assert!(n.x + n.width <= 1920 && n.y + n.height <= 1080 && n.width >= 2 && n.width % 2 + n.height % 2 + n.x % 2 + n.y % 2 == 0, "{n:?}");
                    if let Some((a, b)) = shape {
                        let off = f64::from(n.width) / f64::from(n.height) / (f64::from(a) / f64::from(b));
                        assert!((0.9..1.1).contains(&off), "{hold:?} {by:?} {n:?}");
                    }
                }
            }
        }
    }
}
