//! Kinescope's window. Recording happens in the background service, so closing the window stops nothing.

mod app;
mod audio_page;
mod client;
mod editor;
mod folders;
mod format_page;
mod gallery_page;
mod games_page;
mod overlay_page;
mod record_page;
mod replay_page;
mod stream_page;
mod tracks;
mod widgets;

use adw::prelude::*;
use app::App;
use client::{Client, Signal};
use gtk::{gio, glib};

const ID: &str = "io.github.nykouu.Kinescope";
type Page = (&'static str, &'static str, fn(&App) -> gtk::Widget);
const PAGES: [Page; 8] = [
    ("Record", "media-record-symbolic", record_page::build),
    ("Stream", "kinescope-stream-symbolic", stream_page::build),
    ("Format", "kinescope-format-symbolic", format_page::build),
    ("Audio", "kinescope-audio-symbolic", audio_page::build),
    ("Instant Replay", "document-open-recent-symbolic", replay_page::build),
    ("Games", "input-gaming-symbolic", games_page::build),
    ("Overlay", "kinescope-overlay-symbolic", overlay_page::build),
    ("Gallery", "view-grid-symbolic", gallery_page::build),
];

fn main() -> glib::ExitCode {
    gio::resources_register_include!("kinescope.gresource").expect("built in");
    let gtk_app = adw::Application::builder().application_id(ID).build();
    gtk_app.connect_startup(|_| {
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().expect("a display"), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        gtk::Window::set_default_icon_name(ID);
    });
    gtk_app.connect_activate(|gtk_app| match gtk_app.active_window() {
        Some(w) => w.present(),
        None => open(gtk_app),
    });
    gtk_app.run()
}

fn open(gtk_app: &adw::Application) {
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

    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(150).build();
    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    for (title, icon, build) in PAGES {
        stack.add_named(&build(&app), Some(title));
        let line = gtk::Box::builder().spacing(12).build();
        line.append(&gtk::Image::from_icon_name(icon));
        line.append(&gtk::Label::new(Some(title)));
        list.append(&line);
    }

    let menu = gio::Menu::new();
    let main = gio::Menu::new();
    main.append(Some("About Kinescope"), Some("win.about"));
    menu.append_section(None, &main);
    let end = gio::Menu::new();
    end.append(Some("Quit and Stop Recording"), Some("win.quit"));
    menu.append_section(None, &end);
    let header = adw::HeaderBar::new();
    header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu).primary(true).tooltip_text("Main Menu").build());

    let side = adw::ToolbarView::new();
    side.add_top_bar(&adw::HeaderBar::new());
    side.set_content(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build()));
    let banner = adw::Banner::builder().title("The background service is not running").button_label("Start").build();
    let body = adw::ToolbarView::new();
    body.add_top_bar(&header);
    body.add_top_bar(&banner);
    body.set_content(Some(&stack));
    let content = adw::NavigationPage::new(&body, PAGES[0].0);
    let split = adw::NavigationSplitView::builder()
        .sidebar(&adw::NavigationPage::new(&side, "Kinescope"))
        .content(&content)
        .min_sidebar_width(200.0)
        .max_sidebar_width(240.0)
        .show_content(true)
        .build();
    toasts.set_child(Some(&split));
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 640.0, adw::LengthUnit::Sp));
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow);

    let (st, sp) = (stack.clone(), split.clone());
    list.connect_row_selected(move |_, row| {
        if let Some((title, _, _)) = row.and_then(|r| PAGES.get(r.index() as usize)) {
            st.set_visible_child_name(title);
            content.set_title(title);
            sp.set_show_content(true);
        }
    });
    // A click on the page that is already selected has to open it too, when there is only room for one.
    list.connect_row_activated(move |_, _| split.set_show_content(true));
    list.select_row(list.row_at_index(0).as_ref());

    let action = |name: &str, f: Box<dyn Fn(&App)>| {
        let (act, a) = (gio::SimpleAction::new(name, None), app.clone());
        act.connect_activate(move |_, _| f(&a));
        window.add_action(&act);
    };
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
    window.present();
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
    about.present(Some(&app.window));
}
