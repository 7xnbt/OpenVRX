//! Which pictures of applications are worth reading, and in which order.
//!
//! One thread reads them one after the other, so what the user looks at first
//! has to come first: what runs and what starts, then the top of the library,
//! then the rest of it.

use openvrx_config::Covers;
use openvrx_ipc::status::ApplicationEntry;

use crate::pictures::Size;
use crate::state::{hero_key, logo_key, poster_key, Picture, State};

/// A picture that isn't there yet.
#[derive(Debug, PartialEq)]
pub(super) struct Wanted {
    /// Its name in [`State::pictures`].
    pub key: String,
    /// `None` when the application has none.
    pub path: Option<String>,
    pub size: Size,
}

struct Wishes<'a> {
    state: &'a State,
    list: Vec<Wanted>,
}

impl Wishes<'_> {
    fn add(&mut self, key: String, path: Option<&String>, size: Size) {
        if !self.state.pictures.contains_key(&key) {
            self.list.push(Wanted { key, path: path.cloned(), size });
        }
    }

    /// The one for lists, which is wide.
    fn image(&mut self, entry: &ApplicationEntry) {
        // Most are there already: ask before copying the name.
        if !self.state.pictures.contains_key(&entry.key) {
            self.add(entry.key.clone(), entry.image.as_ref(), Size::List);
        }
    }

    /// The upright cover, or the wide picture where there is none.
    fn cover(&mut self, entry: &ApplicationEntry) {
        let key = poster_key(&entry.key);
        let is_missing = matches!(self.state.pictures.get(&key), Some(Picture::Missing));
        match entry.poster.as_ref().filter(|_| !is_missing) {
            Some(poster) => self.add(key, Some(poster), Size::Cover),
            None => self.image(entry),
        }
    }
}

/// The pictures that are missing for what the dashboard shows now.  A name
/// can be there twice.
pub(super) fn pictures(state: &State) -> Vec<Wanted> {
    let mut wishes = Wishes { state, list: Vec::new() };
    if let Some(entry) = state.running().and_then(|running| running.entry) {
        wishes.image(entry);
    }
    if let Some(entry) = state.starting.as_ref().and_then(|s| state.applications.iter().flatten().find(|e| e.key == s.key)) {
        // The large ones only of the game that is being started.
        for (key, path, size) in [(hero_key(&entry.key), &entry.hero, Size::Wide), (logo_key(&entry.key), &entry.logo, Size::Wide)] {
            if path.is_some() {
                wishes.add(key, path.as_ref(), size);
            }
        }
        wishes.image(entry);
    }
    if let Some(entry) = state.leaving().and_then(|l| state.applications.iter().flatten().find(|e| e.key == l.key)) {
        for (key, path) in [(hero_key(&entry.key), &entry.hero), (logo_key(&entry.key), &entry.logo)] {
            if path.is_some() {
                wishes.add(key, path.as_ref(), Size::Wide);
            }
        }
        wishes.image(entry);
    }
    let entries = state.library();
    let layout = &state.config.dashboard.layout;
    if layout.shelf {
        for (index, entry) in entries.iter().take(crate::ui::SHELF).enumerate() {
            if index > 0 {
                wishes.cover(entry);
                continue;
            }
            if entry.hero.is_some() {
                wishes.add(hero_key(&entry.key), entry.hero.as_ref(), Size::Wide);
            }
            wishes.image(entry);
        }
    }
    for entry in entries {
        match layout.covers {
            Covers::Wide => wishes.image(entry),
            Covers::Upright => wishes.cover(entry),
        }
    }
    wishes.list
}

/// The names of the pictures whose file is another one than `before`: the
/// user chose a picture, or took it back.
pub(super) fn outdated(before: &[ApplicationEntry], now: &[ApplicationEntry]) -> Vec<String> {
    fn files(entry: &ApplicationEntry) -> [&Option<String>; 4] {
        [&entry.image, &entry.poster, &entry.hero, &entry.logo]
    }
    let mut names = Vec::new();
    for entry in now {
        let Some(old) = before.iter().find(|old| old.key == entry.key) else { continue };
        let of = [entry.key.clone(), poster_key(&entry.key), hero_key(&entry.key), logo_key(&entry.key)];
        let changed = files(old).into_iter().zip(files(entry)).map(|(old, new)| old != new);
        names.extend(of.into_iter().zip(changed).filter(|(_, changed)| *changed).map(|(name, _)| name));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Twelve applications with every picture, of which the tenth runs.
    fn state() -> State {
        let mut applications = crate::sample::applications();
        applications.truncate(12);
        for entry in &mut applications {
            let file = |kind: &str| Some(format!("{}/{kind}.png", entry.key));
            (entry.image, entry.poster, entry.hero, entry.logo) = (file("image"), file("poster"), file("hero"), file("logo"));
        }
        let mut session = crate::sample::session();
        session.app_key = applications[9].key.clone();
        State { applications: Some(applications), sessions: vec![session], ..State::default() }
    }

    /// The names of the pictures, each once, as they are read.
    fn names(state: &State) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for wanted in pictures(state) {
            if !names.contains(&wanted.key) {
                names.push(wanted.key);
            }
        }
        names
    }

    fn app(number: usize) -> String {
        format!("sample.app.{number}")
    }

    #[test]
    fn what_is_seen_first_is_read_first() {
        let mut state = state();
        for covers in [Covers::Wide, Covers::Upright] {
            state.config.dashboard.layout.covers = covers;
            let names = names(&state);
            let mut first = vec![app(10), hero_key(&app(1)), app(1)];
            first.extend((2..=5).map(|n| poster_key(&app(n))));
            assert_eq!(names[..7], first, "{covers:?}");
        }
        state.starting = Some(crate::state::Starting { key: app(7), name: "Starts".into(), since: std::time::Instant::now() });
        assert_eq!(names(&state)[1..4], [hero_key(&app(7)), logo_key(&app(7)), app(7)]);
        // What closes is shown just as large.
        state.starting = None;
        state.sessions[0].state = openvrx_ipc::shared::SessionState::Stopping;
        assert_eq!(names(&state)[..3], [hero_key(&app(10)), logo_key(&app(10)), app(10)]);
    }

    #[test]
    fn upright_covers_take_the_place_of_the_wide_pictures() {
        let mut state = state();
        let wide = names(&state);
        assert!((1..=12).all(|n| wide.contains(&app(n))), "{wide:?}");
        assert_eq!(wide.iter().filter(|name| **name == poster_key(&app(8))).count(), 0);
        state.config.dashboard.layout.covers = Covers::Upright;
        let upright = names(&state);
        assert!((1..=12).all(|n| upright.contains(&poster_key(&app(n)))), "{upright:?}");
        // Wide ones only for what runs and what is first on the shelf.
        assert_eq!((1..=12).filter(|n| upright.contains(&app(*n))).collect::<Vec<_>>(), [1, 10]);
    }

    #[test]
    fn without_a_cover_there_is_the_wide_picture() {
        let mut state = state();
        state.config.dashboard.layout.covers = Covers::Upright;
        // One has none, and the file of another can't be read.
        state.applications.as_mut().unwrap()[7].poster = None;
        state.pictures.insert(poster_key(&app(3)), Picture::Missing);
        let names = names(&state);
        assert!(names.contains(&app(8)) && !names.contains(&poster_key(&app(8))));
        assert!(names.contains(&app(3)) && !names.contains(&poster_key(&app(3))));
    }

    #[test]
    fn another_picture_is_read_again_and_the_rest_stays() {
        let before = state().applications.unwrap();
        assert!(outdated(&before, &before).is_empty());
        let mut now = before.clone();
        let own = Some("covers/cat.png".to_owned());
        (now[3].image, now[3].poster, now[3].hero, now[3].logo) = (own.clone(), own.clone(), own, None);
        let four = [app(4), poster_key(&app(4)), hero_key(&app(4)), logo_key(&app(4))];
        assert_eq!(outdated(&before, &now), four);
        assert_eq!(outdated(&now, &before), four, "and back");
        now[3] = before[3].clone();
        now[5].poster = None;
        assert_eq!(outdated(&before, &now), [poster_key(&app(6))]);
    }

    #[test]
    fn nothing_is_read_twice() {
        let mut state = state();
        for name in names(&state) {
            state.pictures.insert(name, Picture::Loading);
        }
        assert_eq!(pictures(&state), []);
        // An application without a picture is known to have none.
        state.pictures.remove(&app(2));
        state.applications.as_mut().unwrap()[1].image = None;
        assert!(pictures(&state).contains(&Wanted { key: app(2), path: None, size: Size::List }));
    }
}
