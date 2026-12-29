//! One list out of everything that knows applications: Steam, the user,
//! manifests.  Each application is in it once, however many know it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use openvrx_ipc::session::{AppKind, RegisteredApplication};
use openvrx_ipc::status::ApplicationSource;
use serde::{Deserialize, Serialize};

use crate::application::{comparable, is_inside, program_key, same_path, steam_key, steam_overlay_key, Application};
use crate::inspect::{inspect, shown, Findings};
use crate::manifest::{Entry, Manifest, Start};
use crate::steam::SteamScan;
use crate::steamvr::Noted;
use crate::store::{Content, OwnProgram};

/// What was read the last time.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Sources {
    /// What Steam has installed.
    pub steam: SteamScan,
    /// The manifests that programs registered, in the order of OpenVRX's list.
    pub own: Vec<Manifest>,
    /// Those that only count until OpenVRX ends, the latest last.
    #[serde(skip)]
    pub temporary: Vec<Manifest>,
    /// Those that SteamVR has.
    pub steamvr: Vec<Manifest>,
    /// What was made from templates, with the template's manifest.
    #[serde(skip)]
    pub instances: Vec<(PathBuf, Entry)>,
    /// What SteamVR has noted, by key.
    pub noted: BTreeMap<String, Noted>,
    /// What the files around programs tell, by program.
    pub findings: BTreeMap<String, Findings>,
}

/// The finished list.
#[derive(Debug, Default)]
pub(crate) struct View {
    /// What is shown to the user, sorted by name.
    pub applications: Vec<Application>,
    /// Everything.
    pub records: Vec<Record>,
}

/// An application with everything that is known about it.
#[derive(Debug, Clone)]
pub(crate) struct Record {
    /// It as the user sees it.
    pub application: Application,
    /// It as programs see it: once for every key they know it by.
    pub registered: Vec<RegisteredApplication>,
    /// What others are made from.
    pub template: Option<Entry>,
    /// The folder of the Steam app it belongs to.
    pub install: Option<PathBuf>,
    /// Its key in the user's own list, if it is in there.
    pub own: Option<String>,
    /// Shown to the user.
    pub listed: bool,
}

impl Record {
    /// True when `key` is one of its keys.  What it merely calls itself
    /// doesn't count: that may change with the next thing installed.
    pub fn has_key(&self, key: &str) -> bool {
        self.application.key == key || self.registered.iter().any(|one| one.key == key)
    }

    /// Its own key and those it is registered with.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.application.key.as_str()).chain(self.registered.iter().map(|one| one.key.as_str()))
    }
}

impl View {
    /// Put the list together.
    pub fn new(sources: &mut Sources, content: &Content) -> Self {
        let mut records: Vec<Record> = Vec::new();
        let Sources { steam, own, temporary, steamvr, instances, noted, findings } = sources;
        let mut look = |program: &Path, install: Option<&Path>| {
            findings.entry(comparable(program)).or_insert_with(|| inspect(program, install)).clone()
        };
        let folder_of = |id: u32| steam.folders.iter().find(|(other, _)| *other == id).map(|(_, folder)| folder.clone());
        records.extend(steam.applications.iter().map(|application| of_steam(application.clone(), application.steam_id.and_then(folder_of))));
        for program in &content.programs {
            // Steam may have learned since then that it is for VR.
            let is_it = |record: &&mut Record| record.application.program.as_deref().is_some_and(|known| same_path(known, &program.path));
            if let Some(record) = records.iter_mut().find(is_it) {
                record.own = Some(program.key.clone());
                continue;
            }
            let key = free_key(&records, &program.key);
            let owner = owner(&steam.folders, &program.path);
            let found = look(&program.path, owner.as_ref().map(|(_, folder)| folder.as_path()));
            records.push(of_user(program, key, owner, found));
        }

        let forgotten = |manifest: &&Manifest| !content.forgotten_manifests.iter().any(|path| same_path(path, &manifest.path));
        // Where two describe the same key the first one counts.
        let instances = instances.iter().map(|(manifest, entry)| (manifest, entry, true));
        let manifests = temporary.iter().rev().chain(own.iter().rev()).chain(steamvr.iter().filter(forgotten));
        let entries = manifests.flat_map(|manifest| manifest.entries.iter().map(|entry| (&manifest.path, entry, false)));
        for (manifest, entry, instanced) in instances.chain(entries) {
            let registered = RegisteredApplication { instanced, ..registration(manifest, entry) };
            if !join(&mut records, entry, &registered) {
                let owner = match &entry.start {
                    Start::Program { program, .. } => owner(&steam.folders, program),
                    Start::Url(_) => None,
                };
                let found = match &entry.start {
                    Start::Program { program, .. } if !entry.template => look(program, owner.as_ref().map(|(_, folder)| folder.as_path())),
                    Start::Program { .. } => Findings::problem("Only applications made from it can be started.".into()),
                    Start::Url(_) => Findings::problem("It is started through a link, and OpenVRX can only start programs.".into()),
                };
                records.push(of_manifest(entry, registered, owner, found));
            }
        }
        for record in &mut records {
            let noted = |key: &str| noted.get(key).copied().unwrap_or_default();
            let starts = record.keys().any(|key| noted(key).auto_launch);
            record.application.starts_with_steamvr = starts;
            for registered in &mut record.registered {
                registered.last_launch = noted(&registered.key).last_launch;
            }
        }
        name_other_keys(&mut records);

        let mut applications: Vec<Application> =
            records.iter().filter(|record| record.listed).map(|record| record.application.clone()).collect();
        applications.sort_by_cached_key(|application| (application.name.to_lowercase(), application.key.clone()));
        Self { applications, records }
    }

    /// The application with this key.
    pub fn find(&self, key: &str) -> Option<&Record> {
        self.records.iter().find(|record| record.has_key(key))
    }
}

/// The Steam app whose folder `program` is in.
fn owner(folders: &[(u32, PathBuf)], program: &Path) -> Option<(u32, PathBuf)> {
    folders.iter().find(|(_, folder)| is_inside(program, folder)).cloned()
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn of_steam(application: Application, install: Option<PathBuf>) -> Record {
    let path = |path: &Option<PathBuf>| path.as_deref().map(text).unwrap_or_default();
    let mut registered = vec![RegisteredApplication {
        key: application.key.clone(),
        name: application.name.clone(),
        binary: path(&application.program),
        arguments: application.arguments.clone(),
        working_directory: path(&application.working_folder),
        image: path(&application.image),
        source: "steam".into(),
        dashboard_overlay: application.kind == AppKind::Overlay,
        ..Default::default()
    }];
    if let (AppKind::Overlay, Some(id)) = (application.kind, application.steam_id) {
        // SteamVR knows overlays only by this key, so that is the one that
        // programs show; the other one is there for those that ask for it.
        let shown = RegisteredApplication { key: steam_overlay_key(id), ..registered[0].clone() };
        registered[0].hidden = true;
        registered.insert(0, shown);
    }
    Record { application, registered, template: None, install, own: None, listed: true }
}

fn of_user(program: &OwnProgram, key: String, owner: Option<(u32, PathBuf)>, found: Findings) -> Record {
    let folder = program.path.parent().map(Path::to_owned);
    let registered = RegisteredApplication {
        key: key.clone(),
        name: program.name.clone(),
        binary: text(&program.path),
        working_directory: folder.as_deref().map(text).unwrap_or_default(),
        source: "user".into(),
        ..Default::default()
    };
    let (steam_id, install) = owner.unzip();
    let application = Application {
        key,
        other_keys: Vec::new(),
        name: program.name.clone(),
        source: ApplicationSource::User,
        kind: AppKind::Scene,
        is_game: false,
        steam_id,
        program: Some(program.path.clone()),
        arguments: String::new(),
        working_folder: folder,
        image: None,
        art: Default::default(),
        apis: found.apis,
        guess: false,
        problem: found.problem,
        notes: found.notes,
        starts_with_steamvr: false,
    };
    Record { application, registered: vec![registered], template: None, install, own: Some(program.key.clone()), listed: true }
}

/// What programs are told about an entry.
fn registration(manifest: &Path, entry: &Entry) -> RegisteredApplication {
    let (binary, arguments, working_directory, url) = match &entry.start {
        Start::Program { program, arguments, folder } => (text(program), arguments.clone(), text(folder), String::new()),
        Start::Url(url) => (String::new(), String::new(), String::new(), url.clone()),
    };
    RegisteredApplication {
        key: entry.key.clone(),
        name: entry.name.clone(),
        description: entry.description.clone(),
        manifest: text(manifest),
        binary,
        arguments,
        working_directory,
        url,
        image: entry.image.clone(),
        action_manifest: entry.action_manifest.clone(),
        source: entry.source.clone(),
        dashboard_overlay: entry.overlay,
        template: entry.template,
        hidden: entry.hidden,
        ..Default::default()
    }
}

fn of_manifest(entry: &Entry, registered: RegisteredApplication, owner: Option<(u32, PathBuf)>, found: Findings) -> Record {
    let (program, arguments, working_folder) = match &entry.start {
        Start::Program { program, arguments, folder } => (Some(program.clone()), arguments.clone(), Some(folder.clone())),
        Start::Url(_) => (None, String::new(), None),
    };
    let (steam_id, install) = owner.unzip();
    let application = Application {
        key: entry.key.clone(),
        other_keys: Vec::new(),
        name: entry.name.clone(),
        source: ApplicationSource::Manifest,
        kind: if entry.overlay { AppKind::Overlay } else { AppKind::Scene },
        is_game: false,
        steam_id,
        program,
        arguments,
        working_folder,
        image: picture(entry),
        art: Default::default(),
        apis: found.apis,
        guess: false,
        problem: found.problem,
        notes: found.notes,
        starts_with_steamvr: false,
    };
    let template = entry.template.then(|| entry.clone());
    Record { application, registered: vec![registered], listed: !entry.template && !entry.hidden, template, install, own: None }
}

/// An entry's picture when it is a file that is there.
fn picture(entry: &Entry) -> Option<PathBuf> {
    let path = Path::new(&entry.image);
    (path.is_absolute() && path.is_file()).then(|| path.to_owned())
}

/// Add an entry to the application that it describes as well.  False when
/// there is none, and it is one of its own.
fn join(records: &mut [Record], entry: &Entry, registered: &RegisteredApplication) -> bool {
    let program = match &entry.start {
        Start::Program { program, .. } => Some(program.as_path()),
        Start::Url(_) => None,
    };
    let same_program = |other: &Record| match (program, &other.application.program) {
        (Some(program), Some(other)) => same_path(program, other),
        _ => false,
    };
    if let Some(record) = records.iter_mut().find(|record| record.has_key(&entry.key)) {
        // What Steam knows about a program is less than what it says itself.
        if same_program(record) {
            for known in record.registered.iter_mut().filter(|known| known.manifest.is_empty()) {
                known.manifest = registered.manifest.clone();
                known.description = registered.description.clone();
                known.action_manifest = registered.action_manifest.clone();
                if known.image.is_empty() {
                    known.image = registered.image.clone();
                }
            }
        } else {
            tracing::debug!(key = entry.key, manifest = registered.manifest, "another application has this key");
        }
        return true;
    }
    if entry.template {
        return false;
    }
    // Several entries may share one program and only differ in what they tell
    // it to start, as those of Revive do.  Steam and the user mean the program.
    let joined = records.iter_mut().filter(|record| record.template.is_none() && same_program(record)).find(|record| {
        record.application.source != ApplicationSource::Manifest || record.application.arguments == registered.arguments
    });
    let Some(record) = joined else {
        return false;
    };
    if record.application.source == ApplicationSource::User && entry.overlay {
        record.application.kind = AppKind::Overlay;
    }
    if record.application.image.is_none() {
        record.application.image = picture(entry);
    }
    record.listed |= !entry.hidden;
    record.registered.push(registered.clone());
    true
}

/// Note what else each application may call itself, as long as that can't
/// mean another one.
fn name_other_keys(records: &mut [Record]) {
    let names: Vec<BTreeSet<String>> = records
        .iter()
        .map(|record| {
            let application = &record.application;
            let program = application.program.as_deref().filter(|path| !path.as_os_str().is_empty()).map(program_key);
            let steam = application.steam_id.map(|id| [steam_key(id), steam_overlay_key(id)]);
            let names = record.keys().map(str::to_owned).chain(program).chain(steam.into_iter().flatten());
            names.filter(|name| *name != application.key).collect()
        })
        .collect();
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    names.iter().flatten().for_each(|name| *count.entry(name).or_default() += 1);
    let others: Vec<Vec<String>> = records
        .iter()
        .zip(&names)
        .map(|(record, names)| {
            let only_here = |name: &&String| {
                record.has_key(name) || count[name.as_str()] == 1 && !records.iter().any(|other| other.has_key(name))
            };
            names.iter().filter(only_here).cloned().collect()
        })
        .collect();
    for (record, others) in records.iter_mut().zip(others) {
        record.application.other_keys = others;
    }
}

/// A key for a program that the user adds, which no other application has.
pub(crate) fn new_key(view: &View, sources: &Sources, program: &Path) -> String {
    if let Some((id, _)) = owner(&sources.steam.folders, program) {
        // What it calls itself when Steam starts it.
        let key = steam_key(id);
        if view.find(&key).is_none() {
            return key;
        }
    }
    let mut key = program_key(program);
    // Room for a number after it.
    let end = (0..=crate::MAX_KEY - 8).rev().find(|&end| key.is_char_boundary(end)).unwrap_or(0);
    key.truncate(end);
    free_key(&view.records, &key)
}

/// `key`, with a number behind it if another application has it.
fn free_key(records: &[Record], key: &str) -> String {
    let numbered = (2..).map(|number| format!("{key}#{number}"));
    let mut keys = std::iter::once(key.to_owned()).chain(numbered);
    keys.find(|key| !records.iter().any(|record| record.has_key(key))).unwrap_or_else(|| key.to_owned())
}

/// The name of a program that has none: its file's.
pub(crate) fn name_of(program: &Path) -> String {
    program.file_stem().map_or_else(|| shown(program), |stem| stem.to_string_lossy().into_owned())
}
