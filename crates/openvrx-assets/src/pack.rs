//! The art pack: device icons and render models in one file of OpenVRX's own.
//!
//! [`build`] collects the art of a SteamVR installation and its drivers:
//! every status icon with its lookup table, plus a version four times the
//! size (see [`crate::upscale`]), and every render model in a compact binary
//! form with its textures.  Afterwards OpenVRX shows every device without
//! SteamVR being there.
//!
//! The pack keeps the folder layout of its source, so icons and models are
//! found in it by the same rules as on disk ([`SteamVrInstall::from_pack`]).
//! It can be a file on its own or part of another one, such as OpenVRX's
//! program file.  It holds artwork of Valve and the headset vendors, which
//! is why none comes with the source code: everyone builds theirs from their
//! own installation.
//!
//! ```text
//! "OVXPACK1" | files ... | index (deflated JSON) | index offset u64, length u64 | "OVXPEND1"
//! ```

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};

use crate::steamvr::{DriverResources, SteamVrInstall};
use crate::{json, model, model_file, parts, upscale, AssetError, Rgba};

const MAGIC: &[u8; 8] = b"OVXPACK1";
const END: &[u8; 8] = b"OVXPEND1";
const TRAILER: u64 = 24;

/// Height the enlarged icons have at least, in pixels: four times SteamVR's.
const ICON_HEIGHT: u32 = 128;
/// Pictures higher than this are not status icons.
const MAX_ICON_SOURCE: u32 = 600;
/// What the enlarged version of an icon is called.
pub(crate) const LARGE_SUFFIX: &str = "_4x";

/// Extension of a single part of a model, whose pictures are those of the
/// whole model.
const PART: &str = "ovxp";

/// Folder the files of a pack seem to be in.
const ROOT: &str = "pack:";

/// Models in SteamVR's folder that are no devices.
const SCENERY: &[&str] = &["stage", "stars", "far_floor", "hard_bounds", "dock_indicator"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Entry {
    at: u64,
    len: u64,
    /// Length once unpacked, when it is deflated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raw: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DriverEntry {
    name: String,
    status_icons: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Index {
    made_from: String,
    drivers: Vec<DriverEntry>,
    files: BTreeMap<String, Entry>,
}

/// What a pack holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackSummary {
    pub drivers: usize,
    pub icons: usize,
    pub models: usize,
    pub bytes: u64,
    /// Files that were left out, with the reason.
    pub skipped: Vec<String>,
}

/// An open art pack.
#[derive(Debug)]
pub struct ArtPack {
    path: PathBuf,
    start: u64,
    len: u64,
    file: File,
    index: Index,
}

/// The name a file has in a pack: lower case, `/` between folders.
fn key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let text = text.strip_prefix(ROOT).unwrap_or(&text);
    text.split('/').filter(|part| !part.is_empty() && *part != ".").collect::<Vec<_>>().join("/")
}

fn read_at(file: &File, at: u64, buf: &mut [u8]) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match file.seek_read(&mut buf[done..], at + done as u64)? {
                0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, at)
    }
}

impl ArtPack {
    /// Open a pack file.
    pub fn open(path: &Path) -> Result<ArtPack, AssetError> {
        let len = std::fs::metadata(path).map_err(|e| AssetError::io(path, e))?.len();
        Self::open_part(path, 0, len)
    }

    /// Open a pack that is part of another file.
    pub fn open_part(path: &Path, start: u64, len: u64) -> Result<ArtPack, AssetError> {
        let file = File::open(path).map_err(|e| AssetError::io(path, e))?;
        let read = |at: u64, n: u64| -> Result<Vec<u8>, AssetError> {
            if at.checked_add(n).is_none_or(|end| end > len) || n > (1 << 30) {
                return Err(AssetError::parse(path, "the art pack is cut off"));
            }
            let mut buf = vec![0; n as usize];
            read_at(&file, start + at, &mut buf).map_err(|e| AssetError::io(path, e))?;
            Ok(buf)
        };
        if len < TRAILER + 8 || read(0, 8)? != MAGIC {
            return Err(AssetError::parse(path, "not an art pack"));
        }
        let trailer = read(len - TRAILER, TRAILER)?;
        if &trailer[16..] != END {
            return Err(AssetError::parse(path, "the art pack is cut off"));
        }
        let number = |b: &[u8]| u64::from_le_bytes(b.try_into().expect("eight bytes"));
        let packed = read(number(&trailer[..8]), number(&trailer[8..16]))?;
        let index = serde_json::from_reader(DeflateDecoder::new(packed.as_slice())).map_err(|e| AssetError::parse(path, e.to_string()))?;
        Ok(ArtPack { path: path.to_owned(), start, len, file, index })
    }

    /// Open the pack at the end of a program.  `Ok(None)` when it has none.
    pub fn open_attached(program: &Path) -> Result<Option<ArtPack>, AssetError> {
        match attached(program).map_err(|e| AssetError::io(program, e))? {
            Some((start, len)) => Self::open_part(program, start, len).map(Some),
            None => Ok(None),
        }
    }

    /// Add the pack at the end of the program `from` to the end of the program
    /// `to`, which takes its place.  Returns `false` when there is none, or
    /// `to` has one of its own.
    pub fn carry_over(from: &Path, to: &Path) -> std::io::Result<bool> {
        let Some((start, len)) = attached(from)? else { return Ok(false) };
        if attached(to)?.is_some() {
            return Ok(false);
        }
        let mut pack = File::open(from)?;
        pack.seek(SeekFrom::Start(start))?;
        let copied = std::io::copy(&mut pack.take(len), &mut File::options().append(true).open(to)?)?;
        if copied == len { Ok(true) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) }
    }

    /// The file it is in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What it was built from.
    pub fn made_from(&self) -> &str {
        &self.index.made_from
    }

    /// What it holds.
    pub fn summary(&self) -> PackSummary {
        let count = |ext: &str| self.index.files.keys().filter(|k| k.ends_with(ext)).count();
        PackSummary {
            drivers: self.index.drivers.len(),
            icons: count(".png") - count(&format!("{LARGE_SUFFIX}.png")),
            models: count(".ovxm"),
            bytes: self.len,
            skipped: Vec::new(),
        }
    }

    /// Whether the pack has this file.
    pub fn has(&self, path: &Path) -> bool {
        self.index.files.contains_key(&key(path))
    }

    /// The contents of a file.
    pub fn read(&self, path: &Path) -> Result<Vec<u8>, AssetError> {
        let entry = self.index.files.get(&key(path)).ok_or_else(|| AssetError::NotFound(path.display().to_string()))?;
        if entry.at + entry.len > self.len {
            return Err(AssetError::parse(&self.path, "the art pack is cut off"));
        }
        let mut data = vec![0; entry.len as usize];
        read_at(&self.file, self.start + entry.at, &mut data).map_err(|e| AssetError::io(&self.path, e))?;
        match entry.raw {
            None => Ok(data),
            Some(raw) => {
                let mut out = Vec::with_capacity(raw.min(1 << 28) as usize);
                DeflateDecoder::new(data.as_slice()).read_to_end(&mut out).map_err(|e| AssetError::io(&self.path, e))?;
                Ok(out)
            }
        }
    }

    /// Render models below a `rendermodels` folder.
    pub(crate) fn models_in(&self, dir: &Path) -> Vec<String> {
        let prefix = format!("{}/", key(dir));
        self.index.files.keys().filter_map(|k| k.strip_prefix(&prefix)?.strip_suffix(".ovxm")?.split('/').next_back().map(str::to_owned)).collect()
    }

    pub(crate) fn runtime() -> PathBuf {
        PathBuf::from(ROOT)
    }

    pub(crate) fn drivers(&self) -> Vec<DriverResources> {
        self.index
            .drivers
            .iter()
            .map(|d| DriverResources {
                name: d.name.clone(),
                root: PathBuf::from(format!("{ROOT}/drivers/{}", d.name)),
                builtin: false,
                status_icons: d.status_icons.clone(),
                resources_error: None,
            })
            .collect()
    }
}

/// Adds files to a pack being written.
struct Packer {
    out: std::io::BufWriter<File>,
    at: u64,
    index: Index,
}

impl Packer {
    fn add(&mut self, name: String, data: &[u8], deflate: bool) -> std::io::Result<()> {
        if self.index.files.contains_key(&name) {
            return Ok(());
        }
        let packed = if deflate {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(7));
            encoder.write_all(data)?;
            Some(encoder.finish()?).filter(|p| p.len() < data.len())
        } else {
            None
        };
        let stored = packed.as_deref().unwrap_or(data);
        self.out.write_all(stored)?;
        self.index.files.insert(name, Entry { at: self.at, len: stored.len() as u64, raw: packed.is_some().then_some(data.len() as u64) });
        self.at += stored.len() as u64;
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<u64> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(9));
        serde_json::to_writer(&mut encoder, &self.index)?;
        let packed = encoder.finish()?;
        self.out.write_all(&packed)?;
        self.out.write_all(&self.at.to_le_bytes())?;
        self.out.write_all(&(packed.len() as u64).to_le_bytes())?;
        self.out.write_all(END)?;
        self.out.flush()?;
        Ok(self.at + packed.len() as u64 + TRAILER)
    }
}

/// SteamVR keeps recolored copies of icons next to them, with a hash in the
/// name (`tracker_status_off.6e6c89c9.png`).
fn is_recolored_copy(stem: &str) -> bool {
    stem.rsplit_once('.').is_some_and(|(_, hash)| (6..=8).contains(&hash.len()) && hash.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The PNG files of a folder and the folders in it.
fn pngs_below(dir: &Path, depth: usize, out: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            if depth > 0 {
                pngs_below(&path, depth - 1, out);
            }
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) && !path.file_stem().is_some_and(|s| is_recolored_copy(&s.to_string_lossy())) {
            out.insert(path);
        }
    }
}

/// One piece of work for the threads that build a pack.
enum Task {
    /// The variants of an icon and its name in the pack, without `.png`.
    Icon { files: Vec<PathBuf>, name: String },
    Model { folder: PathBuf, bare: String, name: String },
}

type Output = (String, Vec<u8>, bool);

fn icon_task(files: &[PathBuf], name: &str) -> Result<Vec<Output>, AssetError> {
    let mut out = Vec::new();
    let mut best: Option<Rgba> = None;
    for file in files {
        let bytes = std::fs::read(file).map_err(|e| AssetError::io(file, e))?;
        let image = Rgba::decode(&bytes, file)?;
        if image.height > MAX_ICON_SOURCE || image.height < 4 {
            return Err(AssetError::parse(file, format!("{}×{} pixels is no icon size", image.width, image.height)));
        }
        if file == files.last().expect("not empty") {
            out.push((format!("{name}.png"), bytes, false));
        }
        if best.as_ref().is_none_or(|b| image.height > b.height) {
            best = Some(image);
        }
    }
    if let Some(best) = best {
        let factor = ICON_HEIGHT.div_ceil(best.height);
        let large = upscale::enlarge(&best, factor);
        out.push((format!("{name}{LARGE_SUFFIX}.png"), large.to_png()?, false));
    }
    Ok(out)
}

fn run(task: &Task) -> Result<Vec<Output>, AssetError> {
    match task {
        Task::Icon { files, name } => icon_task(files, name),
        Task::Model { folder, bare, name } => {
            let model = model::load(folder, bare)?;
            let mut out = vec![(format!("{name}.ovxm"), model_file::encode(&model)?, true)];
            let about = folder.join(format!("{bare}.json"));
            if about.is_file() {
                out.extend(part_files(folder, name, &about, &model)?);
            }
            Ok(out)
        }
    }
}

/// What describes a model's parts, and the shape of each.
fn part_files(folder: &Path, name: &str, about: &Path, whole: &model::RenderModel) -> Result<Vec<Output>, AssetError> {
    let description = json::read(about)?;
    let text = serde_json::to_vec(&description).map_err(|e| AssetError::parse(about, e.to_string()))?;
    let mut out = vec![(format!("{name}.json"), text, true)];
    let place = name.rsplit_once('/').map_or("", |(place, _)| place);
    let stems: BTreeSet<String> = parts::files(&description).iter().filter_map(|file| Some(file.file_stem()?.to_str()?.to_owned())).collect();
    for stem in stems {
        // SteamVR's own lists name a few files that don't exist.
        if !folder.join(format!("{stem}.obj")).is_file() {
            continue;
        }
        let mut part = model::load(folder, &stem)?;
        for texture in &mut part.textures {
            if whole.textures.iter().any(|t| t.path == texture.path) {
                texture.image = Rgba { width: 1, height: 1, pixels: vec![0; 4] };
            }
        }
        out.push((key(&Path::new(place).join(format!("{stem}.{PART}"))), model_file::encode(&part)?, true));
    }
    Ok(out)
}

/// Everything in an installation that goes into its pack.
fn tasks(install: &SteamVrInstall) -> Vec<Task> {
    let mut tasks = Vec::new();
    let mut folders: Vec<(String, PathBuf, Option<&DriverResources>)> = Vec::new();
    if let Some(resources) = install.runtime_resources() {
        folders.push(("resources".into(), resources, None));
    }
    let mut seen = HashSet::new();
    for driver in &install.drivers {
        if seen.insert(driver.name.to_lowercase()) {
            folders.push((format!("drivers/{}/resources", driver.name), driver.resources(), Some(driver)));
        }
    }
    for (prefix, resources, driver) in folders {
        let mut icons = BTreeSet::new();
        pngs_below(&resources.join("icons"), 2, &mut icons);
        // Icons of the driver's table may be anywhere in its folder.
        for raw in driver.iter().flat_map(|d| d.status_icons.values().flat_map(|props| props.values())) {
            let Some(path) = install.resolve(raw, driver.map(|d| d.name.as_str())) else { continue };
            for file in crate::icons::variants(&path.with_extension("png")) {
                if file.is_file() && file.starts_with(&resources) {
                    icons.insert(file);
                }
            }
        }
        // Together by name, the ordinary file last.
        let mut groups: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        for file in icons {
            groups.entry(crate::icons::plain_path(&file)).or_default().push(file);
        }
        for (plain, mut files) in groups {
            files.sort_by_key(|f| *f == plain);
            let Ok(relative) = plain.strip_prefix(&resources) else { continue };
            tasks.push(Task::Icon { files, name: key(&Path::new(&prefix).join(relative.with_extension(""))) });
        }
        if let Ok(entries) = std::fs::read_dir(resources.join("rendermodels")) {
            for folder in entries.flatten().map(|e| e.path()) {
                let Some(bare) = folder.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
                if folder.is_dir() && !bare.contains('.') && !SCENERY.contains(&bare.as_str()) && crate::steamvr::has_obj(&folder) {
                    let name = key(&Path::new(&prefix).join("rendermodels").join(&bare).join(&bare));
                    tasks.push(Task::Model { folder, bare, name });
                }
            }
        }
    }
    tasks
}

/// Collect the art of `install` into a pack at `out`.  `progress` is told
/// how far it is, from 0 to 1.
pub fn build(install: &SteamVrInstall, made_from: &str, out: &Path, progress: &dyn Fn(f32)) -> Result<PackSummary, AssetError> {
    let io = |e: std::io::Error| AssetError::io(out, e);
    let tasks = tasks(install);
    if tasks.is_empty() {
        return Err(AssetError::NotFound("device art: there is no SteamVR installation to take it from".into()));
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    // Complete before it gets its name, so a pack is never half there.
    let partial = out.with_extension("part");
    let mut packer = Packer { out: std::io::BufWriter::new(File::create(&partial).map_err(io)?), at: 0, index: Index::default() };
    packer.out.write_all(MAGIC).map_err(io)?;
    packer.at = MAGIC.len() as u64;
    packer.index.made_from = made_from.to_owned();
    let mut seen = HashSet::new();
    for driver in &install.drivers {
        if seen.insert(driver.name.to_lowercase()) {
            packer.index.drivers.push(DriverEntry { name: driver.name.clone(), status_icons: driver.status_icons.clone() });
        }
    }

    let total = tasks.len();
    let queue = Mutex::new(tasks.into_iter().enumerate());
    let mut skipped = Vec::new();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 12);
    std::thread::scope(|scope| -> Result<(), AssetError> {
        let (tx, rx) = channel();
        for _ in 0..threads {
            let (tx, queue) = (tx.clone(), &queue);
            scope.spawn(move || loop {
                let next = queue.lock().ok().and_then(|mut q| q.next());
                let Some((i, task)) = next else { break };
                if tx.send((i, run(&task))).is_err() {
                    break;
                }
            });
        }
        drop(tx);
        for (done, (_, result)) in rx.iter().enumerate() {
            match result {
                Ok(files) => {
                    for (name, data, deflate) in files {
                        packer.add(name, &data, deflate).map_err(io)?;
                    }
                }
                Err(e) => skipped.push(e.to_string()),
            }
            progress((done + 1) as f32 / total as f32);
        }
        Ok(())
    })?;
    skipped.sort();
    packer.finish().map_err(io)?;
    std::fs::rename(&partial, out).map_err(io)?;
    let mut summary = ArtPack::open(out)?.summary();
    summary.skipped = skipped;
    Ok(summary)
}

/// Where art files are read from.
#[derive(Debug, Clone, Default)]
pub enum Files {
    /// The disk.
    #[default]
    Disk,
    /// An art pack.
    Pack(Arc<ArtPack>),
}

impl PartialEq for Files {
    fn eq(&self, other: &Files) -> bool {
        match (self, other) {
            (Files::Disk, Files::Disk) => true,
            (Files::Pack(a), Files::Pack(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Files {
    /// The pack that holds `path`, or `None` for a file on the disk.  An
    /// install made from a pack also has the drivers found on this PC, whose
    /// files stay on the disk.
    fn pack_of(&self, path: &Path) -> Option<&ArtPack> {
        match self {
            Files::Pack(pack) if path.starts_with(ROOT) => Some(pack),
            _ => None,
        }
    }

    pub fn is_file(&self, path: &Path) -> bool {
        match self.pack_of(path) {
            None => path.is_file(),
            Some(pack) => pack.has(path),
        }
    }

    /// An image file.
    pub fn image(&self, path: &Path) -> Result<Rgba, AssetError> {
        match self.pack_of(path) {
            None => Rgba::load(path),
            Some(pack) => Rgba::decode(&pack.read(path)?, path),
        }
    }

    /// Whether `folder` holds the render model `name`.
    pub(crate) fn has_model(&self, folder: &Path, name: &str) -> bool {
        match self.pack_of(folder) {
            None => crate::steamvr::has_obj(folder),
            Some(pack) => pack.has(&folder.join(format!("{name}.ovxm"))),
        }
    }

    /// What a JSON file says.
    pub(crate) fn json(&self, path: &Path) -> Result<serde_json::Value, AssetError> {
        match self.pack_of(path) {
            None => json::read(path),
            Some(pack) => serde_json::from_slice(&pack.read(path)?).map_err(|e| AssetError::parse(path, e.to_string())),
        }
    }

    /// Whether `path` is inside the art pack these are from.
    pub fn is_packed(&self, path: &Path) -> bool {
        self.pack_of(path).is_some()
    }

    /// Load a part of a model by the path of its file, see
    /// [`crate::parts::Part::file`].
    pub fn part(&self, path: &Path) -> Result<model::RenderModel, AssetError> {
        let names = path.parent().zip(path.file_stem().and_then(|stem| stem.to_str()));
        let (folder, stem) = names.ok_or_else(|| AssetError::NotFound(path.display().to_string()))?;
        let Some(pack) = self.pack_of(folder) else { return model::load(folder, stem) };
        let mut part = model_file::decode(&pack.read(&folder.join(format!("{stem}.{PART}")))?).map_err(|e| AssetError::parse(path, e))?;
        // The whole model has the name of the folder.
        if let Some(whole) = folder.file_name().and_then(|name| name.to_str()) {
            let whole = self.model(folder, whole)?;
            for texture in &mut part.textures {
                if let Some(same) = whole.textures.iter().find(|t| t.path == texture.path) {
                    texture.image = same.image.clone();
                }
            }
        }
        Ok(part)
    }

    /// Load the render model `name` from its folder.
    pub fn model(&self, folder: &Path, name: &str) -> Result<model::RenderModel, AssetError> {
        match self.pack_of(folder) {
            None => model::load(folder, name),
            Some(pack) => {
                let path = folder.join(format!("{name}.ovxm"));
                model_file::decode(&pack.read(&path)?).map_err(|e| AssetError::parse(&path, e))
            }
        }
    }
}

/// Where the pack at the end of a program is: its first byte and its length.
/// A signature may follow it, after some zeros.
fn attached(program: &Path) -> std::io::Result<Option<(u64, u64)>> {
    let file = File::open(program)?;
    let len = file.metadata()?.len();
    let read = |at: u64, buf: &mut [u8]| if at + buf.len() as u64 <= len { read_at(&file, at, buf).map(|()| true) } else { Ok(false) };
    let mut number = [0; 4];
    // A program's header says where the signature is.
    if !read(0x3C, &mut number)? {
        return Ok(None);
    }
    let header = u64::from(u32::from_le_bytes(number));
    let (mut mark, mut signature) = ([0; 4], [0; 8]);
    if !read(header, &mut mark)? || &mark != b"PE\0\0" || !read(header + 168, &mut signature)? {
        return Ok(None);
    }
    let [offset, size] = [0, 4].map(|at| u64::from(u32::from_le_bytes(signature[at..at + 4].try_into().expect("four bytes"))));
    let end = if size > 0 { offset } else { len };
    for zeros in 0..8 {
        let mut trailer = [0; TRAILER as usize];
        let Some(at) = end.checked_sub(TRAILER + zeros) else { break };
        if read(at, &mut trailer)? && &trailer[16..] == END {
            let [index, index_len] = [0, 8].map(|at| u64::from_le_bytes(trailer[at..at + 8].try_into().expect("eight bytes")));
            let pack = index.checked_add(index_len).and_then(|n| n.checked_add(TRAILER));
            return Ok(pack.and_then(|pack| Some(((at + TRAILER).checked_sub(pack)?, pack))));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::{IconKind, IconRequest, IconState};
    use crate::steamvr::tests::fake_install;

    #[test]
    fn recolored_copies_are_told_apart() {
        assert!(is_recolored_copy("tracker_status_off.6e6c89c9"));
        assert!(is_recolored_copy("headset_status_error@2x.221d7d3"));
        assert!(!is_recolored_copy("tracker_status_off"));
        assert!(!is_recolored_copy("tracker_v1.0"));
    }

    #[test]
    fn a_pack_has_the_parts_of_a_model() {
        let dir = std::env::temp_dir().join(format!("openvrx-assets-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = fake_install(&dir);
        let wand = dir.join("SteamVR/resources/rendermodels/wand");
        std::fs::create_dir_all(&wand).unwrap();
        let shape = |size: u32| format!("mtllib wand.mtl\nusemtl skin\nv 0 0 0\nv {size} 0 0\nv 0 {size} 0\nvt 0 0\nf 1/1 2/1 3/1\n");
        std::fs::write(wand.join("wand.obj"), shape(9)).unwrap();
        std::fs::write(wand.join("button.obj"), shape(1)).unwrap();
        std::fs::write(wand.join("wand.mtl"), "newmtl skin\nmap_Kd skin.png\n").unwrap();
        let skin = Rgba { width: 8, height: 8, pixels: [1, 2, 3, 255].repeat(64) };
        std::fs::write(wand.join("skin.png"), skin.to_png().unwrap()).unwrap();
        let about = r#"{ "thumbnail": "wand.png", "components": { "button": { "filename": "button.obj", }, "lost": { "filename": "lost.obj" }, "tip": {} } }"#;
        std::fs::write(wand.join("wand.json"), about).unwrap();

        let file = dir.join("art.ovxpack");
        let summary = build(&install, "a test", &file, &|_| {}).unwrap();
        assert!(summary.skipped.iter().all(|problem| !problem.contains("wand")), "{:?}", summary.skipped);
        let packed = SteamVrInstall::from_pack(Arc::new(ArtPack::open(&file).unwrap()));
        let (mut there, here) = (packed.parts("wand"), install.parts("wand"));
        assert_eq!(there.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["button", "lost", "tip"]);
        let button = there.remove(0).file.unwrap();
        assert!(packed.files.is_packed(&button) && !install.files.is_packed(here[0].file.as_ref().unwrap()));
        for model in [packed.files.part(&button).unwrap(), install.files.part(here[0].file.as_ref().unwrap()).unwrap()] {
            assert_eq!(model.bounds.1, [1.0, 1.0, 0.0]);
            let texture = model.materials[model.meshes[0].material].texture.unwrap();
            let image = &model.textures[texture].image;
            // Pictures of models are kept with a small loss.
            assert_eq!([image.width, image.height], [8, 8]);
            assert!(image.pixels.iter().zip(&skin.pixels).all(|(a, b)| a.abs_diff(*b) < 8), "{:?}", &image.pixels[..4]);
        }
        assert!(packed.files.part(&there[0].file.clone().unwrap()).is_err());
        assert_eq!(packed.thumbnail("wand"), None);
        // A part is no model of its own.
        assert!(packed.render_models().iter().all(|(_, name)| name != "button"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pack_finds_what_its_source_had() {
        let dir = std::env::temp_dir().join(format!("openvrx-assets-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = fake_install(&dir);
        let icons = dir.join("SteamVR/drivers/htc/resources/icons");
        let picture = Rgba { width: 50, height: 32, pixels: [180, 190, 200, 255].repeat(50 * 32) };
        std::fs::write(icons.join("headset_status_ready.png"), picture.to_png().unwrap()).unwrap();
        std::fs::write(icons.join("headset_status_ready.6e6c89c9.png"), picture.to_png().unwrap()).unwrap();
        let model = dir.join("SteamVR/resources/rendermodels/thing");
        std::fs::create_dir_all(&model).unwrap();
        std::fs::write(model.join("thing.obj"), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();

        let file = dir.join("art/device-art.ovxpack");
        let summary = build(&install, "a test", &file, &|_| {}).unwrap();
        assert_eq!((summary.icons, summary.models > 0), (1, true), "{summary:?}");

        // At the end of a program, signed or not.
        let pack = std::fs::read(&file).unwrap();
        let mut program = vec![7u8; 1000];
        program[0x3C..0x40].copy_from_slice(&64u32.to_le_bytes());
        program[64..68].copy_from_slice(b"PE\0\0");
        program[232..240].fill(0);
        let (whole, newer) = (dir.join("program.exe"), dir.join("newer.exe"));
        std::fs::write(&whole, &program).unwrap();
        std::fs::write(&newer, [&program[..], &[7; 100]].concat()).unwrap();
        assert!(ArtPack::open_attached(&whole).unwrap().is_none());
        assert!(!ArtPack::carry_over(&whole, &newer).unwrap(), "there is none");
        std::fs::write(&whole, [&program[..], &pack].concat()).unwrap();
        assert_eq!(ArtPack::open_attached(&whole).unwrap().unwrap().summary().icons, 1);
        program[232..236].copy_from_slice(&(1000 + pack.len() as u32 + 5).to_le_bytes());
        program[236..240].copy_from_slice(&16u32.to_le_bytes());
        std::fs::write(&whole, [&program[..], &pack, &[0; 5], &[9; 16]].concat()).unwrap();
        assert_eq!(ArtPack::open_attached(&whole).unwrap().unwrap().summary().icons, 1);
        assert!(ArtPack::open_attached(&file).unwrap().is_none());
        // It stays when a newer program takes the place of this one.
        assert!(ArtPack::carry_over(&whole, &newer).unwrap());
        assert_eq!(std::fs::read(&newer).unwrap()[1100..], pack[..]);
        assert_eq!(ArtPack::open_attached(&newer).unwrap().unwrap().summary().icons, 1);
        assert!(!ArtPack::carry_over(&whole, &newer).unwrap(), "it has one already");

        // Inside another file it works the same.
        let shifted = dir.join("program.exe");
        let mut bytes = b"a program".to_vec();
        bytes.extend(std::fs::read(&file).unwrap());
        let len = bytes.len() as u64 - 9;
        bytes.extend(b"more data");
        std::fs::write(&shifted, bytes).unwrap();
        let pack = Arc::new(ArtPack::open_part(&shifted, 9, len).unwrap());
        assert_eq!(pack.made_from(), "a test");

        let packed = SteamVrInstall::from_pack(pack);
        let request = IconRequest { driver: Some("htc".into()), key: None, kind: IconKind::Headset, state: IconState::Ready, named: Vec::new(), own: None };
        let found = packed.find_icon(&request).unwrap();
        assert_eq!(found.origin, "htc");
        let large = packed.files.image(&found.path).unwrap();
        assert_eq!((large.width, large.height), (200, 128));
        let plain = packed.files.image(&found.plain_variant(&packed.files).unwrap()).unwrap();
        assert_eq!(plain, picture);

        let (folder, bare) = packed.find_render_model("thing").unwrap();
        assert_eq!(packed.files.model(&folder, &bare).unwrap().triangle_count(), 1);
        assert!(packed.find_render_model("other thing").is_none());
        assert!(ArtPack::open(&shifted).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
