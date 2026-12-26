//! Lets somebody draw the area to record: kinescope-overlay --select-area. Prints it as X,Y,WIDTH,HEIGHT.

use adw::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Anything smaller was more likely a click.
const SMALLEST: f64 = 32.0;

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder().application_id("io.github.nykouu.Kinescope.Area").flags(gtk::gio::ApplicationFlags::NON_UNIQUE).build();
    let area = Rc::new(Cell::new(None));
    let a = area.clone();
    app.connect_activate(move |app| {
        super::look();
        let display = gdk::Display::default().expect("a display");
        let windows: Rc<RefCell<Vec<gtk::ApplicationWindow>>> = Rc::default();
        for monitor in display.monitors().iter::<gdk::Monitor>().flatten() {
            let window = one(app, &monitor, &a, &windows);
            windows.borrow_mut().push(window);
        }
        windows.borrow().iter().for_each(|w| w.present());
    });
    app.run_with_args::<&str>(&[]);
    match area.get() {
        Some((x, y, w, h)) => {
            println!("{x},{y},{w},{h}");
            glib::ExitCode::SUCCESS
        }
        None => glib::ExitCode::FAILURE,
    }
}

type Rect = (i32, i32, i32, i32);
type Drawn = Option<(f64, f64, f64, f64)>;

/// A window that covers one display.
fn one(
    app: &adw::Application,
    monitor: &gdk::Monitor,
    result: &Rc<Cell<Option<Rect>>>,
    all: &Rc<RefCell<Vec<gtk::ApplicationWindow>>>,
) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::builder().application(app).title("Select an Area").decorated(false).css_classes(["k-overlay"]).build();
    let drawn: Rc<Cell<Drawn>> = Rc::default();
    let canvas = gtk::DrawingArea::builder().hexpand(true).vexpand(true).css_classes(["k-area"]).build();
    canvas.set_cursor_from_name(Some("crosshair"));
    let d = drawn.clone();
    canvas.set_draw_func(move |area, cr, w, h| {
        cr.set_source_rgba(0.0, 0.0, 0.02, 0.45);
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        cr.rectangle(0.0, 0.0, w.into(), h.into());
        let c = area.color();
        if let Some((x, y, w, h)) = d.get() {
            cr.rectangle(x, y, w, h);
            let _ = cr.fill();
            cr.set_source_rgb(c.red().into(), c.green().into(), c.blue().into());
            cr.set_line_width(2.0);
            cr.rectangle(x, y, w, h);
            let _ = cr.stroke();
        } else {
            let _ = cr.fill();
        }
    });
    let hint = gtk::Label::builder().label("Drag to select an area. Press Escape to cancel.").css_classes(["k-panel", "k-hint"]).build();
    hint.set_halign(gtk::Align::Center);
    hint.set_valign(gtk::Align::Start);
    hint.set_can_target(false);
    let over = gtk::Overlay::builder().child(&canvas).build();
    over.add_overlay(&hint);
    window.set_child(Some(&over));

    let end = {
        let all = all.clone();
        move || all.borrow().iter().for_each(|w| w.close())
    };
    let drag = gtk::GestureDrag::new();
    let rect = |g: &gtk::GestureDrag, dx: f64, dy: f64| {
        let (x, y) = g.start_point()?;
        let widget = g.widget()?;
        let (w, h) = (f64::from(widget.width()), f64::from(widget.height()));
        let (x2, y2) = ((x + dx).clamp(0.0, w), (y + dy).clamp(0.0, h));
        Some((x.min(x2).round(), y.min(y2).round(), (x - x2).abs().round(), (y - y2).abs().round()))
    };
    let (d, c, l) = (drawn.clone(), canvas.clone(), hint.clone());
    drag.connect_drag_update(move |g, dx, dy| {
        d.set(rect(g, dx, dy));
        if let Some((_, _, w, h)) = d.get() {
            l.set_label(&format!("{w} × {h}"));
        }
        c.queue_draw();
    });
    let (d, c, r, origin, e) = (drawn, canvas.clone(), result.clone(), monitor.geometry(), end.clone());
    drag.connect_drag_end(move |g, dx, dy| {
        d.set(rect(g, dx, dy).filter(|(_, _, w, h)| *w >= SMALLEST && *h >= SMALLEST));
        c.queue_draw();
        if let Some((x, y, w, h)) = d.get() {
            // Where it is on the whole desktop
            r.set(Some((origin.x() + x as i32, origin.y() + y as i32, w as i32, h as i32)));
            e();
        }
    });
    canvas.add_controller(drag);
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            end();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    super::cover(&window, monitor);
    window
}
