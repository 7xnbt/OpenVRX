//! What the user leaves out is gone, what stays can be clicked, and nobody
//! can lock themselves out.  egui alone draws the panels here.

use egui::{Event, Modifiers, PointerButton, Pos2, Vec2, ViewportId};
use openvrx_brand::look::Appearance;
use openvrx_config::{Covers, DashboardLayout, RailButton, RailSide, TileSize};

use super::*;
use crate::placement::{BAR, RAIL};
use crate::state::Popover;

type Draw = fn(&egui::Context, &State, &mut Vec<Action>);

/// One panel in an egui of its own.
struct Bench {
    ctx: egui::Context,
    draw: Draw,
    size: Vec2,
    time: f64,
}

impl Bench {
    fn new(draw: Draw, size: Vec2) -> Self {
        let ctx = egui::Context::default();
        prepare(&ctx, &Appearance::default(), true);
        Self { ctx, draw, size, time: 1.0 }
    }

    fn frame(&mut self, state: &State, events: Vec<Event>) -> Vec<Action> {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut act = Vec::new();
        let _ = self.ctx.run(input, |ctx| (self.draw)(ctx, state, &mut act));
        act
    }

    /// Where everything is.
    fn places(&mut self, state: &State) -> HashMap<String, Rect> {
        for _ in 0..3 {
            self.frame(state, Vec::new());
        }
        marks(&self.ctx, ViewportId::ROOT).places
    }

    fn click(&mut self, state: &State, name: &str) -> Vec<Action> {
        let at = self.places(state).get(name).unwrap_or_else(|| panic!("there is no {name}")).center();
        let mut act = self.frame(state, vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            let event = Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            act.extend(self.frame(state, vec![event]));
        }
        act
    }
}

/// Everything the bar can show, with a layout.
fn state(change: impl FnOnce(&mut DashboardLayout)) -> State {
    let mut state = State {
        applications: Some(crate::sample::applications()),
        sessions: vec![crate::sample::session()],
        others: crate::sample::pages(),
        devices: crate::sample::devices(),
        camera: Some(openvrx_ipc::protocol::CameraStatus { present: true, allowed: true, ..Default::default() }),
        clock: "12:34".into(),
        ..State::default()
    };
    change(&mut state.config.dashboard.layout);
    state
}

#[test]
fn the_rail_has_the_buttons_the_user_wants_in_their_order() {
    let mut bench = Bench::new(rail, RAIL);
    let all = bench.places(&state(|_| {}));
    let own = state(|l| {
        l.rail = vec![RailButton::Status, RailButton::Library, RailButton::Settings];
    });
    let few = bench.places(&own);
    for hidden in ["room", "devices", "surroundings"] {
        assert!(all.contains_key(hidden) && !few.contains_key(hidden), "{hidden}");
    }
    let order = ["status", "library", "settings", "menu"].map(|name| few[name].top());
    assert!(order.is_sorted(), "{order:?}");
    assert!(few[RAIL_PLACE].height() < all[RAIL_PLACE].height(), "nobody clicks where nothing is");
    assert!(bench.click(&own, "status").iter().any(|a| matches!(a, Action::Show(Page::Settings(crate::state::Section::Status)))));
}

#[test]
fn a_rail_on_the_right_stands_at_the_panel_too() {
    let mut bench = Bench::new(rail, RAIL);
    let left = bench.places(&state(|_| {}));
    assert_eq!(left[RAIL_PLACE].right(), RAIL.x);
    let own = state(|l| l.rail_side = RailSide::Right);
    let right = bench.places(&own);
    assert_eq!(right[RAIL_PLACE].left(), 0.0);
    assert_eq!(right[RAIL_PLACE].size(), left[RAIL_PLACE].size());
    let asked = bench.click(&own, "menu");
    let Some(Action::Toggle(Popover::Menu, at)) = asked.first() else { panic!("{asked:?}") };
    assert!(right["menu"].contains(*at), "the menu stands next to it");
}

#[test]
fn the_bar_shows_what_the_user_wants_and_the_quick_settings_always() {
    let mut bench = Bench::new(bar, BAR);
    let all = bench.places(&state(|_| {}));
    type Hide = fn(&mut DashboardLayout);
    let parts: [(&str, Hide); 5] = [
        ("desktop", |l| l.monitors = false),
        ("playing", |l| l.game = false),
        ("page:101", |l| l.programs = false),
        ("recenter", |l| l.recenter = false),
        ("camera", |l| l.camera = false),
    ];
    for (name, hide) in parts {
        assert!(all.contains_key(name), "{name}");
        let left = bench.places(&state(hide));
        assert!(!left.contains_key(name), "{name}");
        for (other, _) in parts.iter().filter(|(other, _)| *other != name) {
            assert!(left.contains_key(*other), "{other} without {name}");
        }
        assert!(left.contains_key("pages"), "everything can be reached without {name}");
    }
    let mut nothing = state(hide_all);
    nothing.sessions.clear();
    (nothing.config.dashboard.clock, nothing.config.dashboard.batteries) = (false, false);
    let left = bench.places(&nothing);
    let mut names: Vec<&str> = left.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, [BAR_PLACE, "handle", "home", "quick"]);
    assert!(left[BAR_PLACE].width() < all[BAR_PLACE].width() && all[BAR_PLACE].width() < BAR.x, "nobody clicks where nothing is");
    assert!(left["quick"].width() >= 36.0 && left["quick"].left() > left["home"].right());
    assert!(matches!(bench.click(&nothing, "quick").first(), Some(Action::Toggle(Popover::Quick, _))));
}

fn hide_all(l: &mut DashboardLayout) {
    (l.monitors, l.game, l.programs, l.recenter, l.camera, l.sound) = (false, false, false, false, false, false);
}

#[test]
fn what_runs_can_be_reached_without_its_place_on_the_bar() {
    // The program isn't in the library, so there is no tile for it either.
    let mut state = state(hide_all);
    state.applications = Some(Vec::new());
    let mut bar = Bench::new(bar, BAR);
    let asked = bar.click(&state, "pages");
    let Some(Action::Toggle(Popover::Pages, _)) = asked.first() else { panic!("{asked:?}") };
    state.popover = Some(Popover::Pages);
    let mut menu = Bench::new(popover, crate::placement::POPOVER);
    let asked = menu.click(&state, "running");
    let Some(Action::Show(page)) = asked.first() else { panic!("{asked:?}") };
    assert_eq!(*page, Page::Playing);
    // While its page is shown it is marked, and the way on stays.
    (state.page, state.popover) = (*page, None);
    let places = bar.places(&state);
    assert!(places.contains_key("playing") && places.contains_key("pages"));
    // With its place on the bar it isn't in the menu a second time.
    state.config.dashboard.layout.game = true;
    state.popover = Some(Popover::Pages);
    assert!(!menu.places(&state).contains_key("running"));
}

#[test]
fn the_bar_shows_where_the_user_is_whatever_is_hidden() {
    let mut bench = Bench::new(bar, BAR);
    let mut state = state(hide_all);
    state.sessions.clear();
    assert!(!bench.places(&state).contains_key("pages"));
    for (page, name) in [(Page::Desktop, "desktop"), (Page::Other(103), "page:103"), (Page::Other(104), "page:104")] {
        state.page = page;
        let places = bench.places(&state);
        let tabs = places.keys().filter(|n| n.starts_with("desktop") || n.starts_with("page:")).collect::<Vec<_>>();
        assert_eq!(tabs, [name], "only the one that is shown");
        assert!(matches!(bench.click(&state, "pages").first(), Some(Action::Toggle(Popover::Pages, _))), "the way to the others");
    }
}

#[test]
fn the_library_has_the_tiles_the_user_wants() {
    let mut bench = Bench::new(panel, PANEL);
    let search = |change: fn(&mut DashboardLayout)| State { search: "e".into(), ..state(change) };
    let row = |places: &HashMap<String, Rect>| {
        let tiles: Vec<Rect> = places.iter().filter(|(name, _)| name.starts_with("app:")).map(|(_, r)| *r).collect();
        let top = tiles.iter().map(|r| r.top()).fold(f32::INFINITY, f32::min);
        let first: Vec<&Rect> = tiles.iter().filter(|r| r.top() < top + 1.0).collect();
        (first.len(), first[0].size())
    };
    for (size, columns) in [(TileSize::Small, 5), (TileSize::Normal, 4), (TileSize::Large, 3)] {
        let set: fn(&mut DashboardLayout) = match size {
            TileSize::Small => |l| l.tiles = TileSize::Small,
            TileSize::Normal => |_| {},
            TileSize::Large => |l| l.tiles = TileSize::Large,
        };
        assert_eq!(row(&bench.places(&search(set))).0, columns, "{size:?}");
    }
    let (_, wide) = row(&bench.places(&search(|_| {})));
    let (_, upright) = row(&bench.places(&search(|l| l.covers = Covers::Upright)));
    assert!(wide.x > wide.y && upright.y > upright.x, "{wide:?} {upright:?}");

    // On the shelf they have one name, and in the list below another.
    let shelf = bench.places(&state(|_| {}));
    assert!(shelf.contains_key("app:sample.app.1") && shelf["app:sample.app.1"].height() > 150.0);
    let without = bench.places(&state(|l| l.shelf = false));
    assert!(without.keys().all(|name| !name.starts_with("all:")));
    assert!(without["app:sample.app.1"].height() < 150.0 && without.contains_key("order:recent"));
    // A few have no list below the shelf, but without the shelf they do.
    let mut few = state(|l| l.shelf = false);
    few.applications.iter_mut().for_each(|a| a.truncate(3));
    assert_eq!(bench.places(&few).keys().filter(|name| name.starts_with("app:")).count(), 3);
}

#[test]
fn a_star_makes_a_favorite_and_the_rest_of_the_tile_starts_it() {
    let mut bench = Bench::new(panel, PANEL);
    let mut state = state(|_| {});
    state.sessions.clear();
    state.applications.iter_mut().flatten().for_each(|e| (e.running, e.problem) = (false, None));
    // In the list, and on the shelf also of the one that the edge cuts off.
    for name in ["app:sample.app.2", "app:sample.app.5", "all:sample.app.2"] {
        let key = name.split_once(':').unwrap().1;
        let asked = bench.click(&state, &format!("star:{name}"));
        assert!(matches!(&asked[..], [Action::Favorite(k)] if k == key), "{name}: {asked:?}");
        let asked = bench.click(&state, name);
        assert!(matches!(&asked[..], [Action::Launch(k)] if k == key), "{name}: {asked:?}");
    }
}

#[test]
fn the_library_lists_what_was_chosen_unless_that_is_nothing() {
    use crate::state::LibraryOrder;
    let mut bench = Bench::new(panel, PANEL);
    let mut state = state(|l| l.shelf = false);
    let listed = |places: &HashMap<String, Rect>| places.keys().filter(|name| name.starts_with("app:")).count();
    let everything = listed(&bench.places(&state));
    assert!(!bench.places(&state).contains_key("order:favorites"), "there are none");
    // Without any, the choice stands for the usual list.
    state.order = LibraryOrder::Favorites;
    assert_eq!(listed(&bench.places(&state)), everything);
    // One that isn't installed any more is none either.
    state.favorites = vec!["gone".into()];
    assert!(!bench.places(&state).contains_key("order:favorites"));
    state.favorites = vec!["gone".into(), "sample.app.3".into(), "sample.app.2".into()];
    let places = bench.places(&state);
    assert_eq!(listed(&places), 2);
    let name = |key: &str| state.applications.iter().flatten().find(|e| e.key == key).unwrap().name.to_lowercase();
    let is_first = places["app:sample.app.2"].left() < places["app:sample.app.3"].left();
    assert_eq!(is_first, name("sample.app.2") < name("sample.app.3"), "by name");
    for (pill, order) in [("recent", LibraryOrder::Recent), ("name", LibraryOrder::Name), ("favorites", LibraryOrder::Favorites)] {
        let asked = bench.click(&state, &format!("order:{pill}"));
        assert!(matches!(asked[..], [Action::Order(o)] if o == order), "{asked:?}");
    }
}

#[test]
fn a_game_that_closes_is_shown_and_ended_only_after_a_question() {
    let mut main = Bench::new(panel, PANEL);
    let mut state = state(|_| {});
    crate::sample::closing(&mut state, true, false);
    let pid = state.closing[0].pid;
    // The library and the bar lead to its page.
    state.page = Page::Library;
    let key = state.closing[0].key.clone();
    assert!(matches!(main.click(&state, &format!("app:{key}"))[..], [Action::Show(Page::Playing)]), "it isn't started again");
    let mut below = Bench::new(bar, BAR);
    assert!(matches!(below.click(&state, "playing")[..], [Action::Show(Page::Playing)]));
    // It has its time first.
    state.page = Page::Playing;
    let places = main.places(&state);
    assert!(["end", "end-now", "keep-waiting", "resume", "quit"].iter().all(|name| !places.contains_key(*name)), "{places:?}");
    state.closing[0].can_end = true;
    let asked = main.click(&state, "end");
    assert!(matches!(asked[..], [Action::AskToEnd(Some(p))] if p == pid), "nothing is ended yet: {asked:?}");
    let end = main.places(&state)["end"];
    state.ending = Some(pid);
    let places = main.places(&state);
    assert!(places["keep-waiting"].contains_rect(end) && !places["end-now"].intersects(end), "a double click ends nothing");
    assert!(!places.contains_key("end"));
    assert!(matches!(main.click(&state, "keep-waiting")[..], [Action::AskToEnd(None)]));
    assert!(matches!(main.click(&state, "end-now")[..], [Action::End(p)] if p == pid));
    // The answer was for another one.
    state.ending = Some(pid + 1);
    let places = main.places(&state);
    assert!(places.contains_key("end") && !places.contains_key("end-now"));
    // One that only makes room for another can't be ended here.
    state.closing.clear();
    assert!(!main.places(&state).contains_key("end"));
}
