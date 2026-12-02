//! Corruption and folder-scramble logic. No UI code lives here.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rand::seq::SliceRandom;

/// What to do with a byte that matches the "old byte".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Operation {
    Replace,
    InsertAfter,
    Delete,
}

impl Operation {
    pub const ALL: [Operation; 3] = [Operation::Replace, Operation::InsertAfter, Operation::Delete];

    pub fn label(self) -> &'static str {
        match self {
            Operation::Replace => "Replace",
            Operation::InsertAfter => "Insert after",
            Operation::Delete => "Delete",
        }
    }
}

/// Byte-level corruption settings.
#[derive(Clone, Debug)]
pub struct CorruptSettings {
    /// Look at every Nth byte, counting from `start`.
    pub every: u64,
    /// First byte offset that may be corrupted.
    pub start: u64,
    /// Offset to stop at (exclusive). `None` means the end of each file.
    pub end: Option<u64>,
    pub op: Operation,
    /// Only bytes equal to this value are corrupted.
    pub old: u8,
    /// Replacement / inserted byte.
    pub new: u8,
}

/// Corrupts `data` and returns the new contents plus how many bytes were hit.
pub fn corrupt_bytes(data: &[u8], s: &CorruptSettings) -> (Vec<u8>, usize) {
    let every = s.every.max(1);
    let end = s.end.map_or(data.len() as u64, |e| e.min(data.len() as u64));
    let mut out = Vec::with_capacity(data.len());
    let mut hits = 0;
    for (i, &b) in data.iter().enumerate() {
        let i = i as u64;
        let hit = i >= s.start && i < end && (i - s.start) % every == 0 && b == s.old;
        if !hit {
            out.push(b);
            continue;
        }
        hits += 1;
        match s.op {
            Operation::Replace => out.push(s.new),
            Operation::InsertAfter => {
                out.push(b);
                out.push(s.new);
            }
            Operation::Delete => {}
        }
    }
    (out, hits)
}

/// A list of file extensions plus whether it is an allow-list or a deny-list.
#[derive(Clone, Debug)]
pub struct TypeFilter {
    types: HashSet<String>,
    except: bool,
}

impl TypeFilter {
    /// Parses text like ".png, .txt jpg" (commas or spaces, leading dot optional, case-insensitive).
    /// An empty list matches every file.
    pub fn parse(text: &str, except: bool) -> Self {
        let types = text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
            .map(|t| {
                let t = t.to_lowercase();
                if t.starts_with('.') { t } else { format!(".{t}") }
            })
            .collect();
        Self { types, except }
    }

    pub fn matches(&self, path: &Path) -> bool {
        self.types.is_empty() || self.types.contains(&extension_of(path)) != self.except
    }

    pub fn describe(&self) -> String {
        if self.types.is_empty() {
            return "all files".into();
        }
        let mut list: Vec<_> = self.types.iter().cloned().collect();
        list.sort();
        format!("{}{}", if self.except { "all except " } else { "only " }, list.join(", "))
    }
}

/// ".png" style lowercase extension, or "" when there is none.
fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

pub enum Input {
    Files(Vec<PathBuf>),
    Folder(PathBuf),
}

pub struct ScrambleJob {
    /// Folder (inside the input folder) whose copy gets scrambled. `None` = the whole input folder.
    pub root: Option<PathBuf>,
    pub filter: TypeFilter,
    pub subfolders: bool,
}

pub struct Job {
    pub input: Input,
    pub out_dir: PathBuf,
    /// Files mode: name outputs "name-corrupted.ext".
    pub add_suffix: bool,
    /// Folder mode: name of the output folder (empty = same as the input folder).
    pub custom_name: String,
    /// Folder mode: which files get corrupted; the rest are copied unchanged.
    pub filter: TypeFilter,
    pub settings: CorruptSettings,
    /// Folder mode only.
    pub scramble: Option<ScrambleJob>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warning,
    Error,
}

pub enum Event {
    Log(Level, String),
    Progress(f32),
    Finished(Result<String, String>),
}

struct Task {
    src: PathBuf,
    dst: PathBuf,
    corrupt: bool,
}

/// Runs a whole job. Progress and log lines go through `emit`. Returns a summary or an error message.
pub fn run(job: &Job, cancel: &AtomicBool, emit: &mut dyn FnMut(Event)) -> Result<String, String> {
    let (tasks, scramble_dir) = plan(job, emit)?;
    emit(Event::Log(Level::Info, format!("Queued {} file(s)", tasks.len())));

    let (mut corrupted, mut copied, mut failed, mut hits) = (0usize, 0usize, 0usize, 0usize);
    for (i, t) in tasks.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(format!("Stopped after {i} of {} file(s).", tasks.len()));
        }
        match process(t, &job.settings) {
            Ok(Some(h)) => {
                corrupted += 1;
                hits += h;
            }
            Ok(None) => copied += 1,
            Err(e) => {
                failed += 1;
                emit(Event::Log(Level::Error, format!("{}: {e}", t.src.display())));
            }
        }
        emit(Event::Progress((i + 1) as f32 / tasks.len().max(1) as f32));
    }

    let mut summary = format!("Corrupted {corrupted} file(s) ({hits} bytes changed)");
    if copied > 0 {
        summary += &format!(", copied {copied} unchanged");
    }
    if failed > 0 {
        summary += &format!(", {failed} failed (see log)");
    }
    summary += ".";

    if let (Some(dir), Some(sc)) = (scramble_dir, &job.scramble) {
        emit(Event::Log(Level::Info, format!("Scrambling names in {} ({})", dir.display(), sc.filter.describe())));
        let renamed = scramble_folder(&dir, &sc.filter, sc.subfolders, cancel, emit);
        summary += &format!(" Scrambled {renamed} file name(s).");
    }
    Ok(summary)
}

/// Validates the job and works out every source → destination pair.
fn plan(job: &Job, emit: &mut dyn FnMut(Event)) -> Result<(Vec<Task>, Option<PathBuf>), String> {
    let out_dir = canonical(&job.out_dir)?;
    match &job.input {
        Input::Files(files) => {
            if files.is_empty() {
                return Err("Choose at least one input file.".into());
            }
            let mut tasks = Vec::new();
            for src in files {
                let src = canonical(src)?;
                let name = src.file_name().ok_or("Input has no file name")?;
                let dst = if job.add_suffix {
                    out_dir.join(suffixed(Path::new(name)))
                } else {
                    out_dir.join(name)
                };
                if dst == src {
                    return Err("The output folder is the same as the input file's folder, so this would overwrite \
                                the original. Turn on the \"-corrupted\" suffix or pick another output folder."
                        .into());
                }
                tasks.push(Task { src, dst, corrupt: true });
            }
            Ok((tasks, None))
        }
        Input::Folder(root) => {
            let root = canonical(root)?;
            let name = if job.custom_name.trim().is_empty() {
                root.file_name().ok_or("Input folder has no name")?.to_os_string()
            } else {
                job.custom_name.trim().into()
            };
            let out_root = out_dir.join(name);
            if root.starts_with(&out_root) {
                return Err("The output folder would be the input folder itself (or contain it), which would \
                            overwrite your originals. Enter a custom name or pick another output folder."
                    .into());
            }
            // Validate the scramble folder before touching anything.
            let scramble_dir = match &job.scramble {
                None => None,
                Some(sc) => {
                    let rel = match &sc.root {
                        None => PathBuf::new(),
                        Some(r) => canonical(r)?
                            .strip_prefix(&root)
                            .map_err(|_| "The folder to scramble must be inside the input folder.".to_string())?
                            .to_path_buf(),
                    };
                    Some(out_root.join(rel))
                }
            };
            if out_root.exists() {
                emit(Event::Log(
                    Level::Warning,
                    format!("{} already exists; files in it may be overwritten", out_root.display()),
                ));
            }
            let mut files = Vec::new();
            walk(&root, &out_root, &mut files, emit);
            let tasks = files
                .into_iter()
                .map(|src| {
                    let rel = src.strip_prefix(&root).expect("walked file is under root");
                    Task { dst: out_root.join(rel), corrupt: job.filter.matches(&src), src }
                })
                .collect();
            Ok((tasks, scramble_dir))
        }
    }
}

fn canonical(p: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// "photo.png" -> "photo-corrupted.png", "README" -> "README-corrupted".
fn suffixed(name: &Path) -> PathBuf {
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    match name.extension() {
        Some(ext) => format!("{stem}-corrupted.{}", ext.to_string_lossy()).into(),
        None => format!("{stem}-corrupted").into(),
    }
}

/// Recursively lists files under `dir`, skipping `skip` (the output folder, if it is inside the input)
/// and not following symlinked folders.
fn walk(dir: &Path, skip: &Path, files: &mut Vec<PathBuf>, emit: &mut dyn FnMut(Event)) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            emit(Event::Log(Level::Warning, format!("Skipping {}: {e}", dir.display())));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if path != skip {
                walk(&path, skip, files, emit);
            }
        } else if ft.is_file() || (ft.is_symlink() && path.is_file()) {
            files.push(path);
        }
    }
}

/// Corrupts or copies one file. Returns the number of corrupted bytes, or `None` if it was copied.
fn process(t: &Task, s: &CorruptSettings) -> io::Result<Option<usize>> {
    if let Some(parent) = t.dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if t.corrupt {
        let data = fs::read(&t.src)?;
        let (out, hits) = corrupt_bytes(&data, s);
        fs::write(&t.dst, out)?;
        Ok(Some(hits))
    } else {
        fs::copy(&t.src, &t.dst)?;
        Ok(None)
    }
}

/// Shuffles file names among files of the same extension in `dir` (and optionally its subfolders).
/// Returns how many files were renamed.
pub fn scramble_folder(
    dir: &Path,
    filter: &TypeFilter,
    subfolders: bool,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Event),
) -> usize {
    if cancel.load(Ordering::Relaxed) {
        return 0;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            emit(Event::Log(Level::Error, format!("Can't scramble {}: {e}", dir.display())));
            return 0;
        }
    };
    let mut groups: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            dirs.push(path);
        } else if ft.is_file() && filter.matches(&path) {
            groups.entry(extension_of(&path)).or_default().push(path);
        }
    }

    let mut rng = rand::rng();
    let mut renamed = 0;
    for paths in groups.values() {
        if paths.len() < 2 {
            continue;
        }
        let mut targets = paths.clone();
        targets.shuffle(&mut rng);
        match rename_all(dir, paths, &targets) {
            Ok(()) => renamed += paths.iter().zip(&targets).filter(|(a, b)| a != b).count(),
            Err(e) => emit(Event::Log(Level::Error, format!("Scramble failed in {}: {e}", dir.display()))),
        }
    }

    if subfolders {
        for d in dirs {
            renamed += scramble_folder(&d, filter, true, cancel, emit);
        }
    }
    renamed
}

/// Renames `from[i]` to `to[i]` (a permutation of the same names) via temporary names.
fn rename_all(dir: &Path, from: &[PathBuf], to: &[PathBuf]) -> io::Result<()> {
    let pid = std::process::id();
    let temps: Vec<PathBuf> = (0..from.len())
        .map(|i| dir.join(format!(".crosscorrupt-scramble-{pid}-{i}.tmp")))
        .collect();
    for (i, (f, t)) in from.iter().zip(&temps).enumerate() {
        if let Err(e) = fs::rename(f, t) {
            // Put back what we already moved.
            for (f, t) in from.iter().zip(&temps).take(i) {
                let _ = fs::rename(t, f);
            }
            return Err(e);
        }
    }
    for (t, dst) in temps.iter().zip(to) {
        fs::rename(t, dst)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(op: Operation) -> CorruptSettings {
        CorruptSettings { every: 2, start: 1, end: None, op, old: 7, new: 9 }
    }

    #[test]
    fn replace_respects_start_and_step() {
        // indices 1,3,5 are candidates; only those equal to 7 change
        let data = [7, 7, 7, 7, 0, 7, 7];
        let (out, hits) = corrupt_bytes(&data, &settings(Operation::Replace));
        assert_eq!(out, [7, 9, 7, 9, 0, 9, 7]);
        assert_eq!(hits, 3);
    }

    #[test]
    fn insert_goes_after_the_byte() {
        let (out, _) = corrupt_bytes(&[0, 7, 0], &settings(Operation::InsertAfter));
        assert_eq!(out, [0, 7, 9, 0]);
    }

    #[test]
    fn delete_handles_last_byte() {
        let (out, hits) = corrupt_bytes(&[0, 7, 0, 7], &settings(Operation::Delete));
        assert_eq!(out, [0, 0]);
        assert_eq!(hits, 2);
    }

    #[test]
    fn end_is_exclusive_and_clamped() {
        let mut s = settings(Operation::Replace);
        s.end = Some(3);
        assert_eq!(corrupt_bytes(&[7, 7, 7, 7], &s).0, [7, 9, 7, 7]);
        s.end = Some(1000);
        assert_eq!(corrupt_bytes(&[7, 7, 7, 7], &s).0, [7, 9, 7, 9]);
    }

    #[test]
    fn filter_parsing() {
        let f = TypeFilter::parse(".PNG, txt  .jpg", false);
        assert!(f.matches(Path::new("a.png")));
        assert!(f.matches(Path::new("b.TXT")));
        assert!(!f.matches(Path::new("c.exe")));
        let f = TypeFilter::parse(".png", true);
        assert!(!f.matches(Path::new("a.png")));
        assert!(f.matches(Path::new("noext")));
        assert!(TypeFilter::parse("  ", false).matches(Path::new("x.bin")));
    }

    #[test]
    fn suffix_names() {
        assert_eq!(suffixed(Path::new("a.tar.gz")), PathBuf::from("a.tar-corrupted.gz"));
        assert_eq!(suffixed(Path::new("README")), PathBuf::from("README-corrupted"));
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("crosscorrupt-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn folder_job_end_to_end() {
        let base = tempdir("folder");
        let input = base.join("game");
        fs::create_dir_all(input.join("sub")).unwrap();
        for i in 0..5 {
            fs::write(input.join(format!("t{i}.png")), vec![i as u8; 10]).unwrap();
        }
        fs::write(input.join("sub/data.bin"), [1u8; 20]).unwrap();
        fs::write(input.join("keep.txt"), [1u8; 20]).unwrap();

        let job = Job {
            input: Input::Folder(input.clone()),
            out_dir: base.clone(),
            add_suffix: false,
            custom_name: "game-corrupted".into(),
            filter: TypeFilter::parse(".bin", false),
            settings: CorruptSettings { every: 1, start: 0, end: None, op: Operation::Replace, old: 1, new: 2 },
            scramble: Some(ScrambleJob { root: None, filter: TypeFilter::parse(".png", false), subfolders: true }),
        };
        let cancel = AtomicBool::new(false);
        let summary = run(&job, &cancel, &mut |_| {}).unwrap();
        assert!(summary.contains("Corrupted 1 file"), "{summary}");

        let out = base.join("game-corrupted");
        assert_eq!(fs::read(out.join("sub/data.bin")).unwrap(), [2u8; 20]);
        assert_eq!(fs::read(out.join("keep.txt")).unwrap(), [1u8; 20]);
        // all 5 pngs still exist with the same set of contents, and no temp files are left behind
        let mut contents: Vec<u8> = (0..5).map(|i| fs::read(out.join(format!("t{i}.png"))).unwrap()[0]).collect();
        contents.sort();
        assert_eq!(contents, [0, 1, 2, 3, 4]);
        assert_eq!(fs::read_dir(&out).unwrap().count(), 7);
        // originals untouched
        assert_eq!(fs::read(input.join("sub/data.bin")).unwrap(), [1u8; 20]);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn refuses_to_overwrite_originals() {
        let base = tempdir("overwrite");
        fs::write(base.join("a.bin"), [1u8]).unwrap();
        let mut job = Job {
            input: Input::Files(vec![base.join("a.bin")]),
            out_dir: base.clone(),
            add_suffix: false,
            custom_name: String::new(),
            filter: TypeFilter::parse("", false),
            settings: settings(Operation::Replace),
            scramble: None,
        };
        let cancel = AtomicBool::new(false);
        assert!(run(&job, &cancel, &mut |_| {}).is_err());
        job.add_suffix = true;
        assert!(run(&job, &cancel, &mut |_| {}).is_ok());
        assert!(base.join("a-corrupted.bin").exists());

        // folder mode into its own parent without a custom name
        let job = Job { input: Input::Folder(base.clone()), out_dir: base.parent().unwrap().into(), ..job };
        assert!(run(&job, &cancel, &mut |_| {}).is_err());
        fs::remove_dir_all(&base).unwrap();
    }
}
