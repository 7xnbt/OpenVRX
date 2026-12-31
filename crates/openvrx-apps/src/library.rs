//! The list of applications that the runtime works with.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use openvrx_ipc::session::{AppApi, AppKind, RegisteredApplication};
use openvrx_ipc::status::ApplicationSource;

use crate::application::{comparable, same_path, steam_key, steam_overlay_key, Application};
use crate::inspect::{inspect, unsuitable};
use crate::launch::{self, Order};
use crate::manifest::{check_key, Manifest, Start};
use crate::store::{take_out, Content, OwnProgram, Store};
use crate::view::{name_of, new_key, Record, Sources, View};
use crate::{recall, steam, steamvr, system, AppError, Launched, RuntimeFiles, ScanProblem};

/// Where something is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Place {
    /// Where the system or the program it belongs to says.
    #[default]
    Find,
    /// Here.
    At(PathBuf),
    /// It is to be treated as if it weren't there.
    Nowhere,
}

impl Place {
    fn resolve(&self, find: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
        match self {
            Place::Find => find(),
            Place::At(path) => Some(path.clone()),
            Place::Nowhere => None,
        }
    }
}

/// What an [`AppLibrary`] works with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryOptions {
    /// A folder that belongs to OpenVRX, for its own list
    /// (`applications.json`).  It is made when there is something to write.
    pub data: PathBuf,
    /// Steam's folder.
    pub steam: Place,
    /// The file in which OpenVR looks up its folders (`openvrpaths.vrpath`).
    /// It leads to the manifests that SteamVR has.
    pub openvr_paths: Place,
}

impl LibraryOptions {
    /// This PC, with OpenVRX's own list in `data`.
    pub fn new(data: impl Into<PathBuf>) -> Self {
        Self { data: data.into(), steam: Place::Find, openvr_paths: Place::Find }
    }
}

/// The VR applications on this PC: those that Steam has installed, those that
/// programs have registered with a manifest, and the user's own.
///
/// Everything but [`new`](Self::new), [`applications`](Self::applications),
/// [`application`](Self::application), [`registered`](Self::registered) and
/// [`auto_launched`](Self::auto_launched) works with files and may take a
/// while; async code calls it through something like `spawn_blocking`.
///
/// Only OpenVRX's own list is ever written.  Two libraries with the same data
/// folder at the same time would overwrite each other's changes.
#[derive(Debug)]
pub struct AppLibrary {
    options: LibraryOptions,
    language: String,
    /// Held while files are read, and always taken before the other two.
    sources: Mutex<Sources>,
    store: Mutex<Store>,
    /// Only ever held to copy or replace what is in it.
    view: Mutex<Arc<View>>,
    /// What was wrong with OpenVRX's own list, until it is told.
    found_at_start: Mutex<Vec<ScanProblem>>,
}

/// A panic elsewhere leaves nothing half done in here.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl AppLibrary {
    /// Open OpenVRX's own list.  Nothing is looked for yet: until the first
    /// [`refresh`](Self::refresh) there are no applications.
    pub fn new(options: LibraryOptions) -> Self {
        let mut problems = Vec::new();
        let store = Store::open(options.data.clone(), &mut problems);
        problems.iter().for_each(|problem| tracing::warn!("{problem}"));
        Self {
            language: system::language(),
            sources: Mutex::default(),
            store: Mutex::new(store),
            view: Mutex::default(),
            found_at_start: Mutex::new(problems),
            options,
        }
    }

    /// The applications that were found last, sorted by name.
    pub fn applications(&self) -> Vec<Application> {
        self.view().applications.clone()
    }

    /// The application that `key` means: by its own key, one that programs
    /// know it by, or what it calls itself when somebody else started it.
    /// This is how a running program is matched with what is stored about it.
    pub fn application(&self, key: &str) -> Option<Application> {
        let view = self.view();
        let called = || view.records.iter().find(|record| record.application.is_called(key));
        view.find(key).or_else(called).map(|record| record.application.clone())
    }

    /// Start with what the last search found, before the first one of this
    /// time is over.  False when nothing is known from then.
    ///
    /// What was installed or removed since then is only noticed by
    /// [`refresh`](Self::refresh), so an application that can't be started may
    /// be gone, and one that isn't in the list may be there.
    pub fn recall(&self) -> bool {
        // Whoever searches already knows better in a moment.
        let mut sources = lock(&self.sources);
        if !self.view().records.is_empty() {
            return true;
        }
        let Some(found) = recall::read(&self.options.data, &self.language) else { return false };
        let remembered = lock(&self.store).content().manifest_paths.clone();
        let own = found.own.into_iter().filter(|manifest| remembered.iter().any(|path| same_path(path, &manifest.path)));
        *sources = Sources { own: own.collect(), ..found };
        self.publish(&mut sources);
        !self.view().records.is_empty()
    }

    /// Look for applications again, and say what couldn't be read.  The list
    /// stays as it was until this is done.
    pub fn refresh(&self) -> Vec<ScanProblem> {
        let _others_first = system::StandBack::now();
        let mut problems = std::mem::take(&mut *lock(&self.found_at_start));
        let mut sources = lock(&self.sources);
        let own_paths = lock(&self.store).content().manifest_paths.clone();
        let steam = self.options.steam.resolve(steam::find);
        let paths = self.options.openvr_paths.resolve(system::usual_openvr_path_file);
        let steamvr = steamvr::config_folder(paths.as_deref(), steam.as_deref());

        let steamvr_paths = steamvr.as_deref().map(|folder| steamvr::manifests(folder, &mut problems)).unwrap_or_default();
        let registered = self.read_manifests(&steamvr_paths, &mut problems);
        sources.own = self.read_manifests(&own_paths, &mut problems);
        let temporary: Vec<PathBuf> = sources.temporary.iter().map(|manifest| manifest.path.clone()).collect();
        sources.temporary = self.read_manifests(&temporary, &mut problems);

        let evidence = registered.iter().flat_map(|manifest| manifest.steam.clone()).collect();
        sources.steam = steam.map(|steam| steam::scan(&steam, &evidence, &mut problems)).unwrap_or_default();
        sources.steamvr = registered;
        sources.noted = BTreeMap::new();
        if let Some(folder) = steamvr {
            let Sources { own, temporary, steamvr, steam, noted, .. } = &mut *sources;
            let described = own.iter().chain(&*temporary).chain(&*steamvr).flat_map(|manifest| &manifest.entries).map(|entry| entry.key.clone());
            let ids = steam.applications.iter().filter_map(|application| application.steam_id);
            let of_steam = ids.flat_map(|id| [steam_key(id), steam_overlay_key(id)]);
            *noted = described.chain(of_steam).map(|key| (key.clone(), steamvr::noted(&folder, &key))).collect();
        }
        sources.findings.clear();
        self.publish(&mut sources);
        recall::write(&self.options.data, &self.language, &sources);
        problems
    }

    fn read_manifests(&self, paths: &[PathBuf], problems: &mut Vec<ScanProblem>) -> Vec<Manifest> {
        let mut manifests: Vec<Manifest> = Vec::new();
        for path in paths {
            if manifests.iter().any(|known| same_path(&known.path, path)) {
                continue;
            }
            match Manifest::read(path, &self.language) {
                Ok(manifest) => {
                    problems.extend(manifest.problems.iter().cloned());
                    manifests.push(manifest);
                }
                Err(error) => problems.push(ScanProblem::new(path, format!("A registered application manifest can't be read: {error}"))),
            }
        }
        manifests
    }

    /// Put the list together again after a change.
    fn publish(&self, sources: &mut Sources) {
        let content = lock(&self.store).content().clone();
        let view = Arc::new(View::new(sources, &content));
        *lock(&self.view) = view;
    }

    fn view(&self) -> Arc<View> {
        lock(&self.view).clone()
    }

    /// Add a program of the user's.  What is in the list already comes back
    /// as it is.
    ///
    /// Without `name` it is called like its file.
    pub fn add(&self, executable: &Path, name: Option<&str>) -> Result<Application, AppError> {
        let path: PathBuf = executable.components().collect();
        if !path.is_absolute() || path.to_str().is_none() {
            return Err(AppError::Invalid(format!("{} is no full path of a program.", executable.display())));
        }
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        let mut sources = lock(&self.sources);
        let view = self.view();
        let known = view.records.iter().filter(|record| record.listed).find(|record| {
            let application = &record.application;
            // What a manifest describes may be one of many things that the
            // same program does.
            let whole = application.source != ApplicationSource::Manifest || application.arguments.is_empty();
            whole && application.program.as_deref().is_some_and(|known| same_path(known, &path))
        });
        let key = match known {
            Some(known) => match &known.own {
                Some(key) => key.clone(),
                None => return Ok(known.application.clone()),
            },
            None => {
                let reason = unsuitable(&path).or_else(|| inspect(&path, None).problem);
                if let Some(reason) = reason {
                    return Err(AppError::CannotStart { name: name.map_or_else(|| name_of(&path), str::to_owned), reason });
                }
                new_key(&view, &sources, &path)
            }
        };
        lock(&self.store).change(|content| match content.programs.iter_mut().find(|own| own.key == key) {
            Some(own) => own.name = name.unwrap_or(&own.name).to_owned(),
            None => {
                content.programs.push(OwnProgram { key: key.clone(), name: name.map_or_else(|| name_of(&path), str::to_owned), path: path.clone() });
            }
        })?;
        self.publish(&mut sources);
        let view = self.view();
        let added = view.records.iter().find(|record| record.own.as_ref() == Some(&key));
        added.map(|record| record.application.clone()).ok_or(AppError::UnknownKey { key })
    }

    /// Take a program of the user's out of the list again.
    pub fn remove(&self, key: &str) -> Result<(), AppError> {
        let mut sources = lock(&self.sources);
        let view = self.view();
        let record = view.find(key).ok_or_else(|| AppError::UnknownKey { key: key.to_owned() })?;
        let Some(own) = &record.own else {
            let name = &record.application.name;
            return Err(AppError::Invalid(format!("{name} wasn't added by hand. It disappears from the list when it is uninstalled.")));
        };
        lock(&self.store).change(|content| {
            content.programs.retain(|program| program.key != *own);
            // What Steam or a manifest describes too stays in the list.
            if record.application.source == ApplicationSource::User {
                content.auto_launch.remove(&record.application.key);
                content.last_launch.remove(&record.application.key);
            }
        })?;
        self.publish(&mut sources);
        Ok(())
    }

    /// Start an application of [`applications`](Self::applications) so that
    /// it uses OpenVRX.
    pub fn launch(&self, key: &str, runtime: &RuntimeFiles) -> Result<Launched, AppError> {
        self.launch_registered(key, None, &[], "", runtime)
    }

    /// The applications that programs know about: those of all manifests, the
    /// Steam apps, and the user's own.  Nobody knows here which of them run.
    pub fn registered(&self) -> Vec<RegisteredApplication> {
        let view = self.view();
        let store = lock(&self.store);
        let content = store.content();
        let described = view.records.iter().flat_map(|record| {
            let auto_launch = starts_along(content, record);
            let last_launch = record.keys().filter_map(|key| content.last_launch.get(key)).max().copied().unwrap_or(0);
            record.registered.iter().map(move |one| RegisteredApplication {
                auto_launch,
                last_launch: one.last_launch.max(last_launch),
                ..one.clone()
            })
        });
        described.collect()
    }

    /// Register the applications that a manifest describes.  One that is
    /// registered already is read again.
    ///
    /// A temporary manifest counts until this library is dropped, the others
    /// are remembered.  SteamVR doesn't learn about either.
    pub fn add_manifest(&self, path: &Path, temporary: bool) -> Result<(), AppError> {
        let path: PathBuf = path.components().collect();
        let broken = |reason: String| AppError::BrokenManifest { path: path.clone(), reason };
        if !path.is_absolute() || path.to_str().is_none() {
            return Err(broken("it needs a full path".into()));
        }
        let mut sources = lock(&self.sources);
        let manifest = Manifest::read(&path, &self.language).map_err(broken)?;
        if manifest.entries.is_empty() && manifest.steam.is_empty() {
            let reason = manifest.problems.first().map_or_else(|| "it describes no application".to_owned(), |problem| problem.message.clone());
            return Err(broken(reason));
        }
        manifest.problems.iter().for_each(|problem| tracing::warn!("{problem}"));

        let remembered = lock(&self.store).content().manifest_paths.iter().any(|known| same_path(known, &path));
        let temporary = temporary && !remembered;
        if !temporary {
            lock(&self.store).change(|content| {
                take_out(&mut content.forgotten_manifests, &path);
                take_out(&mut content.manifest_paths, &path);
                content.manifest_paths.push(path.clone());
            })?;
        }
        let others = |known: &Manifest| !same_path(&known.path, &path);
        sources.own.retain(others);
        sources.temporary.retain(others);
        for entry in &manifest.entries {
            if let Start::Program { program, .. } = &entry.start {
                // It may be a new version.
                sources.findings.remove(&comparable(program));
            }
        }
        if temporary { &mut sources.temporary } else { &mut sources.own }.push(manifest);
        self.publish(&mut sources);
        tracing::info!(manifest = %path.display(), temporary, "registered applications");
        Ok(())
    }

    /// Forget the applications of a manifest.  One that SteamVR has stays in
    /// SteamVR's list, and OpenVRX remembers to leave it out.
    pub fn remove_manifest(&self, path: &Path) -> Result<(), AppError> {
        let mut sources = lock(&self.sources);
        let is_it = |known: &Path| same_path(known, path);
        let temporary = sources.temporary.iter().any(|known| is_it(&known.path));
        let steamvr = sources.steamvr.iter().any(|known| is_it(&known.path));
        {
            let mut store = lock(&self.store);
            let content = store.content();
            let remembered = content.manifest_paths.iter().any(|known| is_it(known));
            let visible = steamvr && !content.forgotten_manifests.iter().any(|known| is_it(known));
            if !temporary && !remembered && !visible {
                return Err(AppError::UnknownManifest { path: path.to_owned() });
            }
            store.change(|content| {
                take_out(&mut content.manifest_paths, path);
                if visible {
                    content.forgotten_manifests.push(path.to_owned());
                }
            })?;
        }
        sources.own.retain(|known| !is_it(&known.path));
        sources.temporary.retain(|known| !is_it(&known.path));
        sources.instances.retain(|(manifest, _)| !is_it(manifest));
        self.publish(&mut sources);
        tracing::info!(manifest = %path.display(), "forgot applications");
        Ok(())
    }

    /// Say whether an application starts along with OpenVRX.  None does
    /// before this was called for it, whatever SteamVR has noted.
    pub fn set_auto_launch(&self, key: &str, on: bool) -> Result<(), AppError> {
        let view = self.view();
        let record = view.find(key).ok_or_else(|| AppError::UnknownKey { key: key.to_owned() })?;
        if on && record.template.is_some() {
            return Err(AppError::Invalid(format!("{} is only a template, and can't be started itself.", record.application.name)));
        }
        lock(&self.store).change(|content| {
            record.keys().for_each(|key| {
                content.auto_launch.remove(key);
            });
            if on {
                content.auto_launch.insert(record.application.key.clone());
            }
        })?;
        Ok(())
    }

    /// Keys of the applications that are to start along with OpenVRX and are
    /// there.
    pub fn auto_launched(&self) -> Vec<String> {
        let view = self.view();
        let store = lock(&self.store);
        let wanted = view.records.iter().filter(|record| starts_along(store.content(), record));
        wanted.map(|record| record.application.key.clone()).collect()
    }

    /// Start a registered application so that it uses OpenVRX.
    ///
    /// With `instance`, `key` is a template, and an application with that new
    /// key is made from it: registered until this library is dropped, with
    /// `overrides` in place of the template's properties, by the names that a
    /// manifest has for them.  `arguments` come after those of the manifest,
    /// quoted the way the program wants them.
    pub fn launch_registered(
        &self,
        key: &str,
        instance: Option<&str>,
        overrides: &[(String, String)],
        arguments: &str,
        runtime: &RuntimeFiles,
    ) -> Result<Launched, AppError> {
        let key = match instance {
            Some(instance) => {
                self.make_instance(key, instance, overrides)?;
                instance
            }
            None if overrides.is_empty() => key,
            None => return Err(AppError::Invalid("Only an application made from a template can have other properties.".into())),
        };
        let view = self.view();
        let (application, mut launched) = self.with_order(&view, key, arguments, |order| launch::start(order, runtime))?;
        launched.notes.splice(0..0, application.notes.iter().cloned());
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let noted = lock(&self.store).change(|content| {
            content.last_launch.insert(application.key.clone(), now);
        });
        if let Err(error) = noted {
            tracing::warn!(key, %error, "the time of this start isn't remembered");
        }
        Ok(launched)
    }

    /// Whether an application could be started now, for somebody who gives
    /// something up for it.  The system may still refuse.
    pub fn check(&self, key: &str, runtime: &RuntimeFiles) -> Result<(), AppError> {
        self.with_order(&self.view(), key, "", |order| launch::check(&order, runtime)).map(|_| ())
    }

    /// Whether an application is known to draw a world of its own.  False for
    /// overlays and tools, and for those that nobody knows anything about
    /// before they have used OpenVRX once.
    pub fn expects_world(&self, key: &str) -> bool {
        let view = self.view();
        let Some(record) = view.find(key) else { return false };
        let application = &record.application;
        let remembered = lock(&self.store).content().draws_world.get(&application.key).copied();
        remembered.unwrap_or(application.kind == AppKind::Scene && (application.is_game || application.apis == [AppApi::OpenXr]))
    }

    /// Whether an application may turn out to draw a world of its own: false
    /// for those that are known to be overlays or tools.
    pub fn may_draw_world(&self, key: &str) -> bool {
        let view = self.view();
        let Some(record) = view.find(key) else { return false };
        let remembered = lock(&self.store).content().draws_world.get(&record.application.key).copied();
        remembered.unwrap_or(record.application.kind == AppKind::Scene)
    }

    /// Remember what an application turned out to be.
    pub fn remember_world(&self, key: &str, draws: bool) {
        let Some(application) = self.application(key) else { return };
        let noted = lock(&self.store).change(|content| {
            content.draws_world.insert(application.key.clone(), draws);
        });
        if let Err(error) = noted {
            tracing::warn!(key, %error, "what kind of application it is isn't remembered");
        }
    }

    /// Put together what starting an application takes, and do something with
    /// that.
    fn with_order<'v, T>(
        &self,
        view: &'v View,
        key: &str,
        arguments: &str,
        act: impl FnOnce(Order<'_>) -> Result<T, String>,
    ) -> Result<(&'v Application, T), AppError> {
        let record = view.find(key).ok_or_else(|| AppError::UnknownKey { key: key.to_owned() })?;
        let application = &record.application;
        let name = || application.name.clone();
        if record.template.is_some() {
            return Err(AppError::Invalid(format!("{} is only a template, and can't be started itself.", name())));
        }
        // Several manifests can describe the same program, with different
        // arguments.
        let (program, own_arguments, folder) = match record.registered.iter().find(|one| one.key == key) {
            Some(one) if one.url.is_empty() => (PathBuf::from(&one.binary), &one.arguments, PathBuf::from(&one.working_directory)),
            Some(one) => {
                let reason = format!("{} is started through a link ({}), which OpenVRX doesn't open.", name(), one.url);
                return Err(AppError::NotSupported(reason));
            }
            None => {
                let path = |path: &Option<PathBuf>| path.clone().unwrap_or_default();
                (path(&application.program), &application.arguments, path(&application.working_folder))
            }
        };
        if let Some(reason) = &application.problem {
            return Err(AppError::CannotStart { name: name(), reason: reason.clone() });
        }
        let mut steam = application.steam_id.zip(record.install.as_deref());
        let mut own_arguments = own_arguments.as_str();
        if launch::STEAM_STARTS_ITS_GAMES {
            // Steam knows how it starts an app, and nothing about other
            // programs that lie in the app's folder.
            let is_the_app = application.source == ApplicationSource::Steam && application.program.as_deref() == Some(program.as_path());
            steam = steam.filter(|_| is_the_app);
            if steam.is_some() {
                own_arguments = "";
            }
        }
        let order = Order {
            key,
            program: &program,
            arguments: [own_arguments, arguments.trim()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" "),
            folder: &folder,
            steam,
            apis: &application.apis,
        };
        let done = act(order).map_err(|reason| AppError::CannotStart { name: name(), reason })?;
        Ok((application, done))
    }

    /// Make an application from a template and register it.
    fn make_instance(&self, template: &str, key: &str, overrides: &[(String, String)]) -> Result<(), AppError> {
        check_key(key).map_err(|reason| AppError::Invalid(format!("{key} can't be the key of an application: {reason}.")))?;
        let mut sources = lock(&self.sources);
        let view = self.view();
        let record = view.find(template).ok_or_else(|| AppError::UnknownKey { key: template.to_owned() })?;
        let name = &record.application.name;
        let (Some(entry), Some(registered)) = (&record.template, record.registered.first()) else {
            return Err(AppError::Invalid(format!("{name} is no template.")));
        };
        if view.find(key).is_some_and(|other| !other.registered.iter().all(|one| one.instanced)) {
            return Err(AppError::KeyTaken { key: key.to_owned() });
        }
        let manifest = PathBuf::from(&registered.manifest);
        let made = entry.instance(&manifest, key, overrides, &self.language);
        let made = made.map_err(|reason| {
            let reason = format!("What was to be made from it can't work: {reason}.");
            AppError::CannotStart { name: name.clone(), reason }
        })?;
        sources.instances.retain(|(_, other)| other.key != key);
        sources.instances.push((manifest, made));
        self.publish(&mut sources);
        Ok(())
    }
}

/// True when the user or a program has switched on that it starts by itself.
fn starts_along(content: &Content, record: &Record) -> bool {
    record.template.is_none() && record.keys().any(|key| content.auto_launch.contains(key))
}

#[cfg(all(test, windows))]
mod tests;
#[cfg(all(test, target_os = "linux"))]
mod tests_linux;
