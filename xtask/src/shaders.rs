//! `cargo shaders`: the shader programs of the compositor and the dashboard for
//! Vulkan.
//!
//! The HLSL files are the only source.  On Windows both compile them
//! themselves; Linux has no compiler for them that everybody has, so the SPIR-V is
//! made here and kept beside the source.  This needs `dxc` with SPIR-V, from the
//! Vulkan SDK (`VULKAN_SDK`) or from the `PATH`.
//!
//! `cargo shaders --check` changes nothing and says whether the files fit the
//! source, and so does a test.
//!
//! How things get to their places (`openvrx_vulkan::program` has the table):
//!
//! - `b0`... become the bindings 0..., `t0`... 10..., `s0`... 20...
//! - Constants lie as Direct3D has them, so the same structures fit.
//! - Vulkan's clip space has its top at -1.  Vertex programs turn it over at the
//!   end (`-fvk-invert-y`), so nothing else has to know: neither viewports nor
//!   the drawing code, and a program that isn't compiled like this stands out,
//!   because its picture is upside down.
//! - Pixel programs get the same `w` in `SV_Position` as in Direct3D.
//! - The language is that of 2018, the last one that means what Windows' own
//!   compiler takes it for: later ones choose between vectors in another way.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::failed;

/// The programs of one crate.  Paths are from the root of the workspace.
#[derive(Debug, Clone, Copy)]
struct Set {
    /// Where it lists them.
    table: &'static str,
    /// The folder with their source.
    sources: &'static str,
    /// A file there that comes before all others.
    common: Option<&'static str>,
}

const SETS: [Set; 2] = [
    Set {
        table: "crates/openvrx-compositor/src/renderer/paint/shaders.rs",
        sources: "crates/openvrx-compositor/src/renderer/shaders",
        common: Some("common.hlsl"),
    },
    Set { table: "crates/openvrx-dashboard/src/gpu/linux/shaders.rs", sources: "crates/openvrx-dashboard/src/gpu/shaders", common: None },
];
/// Within the folder with the source.
const RESULTS: &str = "spirv";
/// What every program was made of: a line for the compiler, and one for each
/// program with the number of its source and its size.
const LIST: &str = "made-of.txt";

const OPTIONS: [&str; 14] = [
    "-spirv",
    "-HV",
    "2018",
    "-O3",
    "-WX",
    "-Ges",
    "-fvk-use-dx-layout",
    "-fspv-target-env=vulkan1.1",
    "-fvk-t-shift",
    "10",
    "0",
    "-fvk-s-shift",
    "20",
    "0",
];

/// A program, as the tables have it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// File with its source, without the end; none when it is in the common one.
    source: Option<String>,
    /// Name of the function, and of the result.
    name: String,
    /// `vs` or `ps`.
    stage: String,
}

impl Entry {
    fn options(&self) -> Vec<String> {
        let own = if self.stage == "vs" { "-fvk-invert-y" } else { "-fvk-use-dx-position-w" };
        let profile = format!("{}_6_0", self.stage);
        OPTIONS.iter().copied().chain([own, "-T", &profile, "-E", &self.name]).map(str::to_owned).collect()
    }
}

/// Read lines like `LensPs = LENS "lens_ps" "ps_5_0",`.
fn table(text: &str) -> Vec<Entry> {
    let entry = |line: &str| {
        let (_, right) = line.trim().split_once(" = ")?;
        let mut words = right.strip_suffix(',')?.split(' ');
        let source = words.next()?;
        let mut quoted = || words.next()?.strip_prefix('"')?.strip_suffix('"');
        let (name, profile) = (quoted()?, quoted()?);
        let stage = profile.strip_suffix("_5_0").filter(|stage| ["vs", "ps"].contains(stage))?;
        let source = (source != "NOTHING").then(|| source.to_lowercase());
        Some(Entry { source, name: name.to_owned(), stage: stage.to_owned() })
    };
    text.lines().filter_map(entry).collect()
}

/// Whatever is checked out with other line ends is the same source.
fn read(path: &Path) -> Result<String, String> {
    Ok(fs::read_to_string(path).map_err(failed(path))?.replace("\r\n", "\n"))
}

impl Set {
    fn folder(&self, root: &Path) -> PathBuf {
        root.join(self.sources)
    }

    fn entries(&self, root: &Path) -> Result<Vec<Entry>, String> {
        Ok(table(&read(&root.join(self.table))?))
    }

    /// The whole source of a program.
    fn source(&self, root: &Path, entry: &Entry) -> Result<String, String> {
        let folder = self.folder(root);
        let mut text = String::new();
        if let Some(common) = self.common {
            text.push_str(&read(&folder.join(common))?);
            text.push_str(if entry.source.is_some() { "\n#line 1\n" } else { "" });
        }
        if let Some(source) = &entry.source {
            text.push_str(&read(&folder.join(format!("{source}.hlsl")))?);
        }
        Ok(text)
    }
}

/// A number that changes with the source and the options.  Nobody tries to
/// outwit it.
fn number_of(entry: &Entry, source: &str) -> u64 {
    let options = entry.options().join(" ");
    let bytes = options.bytes().chain([0]).chain(source.bytes());
    bytes.fold(0xCBF2_9CE4_8422_2325, |number, byte| (number ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3))
}

/// The compiler that is there, and its version.
fn compiler() -> Result<(PathBuf, String), String> {
    let of_sdk = env::var_os("VULKAN_SDK").map(|sdk| {
        let folder = PathBuf::from(sdk).join(if cfg!(windows) { "Bin" } else { "bin" });
        folder.join(if cfg!(windows) { "dxc.exe" } else { "dxc" })
    });
    for program in of_sdk.into_iter().chain([PathBuf::from("dxc")]) {
        // The one in the Windows SDK can't make SPIR-V, and says so only when
        // it is asked to; that error is as clear as one from here.
        if let Ok(output) = Command::new(&program).arg("--version").output() {
            let version = String::from_utf8_lossy(&output.stdout).lines().next().unwrap_or_default().trim().to_owned();
            return Ok((program, version));
        }
    }
    Err("dxc isn't there.  It is part of the Vulkan SDK".into())
}

fn compile(dxc: &Path, entry: &Entry, source: &str, work: &Path) -> Result<Vec<u8>, String> {
    let (from, into) = (work.join(format!("{}.hlsl", entry.name)), work.join(format!("{}.spv", entry.name)));
    fs::write(&from, source).map_err(failed(&from))?;
    let output = Command::new(dxc).args(entry.options()).arg(&from).arg("-Fo").arg(&into).output().map_err(|e| format!("dxc can't be started: {e}"))?;
    if !output.status.success() {
        return Err(format!("{} can't be compiled:\n{}", entry.name, String::from_utf8_lossy(&output.stderr)));
    }
    fs::read(&into).map_err(failed(&into))
}

/// Compile all of them at the same time.
fn compile_all(dxc: &Path, root: &Path, set: &Set, entries: &[Entry]) -> Result<Vec<Vec<u8>>, String> {
    let work = env::temp_dir().join(format!("openvrx-shaders-{}", std::process::id()));
    fs::create_dir_all(&work).map_err(failed(&work))?;
    let result = std::thread::scope(|scope| {
        let jobs: Vec<_> = entries.iter().map(|entry| scope.spawn(|| compile(dxc, entry, &set.source(root, entry)?, &work))).collect();
        jobs.into_iter().map(|job| job.join().map_err(|_| "compiling crashed".to_owned())?).collect()
    });
    let _ = fs::remove_dir_all(&work);
    result
}

/// What the list says: the compiler, and number and size for every program.
fn listed(text: &str) -> (String, BTreeMap<String, (u64, usize)>) {
    let mut lines = text.lines();
    let compiler = lines.next().unwrap_or_default().to_owned();
    let line = |line: &str| {
        let mut words = line.split(' ');
        let (name, number, size) = (words.next()?, words.next()?, words.next()?);
        Some((name.to_owned(), (u64::from_str_radix(number, 16).ok()?, size.parse().ok()?)))
    };
    (compiler, lines.filter_map(line).collect())
}

/// What doesn't fit the source.  Needs no compiler.
fn outdated(root: &Path, set: &Set) -> Result<Vec<String>, String> {
    let entries = set.entries(root)?;
    let results = set.folder(root).join(RESULTS);
    let (_, list) = listed(&read(&results.join(LIST)).unwrap_or_default());
    let mut wrong = Vec::new();
    for entry in &entries {
        let size = fs::metadata(results.join(format!("{}.spv", entry.name))).map(|about| about.len() as usize).ok();
        let now = (number_of(entry, &set.source(root, entry)?), size);
        if !list.get(&entry.name).is_some_and(|(number, size)| now == (*number, Some(*size))) {
            wrong.push(entry.name.clone());
        }
    }
    wrong.extend(list.into_keys().filter(|name| !entries.iter().any(|entry| entry.name == *name)));
    Ok(wrong)
}

/// The command.
pub fn run(root: &Path, only_check: bool) -> Result<(), String> {
    if only_check {
        let mut wrong = Vec::new();
        for set in &SETS {
            wrong.extend(outdated(root, set)?);
        }
        return if wrong.is_empty() { Ok(()) } else { Err(format!("cargo shaders has to run again for {}", wrong.join(", "))) };
    }
    let (dxc, version) = compiler()?;
    SETS.iter().try_for_each(|set| make(root, set, &dxc, &version))
}

/// Compile the programs of a crate and keep them.
fn make(root: &Path, set: &Set, dxc: &Path, version: &str) -> Result<(), String> {
    let entries = set.entries(root)?;
    let compiled = compile_all(dxc, root, set, &entries)?;
    let results = set.folder(root).join(RESULTS);
    fs::create_dir_all(&results).map_err(failed(&results))?;
    let mut list = format!("{version}\n");
    for (entry, code) in entries.iter().zip(&compiled) {
        let file = results.join(format!("{}.spv", entry.name));
        fs::write(&file, code).map_err(failed(&file))?;
        list.push_str(&format!("{} {:016x} {}\n", entry.name, number_of(entry, &set.source(root, entry)?), code.len()));
    }
    // Programs that are gone.
    for file in fs::read_dir(&results).map_err(failed(&results))? {
        let path = file.map_err(failed(&results))?.path();
        let known = path.file_stem().is_some_and(|name| entries.iter().any(|entry| name == entry.name.as_str()));
        if path.extension().is_some_and(|end| end == "spv") && !known {
            fs::remove_file(&path).map_err(failed(&path))?;
        }
    }
    let path = results.join(LIST);
    fs::write(&path, list).map_err(failed(&path))?;
    println!("{}: {} programs, {} bytes, by {version}", set.sources, entries.len(), compiled.iter().map(Vec::len).sum::<usize>());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
    }

    #[test]
    fn the_tables_are_understood() {
        let entries = table("    /// The lens.\n    LensPs = LENS \"lens_ps\" \"ps_5_0\",\n    FullVs = NOTHING \"full_vs\" \"vs_5_0\",\nconst A: u8 = 1;\n");
        let entry = |source: Option<&str>, name: &str, stage: &str| Entry { source: source.map(str::to_owned), name: name.into(), stage: stage.into() };
        assert_eq!(entries, [entry(Some("lens"), "lens_ps", "ps"), entry(None, "full_vs", "vs")]);
        // Every line of the real ones is.
        for set in &SETS {
            let text = read(&root().join(set.table)).unwrap();
            assert_ne!(table(&text).len(), 0, "{}", set.table);
            assert_eq!(table(&text).len(), text.matches("_5_0\",").count(), "{}", set.table);
        }
    }

    #[test]
    fn what_a_program_was_made_of_is_told_apart() {
        let entry = &table("A = LENS \"a\" \"ps_5_0\",")[0];
        let other = Entry { stage: "vs".into(), ..entry.clone() };
        assert_ne!(number_of(entry, "x"), number_of(entry, "y"));
        assert_ne!(number_of(entry, "x"), number_of(&other, "x"));
    }

    /// Whoever changes a shader has to run `cargo shaders`, or Linux goes on with
    /// the old one.
    #[test]
    fn the_programs_for_vulkan_fit_their_source() {
        for set in &SETS {
            assert_eq!(outdated(root(), set).unwrap(), Vec::<String>::new(), "run `cargo shaders`");
        }
    }

    /// The files are what the compiler makes of the source, and nothing else.
    #[test]
    fn the_programs_for_vulkan_can_be_made_again() {
        let (dxc, version) = match compiler() {
            Ok(found) => found,
            Err(missing) => return println!("skipped: {missing}"),
        };
        for set in &SETS {
            let results = set.folder(root()).join(RESULTS);
            let (made_by, _) = listed(&read(&results.join(LIST)).unwrap());
            if version != made_by {
                println!("skipped: this is {version}, and the files in {} were made by {made_by}", set.sources);
                continue;
            }
            let entries = set.entries(root()).unwrap();
            for (entry, code) in entries.iter().zip(compile_all(&dxc, root(), set, &entries).unwrap()) {
                let kept = fs::read(results.join(format!("{}.spv", entry.name))).unwrap();
                assert!(kept == code, "{} isn't what its source gives", entry.name);
            }
        }
    }
}
