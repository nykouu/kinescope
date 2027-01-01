//! All clips, by game or by date.

use crate::app::App;
use crate::editor;
use crate::files;
use crate::tracks::ask_name;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kinescope_core::clips::{self, Clip, Kind};
use kinescope_core::trash;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

/// More only when asked for, as each clip needs a picture.
const AT_ONCE: usize = 120;
const NO_GAME: &str = "No Game";

struct Waiting {
    clip: Clip,
    picture: glib::WeakRef<gtk::Picture>,
    length: glib::WeakRef<gtk::Label>,
}

struct State {
    app: App,
    clips: RefCell<Vec<Clip>>,
    /// The picture and length by the clip's key. None: it can't be read
    known: RefCell<HashMap<String, Option<(gdk::Texture, f64)>>>,
    queue: RefCell<VecDeque<Waiting>>,
    working: Cell<bool>,
    scanning: Cell<bool>,
    again: Cell<bool>,
    kind: Cell<Option<Kind>>,
    /// Empty: all of them
    game: RefCell<Option<String>>,
    text: RefCell<String>,
    by_date: Cell<bool>,
    order: RefCell<String>,
    limit: Cell<usize>,
    list: gtk::Box,
    stack: gtk::Stack,
    nothing: adw::StatusPage,
    games: gtk::DropDown,
    filling: Cell<bool>,
    summary: gtk::Label,
    /// The clips that are picked, while somebody picks
    picked: RefCell<Option<Vec<Clip>>>,
    /// What went to the trash each time, to bring it back, and the message about it
    gone: RefCell<Vec<(Vec<PathBuf>, adw::Toast)>>,
    bar: gtk::ActionBar,
    count: gtk::Label,
}

#[derive(Clone)]
struct Gallery(Rc<State>);

type ForClip = Rc<dyn Fn(&Gallery, &Clip)>;
type ForChoice = Rc<dyn Fn(&Gallery, &str)>;

impl std::ops::Deref for Gallery {
    type Target = State;
    fn deref(&self) -> &State {
        &self.0
    }
}

pub fn build(app: &App) -> gtk::Widget {
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_bottom(24).build();
    let nothing = adw::StatusPage::new();
    let stack = gtk::Stack::builder().vexpand(true).build();
    let g = Gallery(Rc::new(State {
        app: app.clone(),
        clips: RefCell::default(),
        known: RefCell::default(),
        queue: RefCell::default(),
        working: Cell::default(),
        scanning: Cell::default(),
        again: Cell::default(),
        kind: Cell::default(),
        game: RefCell::default(),
        text: RefCell::default(),
        by_date: Cell::default(),
        order: RefCell::new("newest".into()),
        limit: Cell::new(AT_ONCE),
        list: list.clone(),
        stack: stack.clone(),
        nothing: nothing.clone(),
        games: gtk::DropDown::from_strings(&["All Games"]),
        filling: Cell::default(),
        summary: gtk::Label::builder().css_classes(["caption", "dim-label"]).build(),
        picked: RefCell::default(),
        gone: RefCell::default(),
        bar: gtk::ActionBar::builder().revealed(false).build(),
        count: gtk::Label::builder().css_classes(["heading"]).build(),
    }));

    let search = gtk::SearchEntry::builder().placeholder_text("Search Clips").hexpand(true).build();
    *app.search.borrow_mut() = Some(search.clone());
    let me = g.clone();
    search.connect_search_changed(move |e| {
        *me.text.borrow_mut() = e.text().trim().to_lowercase();
        me.fill();
    });
    let undo = gio::SimpleAction::new("undo-trash", None);
    let me = g.clone();
    undo.connect_activate(move |_, _| {
        // While somebody types, it is for the text.
        let text = gtk::prelude::GtkWindowExt::focus(&me.app.window).and_downcast::<gtk::Text>().filter(|t| !t.text().is_empty());
        match text {
            Some(t) => drop(t.activate_action("text.undo", None)),
            None => me.bring_back(None),
        }
    });
    app.window.add_action(&undo);
    let first = gtk::Box::builder().spacing(6).build();
    first.append(&search);

    const KINDS: [(Option<Kind>, &str); 5] = [
        (None, "All Kinds"),
        (Some(Kind::Replay), "Replays"),
        (Some(Kind::Recording), "Recordings"),
        (Some(Kind::Trimmed), "Trimmed"),
        (Some(Kind::Screenshot), "Screenshots"),
    ];
    let kinds = gtk::DropDown::from_strings(&KINDS.map(|(_, name)| name));
    kinds.set_tooltip_text(Some("Kind"));
    let me = g.clone();
    kinds.connect_selected_notify(move |d| {
        let kind = KINDS.get(d.selected() as usize).and_then(|(k, _)| *k);
        if me.kind.replace(kind) != kind {
            me.fill();
        }
    });
    let me = g.clone();
    g.games.connect_selected_notify(move |d| {
        if !me.filling.get() {
            let name = d.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string());
            *me.game.borrow_mut() = if d.selected() == 0 { None } else { name.map(|n| if n == NO_GAME { String::new() } else { n }) };
            me.fill();
        }
    });
    g.games.set_tooltip_text(Some("Game"));
    // Long names are shortened, or they would make the window wide.
    let names = gtk::SignalListItemFactory::new();
    names.connect_setup(|_, item| {
        let label = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).width_chars(8).max_width_chars(20).build();
        item.downcast_ref::<gtk::ListItem>().expect("a list item").set_child(Some(&label));
    });
    names.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a list item");
        if let (Some(label), Some(text)) = (item.child().and_downcast::<gtk::Label>(), item.item().and_downcast::<gtk::StringObject>()) {
            label.set_label(&text.string());
        }
    });
    g.games.set_factory(Some(&names));
    let second = gtk::Box::builder().spacing(6).build();
    second.append(&kinds);
    second.append(&g.games);
    first.append(&g.menu());

    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build();
    let wait = adw::StatusPage::builder().title("Looking for Clips").build();
    stack.add_named(&wait, Some("wait"));
    stack.add_named(&nothing, Some("nothing"));
    stack.add_named(&scroll, Some("clips"));

    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(12).margin_start(18).margin_end(18).margin_bottom(6).build();
    page.append(&g.old_ones());
    page.append(&first);
    page.append(&second);
    page.append(&stack);
    page.append(&g.summary);
    g.fill_bar();
    page.append(&g.bar);

    let me = g.clone();
    page.connect_map(move |_| me.look());
    // Something may have been changed in a file manager meanwhile.
    let (me, p) = (g.clone(), page.downgrade());
    app.window.connect_is_active_notify(move |w| {
        if w.is_active() && p.upgrade().is_some_and(|p| p.is_mapped()) {
            me.look();
        }
    });
    let (me, p) = (g.clone(), page.downgrade());
    let before = RefCell::new(None);
    app.watch(move |app| {
        let s = app.settings();
        let now = Some((s.recordings(), s.replays(), s.trimmed(), s.screenshots(), app.recording(), app.saves.get()));
        if before.replace(now.clone()) != now && p.upgrade().is_some_and(|p| p.is_mapped()) {
            me.look();
        }
    });
    page.upcast()
}

/// The number of clips that belong together, and their name
struct Group {
    name: String,
    clips: Vec<Clip>,
}

impl Gallery {
    /// Reads the folders again.
    fn look(&self) {
        if self.scanning.replace(true) {
            self.again.set(true);
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            let settings = me.app.settings();
            let recording = !matches!(me.app.recording().as_str(), "" | "off");
            let clips = gio::spawn_blocking(move || {
                let clips = clips::find(&settings, recording);
                if !recording {
                    clips::tidy(&clips);
                }
                clips
            });
            let clips = clips.await.unwrap_or_default();
            let first = me.stack.visible_child_name().as_deref() == Some("wait");
            if first || *me.clips.borrow() != clips {
                if let Some(p) = me.picked.borrow_mut().as_mut() {
                    p.retain(|c| clips.contains(c));
                }
                *me.clips.borrow_mut() = clips;
                me.show_count();
                me.fill_games();
                me.fill();
            }
            me.scanning.set(false);
            if me.again.take() {
                me.look();
            }
        });
    }

    /// The games, the one with the newest clip first.
    fn all_games(&self) -> Vec<String> {
        let mut games: Vec<String> = Vec::new();
        for c in self.clips.borrow().iter() {
            if !c.game.is_empty() && !games.contains(&c.game) {
                games.push(c.game.clone());
            }
        }
        games
    }

    fn fill_games(&self) {
        let games = self.all_games();
        let mut names = vec!["All Games"];
        names.extend(games.iter().map(String::as_str));
        if !games.is_empty() && self.clips.borrow().iter().any(|c| c.game.is_empty()) {
            names.push(NO_GAME);
        }
        let wanted = self.game.borrow().clone();
        let at = wanted.as_ref().and_then(|g| names.iter().position(|n| n == g || (g.is_empty() && *n == NO_GAME)));
        self.filling.set(true);
        self.games.set_model(Some(&gtk::StringList::new(&names)));
        self.games.set_selected(at.unwrap_or(0) as u32);
        self.games.set_visible(!games.is_empty());
        self.filling.set(false);
        if at.is_none() {
            *self.game.borrow_mut() = None;
        }
    }

    fn shown(&self) -> Vec<Clip> {
        let (text, game) = (self.text.borrow(), self.game.borrow());
        let mut clips: Vec<Clip> = self
            .clips
            .borrow()
            .iter()
            .filter(|c| self.kind.get().is_none_or(|k| k == c.kind) && game.as_ref().is_none_or(|g| *g == c.game))
            .filter(|c| text.split_whitespace().all(|w| c.title().to_lowercase().contains(w) || c.game.to_lowercase().contains(w)))
            .cloned()
            .collect();
        match self.order.borrow().as_str() {
            "oldest" => clips.reverse(),
            "name" => clips.sort_by_key(|c| c.title().to_lowercase()),
            "largest" => clips.sort_by_key(|c| std::cmp::Reverse(c.size)),
            _ => {}
        }
        clips
    }

    fn fill(&self) {
        while let Some(old) = self.list.first_child() {
            self.list.remove(&old);
        }
        self.queue.borrow_mut().clear();
        let mut clips = self.shown();
        let count = clips.len();
        let size: u64 = clips.iter().map(|c| c.size).sum();
        self.summary.set_label(&if count == 0 { String::new() } else { format!("{}, {}", many(count), glib::format_size(size)) });
        if count == 0 {
            let none = self.clips.borrow().is_empty();
            self.nothing.set_icon_name(Some(if none { "view-grid-symbolic" } else { "edit-find-symbolic" }));
            self.nothing.set_title(if none { "No Clips Yet" } else { "No Clips Found" });
            self.nothing.set_description(none.then_some("Recordings and replays show up here"));
            return self.stack.set_visible_child_name("nothing");
        }
        clips.truncate(self.limit.get());
        let shown = clips.len();
        let mut groups: Vec<Group> = Vec::new();
        // Without any games, their headings would only be in the way.
        let headings = self.by_date.get() || !self.all_games().is_empty();
        for c in clips {
            let name = match (headings, self.by_date.get()) {
                (false, _) => String::new(),
                (_, true) => day(&c),
                _ if c.game.is_empty() => NO_GAME.into(),
                _ => c.game.clone(),
            };
            match groups.iter_mut().find(|g| g.name == name) {
                Some(g) => g.clips.push(c),
                None => groups.push(Group { name, clips: vec![c] }),
            }
        }
        groups.sort_by_key(|g| !self.by_date.get() && g.name == NO_GAME);
        for g in groups {
            if !g.name.is_empty() {
                let head = gtk::Box::builder().spacing(9).margin_top(6).build();
                head.append(&gtk::Label::builder().label(&g.name).css_classes(["title-4"]).ellipsize(gtk::pango::EllipsizeMode::End).build());
                head.append(&gtk::Label::builder().label(many(g.clips.len())).css_classes(["dim-label", "caption"]).valign(gtk::Align::Center).build());
                self.list.append(&head);
            }
            let flow = gtk::FlowBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .homogeneous(true)
                .min_children_per_line(1)
                .max_children_per_line(6)
                .column_spacing(12)
                .row_spacing(12)
                .valign(gtk::Align::Start)
                .build();
            for c in g.clips {
                let child = gtk::FlowBoxChild::builder().child(&self.card(c)).focusable(false).build();
                flow.append(&child);
            }
            self.list.append(&flow);
        }
        if count > shown {
            let more =
                gtk::Button::builder().label(format!("Show {} More", (count - shown).min(AT_ONCE))).halign(gtk::Align::Center).css_classes(["pill"]).build();
            let me = self.clone();
            more.connect_clicked(move |_| {
                me.limit.set(me.limit.get() + AT_ONCE);
                me.fill();
            });
            self.list.append(&more);
        }
        self.stack.set_visible_child_name("clips");
        self.work();
    }

    fn card(&self, clip: Clip) -> gtk::Box {
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).width_request(190).build();
        let picture = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).css_classes(["k-thumb"]).overflow(gtk::Overflow::Hidden).build();
        let length = gtk::Label::builder()
            .css_classes(["caption-heading", "numeric", "k-length"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .visible(false)
            .build();
        // On top of something empty, so the picture's own size doesn't matter.
        let over = gtk::Overlay::builder().child(&adw::Bin::builder().height_request(118).build()).build();
        over.add_overlay(&picture);
        over.add_overlay(&length);
        let is_picked = self.picked.borrow().as_ref().map(|p| p.contains(&clip));
        let check = gtk::CheckButton::builder()
            .css_classes(["selection-mode", "k-check"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .can_target(false)
            .focusable(false)
            .active(is_picked == Some(true))
            .visible(is_picked.is_some())
            .build();
        over.add_overlay(&check);
        let open = gtk::Button::builder()
            .child(&over)
            .css_classes(["flat", "k-clip"])
            .tooltip_text(if clip.kind == Kind::Screenshot { "Open" } else { "Play and Trim" })
            .build();
        open.update_property(&[gtk::accessible::Property::Label(&clip.title())]);
        let (me, c) = (self.clone(), clip.clone());
        open.connect_clicked(move |_| {
            let picking = me.picked.borrow().is_some();
            if !picking {
                return me.open(&c);
            }
            if let Some(p) = me.picked.borrow_mut().as_mut() {
                match p.iter().position(|x| *x == c) {
                    Some(i) => drop(p.remove(i)),
                    None => p.push(c.clone()),
                }
                check.set_active(p.contains(&c));
            }
            me.show_count();
        });
        card.append(&open);

        let line = gtk::Box::builder().spacing(3).build();
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).margin_start(3).build();
        let label = |text: &str, class: &str| {
            gtk::Label::builder()
                .label(text)
                .css_classes([class])
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(1)
                .hexpand(true)
                .tooltip_text(text)
                .build()
        };
        let name = label(&short(&clip), "heading");
        name.set_tooltip_text(Some(&clip.title()));
        words.append(&name);
        let about = label(&format!("{}, {}", date(&clip).format("%x").unwrap_or_default(), glib::format_size(clip.size)), "caption");
        about.add_css_class("dim-label");
        words.append(&about);
        line.append(&words);
        let more =
            gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("Clip Options").css_classes(["flat"]).valign(gtk::Align::Center).build();
        line.append(&more);
        card.append(&line);
        self.card_menu(&card, &more, &clip);

        let known = self.known.borrow().get(&clip.key()).cloned();
        match known {
            Some(Some((texture, seconds))) => {
                picture.set_paintable(Some(&texture));
                length.set_label(&clock(seconds));
                length.set_visible(seconds > 0.0);
            }
            Some(None) => {}
            None => self.queue.borrow_mut().push_back(Waiting { clip, picture: picture.downgrade(), length: length.downgrade() }),
        }
        card
    }

    fn card_menu(&self, card: &gtk::Box, more: &gtk::MenuButton, clip: &Clip) {
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let m = more.clone();
        click.connect_pressed(move |_, _, _, _| m.popup());
        card.add_controller(click);

        // Filled when it opens: there may be many clips, and the games change.
        let (me, clip, card) = (self.clone(), clip.clone(), card.downgrade());
        more.set_create_popup_func(move |more| {
            let Some(card) = card.upgrade() else { return };
            let actions = gio::SimpleActionGroup::new();
            let add = |name: &str, f: ForClip| {
                let (action, me, clip) = (gio::SimpleAction::new(name, None), me.clone(), clip.clone());
                action.connect_activate(move |_, _| {
                    let (f, me, clip) = (f.clone(), me.clone(), clip.clone());
                    glib::idle_add_local_once(move || f(&me, &clip));
                });
                actions.add_action(&action);
            };
            add("open", Rc::new(|me, c| me.open(c)));
            add("play", Rc::new(|me, c| me.launch(c)));
            add("show", Rc::new(|me, c| files::show(&c.path, Some(&me.app.window))));
            add(
                "rename",
                Rc::new(|me, c| {
                    let (me2, c2) = (me.clone(), c.clone());
                    ask_name(&me.app.window, "Rename Clip", "Rename", &c.title(), move |name| me2.done(clips::rename(&c2.path, &name)));
                }),
            );
            add(
                "new-game",
                Rc::new(|me, c| {
                    let (me2, c2) = (me.clone(), c.clone());
                    ask_name(&me.app.window, "Which Game Is This?", "Move", "", move |name| me2.done(clips::move_to_game(&me2.app.settings(), &c2, &name)));
                }),
            );
            add("trash", Rc::new(|me, c| me.trash(vec![c.clone()])));
            let game = gio::SimpleAction::new_stateful("game", Some(glib::VariantTy::STRING), &clip.game.to_variant());
            let (me2, c) = (me.clone(), clip.clone());
            game.connect_activate(move |_, to| {
                let (me, c, to) = (me2.clone(), c.clone(), to.and_then(|v| v.get::<String>()).unwrap_or_default());
                glib::idle_add_local_once(move || me.done(clips::move_to_game(&me.app.settings(), &c, &to)));
            });
            actions.add_action(&game);
            card.insert_action_group("clip", Some(&actions));

            let games = gio::Menu::new();
            let known = gio::Menu::new();
            for name in std::iter::once(String::new()).chain(me.all_games()) {
                let item = gio::MenuItem::new(Some(if name.is_empty() { NO_GAME } else { &name }), None);
                item.set_action_and_target_value(Some("clip.game"), Some(&name.to_variant()));
                known.append_item(&item);
            }
            games.append_section(None, &known);
            let other = gio::Menu::new();
            other.append(Some("Another Game…"), Some("clip.new-game"));
            games.append_section(None, &other);

            let menu = gio::Menu::new();
            let section = |items: &[(&str, &str)]| {
                let s = gio::Menu::new();
                items.iter().for_each(|(label, action)| s.append(Some(label), Some(action)));
                menu.append_section(None, &s);
                s
            };
            if clip.kind == Kind::Screenshot {
                section(&[("Open", "clip.play"), ("Show in Files", "clip.show")]);
            } else {
                section(&[("Trim…", "clip.open"), ("Open in Video Player", "clip.play"), ("Show in Files", "clip.show")]);
            }
            section(&[("Rename…", "clip.rename")]).append_submenu(Some("Game"), &games);
            section(&[("Move to Trash", "clip.trash")]);
            more.set_menu_model(Some(&menu));
        });
    }

    /// Offers to move clips from where earlier versions saved them.
    fn old_ones(&self) -> adw::Bin {
        let bin = adw::Bin::builder().visible(false).build();
        let line = gtk::Box::builder().spacing(12).css_classes(["card", "k-old"]).build();
        let text = gtk::Label::builder().xalign(0.0).wrap(true).hexpand(true).build();
        let go = gtk::Button::builder().label("Move Them").valign(gtk::Align::Center).build();
        line.append(&text);
        line.append(&go);
        bin.set_child(Some(&line));
        let (me, b) = (self.clone(), bin.clone());
        go.connect_clicked(move |_| {
            let (me, b) = (me.clone(), b.clone());
            b.set_visible(false);
            glib::spawn_future_local(async move {
                let settings = me.app.settings();
                match gio::spawn_blocking(move || clips::bring_along(&settings)).await {
                    Ok(Ok(n)) => me.app.toast(&format!("{} moved", many(n))),
                    Ok(Err(e)) => me.app.toast(&format!("Not all of them could be moved: {e}")),
                    Err(_) => {}
                }
                me.look();
            });
        });
        let b = bin.clone();
        let look = move |app: &App| {
            let (app, b, text) = (app.clone(), b.clone(), text.clone());
            glib::spawn_future_local(async move {
                // Not before the real settings are there
                if app.client().is_none() {
                    return;
                }
                let settings = app.settings();
                let n = gio::spawn_blocking(move || clips::left_behind(&settings).len()).await.unwrap_or(0);
                b.set_visible(n > 0);
                text.set_label(&format!("{} in the folders that Kinescope used before", if n == 1 { "1 clip is".into() } else { format!("{n} clips are") }));
            });
        };
        let last = RefCell::new(None);
        self.app.watch(move |app| {
            let s = app.settings();
            let now = Some((app.client().is_some(), s.recordings_folder, s.replays_folder, s.screenshots_folder));
            if last.replace(now.clone()) != now {
                look(app);
            }
        });
        bin
    }

    /// What can be done with several clips.
    fn fill_bar(&self) {
        let button = |label: &str, class: &str, f: Rc<dyn Fn(&Gallery)>| {
            let b = gtk::Button::builder().label(label).build();
            if !class.is_empty() {
                b.add_css_class(class);
            }
            let me = self.clone();
            b.connect_clicked(move |_| f(&me));
            b
        };
        self.bar.pack_start(&button("Cancel", "", Rc::new(|me| me.pick(false))));
        self.bar.pack_start(&button(
            "Select All",
            "",
            Rc::new(|me| {
                let all = me.shown();
                *me.picked.borrow_mut() = Some(all);
                me.fill();
                me.show_count();
            }),
        ));
        self.bar.set_center_widget(Some(&self.count));
        self.bar.pack_end(&button(
            "Trash",
            "destructive-action",
            Rc::new(|me| {
                let clips = me.picked.take().unwrap_or_default();
                me.pick(false);
                me.trash(clips);
            }),
        ));
        self.bar.pack_end(&button(
            "Set Game…",
            "",
            Rc::new(|me| {
                let me2 = me.clone();
                ask_name(&me.app.window, "Which Game Are These?", "Move", "", move |name| {
                    let clips = me2.picked.take().unwrap_or_default();
                    me2.pick(false);
                    let settings = me2.app.settings();
                    // All of them get their turn, whatever happens to one.
                    let mut failed = None;
                    for c in &clips {
                        failed = clips::move_to_game(&settings, c, &name).err().or(failed);
                    }
                    me2.app.toast(&match failed {
                        None => format!("{} moved to {name}", many(clips.len())),
                        Some(e) => format!("Not all of them could be moved: {e}"),
                    });
                    me2.look();
                });
            }),
        ));
        self.show_count();
    }

    /// Starts or ends picking.
    fn pick(&self, on: bool) {
        *self.picked.borrow_mut() = on.then(Vec::new);
        self.bar.set_revealed(on);
        self.show_count();
        self.fill();
    }

    fn show_count(&self) {
        let n = self.picked.borrow().as_ref().map_or(0, Vec::len);
        self.count.set_label(&if n == 0 { "Select Clips".into() } else { many(n) });
        // Everything but cancelling and selecting all needs a clip.
        let mut child = self.bar.first_child();
        while let Some(c) = child {
            for_buttons(&c, &|b| {
                let label = b.label().unwrap_or_default();
                b.set_sensitive(n > 0 || label == "Cancel" || label == "Select All");
            });
            child = c.next_sibling();
        }
    }

    fn launch(&self, clip: &Clip) {
        gtk::FileLauncher::new(Some(&gio::File::for_path(&clip.path))).launch(Some(&self.app.window), gio::Cancellable::NONE, |_| {});
    }

    fn open(&self, clip: &Clip) {
        if clip.kind == Kind::Screenshot {
            return self.launch(clip);
        }
        let me = self.clone();
        editor::open(&self.app, &clip.path, move || me.look());
    }

    fn done(&self, result: std::io::Result<PathBuf>) {
        if let Err(e) = result {
            self.app.toast(&format!("That didn’t work: {e}"));
        }
        self.look();
    }

    fn trash(&self, clips: Vec<Clip>) {
        let me = self.clone();
        glib::spawn_future_local(async move {
            let (mut gone, mut problem) = (Vec::new(), None);
            for c in &clips {
                match gio::File::for_path(&c.path).trash_future(glib::Priority::DEFAULT).await {
                    Ok(()) => gone.push(c.path.clone()),
                    Err(e) => problem = Some(e),
                }
            }
            me.look();
            let text = match (&clips[..], problem) {
                ([], _) => return,
                ([_], Some(e)) => format!("It could not be moved to the trash: {e}"),
                ([one], None) => format!("“{}” is in the trash", one.title()),
                (all, Some(_)) => format!("Only {} of {} clips could be moved to the trash", gone.len(), all.len()),
                (all, None) => format!("{} in the trash", many(all.len())),
            };
            if gone.is_empty() {
                return me.app.toast(&text);
            }
            let toast = adw::Toast::builder().title(glib::markup_escape_text(&text)).button_label("Undo").timeout(6).build();
            me.gone.borrow_mut().push((gone.clone(), toast.clone()));
            let m = me.clone();
            toast.connect_button_clicked(move |_| m.bring_back(Some(&gone)));
            me.app.toasts.add_toast(toast);
        });
    }

    /// Takes clips out of the trash again. None: those that went there last
    fn bring_back(&self, which: Option<&[PathBuf]>) {
        let found = {
            let mut gone = self.gone.borrow_mut();
            let at = match which {
                Some(w) => gone.iter().rposition(|g| g.0 == w),
                None => gone.len().checked_sub(1),
            };
            at.map(|i| gone.remove(i))
        };
        let Some((paths, toast)) = found else { return };
        toast.dismiss();
        let me = self.clone();
        glib::spawn_future_local(async move {
            let all = paths.len();
            let work = move || paths.iter().filter_map(|p| trash::restore(p).err()).collect::<Vec<_>>();
            let problems = gio::spawn_blocking(work).await.unwrap_or_default();
            me.look();
            me.app.toast(&match &problems[..] {
                [] if all == 1 => "The clip is back".into(),
                [] => format!("{} are back", many(all)),
                [e] if all == 1 => format!("The clip could not be brought back: {e}"),
                [e, ..] => format!("Only {} of {all} clips could be brought back: {e}", all - problems.len()),
            });
        });
    }

    fn menu(&self) -> gtk::MenuButton {
        let actions = gio::SimpleActionGroup::new();
        let choice = |name: &str, now: &str, f: ForChoice| {
            let action = gio::SimpleAction::new_stateful(name, Some(glib::VariantTy::STRING), &now.to_variant());
            let me = self.clone();
            action.connect_activate(move |a, v| {
                if let Some(v) = v {
                    a.set_state(v);
                    f(&me, v.str().unwrap_or_default());
                    me.fill();
                }
            });
            actions.add_action(&action);
        };
        choice("group", "game", Rc::new(|me, v| me.by_date.set(v == "date")));
        choice("order", "newest", Rc::new(|me, v| *me.order.borrow_mut() = v.into()));
        let pick = gio::SimpleAction::new("pick", None);
        let me = self.clone();
        pick.connect_activate(move |_, _| me.pick(true));
        actions.add_action(&pick);
        let folders = gio::SimpleAction::new("folders", None);
        let app = self.app.clone();
        folders.connect_activate(move |_, _| app.go("settings", "Folders"));
        actions.add_action(&folders);

        let menu = gio::Menu::new();
        let section = |title: Option<&str>, items: &[(&str, &str)]| {
            let s = gio::Menu::new();
            items.iter().for_each(|(label, action)| s.append(Some(label), Some(action)));
            menu.append_section(title, &s);
        };
        section(None, &[("Group by Game", "gallery.group::game"), ("Group by Date", "gallery.group::date")]);
        let order = [
            ("Newest First", "gallery.order::newest"),
            ("Oldest First", "gallery.order::oldest"),
            ("By Name", "gallery.order::name"),
            ("Largest First", "gallery.order::largest"),
        ];
        section(Some("Order"), &order);
        section(None, &[("Select Clips…", "gallery.pick"), ("Folders…", "gallery.folders")]);
        let button = gtk::MenuButton::builder().icon_name("view-sort-descending-symbolic").tooltip_text("View Options").menu_model(&menu).build();
        button.insert_action_group("gallery", Some(&actions));
        button
    }

    /// Makes the missing pictures, one after the other, so the computer stays free for a game.
    fn work(&self) {
        if self.working.replace(true) {
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            loop {
                let next = me.queue.borrow_mut().pop_front();
                let Some(w) = next else { break };
                if w.picture.upgrade().is_none() {
                    continue;
                }
                let clip = w.clip.clone();
                let result = gio::spawn_blocking(move || clips::preview(&clip)).await.unwrap_or_else(|_| Err("stopped".into()));
                let known = result.ok().and_then(|(data, seconds)| Some((gdk::Texture::from_bytes(&glib::Bytes::from_owned(data)).ok()?, seconds)));
                if let (Some((texture, seconds)), Some(picture), Some(length)) = (&known, w.picture.upgrade(), w.length.upgrade()) {
                    picture.set_paintable(Some(texture));
                    length.set_label(&clock(*seconds));
                    length.set_visible(*seconds > 0.0);
                }
                me.known.borrow_mut().insert(w.clip.key(), known);
            }
            me.working.set(false);
        });
    }
}

fn for_buttons(widget: &gtk::Widget, f: &dyn Fn(&gtk::Button)) {
    if let Some(b) = widget.downcast_ref::<gtk::Button>() {
        return f(b);
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        for_buttons(&c, f);
        child = c.next_sibling();
    }
}

fn many(n: usize) -> String {
    if n == 1 {
        "1 clip".into()
    } else {
        format!("{n} clips")
    }
}

fn date(clip: &Clip) -> glib::DateTime {
    let seconds = clip.time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    glib::DateTime::from_unix_local(seconds).or_else(|_| glib::DateTime::now_local()).expect("the time is known")
}

/// "Replay, 11:20 AM" for names that came by themselves. The date is right below.
fn short(clip: &Clip) -> String {
    let title = clip.title();
    let kind = ["Replay ", "Recording ", "Screenshot "].into_iter().find_map(|k| Some((k, title.strip_prefix(k)?)));
    let Some((kind, _)) = kind.filter(|(_, rest)| rest.len() >= 19 && rest.starts_with(|c: char| c.is_ascii_digit())) else { return title };
    let time = date(clip);
    // Not all languages have an AM and PM.
    let twelve = time.format("%p").is_ok_and(|p| !p.is_empty());
    let end = if clip.kind == Kind::Trimmed { ", trimmed" } else { "" };
    format!("{}, {}{end}", kind.trim(), time.format(if twelve { "%-l:%M %p" } else { "%R" }).unwrap_or_default())
}

fn day(clip: &Clip) -> String {
    let (then, now) = (date(clip), glib::DateTime::now_local().expect("the time is known"));
    let same = |a: &glib::DateTime, b: &glib::DateTime| a.ymd() == b.ymd();
    if same(&then, &now) {
        "Today".into()
    } else if now.add_days(-1).is_ok_and(|y| same(&then, &y)) {
        "Yesterday".into()
    } else {
        then.format("%B %Y").unwrap_or_default().into()
    }
}

pub fn clock(seconds: f64) -> String {
    let t = seconds as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{}:{:02}", t / 60, t % 60)
    }
}
