//! Kinescope's window. Recording happens in the background service, so closing the window stops nothing.

mod app;
mod audio_page;
mod camera_page;
mod client;
mod crop;
mod editor;
mod files;
mod folders;
mod format_page;
mod gallery_page;
mod games_page;
mod keys_page;
mod overlay_page;
mod record_page;
mod replay_page;
mod settings_page;
mod shortcuts;
mod stream_page;
mod timeline;
mod tracks;
mod view;
mod widgets;

use adw::prelude::*;
use app::App;
use client::{Client, Signal};
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

const ID: &str = "io.github.nykouu.Kinescope";
fn main() -> glib::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("kinescope {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    gio::resources_register_include!("kinescope.gresource").expect("built in");
    let gtk_app = adw::Application::builder().application_id(ID).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    gtk_app.connect_startup(|app| {
        shortcuts::set_up(app);
        editor::tidy();
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().expect("a display"), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        gtk::Window::set_default_icon_name(ID);
    });
    let app: Rc<RefCell<Option<App>>> = Rc::default();
    gtk_app.connect_command_line(move |gtk_app, line| {
        // Without a window the old one is gone, and only an editor may be left.
        let old = app.borrow().clone().filter(|a| a.window.application().is_some());
        let app = old.unwrap_or_else(|| app.borrow_mut().insert(open(gtk_app)).clone());
        // From a click on a notification. Only the editor opens then.
        if let [_, option, path, ..] = &line.arguments()[..] {
            if option == "--edit" {
                let a = app.clone();
                editor::open(&app, std::path::Path::new(path), move || a.refresh());
                return glib::ExitCode::SUCCESS;
            }
        }
        if line.arguments().iter().any(|a| a == "--settings") {
            app.go("settings", "");
        }
        app.window.present();
        glib::ExitCode::SUCCESS
    });
    gtk_app.connect_window_removed(|gtk_app, _| {
        // A main window that never showed up, behind an editor, would keep the program running unseen.
        let g = gtk_app.clone();
        glib::idle_add_local_once(move || {
            let windows = g.windows();
            if !windows.iter().any(|w| w.is_visible()) {
                windows.iter().for_each(|w| w.destroy());
            }
        });
    });
    gtk_app.run()
}

fn open(gtk_app: &adw::Application) -> App {
    let toasts = adw::ToastOverlay::new();
    let window = adw::ApplicationWindow::builder()
        .application(gtk_app)
        .title("Kinescope")
        .default_width(940)
        .default_height(680)
        .width_request(360)
        .height_request(320)
        .content(&toasts)
        .build();
    let app = App::new(window.clone(), toasts.clone());

    let menu = gio::Menu::new();
    let main = gio::Menu::new();
    main.append(Some("Keyboard Shortcuts"), Some("app.shortcuts"));
    main.append(Some("About Kinescope"), Some("win.about"));
    menu.append_section(None, &main);
    let end = gio::Menu::new();
    end.append(Some("Quit and Stop Recording"), Some("win.quit"));
    menu.append_section(None, &end);
    let header = adw::HeaderBar::new();
    header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu).primary(true).tooltip_text("Main Menu").build());

    let pages = settings_page::Pages::new(&app);
    let tabs = adw::ViewStack::new();
    tabs.add_titled_with_icon(&gallery_page::build(&app), Some("gallery"), "Gallery", "view-grid-symbolic");
    tabs.add_titled_with_icon(&record_page::build(&app), Some("record"), "Record", "media-record-symbolic");
    tabs.add_titled_with_icon(&stream_page::build(&app), Some("stream"), "Stream", "kinescope-stream-symbolic");
    tabs.add_titled_with_icon(&pages.split, Some("settings"), "Settings", "emblem-system-symbolic");
    let switcher = adw::ViewSwitcher::builder().stack(&tabs).policy(adw::ViewSwitcherPolicy::Wide).build();
    header.set_title_widget(Some(&switcher));
    let bottom = adw::ViewSwitcherBar::builder().stack(&tabs).build();
    let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text("Back").visible(false).build();
    header.pack_start(&back);

    let banner = adw::Banner::builder().title("The background service is not running").button_label("Start").build();
    let body = adw::ToolbarView::new();
    body.add_top_bar(&header);
    body.add_top_bar(&banner);
    body.add_bottom_bar(&bottom);
    body.set_content(Some(&tabs));
    toasts.set_child(Some(&body));

    // In a narrow window the tabs move to the bottom, and the settings are a list first.
    let title = adw::WindowTitle::new("Gallery", "");
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 640.0, adw::LengthUnit::Sp));
    narrow.add_setter(&header, "title-widget", Some(&title.to_value()));
    narrow.add_setter(&bottom, "reveal", Some(&true.to_value()));
    narrow.add_setter(&pages.split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow);
    let retitle = {
        let (tabs, pages, title, back) = (tabs.clone(), pages.clone(), title.clone(), back.clone());
        move || {
            let inside = tabs.visible_child_name().as_deref() == Some("settings") && pages.split.is_collapsed() && pages.split.shows_content();
            back.set_visible(inside);
            let tab = tabs.visible_child().and_then(|c| tabs.page(&c).title()).unwrap_or_default();
            title.set_title(&if inside { pages.title() } else { tab.into() });
        }
    };
    let f = retitle.clone();
    tabs.connect_visible_child_notify(move |_| f());
    let f = retitle.clone();
    pages.split.connect_collapsed_notify(move |_| f());
    let f = retitle.clone();
    pages.split.connect_show_content_notify(move |_| f());
    let p = pages.clone();
    back.connect_clicked(move |_| p.split.set_show_content(false));
    *app.navigate.borrow_mut() = Some(Rc::new(move |tab: &str, page: &str| {
        tabs.set_visible_child_name(tab);
        pages.show(page);
        retitle();
    }));

    let action = |name: &str, f: Box<dyn Fn(&App)>| {
        let (act, a) = (gio::SimpleAction::new(name, None), app.clone());
        act.connect_activate(move |_, _| f(&a));
        window.add_action(&act);
    };
    shortcuts::actions(&app);
    action("about", Box::new(about));
    action(
        "quit",
        Box::new(|app| {
            let app = app.clone();
            glib::spawn_future_local(async move {
                if let Some(c) = app.client() {
                    c.quit().await;
                }
                app.window.close();
            });
        }),
    );

    let b = banner.clone();
    app.watch(move |app| {
        // Not before the first try to connect is over
        if app.client().is_some() {
            b.set_revealed(false);
        }
    });
    let (a, b) = (app.clone(), banner.clone());
    banner.connect_button_clicked(move |_| {
        connect(&a, &b);
    });
    connect(&app, &banner);
    app
}

fn connect(app: &App, banner: &adw::Banner) {
    let (app, banner) = (app.clone(), banner.clone());
    glib::spawn_future_local(async move {
        match Client::connect().await {
            Ok(client) => {
                let a = app.clone();
                client.on_signal(move |s| tell(&a, s));
                app.connect(client);
                // While somebody looks at the window, it shows what happened itself.
                let a = app.clone();
                let look = move || {
                    let a = a.clone();
                    glib::spawn_future_local(async move {
                        if let Some(c) = a.client() {
                            c.set_watched(a.window.is_active() && a.window.is_visible()).await;
                        }
                    });
                };
                look();
                app.window.connect_is_active_notify(move |_| look());
            }
            Err(e) => app.toast(&e),
        }
        banner.set_revealed(app.client().is_none());
        let b = banner.clone();
        app.watch(move |app| b.set_revealed(app.client().is_none()));
    });
}

fn tell(app: &App, signal: Signal) {
    match signal {
        Signal::Saved { path, kind } => {
            app.saves.set(app.saves.get() + 1);
            app.refresh();
            let title = match kind.as_str() {
                "replay" => "Replay saved",
                "screenshot" => "Screenshot saved",
                _ => "Recording saved",
            };
            let toast = adw::Toast::builder().title(title).button_label("Open").timeout(6).build();
            let a = app.clone();
            toast.connect_button_clicked(move |_| {
                if kind == "screenshot" {
                    return gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(Some(&a.window), gio::Cancellable::NONE, |_| {});
                }
                let a2 = a.clone();
                editor::open(&a, path.as_ref(), move || a2.refresh());
            });
            app.toasts.add_toast(toast);
        }
        Signal::Problem { message } => app.toast(&message),
    }
}

fn about(app: &App) {
    let about = adw::AboutDialog::builder()
        .application_name("Kinescope")
        .application_icon(ID)
        .developer_name("nykouu")
        .version(env!("CARGO_PKG_VERSION"))
        .website("https://github.com/nykouu/kinescope")
        .license_type(gtk::License::Gpl30)
        .build();
    about.add_acknowledgement_section(Some("Recording Engine"), &["GPU Screen Recorder by dec05eba https://git.dec05eba.com/gpu-screen-recorder/about/"]);
    about.add_acknowledgement_section(Some("Removes the Background"), &["MediaPipe Selfie Segmentation by Google https://ai.google.dev/edge/mediapipe"]);
    about.present(Some(&app.window));
}
