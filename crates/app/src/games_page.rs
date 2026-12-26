use crate::app::App;
use crate::record_page::length;
use crate::tracks::ask_name;
use crate::widgets::{group, page, switch};
use adw::prelude::*;
use gtk::{gio, glib};
use kinescope_core::settings::{Game, Quality};
use kinescope_core::{clips, games};
use std::cell::RefCell;
use std::rc::Rc;

const LENGTHS: [u32; 8] = [15, 30, 60, 120, 300, 600, 1200, 1800];
const RATES: [u32; 5] = [30, 60, 90, 120, 144];

pub fn build(app: &App) -> gtk::Widget {
    let when = group("Instant Replay");
    when.add(&switch(
        app,
        "Only While a Game Runs",
        "It has to be switched on, and then starts and stops by itself",
        |s| s.replay.only_in_games,
        |s, on| s.replay.only_in_games = on,
    ));
    page(&[when.upcast_ref(), list(app).upcast_ref()]).upcast()
}

fn list(app: &App) -> adw::PreferencesGroup {
    let group = group("Settings for Single Games");
    group.set_description(Some("Games from Steam, Lutris and Heroic are noticed by themselves."));
    let add =
        gtk::Button::builder().child(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label("Add Game").build()).css_classes(["flat"]).build();
    let a = app.clone();
    add.connect_clicked(move |_| choose(&a));
    group.set_header_suffix(Some(&add));
    // The games there, unless it is still empty, and their rows
    let shown: RefCell<(Option<Vec<Game>>, Vec<gtk::Widget>)> = RefCell::default();
    let g = group.clone();
    app.watch(move |app| {
        let games = app.settings().games;
        let same = |a: &[Game], b: &[Game]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.name == b.name);
        let mut shown = shown.borrow_mut();
        if shown.0.as_deref().is_some_and(|s| same(s, &games)) {
            for (w, game) in shown.1.iter().zip(&games) {
                if let Some(row) = w.downcast_ref::<adw::ExpanderRow>() {
                    row.set_subtitle(&about(game));
                }
            }
        } else {
            shown.1.drain(..).for_each(|w| g.remove(&w));
            shown.1 = games.iter().map(|game| one(app, game).upcast()).collect();
            if games.is_empty() {
                shown.1.push(adw::ActionRow::builder().title("No Games Yet").subtitle("All games use the usual settings").build().upcast());
            }
            shown.1.iter().for_each(|w| g.add(w));
        }
        shown.0 = Some(games);
    });
    group
}

fn quality(q: Quality) -> &'static str {
    match q {
        Quality::Medium => "Medium",
        Quality::High => "High",
        Quality::VeryHigh => "Very High",
        Quality::Ultra => "Ultra",
    }
}

fn about(g: &Game) -> String {
    let parts = [
        g.replay.map(|on| if on { "Replay always on".to_owned() } else { "No replay".into() }),
        g.seconds.map(|s| format!("Last {}", length(s))),
        g.quality.map(|q| format!("{} quality", quality(q))),
        g.fps.map(|f| format!("{f} fps")),
    ];
    let text = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
    if text.is_empty() {
        "As usual".into()
    } else {
        text
    }
}

fn one(app: &App, game: &Game) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder().title(glib::markup_escape_text(&game.name)).subtitle(about(game)).build();
    let name = Rc::new(game.name.clone());
    let remove = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove").css_classes(["flat"]).valign(gtk::Align::Center).build();
    let (a, n) = (app.clone(), name.clone());
    remove.connect_clicked(move |_| {
        let (a, n) = (a.clone(), n.clone());
        glib::idle_add_local_once(move || a.change(|s| s.games.retain(|g| g.name != *n)));
    });
    row.add_suffix(&remove);

    /// A list where the first entry means: nothing special.
    fn choice<T: PartialEq + Clone + 'static>(
        app: &App,
        name: &Rc<String>,
        title: &str,
        now: &Option<T>,
        options: Vec<(T, String)>,
        set: fn(&mut Game, Option<T>),
    ) -> adw::ComboRow {
        let mut labels = vec!["As Usual".to_owned()];
        let mut options = options;
        // Something else from the settings file
        if let Some(v) = now.as_ref().filter(|v| !options.iter().any(|(o, _)| o == *v)) {
            options.push((v.clone(), "Custom".into()));
        }
        labels.extend(options.iter().map(|(_, l)| l.clone()));
        let names: Vec<&str> = labels.iter().map(String::as_str).collect();
        let row = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&names)).build();
        row.set_selected(now.as_ref().and_then(|v| options.iter().position(|(o, _)| o == v)).map_or(0, |i| i as u32 + 1));
        let (a, name) = (app.clone(), name.clone());
        row.connect_selected_notify(move |r| {
            let value = (r.selected() as usize).checked_sub(1).and_then(|i| options.get(i)).map(|(v, _)| v.clone());
            a.change(|s| {
                if let Some(g) = s.games.iter_mut().find(|g| g.name == *name) {
                    set(g, value);
                }
            });
        });
        row
    }
    let capital = |s: String| s.split(' ').map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ");
    row.add_row(&choice(app, &name, "Instant Replay", &game.replay, vec![(true, "Always On".into()), (false, "Off".into())], |g, v| g.replay = v));
    row.add_row(&choice(app, &name, "Replay Length", &game.seconds, LENGTHS.map(|l| (l, capital(length(l)))).to_vec(), |g, v| g.seconds = v));
    let qualities = [Quality::Medium, Quality::High, Quality::VeryHigh, Quality::Ultra].map(|q| (q, quality(q).to_owned())).to_vec();
    row.add_row(&choice(app, &name, "Quality", &game.quality, qualities, |g, v| g.quality = v));
    row.add_row(&choice(app, &name, "Frames per Second", &game.fps, RATES.map(|r| (r, r.to_string())).to_vec(), |g, v| g.fps = v));
    row
}

fn choose(app: &App) {
    let list = adw::PreferencesPage::new();
    let bar = adw::ToolbarView::new();
    bar.add_top_bar(&adw::HeaderBar::new());
    bar.set_content(Some(&list));
    let dialog = adw::Dialog::builder().title("Add Game").content_width(460).content_height(540).child(&bar).build();
    let pick = {
        let (app, dialog) = (app.clone(), dialog.clone());
        move |name: String| {
            // The same name as the folder of its clips would get
            app.change(|s| {
                if !s.games.iter().any(|g| g.name == name) {
                    s.games.push(Game { name, ..Default::default() });
                }
            });
            dialog.close();
        }
    };
    let (a, p) = (app.clone(), pick.clone());
    let other = adw::PreferencesGroup::new();
    let enter = adw::ActionRow::builder().title("Another Game…").subtitle("Its name as Steam, Lutris or Heroic shows it").activatable(true).build();
    enter.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    enter.connect_activated(move |_| {
        ask_name(&a.window, "Which Game?", "Add", "", p.clone());
    });
    other.add(&enter);
    list.add(&other);

    let a = app.clone();
    glib::spawn_future_local(async move {
        let settings = a.settings();
        let have: Vec<String> = settings.games.iter().map(|g| g.name.clone()).collect();
        let found = gio::spawn_blocking(move || {
            let running: Vec<String> = games::running().into_iter().collect();
            let mut known = games::installed();
            for c in clips::find(&settings, false) {
                // A folder can lack characters that the real name has.
                if !c.game.is_empty() && !known.iter().any(|k| games::folder(k).as_ref() == Some(&c.game)) {
                    known.push(c.game);
                }
            }
            known.sort_by_key(|n| n.to_lowercase());
            known.retain(|n| !running.contains(n));
            (running, known)
        });
        let (running, known) = found.await.unwrap_or_default();
        for (title, names) in [("Running Now", running), ("Installed or Recorded Before", known)] {
            let names: Vec<_> = names.into_iter().filter(|n| !have.contains(n)).collect();
            if names.is_empty() {
                continue;
            }
            let g = adw::PreferencesGroup::builder().title(title).build();
            for name in names {
                let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).activatable(true).build();
                row.add_suffix(&gtk::Image::from_icon_name("list-add-symbolic"));
                let p = pick.clone();
                row.connect_activated(move |_| p(name.clone()));
                g.add(&row);
            }
            list.add(&g);
        }
    });
    dialog.present(Some(&app.window));
}
