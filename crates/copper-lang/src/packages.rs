//! Go-style package manifests and deterministic dependency resolution
//! (`pcbir.packages`).
//!
//! Import paths are stable source identities. Versions, local replacements and
//! remote source replacements live in `copper.mod`; content inventories live in
//! `copper.lock`. Remote modules are shallow Git clones in a project-local
//! cache (`.copper-cache/pkg`); package code is never executed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use copper_json::{Dumps, Object, Value, python_str_repr};
use indexmap::IndexMap;
use sha2::{Digest, Sha256};

use crate::error::CopperScriptError;
use crate::paths;
use crate::syntax::Location;

type Result<T> = std::result::Result<T, CopperScriptError>;

/// An editor's snapshot read of a package source (`source_reader`): open
/// buffers instead of disk. Builds always read the filesystem.
pub type SourceReader = Arc<dyn Fn(&Path) -> std::io::Result<String> + Send + Sync>;

pub const LOCK_SCHEMA: &str = "copperscript.package-lock/v1";
const LOCKED_SUFFIXES: [&str; 7] = [".copper", ".kicad_mod", ".step", ".stp", ".wrl", ".json", ".csv"];
const IGNORED_PARTS: [&str; 5] = [".git", ".copper-cache", "cache", "__pycache__", ".pytest_cache"];

pub(crate) fn location(filename: &str, line: usize) -> Location {
    Location { filename: Arc::from(filename), offset: 0, line, column: 1 }
}

fn error(code: &str, message: impl Into<String>, location: &Location) -> CopperScriptError {
    CopperScriptError::new(code, message, location.clone())
}

/// A parsed `copper.mod`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleManifest {
    pub path: String,
    pub requirements: IndexMap<String, String>,
    pub replacements: IndexMap<String, String>,
    /// The resolved manifest file.
    pub filename: PathBuf,
    pub footprint_libraries: IndexMap<String, String>,
    /// Module path -> (source module path, revision).
    pub remote_replacements: IndexMap<String, (String, String)>,
}

impl ModuleManifest {
    pub fn root(&self) -> PathBuf {
        self.filename.parent().map(Path::to_path_buf).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPackage {
    pub import_path: String,
    pub module_path: String,
    pub version: String,
    pub directory: PathBuf,
    pub checksum: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedAsset {
    pub path: PathBuf,
    pub identity: String,
    pub module_path: String,
    pub version: String,
    pub checksum: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedModule {
    pub module_path: String,
    pub version: String,
    pub source: String,
    pub checksum: String,
    pub files: Vec<LockedFile>,
}

fn lock_difference(expected: Option<&LockedModule>, actual: &LockedModule) -> String {
    match expected {
        None => format!("expected missing, got {}", actual.checksum),
        Some(expected) if expected.checksum != actual.checksum => {
            format!("expected {}, got {}", expected.checksum, actual.checksum)
        }
        Some(expected) if expected.source != actual.source => {
            format!("expected source {}, got {}", expected.source, actual.source)
        }
        Some(_) => "file inventory differs".to_owned(),
    }
}

/// The nearest `copper.mod` at or above `start` (a file's directory).
pub fn find_manifest(start: &Path) -> Option<PathBuf> {
    let directory = if start.is_dir() { start } else { start.parent()? };
    directory.ancestors().map(|root| root.join("copper.mod")).find(|candidate| candidate.is_file())
}

fn manifest_error(path: &Path, line: usize, message: impl Into<String>) -> CopperScriptError {
    error("PKG009", message, &location(&paths::display(path), line))
}

/// Strip a `//` or `#` comment that starts the line or follows whitespace.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for (index, _) in line.char_indices() {
        let starts = line[index..].starts_with("//") || line[index..].starts_with('#');
        if !starts {
            continue;
        }
        if index == 0 {
            return "";
        }
        let previous = line[..index].chars().next_back().expect("index > 0");
        if previous.is_whitespace() {
            return &line[..index - previous.len_utf8()];
        }
        let _ = bytes;
    }
    line
}

fn is_git_module_path(module_path: &str) -> bool {
    let parts: Vec<&str> = module_path.split('/').collect();
    let name_ok = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
    let shape = match parts.first() {
        Some(&"github.com") => parts.len() == 3 && parts[1..].iter().all(|part| name_ok(part)),
        Some(&"gitlab.com") => parts.len() >= 3 && parts[1..].iter().all(|part| name_ok(part)),
        _ => false,
    };
    shape && !parts.iter().any(|part| *part == "." || *part == "..")
}

/// Whether a required module is too large to clone and inventory (the KiCad
/// 3D model library, several GB). Such a module is never walked as a package:
/// [`PackageResolver::resolve_model_asset`] reads single files from it.
pub fn is_sparse_module(module_path: &str) -> bool {
    module_path.ends_with("/kicad-packages3D")
}

const MODEL_SUFFIXES: [&str; 3] = [".step", ".stp", ".wrl"];

/// Runs `git`, in `directory` when given, and returns its standard output.
/// The directory is the child's working directory rather than `git -C`,
/// which git before 1.8.5 rejects.
fn run_git(directory: Option<&Path>, arguments: &[&str], location: &Location) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let output = command
        .args(["-c", "core.autocrlf=false", "-c", "core.eol=lf", "-c", "core.longpaths=true"])
        .args(arguments)
        .output()
        .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(error("PKG006", if detail.is_empty() { "git failed".to_owned() } else { detail }, location))
    }
}

/// `git show REVISION:PATH` from a blobless shallow clone of `url` kept in
/// `directory`, cloning it first. Git fetches just that blob on demand.
fn sparse_git_blob(
    url: &str,
    revision: &str,
    relative: &str,
    directory: &Path,
    location: &Location,
) -> Result<Vec<u8>> {
    let repository = directory.join("repo");
    let is_commit = revision.len() == 40 && revision.chars().all(|c| c.is_ascii_hexdigit());
    if !repository.is_dir() {
        std::fs::create_dir_all(directory)
            .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))?;
        let temporary = directory.join(format!("repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temporary);
        let temporary_text = paths::display(&temporary);
        let mut clone = vec!["clone", "--quiet", "--depth", "1", "--filter=blob:none", "--no-checkout"];
        if !is_commit {
            clone.extend(["--branch", revision]);
        }
        clone.extend([url, temporary_text.as_str()]);
        let outcome = run_git(None, &clone, location)
            .map_err(|mut failure| {
                if failure.message.contains("filter=blob:none") {
                    failure.hint =
                        Some("3D models are read from a blobless clone, which needs git 2.19 or newer".to_owned());
                }
                failure
            })
            .and_then(|_| {
                if is_commit {
                    run_git(Some(&temporary), &["fetch", "--quiet", "--depth", "1", "origin", revision], location)?;
                }
                std::fs::rename(&temporary, &repository)
                    .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))
            });
        if temporary.exists() {
            let _ = std::fs::remove_dir_all(&temporary);
        }
        outcome?;
    }
    let object = format!("{}:{relative}", if is_commit { revision } else { "HEAD" });
    run_git(Some(&repository), &["show", &object], location)
        .map_err(|_| error("PKG004", format!("model {relative} does not exist at revision {revision}"), location))
}

/// [`sparse_git_blob`] for tests, which clone a local repository.
#[doc(hidden)]
pub fn sparse_git_blob_for_tests(
    url: &str,
    revision: &str,
    relative: &str,
    directory: &Path,
    location: &Location,
) -> Result<Vec<u8>> {
    sparse_git_blob(url, revision, relative, directory, location)
}

fn is_footprint_library_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters.next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && characters.all(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c))
}

/// `pcbir.packages.read_manifest`.
pub fn read_manifest(path: &Path) -> Result<ModuleManifest> {
    let text = std::fs::read_to_string(path).map_err(|failure| {
        manifest_error(
            path,
            1,
            format!("cannot read manifest: {}", paths::python_os_error(&failure, Some(&paths::display(path)))),
        )
    })?;
    parse_manifest(&text, path)
}

/// Parse an in-memory manifest with the same rules as the CLI.
pub fn parse_manifest(text: &str, path: &Path) -> Result<ModuleManifest> {
    let mut module_path: Option<String> = None;
    let mut requirements = IndexMap::new();
    let mut replacements = IndexMap::new();
    let mut remote_replacements = IndexMap::new();
    let mut footprint_libraries = IndexMap::new();
    for (index, raw_line) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        match (fields[0], fields.len()) {
            ("module", 2) => {
                if module_path.is_some() {
                    return Err(manifest_error(path, line_number, "duplicate module directive"));
                }
                module_path = Some(fields[1].to_owned());
            }
            ("require", 3) => {
                if requirements.contains_key(fields[1]) {
                    return Err(manifest_error(
                        path,
                        line_number,
                        format!("duplicate requirement {}", python_str_repr(fields[1])),
                    ));
                }
                requirements.insert(fields[1].to_owned(), fields[2].to_owned());
            }
            ("replace", 4 | 5) if fields[2] == "=>" => {
                if replacements.contains_key(fields[1]) || remote_replacements.contains_key(fields[1]) {
                    return Err(manifest_error(
                        path,
                        line_number,
                        format!("duplicate replacement {}", python_str_repr(fields[1])),
                    ));
                }
                if fields.len() == 4 {
                    replacements.insert(fields[1].to_owned(), fields[3].to_owned());
                } else {
                    let source = fields[3].strip_prefix("https://").unwrap_or(fields[3]);
                    let source = source.strip_suffix(".git").unwrap_or(source);
                    let revision = fields[4];
                    if !is_git_module_path(source) || source == fields[1] {
                        return Err(manifest_error(
                            path,
                            line_number,
                            format!("invalid remote replacement module {}", python_str_repr(fields[3])),
                        ));
                    }
                    if revision.starts_with('-') {
                        return Err(manifest_error(
                            path,
                            line_number,
                            format!("invalid remote replacement revision {}", python_str_repr(revision)),
                        ));
                    }
                    remote_replacements.insert(fields[1].to_owned(), (source.to_owned(), revision.to_owned()));
                }
            }
            ("footprint-library", 3) => {
                let (name, target) = (fields[1], fields[2]);
                if !is_footprint_library_name(name) || footprint_libraries.contains_key(name) {
                    return Err(manifest_error(
                        path,
                        line_number,
                        format!("invalid or duplicate footprint library {}", python_str_repr(name)),
                    ));
                }
                let target = target.strip_prefix("https://").unwrap_or(target);
                let bad_part = target.split('/').any(|part| part.is_empty() || part == "." || part == "..");
                if !(target.starts_with("github.com/") || target.starts_with("gitlab.com/"))
                    || target.contains('\\')
                    || bad_part
                    || target.chars().any(|c| "?#%:".contains(c))
                {
                    return Err(manifest_error(
                        path,
                        line_number,
                        format!("invalid footprint library target {}", python_str_repr(target)),
                    ));
                }
                footprint_libraries.insert(name.to_owned(), target.to_owned());
            }
            _ => return Err(manifest_error(path, line_number, format!("invalid directive: {}", raw_line.trim()))),
        }
    }
    let Some(module_path) = module_path else {
        return Err(manifest_error(path, 1, "manifest must declare its module path"));
    };
    let mut unknown: Vec<&String> = replacements
        .keys()
        .chain(remote_replacements.keys())
        .filter(|name| !requirements.contains_key(*name))
        .collect();
    unknown.sort();
    if let Some(name) = unknown.first() {
        return Err(manifest_error(
            path,
            1,
            format!("replacement has no matching requirement: {}", python_str_repr(name)),
        ));
    }
    for (name, target) in &footprint_libraries {
        let provided = requirements.keys().any(|module| target == module || target.starts_with(&format!("{module}/")));
        if !provided {
            return Err(manifest_error(
                path,
                1,
                format!("footprint library {} has no matching requirement", python_str_repr(name)),
            ));
        }
    }
    Ok(ModuleManifest {
        path: module_path,
        requirements,
        replacements,
        filename: paths::resolve(path),
        footprint_libraries,
        remote_replacements,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A file's size and modification time in nanoseconds since the epoch.
type FileStat = (u64, u128);

/// The hashes of files already read, by path. A file is hashed again only when
/// its size or modification time differs, so an inventory that is taken many
/// times in one run (once per imported package, and again by every recompile
/// in the editor) reads each file once.
static FILE_HASHES: std::sync::Mutex<Option<std::collections::BTreeMap<PathBuf, (FileStat, String)>>> =
    std::sync::Mutex::new(None);

/// A file modified this recently is hashed every time: a later write in the
/// same timestamp tick would otherwise go unnoticed.
const RECENT_NANOSECONDS: u128 = 2_000_000_000;

/// `COPPER_INVENTORY_CACHE`: `off` hashes every file on every inventory;
/// `stored` also keeps the hashes of fetched modules between runs. By default
/// hashes are kept for the run only, so each run reads every file once.
fn inventory_cache_mode() -> (bool, bool) {
    let mode = std::env::var("COPPER_INVENTORY_CACHE").unwrap_or_default();
    (mode != "off", mode == "stored")
}

fn file_stat(metadata: &std::fs::Metadata) -> Option<FileStat> {
    let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((metadata.len(), modified.as_nanos()))
}

fn settled(stat: FileStat) -> bool {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    stat.1 + RECENT_NANOSECONDS < now
}

/// The hash file of a fetched module (`.copper-cache/pkg/<id>.hashes`): the
/// stats and hashes of its files from an earlier run, kept only in `stored`
/// mode. Only modules in the package cache have one; workspace and replacement
/// directories do not.
fn stored_hashes_path(root: &Path) -> Option<PathBuf> {
    let parent = root.parent()?;
    let in_cache = parent.file_name().is_some_and(|name| name == "pkg")
        && parent.parent().and_then(Path::file_name).is_some_and(|name| name == ".copper-cache");
    let name = root.file_name()?.to_string_lossy();
    in_cache.then(|| parent.join(format!("{name}.hashes")))
}

fn read_stored_hashes(path: &Path) -> std::collections::BTreeMap<String, (FileStat, String)> {
    let Ok(text) = std::fs::read_to_string(path) else { return Default::default() };
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            let size = fields.next()?.parse().ok()?;
            let modified = fields.next()?.parse().ok()?;
            let sha256 = fields.next()?.to_owned();
            Some((fields.next()?.to_owned(), ((size, modified), sha256)))
        })
        .collect()
}

fn write_stored_hashes(path: &Path, files: &[(String, FileStat, String)]) {
    let text: String = files
        .iter()
        .map(|(relative, stat, sha256)| format!("{}\t{}\t{sha256}\t{relative}\n", stat.0, stat.1))
        .collect();
    let temporary = path.with_extension(format!("hashes.{}.tmp", std::process::id()));
    if std::fs::write(&temporary, text).is_ok() && std::fs::rename(&temporary, path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Set by `copper lock`: every resolution inventories its whole module, as an
/// unlocked one does, so `copper lock --locked` verifies every locked file.
static WHOLE_MODULES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Make every later resolution in this process inventory whole modules.
pub fn verify_whole_modules() {
    WHOLE_MODULES.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the lock covers a file of this name.
fn is_locked_name(name: &str) -> bool {
    name == "copper.mod"
        // A file named `.copper` has no extension, but `package_sources`
        // compiles it.
        || name.to_lowercase().ends_with(".copper")
        || LOCKED_SUFFIXES.contains(&paths::extension(name).to_lowercase().as_str())
}

/// Whether the locked files directly in `directory` (not below it) are exactly
/// the ones `entry` lists there, byte for byte. This is what a locked
/// resolution checks before a package directory of a fetched module is
/// compiled; assets are checked one by one as they are resolved.
fn directory_matches_lock(root: &Path, directory: &Path, entry: &LockedModule) -> bool {
    let Ok(relative) = directory.strip_prefix(root) else { return false };
    let relative = paths::as_posix(relative);
    let prefix = if relative.is_empty() { String::new() } else { format!("{relative}/") };
    let expected: Vec<&LockedFile> = entry
        .files
        .iter()
        .filter(|file| file.path.strip_prefix(prefix.as_str()).is_some_and(|name| !name.contains('/')))
        .collect();
    let Ok(entries) = std::fs::read_dir(directory) else { return false };
    let mut candidates: Vec<(String, PathBuf, Option<FileStat>)> = Vec::new();
    for item in entries {
        let Ok(item) = item else { return false };
        let name = item.file_name().to_string_lossy().into_owned();
        if IGNORED_PARTS.contains(&name.as_str()) {
            continue;
        }
        let Ok(kind) = item.file_type() else { return false };
        if kind.is_symlink() {
            return false;
        }
        if kind.is_file() && is_locked_name(&name) {
            let stat = item.metadata().ok().as_ref().and_then(file_stat);
            candidates.push((format!("{prefix}{name}"), item.path(), stat));
        }
    }
    candidates.sort();
    let (caching, _) = inventory_cache_mode();
    hash_files(None, candidates, caching).is_ok_and(|files| files.iter().eq(expected.iter().copied()))
}

/// `_module_inventory`: every locked file under `root`, sorted by path.
///
/// A file whose size and modification time match an earlier read in this run
/// keeps that read's hash (see [`FILE_HASHES`] and [`inventory_cache_mode`]).
pub fn module_inventory(root: &Path) -> std::result::Result<Vec<LockedFile>, String> {
    let (caching, stored) = inventory_cache_mode();
    inventory_with(root, caching, stored)
}

fn inventory_with(root: &Path, caching: bool, stored: bool) -> std::result::Result<Vec<LockedFile>, String> {
    let mut candidates: Vec<(String, PathBuf, Option<FileStat>)> = Vec::new();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|failure| paths::python_os_error(&failure, Some(&paths::display(&directory))))?;
        for entry in entries {
            let entry = entry.map_err(|failure| paths::python_os_error(&failure, None))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if IGNORED_PARTS.contains(&name.as_str()) {
                continue;
            }
            let relative = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|failure| paths::python_os_error(&failure, None))?;
            if kind.is_symlink() {
                return Err(format!("package assets may not be symlinks: {relative}"));
            }
            if kind.is_dir() {
                pending.push((entry.path(), format!("{relative}/")));
            } else if kind.is_file() && is_locked_name(&name) {
                let stat = entry.metadata().ok().as_ref().and_then(file_stat);
                candidates.push((relative, entry.path(), stat));
            }
        }
    }
    candidates.sort();
    hash_files(stored_hashes_path(root).filter(|_| caching && stored), candidates, caching)
}

/// The size and hash of each candidate, in order, reusing earlier reads (see
/// [`FILE_HASHES`]). `stored_path` is the module's hash file in stored mode.
fn hash_files(
    stored_path: Option<PathBuf>,
    candidates: Vec<(String, PathBuf, Option<FileStat>)>,
    caching: bool,
) -> std::result::Result<Vec<LockedFile>, String> {
    let mut known = FILE_HASHES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let known = known.get_or_insert_with(Default::default);
    // An earlier run's hashes are read once, when none of this module's files is known yet.
    let stored = match &stored_path {
        Some(path) if candidates.first().is_some_and(|(_, first, _)| !known.contains_key(first)) => {
            read_stored_hashes(path)
        }
        _ => Default::default(),
    };
    let mut hashed = 0;
    let mut settled_files: Vec<(String, FileStat, String)> = Vec::new();
    let mut files = Vec::with_capacity(candidates.len());
    for (relative, path, stat) in candidates {
        let trusted = stat.filter(|stat| caching && settled(*stat));
        let cached = trusted.and_then(|stat| {
            let earlier = known.get(&path).or_else(|| stored.get(&relative))?;
            (earlier.0 == stat).then(|| earlier.1.clone())
        });
        let (size, sha256) = match (cached, trusted) {
            (Some(sha256), Some(stat)) => (stat.0, sha256),
            _ => {
                let data = std::fs::read(&path)
                    .map_err(|failure| paths::python_os_error(&failure, Some(&paths::display(&path))))?;
                hashed += 1;
                (data.len() as u64, hex(&Sha256::digest(&data)))
            }
        };
        if let Some(stat) = trusted.filter(|stat| stat.0 == size) {
            known.insert(path, (stat, sha256.clone()));
            settled_files.push((relative.clone(), stat, sha256.clone()));
        }
        files.push(LockedFile { path: relative, size, sha256 });
    }
    if let Some(path) = stored_path.filter(|path| hashed > 0 || !path.is_file()) {
        write_stored_hashes(&path, &settled_files);
    }
    Ok(files)
}

/// `_inventory_checksum`.
pub fn inventory_checksum(files: &[LockedFile]) -> String {
    let mut digest = Sha256::new();
    for file in files {
        digest.update(file.path.as_bytes());
        digest.update(b"\0");
        digest.update(file.size.to_string().as_bytes());
        digest.update(b"\0");
        digest.update(file.sha256.as_bytes());
        digest.update(b"\0");
    }
    format!("sha256:{}", hex(&digest.finalize()))
}

pub type LockEntries = IndexMap<(String, String), LockedModule>;

/// `_read_lock`.
pub fn read_lock(path: &Path) -> Result<LockEntries> {
    if !path.exists() {
        return Ok(LockEntries::new());
    }
    let failure = |message: String| {
        error("PKG007", format!("cannot read copper.lock: {message}"), &location(&paths::display(path), 1))
    };
    let text =
        std::fs::read_to_string(path).map_err(|e| failure(paths::python_os_error(&e, Some(&paths::display(path)))))?;
    parse_lock(&text, path)
}

/// Parse a supplied lockfile without filesystem access or lock mutation.
pub fn parse_lock(text: &str, path: &Path) -> Result<LockEntries> {
    let failure = |message: String| {
        error("PKG007", format!("cannot read copper.lock: {message}"), &location(&paths::display(path), 1))
    };
    let document = copper_json::parse(text).map_err(|e| failure(e.python_message(text)))?;
    let modules =
        match (document.get("schema").and_then(Value::as_str), document.get("modules").and_then(Value::as_array)) {
            (Some(LOCK_SCHEMA), Some(modules)) => modules,
            _ => return Err(failure("unsupported schema".to_owned())),
        };
    let text_field = |raw: &Value, key: &str| -> std::result::Result<String, String> {
        raw.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| python_str_repr(key))
    };
    let mut entries = LockEntries::new();
    for raw in modules {
        let parsed = (|| -> std::result::Result<LockedModule, String> {
            let files = raw
                .get("files")
                .and_then(Value::as_array)
                .ok_or_else(|| python_str_repr("files"))?
                .iter()
                .map(|item| {
                    let size = match item.get("size") {
                        Some(Value::Int(size)) => u64::try_from(size.clone()).map_err(|_| "invalid size".to_owned())?,
                        _ => return Err(python_str_repr("size")),
                    };
                    Ok(LockedFile { path: text_field(item, "path")?, size, sha256: text_field(item, "sha256")? })
                })
                .collect::<std::result::Result<Vec<_>, String>>()?;
            Ok(LockedModule {
                module_path: text_field(raw, "module")?,
                version: text_field(raw, "version")?,
                source: text_field(raw, "source")?,
                checksum: text_field(raw, "checksum")?,
                files,
            })
        })()
        .map_err(failure)?;
        let key = (parsed.module_path.clone(), parsed.version.clone());
        if entries.contains_key(&key) {
            return Err(failure(format!("duplicate module {}@{}", key.0, key.1)));
        }
        entries.insert(key, parsed);
    }
    Ok(entries)
}

/// `_write_lock`: sorted modules, `indent=2`, LF newlines on every platform.
pub fn lock_text(entries: &LockEntries) -> String {
    let mut keys: Vec<&(String, String)> = entries.keys().collect();
    keys.sort();
    let modules: Vec<Value> = keys
        .into_iter()
        .map(|key| {
            let entry = &entries[key];
            let files: Vec<Value> = entry
                .files
                .iter()
                .map(|file| {
                    Value::Object(Object::from([
                        ("path".to_owned(), Value::from(file.path.as_str())),
                        ("size".to_owned(), Value::from(file.size)),
                        ("sha256".to_owned(), Value::from(file.sha256.as_str())),
                    ]))
                })
                .collect();
            Value::Object(Object::from([
                ("module".to_owned(), Value::from(entry.module_path.as_str())),
                ("version".to_owned(), Value::from(entry.version.as_str())),
                ("source".to_owned(), Value::from(entry.source.as_str())),
                ("checksum".to_owned(), Value::from(entry.checksum.as_str())),
                ("files".to_owned(), Value::Array(files)),
            ]))
        })
        .collect();
    let document = Value::Object(Object::from([
        ("schema".to_owned(), Value::from(LOCK_SCHEMA)),
        ("modules".to_owned(), Value::Array(modules)),
    ]));
    format!("{}\n", Dumps::new().indent(2).sort_keys(true).dumps(&document))
}

fn write_lock(path: &Path, entries: &LockEntries) -> std::io::Result<()> {
    let directory = path.parent().unwrap_or(Path::new("."));
    let temporary = directory.join(format!(".copper-lock-{}", std::process::id()));
    let result = std::fs::write(&temporary, lock_text(entries)).and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn starts_with_any(text: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| text.starts_with(prefix))
}

fn bad_identity(identity: &str) -> bool {
    identity.contains('\\')
        || identity.split('/').any(|part| part.is_empty() || part == "." || part == "..")
        || identity.chars().any(|c| "?#%:".contains(c))
}

/// Whether `path` lies in a directory below `root` that `module_inventory` skips.
fn in_ignored_part(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|relative| {
        relative.components().any(|part| IGNORED_PARTS.contains(&part.as_os_str().to_string_lossy().as_ref()))
    })
}

/// Whether `path` or a parent below `root` is a symlink.
fn crosses_symlink(unresolved: &Path, root: &Path) -> bool {
    unresolved
        .ancestors()
        .filter(|candidate| paths::is_relative_to(candidate, root))
        .any(|candidate| candidate.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()))
}

/// A `prepare_dependencies` failure: a located error, or an uncaught `OSError`.
#[derive(Debug)]
pub enum PrepareFailure {
    Copper(CopperScriptError),
    Os(String),
}

impl From<CopperScriptError> for PrepareFailure {
    fn from(error: CopperScriptError) -> Self {
        PrepareFailure::Copper(error)
    }
}

/// `prepare_dependencies`: resolve every declared requirement, adding missing
/// pins without changing existing ones, and write `copper.lock` once at the
/// end. Returns the manifest and lock paths, or `None` without a manifest.
pub fn prepare_dependencies(
    source: &Path,
    offline: bool,
    locked: bool,
    progress: &mut dyn FnMut(&str),
) -> std::result::Result<Option<(PathBuf, PathBuf)>, PrepareFailure> {
    let resolved = paths::resolve(source);
    let Some(manifest_path) = find_manifest(resolved.parent().unwrap_or(Path::new("/"))) else { return Ok(None) };
    let manifest = read_manifest(&manifest_path)?;
    let lock_path = manifest.root().join("copper.lock");
    let original = std::fs::read(&lock_path).ok();
    let manifest_bytes = std::fs::read(&manifest_path).ok();
    let mut requirements: Vec<(String, String)> =
        manifest.requirements.iter().map(|(module, version)| (module.clone(), version.clone())).collect();
    requirements.sort();
    let mut resolver = PackageResolver::new(manifest, locked, offline)?;
    resolver.preparation = true;
    let before = resolver.lock_entries.clone();
    let location = Location { filename: Arc::from(paths::display(source).as_str()), offset: 0, line: 1, column: 1 };
    for (module, version) in requirements {
        if is_sparse_module(&module) {
            continue;
        }
        progress(&format!("Preparing {module}@{version}"));
        resolver.resolve(&module, &location)?;
    }
    let same = resolver.lock_entries.len() == before.len()
        && resolver.lock_entries.iter().all(|(key, entry)| before.get(key) == Some(entry));
    if !same {
        let current = std::fs::read(&lock_path).ok();
        if current != original || std::fs::read(&manifest_path).ok() != manifest_bytes {
            return Err(
                error("PKG007", "dependency inputs changed during preparation; retry opening", &location).into()
            );
        }
        write_lock(&lock_path, &resolver.lock_entries)
            .map_err(|failure| PrepareFailure::Os(paths::python_os_error(&failure, None)))?;
    }
    Ok(Some((manifest_path, lock_path)))
}

/// `pcbir.packages.PackageResolver`.
pub struct PackageResolver {
    pub manifest: ModuleManifest,
    pub cache_root: PathBuf,
    pub locked: bool,
    pub offline: bool,
    pub lock_path: PathBuf,
    lock_entries: LockEntries,
    /// Module roots resolved so far -> (module path, version, checksum).
    source_roots: IndexMap<PathBuf, (String, String, String)>,
    /// Fetched module roots resolved from their lock entry, without a full
    /// inventory (locked resolution only).
    lock_checked_roots: std::collections::BTreeSet<PathBuf>,
    /// The inventory of each directory this resolver has taken: a resolver
    /// serves one compile, which imports many packages of the same module.
    inventories: std::sync::Mutex<std::collections::BTreeMap<PathBuf, Arc<Vec<LockedFile>>>>,
    pub source_directory: PathBuf,
    /// Reads package sources instead of the filesystem (the language server).
    pub source_reader: Option<SourceReader>,
    /// Read-only, bounded source snapshot used by browser electrical review.
    pub snapshot: Option<Arc<crate::snapshot::SourceSnapshot>>,
    /// `prepare_dependencies`' resolver: new pins are recorded in memory and
    /// a changed existing pin is an error.
    pub preparation: bool,
}

impl PackageResolver {
    pub fn new(manifest: ModuleManifest, locked: bool, offline: bool) -> Result<Self> {
        let root = manifest.root();
        let lock_path = root.join("copper.lock");
        let lock_entries = read_lock(&lock_path)?;
        Ok(PackageResolver {
            cache_root: root.join(".copper-cache").join("pkg"),
            locked,
            offline,
            lock_path,
            lock_entries,
            source_roots: IndexMap::new(),
            lock_checked_roots: Default::default(),
            inventories: Default::default(),
            source_directory: paths::resolve(&root),
            manifest,
            source_reader: None,
            snapshot: None,
            preparation: false,
        })
    }

    /// A resolver over already supplied source files; never reads or writes a
    /// cache. `source_directory` is the entry file's directory, as in
    /// `for_source`, so relative assets are based where native ones are.
    pub fn from_snapshot(
        manifest: ModuleManifest,
        lock_entries: LockEntries,
        snapshot: Arc<crate::snapshot::SourceSnapshot>,
        source_directory: PathBuf,
    ) -> Self {
        let root = manifest.root();
        let reader = snapshot.clone();
        Self {
            cache_root: root.join(".copper-cache/pkg"),
            locked: true,
            offline: true,
            lock_path: root.join("copper.lock"),
            lock_entries,
            source_roots: IndexMap::new(),
            lock_checked_roots: Default::default(),
            inventories: Default::default(),
            source_directory,
            manifest,
            source_reader: Some(Arc::new(move |path| reader.read(path))),
            snapshot: Some(snapshot),
            preparation: false,
        }
    }

    /// `module_inventory` of `directory`, taken once per resolver.
    fn inventory(&self, directory: &Path) -> std::result::Result<Arc<Vec<LockedFile>>, String> {
        if let Some(snapshot) = &self.snapshot {
            return snapshot.inventory(directory).map(Arc::new);
        }
        let mut taken = self.inventories.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(files) = taken.get(directory) {
            return Ok(files.clone());
        }
        let files = Arc::new(module_inventory(directory)?);
        taken.insert(directory.to_path_buf(), files.clone());
        Ok(files)
    }

    pub fn source_paths(&self, directory: &Path) -> Vec<PathBuf> {
        match &self.snapshot {
            Some(snapshot) => snapshot.sources(directory),
            None => crate::compiler::package_sources(directory),
        }
    }

    /// `PackageResolver.for_source`: the manifest at or above `source`, or an
    /// empty workspace manifest beside it.
    pub fn for_source(source: &Path, locked: bool, offline: bool) -> Result<Self> {
        let manifest = match find_manifest(source) {
            Some(path) => read_manifest(&path)?,
            None => ModuleManifest {
                path: "workspace".to_owned(),
                requirements: IndexMap::new(),
                replacements: IndexMap::new(),
                filename: paths::resolve(source).parent().unwrap_or(Path::new("/")).join("copper.mod"),
                footprint_libraries: IndexMap::new(),
                remote_replacements: IndexMap::new(),
            },
        };
        let mut resolver = PackageResolver::new(manifest, locked, offline)?;
        let resolved = paths::resolve(source);
        resolver.source_directory =
            if resolved.is_dir() { resolved } else { resolved.parent().map(Path::to_path_buf).unwrap_or(resolved) };
        Ok(resolver)
    }

    pub fn lock_entries(&self) -> &LockEntries {
        &self.lock_entries
    }

    /// The deepest resolved module root containing `importer`, else the
    /// manifest root.
    fn owning_root(&self, importer: &Path) -> PathBuf {
        self.source_roots
            .keys()
            .filter(|root| paths::is_relative_to(importer, root))
            .max_by_key(|root| root.components().count())
            .cloned()
            .unwrap_or_else(|| paths::resolve(&self.manifest.root()))
    }

    /// `qualify_footprint`: keep a relative `.kicad_mod` attached to its module.
    pub fn qualify_footprint(&self, reference: &str, location: &Location) -> Result<String> {
        if starts_with_any(reference, &["github.com/", "gitlab.com/", "https://"])
            || !reference.to_lowercase().ends_with(".kicad_mod")
        {
            return Ok(reference.to_owned());
        }
        if Path::new(reference).is_absolute() || reference.contains('\\') || reference.contains(':') {
            return Err(error("PKG004", "package footprint must be a module-relative .kicad_mod path", location));
        }
        let importer = paths::resolve(Path::new(&*location.filename));
        let root = self.owning_root(&importer);
        let asset = paths::resolve(&importer.parent().unwrap_or(Path::new("/")).join(reference));
        if !paths::is_relative_to(&asset, &root) {
            return Err(error("PKG004", "package footprint path must stay inside its source module", location));
        }
        if let Some((module, _, _)) = self.source_roots.get(&root) {
            return Ok(format!("{module}/{}", paths::as_posix(asset.strip_prefix(&root).expect("inside root"))));
        }
        Ok(paths::as_posix(&paths::relpath(&asset, &self.source_directory)))
    }

    /// `qualify_macro_asset`: qualify a data import without fetching it.
    pub fn qualify_macro_asset(&self, reference: &str, location: &Location) -> Result<String> {
        let identity = reference.strip_prefix("https://").unwrap_or(reference);
        if starts_with_any(identity, &["github.com/", "gitlab.com/"]) {
            if !(identity.ends_with(".json") || identity.ends_with(".copper")) || bad_identity(identity) {
                return Err(error("PKG004", "invalid macro module asset path", location));
            }
            if self.matching_module(identity).is_none() {
                return Err(error(
                    "PKG002",
                    format!("no requirement in copper.mod provides macro asset {}", python_str_repr(identity)),
                    location,
                ));
            }
            return Ok(identity.to_owned());
        }
        if !(reference.ends_with(".json") || reference.ends_with(".copper"))
            || !starts_with_any(reference, &["./", "../"])
            || reference.contains('\\')
            || reference.contains(':')
        {
            return Err(error("PKG004", "local macro asset must be a relative .json or .copper path", location));
        }
        let importer = paths::resolve(Path::new(&*location.filename));
        let root = self.owning_root(&importer);
        let unresolved = importer.parent().unwrap_or(Path::new("/")).join(reference);
        let asset = paths::resolve(&unresolved);
        if !paths::is_relative_to(&asset, &root) || crosses_symlink(&unresolved, &root) {
            return Err(error("PKG004", "macro path must stay inside its source module without symlinks", location));
        }
        if let Some((module, _, _)) = self.source_roots.get(&root) {
            return Ok(format!("{module}/{}", paths::as_posix(asset.strip_prefix(&root).expect("inside root"))));
        }
        Ok(paths::as_posix(&paths::relpath(&asset, &self.source_directory)))
    }

    /// `resolve_asset`: checked module data, hashed against the lock.
    pub fn resolve_asset(&mut self, import_path: &str, location: &Location) -> Result<ResolvedAsset> {
        self.resolve_asset_with(import_path, location, None)
    }

    /// `resolve_asset` reusing (and recording) verified module snapshots.
    pub fn resolve_asset_with(
        &mut self,
        import_path: &str,
        location: &Location,
        verified: Option<&mut IndexMap<String, ResolvedPackage>>,
    ) -> Result<ResolvedAsset> {
        let identity = import_path.strip_prefix("https://").unwrap_or(import_path);
        if !starts_with_any(identity, &["github.com/", "gitlab.com/"]) || bad_identity(identity) {
            return Err(error("PKG004", "invalid module asset path", location));
        }
        let Some(module) = self.matching_module(identity) else {
            return Err(error(
                "PKG002",
                format!("no requirement in copper.mod provides asset {}", python_str_repr(identity)),
                location,
            ));
        };
        let package = match verified {
            Some(verified) => match verified.get(&module) {
                Some(package) => package.clone(),
                None => {
                    let package = self.resolve(&module, location)?;
                    verified.insert(module.clone(), package.clone());
                    package
                }
            },
            None => self.resolve(&module, location)?,
        };
        let relative = identity[module.len()..].trim_start_matches('/');
        let unresolved = package.directory.join(relative);
        let asset = paths::resolve(&unresolved);
        if relative.is_empty()
            || !paths::is_relative_to(&asset, &package.directory)
            || !asset.is_file()
            || crosses_symlink(&unresolved, &package.directory)
        {
            return Err(error(
                "PKG004",
                format!("module asset does not exist or escapes its module: {identity}"),
                location,
            ));
        }
        let key = (module.clone(), package.version.clone());
        let entry = self
            .lock_entries
            .get(&key)
            .and_then(|entry| entry.files.iter().find(|file| file.path == relative))
            .cloned();
        let actual = std::fs::read(&asset).map(|data| hex(&Sha256::digest(&data))).ok();
        match (entry, actual) {
            (Some(entry), Some(actual)) if entry.sha256 == actual => Ok(ResolvedAsset {
                path: asset,
                identity: identity.to_owned(),
                module_path: module,
                version: package.version,
                checksum: package.checksum,
                sha256: entry.sha256,
            }),
            _ => Err(error(
                "PKG008",
                format!("lock mismatch: asset differs from verified module inventory: {identity}"),
                location,
            )),
        }
    }

    /// A 3D model file of a module under a pinned revision, hashed against the
    /// lock. A sparse module ([`is_sparse_module`]) is not cloned whole: the
    /// file is read from a blobless clone and the lock gains one entry for it,
    /// so `copper.lock` lists exactly the models a design uses. Any other
    /// module resolves like an ordinary asset.
    pub fn resolve_model_asset(&mut self, import_path: &str, location: &Location) -> Result<ResolvedAsset> {
        let identity = import_path.strip_prefix("https://").unwrap_or(import_path);
        if !starts_with_any(identity, &["github.com/", "gitlab.com/"]) || bad_identity(identity) {
            return Err(error("PKG004", "invalid module asset path", location));
        }
        let Some(module) = self.matching_module(identity) else {
            return Err(error(
                "PKG002",
                format!("no requirement in copper.mod provides model {}", python_str_repr(identity)),
                location,
            ));
        };
        if !is_sparse_module(&module) {
            return self.resolve_asset_with(identity, location, None);
        }
        let relative = identity[module.len()..].trim_start_matches('/').to_owned();
        let extension = paths::extension(&relative).to_lowercase();
        if relative.is_empty() || !MODEL_SUFFIXES.contains(&extension.as_str()) {
            return Err(error("PKG004", format!("not a 3D model file: {identity}"), location));
        }
        if self.snapshot.is_some() {
            return Err(error("WEB_PACKAGE", "3D model libraries are not available in this source snapshot", location));
        }
        let version = self.manifest.requirements[&module].clone();
        let replacement = self.manifest.replacements.get(&module).cloned();
        let remote = self.manifest.remote_replacements.get(&module).cloned();
        let key = (module.clone(), version.clone());
        if self.locked && !self.lock_entries.contains_key(&key) {
            return Err(error(
                "PKG010",
                format!("locked resolution requires {module}@{version} in copper.lock"),
                location,
            ));
        }
        let (path, bytes) = if let Some(replacement) = &replacement {
            let mut root = PathBuf::from(replacement);
            if !root.is_absolute() {
                root = self.manifest.root().join(root);
            }
            let unresolved = root.join(&relative);
            let path = paths::resolve(&unresolved);
            if !paths::is_relative_to(&path, &paths::resolve(&root))
                || !path.is_file()
                || crosses_symlink(&unresolved, &root)
            {
                return Err(error("PKG004", format!("model does not exist in the replacement: {identity}"), location));
            }
            let bytes = std::fs::read(&path)
                .map_err(|failure| error("PKG004", paths::python_os_error(&failure, None), location))?;
            (path, bytes)
        } else {
            let (source, revision) = remote.clone().unwrap_or_else(|| (module.clone(), version.clone()));
            if !is_git_module_path(&source) {
                return Err(error("PKG005", "invalid Git module path", location));
            }
            if revision.is_empty() || revision.starts_with('-') {
                return Err(error("PKG006", "invalid Git revision", location));
            }
            let cache_key = &hex(&Sha256::digest(format!("{source}@{revision}").as_bytes()))[..20];
            let directory = self.cache_root.join(format!("{cache_key}-sparse"));
            if directory.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()) {
                return Err(error("PKG012", "package cache roots may not be symlinks", location));
            }
            let path = directory.join("files").join(&relative);
            if path.is_file() {
                let bytes = std::fs::read(&path)
                    .map_err(|failure| error("PKG004", paths::python_os_error(&failure, None), location))?;
                (paths::resolve(&path), bytes)
            } else {
                if self.offline {
                    return Err(error(
                        "PKG011",
                        format!("offline resolution cache miss for {source}@{revision}: {relative}"),
                        location,
                    ));
                }
                let url = format!("https://{source}.git");
                let bytes = sparse_git_blob(&url, &revision, &relative, &directory, location)?;
                let parent = path.parent().unwrap_or(&directory);
                std::fs::create_dir_all(parent)
                    .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))?;
                let temporary = parent.join(format!(".model-{}", std::process::id()));
                std::fs::write(&temporary, &bytes)
                    .and_then(|()| std::fs::rename(&temporary, &path))
                    .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))?;
                (paths::resolve(&path), bytes)
            }
        };
        let sha256 = hex(&Sha256::digest(&bytes));
        let file = LockedFile { path: relative.clone(), size: bytes.len() as u64, sha256: sha256.clone() };
        let source = match (&replacement, &remote) {
            (Some(replacement), _) => format!("replace:{replacement}"),
            (None, Some((source, revision))) => format!("replace:sparse-git:https://{source}.git@{revision}"),
            (None, None) => format!("sparse-git:https://{module}.git"),
        };
        let checksum = self.record_model_file(&key, source, file, location)?;
        Ok(ResolvedAsset { path, identity: identity.to_owned(), module_path: module, version, sha256, checksum })
    }

    /// Checks `file` against the lock entry of a sparse module, or adds it
    /// (unless locked). Returns the entry's checksum.
    fn record_model_file(
        &mut self,
        key: &(String, String),
        source: String,
        file: LockedFile,
        location: &Location,
    ) -> Result<String> {
        if let Some(entry) = self.lock_entries.get(key) {
            if let Some(known) = entry.files.iter().find(|known| known.path == file.path) {
                if *known == file {
                    return Ok(entry.checksum.clone());
                }
                return Err(error(
                    "PKG008",
                    format!("lock mismatch: model differs from copper.lock: {}/{}", key.0, file.path),
                    location,
                ));
            }
            if entry.source != source {
                return Err(error(
                    "PKG008",
                    format!("lock mismatch for {}@{}: expected source {}, got {source}", key.0, key.1, entry.source),
                    location,
                ));
            }
        }
        if self.locked {
            return Err(error(
                "PKG008",
                format!("model {}/{} is not in copper.lock; run copper lock", key.0, file.path),
                location,
            ));
        }
        let mut entry = self.lock_entries.get(key).cloned().unwrap_or_else(|| LockedModule {
            module_path: key.0.clone(),
            version: key.1.clone(),
            source,
            checksum: String::new(),
            files: Vec::new(),
        });
        entry.files.push(file);
        entry.files.sort_by(|a, b| a.path.cmp(&b.path));
        entry.checksum = inventory_checksum(&entry.files);
        let checksum = entry.checksum.clone();
        self.lock_entries.insert(key.clone(), entry);
        if !self.preparation {
            write_lock(&self.lock_path, &self.lock_entries).map_err(|failure| {
                error(
                    "PKG007",
                    format!("cannot write copper.lock: {}", paths::python_os_error(&failure, None)),
                    location,
                )
            })?;
        }
        Ok(checksum)
    }

    /// `PackageResolver.resolve`.
    pub fn resolve(&mut self, import_path: &str, location: &Location) -> Result<ResolvedPackage> {
        if starts_with_any(import_path, &["./", "../"]) {
            return self.resolve_relative(import_path, location);
        }
        if self.snapshot.is_none() && !self.manifest.filename.is_file() {
            return Err(error(
                "PKG001",
                "URL package imports require a copper.mod in this directory or a parent",
                location,
            ));
        }
        let Some(module_path) = self.matching_module(import_path) else {
            return Err(error(
                "PKG002",
                format!("no requirement in copper.mod provides package {}", python_str_repr(import_path)),
                location,
            ));
        };
        let version = self.manifest.requirements[&module_path].clone();
        let replacement = self.manifest.replacements.get(&module_path).cloned();
        let remote = self.manifest.remote_replacements.get(&module_path).cloned();
        let key = (module_path.clone(), version.clone());
        if self.locked && !self.lock_entries.contains_key(&key) {
            return Err(error(
                "PKG010",
                format!("locked resolution requires {module_path}@{version} in copper.lock"),
                location,
            ));
        }
        let module_root = if let Some(snapshot) = &self.snapshot {
            snapshot
                .module_roots
                .get(&module_path)
                .cloned()
                .ok_or_else(|| error("WEB_PACKAGE", "module is not present in this source snapshot", location))?
        } else if let Some(replacement) = &replacement {
            let mut root = PathBuf::from(replacement);
            if !root.is_absolute() {
                root = self.manifest.root().join(root);
            }
            let root = paths::resolve(&root);
            if !root.is_dir() {
                return Err(error(
                    "PKG003",
                    format!("replacement directory does not exist: {}", paths::display(&root)),
                    location,
                ));
            }
            root
        } else if let Some((source, revision)) = &remote {
            self.fetch_git_module(source, revision, location)?
        } else {
            self.fetch_git_module(&module_path, &version, location)?
        };
        let suffix = import_path[module_path.len()..].trim_start_matches('/');
        let package_dir = paths::resolve(&module_root.join(suffix));
        // `module_inventory` skips ignored directories, so a package inside
        // one would compile files the lock checksum never covers.
        if !self.snapshot.as_ref().map_or_else(|| package_dir.is_dir(), |s| s.is_dir(&package_dir))
            || !paths::is_relative_to(&package_dir, &module_root)
            || in_ignored_part(&package_dir, &module_root)
        {
            return Err(error(
                "PKG004",
                format!(
                    "package {} does not exist in module {}",
                    python_str_repr(import_path),
                    python_str_repr(&module_path)
                ),
                location,
            ));
        }
        let source = match (&replacement, &remote) {
            (Some(replacement), _) => format!("replace:{replacement}"),
            (None, Some((source, revision))) => format!("replace:git:https://{source}.git@{revision}"),
            (None, None) => format!("git:https://{module_path}.git"),
        };
        // A locked resolution of a fetched module checks what it reads against
        // `copper.lock` instead of hashing the whole module: this package
        // directory's files here, each asset when it is resolved. Anything
        // that does not match takes the full inventory below, which reports it.
        let lock_checked = self.locked
            && self.snapshot.is_none()
            && replacement.is_none()
            && inventory_cache_mode().0
            && !WHOLE_MODULES.load(std::sync::atomic::Ordering::Relaxed)
            && self.lock_entries.get(&key).is_some_and(|entry| {
                entry.source == source && directory_matches_lock(&module_root, &package_dir, entry)
            });
        if lock_checked {
            let checksum = self.lock_entries[&key].checksum.clone();
            self.source_roots.insert(module_root.clone(), (module_path.clone(), version.clone(), checksum.clone()));
            self.lock_checked_roots.insert(module_root);
            return Ok(ResolvedPackage {
                import_path: import_path.to_owned(),
                module_path,
                version,
                directory: package_dir,
                checksum,
            });
        }
        let files = self.inventory(&module_root).map_err(|message| {
            error("PKG012", format!("cannot inventory {module_path}@{version}: {message}"), location)
        })?;
        let files: Vec<LockedFile> = files.as_ref().clone();
        let checksum = inventory_checksum(&files);
        self.verify_or_record_lock(
            LockedModule {
                module_path: module_path.clone(),
                version: version.clone(),
                source,
                checksum: checksum.clone(),
                files,
            },
            location,
        )?;
        self.source_roots.insert(module_root, (module_path.clone(), version.clone(), checksum.clone()));
        Ok(ResolvedPackage {
            import_path: import_path.to_owned(),
            module_path,
            version,
            directory: package_dir,
            checksum,
        })
    }

    fn resolve_relative(&self, import_path: &str, location: &Location) -> Result<ResolvedPackage> {
        let importer = paths::resolve(Path::new(&*location.filename));
        let root = self.owning_root(&importer);
        let unresolved = importer.parent().unwrap_or(Path::new("/")).join(import_path);
        let directory = paths::resolve(&unresolved);
        if import_path.contains('\\')
            || !paths::is_relative_to(&importer, &root)
            || !paths::is_relative_to(&directory, &root)
            || !self.snapshot.as_ref().map_or_else(|| directory.is_dir(), |s| s.is_dir(&directory))
            || (self.snapshot.is_none() && crosses_symlink(&unresolved, &root))
        {
            return Err(error("PKG004", "relative package import must stay inside its source module", location));
        }
        let checksum = self
            .inventory(&directory)
            .map(|files| inventory_checksum(&files))
            .map_err(|message| error("PKG012", format!("cannot inventory local package: {message}"), location))?;
        let external = self.source_roots.get(&root).cloned();
        if external.is_some() && in_ignored_part(&directory, &root) {
            return Err(error("PKG004", "relative package import must stay inside its source module", location));
        }
        let (module, version, root_checksum) =
            external.clone().unwrap_or((self.manifest.path.clone(), "workspace".to_owned(), checksum.clone()));
        let lock_checked = self.lock_checked_roots.contains(&root)
            && self
                .lock_entries
                .get(&(module.clone(), version.clone()))
                .is_some_and(|entry| directory_matches_lock(&root, &directory, entry));
        if external.is_some() && !lock_checked {
            let current = self.inventory(&root).map(|files| inventory_checksum(&files)).ok();
            if current.as_deref() != Some(root_checksum.as_str()) {
                return Err(error("PKG008", "source module changed during relative import resolution", location));
            }
        }
        let relative = paths::as_posix(directory.strip_prefix(&root).expect("inside root"));
        let identity = format!("{module}/{}", if relative.is_empty() { "." } else { &relative });
        Ok(ResolvedPackage {
            import_path: identity,
            module_path: module,
            version,
            directory,
            checksum: if external.is_some() { root_checksum } else { checksum },
        })
    }

    /// The longest required module that `import_path` falls under.
    pub fn matching_module(&self, import_path: &str) -> Option<String> {
        self.manifest
            .requirements
            .keys()
            .filter(|module| import_path == module.as_str() || import_path.starts_with(&format!("{module}/")))
            .max_by_key(|module| module.len())
            .cloned()
    }

    fn fetch_git_module(&self, module_path: &str, version: &str, location: &Location) -> Result<PathBuf> {
        if !starts_with_any(module_path, &["github.com/", "gitlab.com/"]) {
            return Err(error(
                "PKG005",
                "remote fetching supports github.com and gitlab.com module paths; use replace for other sources",
                location,
            ));
        }
        if !is_git_module_path(module_path) {
            return Err(error("PKG005", "invalid Git module path", location));
        }
        if version.is_empty() || version.starts_with('-') {
            return Err(error("PKG006", "invalid Git revision", location));
        }
        let cache_key = &hex(&Sha256::digest(format!("{module_path}@{version}").as_bytes()))[..20];
        let destination = self.cache_root.join(cache_key);
        if destination.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(error("PKG012", "package cache roots may not be symlinks", location));
        }
        if destination.is_dir() {
            return Ok(paths::resolve(&destination));
        }
        if self.offline {
            return Err(error(
                "PKG011",
                format!("offline resolution cache miss for {module_path}@{version}"),
                location,
            ));
        }
        std::fs::create_dir_all(&self.cache_root)
            .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))?;
        let temporary = self.cache_root.join(format!("{cache_key}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temporary);
        let is_commit = version.len() == 40 && version.chars().all(|c| c.is_ascii_hexdigit());
        let git = |directory: Option<&Path>, arguments: &[&str]| -> Result<()> {
            let mut command = Command::new("git");
            if let Some(directory) = directory {
                command.current_dir(directory);
            }
            let output = command
                .args(["-c", "core.autocrlf=false", "-c", "core.eol=lf", "-c", "core.longpaths=true"])
                .args(arguments)
                .output()
                .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))?;
            if output.status.success() {
                Ok(())
            } else {
                let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                Err(error("PKG006", if detail.is_empty() { "git clone failed".to_owned() } else { detail }, location))
            }
        };
        let temporary_text = paths::display(&temporary);
        let url = format!("https://{module_path}.git");
        let mut clone = vec!["clone", "--quiet", "--depth", "1"];
        if !is_commit {
            clone.extend(["--branch", version]);
        }
        clone.extend([url.as_str(), temporary_text.as_str()]);
        let outcome = git(None, &clone).and_then(|()| {
            if is_commit {
                git(Some(&temporary), &["fetch", "--quiet", "--depth", "1", "origin", version])?;
                git(Some(&temporary), &["checkout", "--quiet", "--detach", version])?;
            }
            std::fs::rename(&temporary, &destination)
                .map_err(|failure| error("PKG006", paths::python_os_error(&failure, None), location))
        });
        if temporary.exists() {
            let _ = std::fs::remove_dir_all(&temporary);
        }
        outcome?;
        Ok(paths::resolve(&destination))
    }

    fn verify_or_record_lock(&mut self, entry: LockedModule, location: &Location) -> Result<()> {
        let key = (entry.module_path.clone(), entry.version.clone());
        if self.preparation {
            if let Some(expected) = self.lock_entries.get(&key).filter(|expected| **expected != entry) {
                return Err(error(
                    "PKG008",
                    format!(
                        "lock mismatch for {}@{}: {}; existing pins were preserved",
                        entry.module_path,
                        entry.version,
                        lock_difference(Some(expected), &entry)
                    ),
                    location,
                ));
            }
            self.lock_entries.insert(key, entry);
            return Ok(());
        }
        let declared: Vec<(String, String)> =
            self.manifest.requirements.iter().map(|(module, version)| (module.clone(), version.clone())).collect();
        let expected = self.lock_entries.get(&key);
        let only_declared = self.lock_entries.keys().all(|known| declared.contains(known));
        if expected == Some(&entry) && (self.locked || only_declared) {
            return Ok(());
        }
        if self.locked {
            return Err(error(
                "PKG008",
                format!(
                    "lock mismatch for {}@{}: {}",
                    entry.module_path,
                    entry.version,
                    lock_difference(expected, &entry)
                ),
                location,
            ));
        }
        self.lock_entries.insert(key, entry);
        self.lock_entries.retain(|known, _| declared.contains(known));
        write_lock(&self.lock_path, &self.lock_entries).map_err(|failure| {
            error("PKG007", format!("cannot write copper.lock: {}", paths::python_os_error(&failure, None)), location)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_strip_like_the_python_regex() {
        assert_eq!(strip_comment("require a b // note"), "require a b");
        assert_eq!(strip_comment("# whole line"), "");
        assert_eq!(
            strip_comment("footprint-library X https://github.com/a/b"),
            "footprint-library X https://github.com/a/b"
        );
        assert_eq!(strip_comment("x\t#y"), "x");
    }

    fn set_modified(path: &Path, seconds_ago: u64) {
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(seconds_ago);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("copper-inventory-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        directory
    }

    #[test]
    fn inventory_rehashes_a_file_whose_size_or_time_changed() {
        let root = scratch("stat");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("a.copper");
        std::fs::write(&file, "board A {}\n").unwrap();
        set_modified(&file, 100);
        let first = inventory_with(&root, true, false).unwrap();
        assert_eq!(inventory_with(&root, true, false).unwrap(), first);
        // Same size, another time: read again.
        std::fs::write(&file, "board B {}\n").unwrap();
        set_modified(&file, 50);
        let second = inventory_with(&root, true, false).unwrap();
        assert_ne!(second[0].sha256, first[0].sha256);
        assert_eq!(second[0].sha256, hex(&Sha256::digest(b"board B {}\n")));
        // A file written just now is always read, whatever its stat says.
        std::fs::write(&file, "board C {}\n").unwrap();
        assert_eq!(inventory_with(&root, true, false).unwrap()[0].sha256, hex(&Sha256::digest(b"board C {}\n")));
        std::fs::write(&file, "board D {}\n").unwrap();
        assert_eq!(inventory_with(&root, true, false).unwrap()[0].sha256, hex(&Sha256::digest(b"board D {}\n")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fetched_module_keeps_its_hashes_between_runs() {
        let cache = scratch("stored").join(".copper-cache").join("pkg");
        let root = cache.join("abc");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        for (name, text) in [("copper.mod", "module example.com/m\n"), ("sub/part.copper", "x\n")] {
            std::fs::write(root.join(name), text).unwrap();
            set_modified(&root.join(name), 100);
        }
        // Hashes are kept for the run only unless stored mode is on.
        let first = inventory_with(&root, true, false).unwrap();
        assert!(!cache.join("abc.hashes").exists());
        assert_eq!(inventory_with(&root, true, true).unwrap(), first);
        let stored = read_stored_hashes(&cache.join("abc.hashes"));
        assert_eq!(stored.len(), 2);
        assert_eq!(stored["sub/part.copper"].1, first[1].sha256);
        // A workspace directory writes no hash file.
        assert_eq!(stored_hashes_path(&scratch("plain")), None);
        // A changed file is hashed again and the stored hashes follow.
        std::fs::write(root.join("sub/part.copper"), "yy\n").unwrap();
        set_modified(&root.join("sub/part.copper"), 60);
        let second = inventory_with(&root, true, true).unwrap();
        assert_eq!(second[1].sha256, hex(&Sha256::digest(b"yy\n")));
        assert_eq!(read_stored_hashes(&cache.join("abc.hashes"))["sub/part.copper"].1, second[1].sha256);
        let _ = std::fs::remove_dir_all(cache.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_directory_is_checked_against_its_lock_entries_only() {
        let root = scratch("directory");
        std::fs::create_dir_all(root.join("parts/deep")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        for (name, text) in [("parts/a.copper", "a"), ("parts/deep/b.copper", "b"), ("other/c.copper", "c")] {
            std::fs::write(root.join(name), text).unwrap();
        }
        let files = inventory_with(&root, false, false).unwrap();
        let entry = LockedModule {
            module_path: "example.com/m".to_owned(),
            version: "v1".to_owned(),
            source: "git:https://example.com/m.git".to_owned(),
            checksum: inventory_checksum(&files),
            files,
        };
        assert!(directory_matches_lock(&root, &root.join("parts"), &entry));
        assert!(directory_matches_lock(&root, &root, &entry));
        // A change elsewhere in the module is not this directory's concern.
        std::fs::write(root.join("other/c.copper"), "changed").unwrap();
        std::fs::write(root.join("parts/deep/b.copper"), "changed").unwrap();
        assert!(directory_matches_lock(&root, &root.join("parts"), &entry));
        assert!(!directory_matches_lock(&root, &root.join("other"), &entry));
        // A changed, an added and a removed file in the directory each fail.
        std::fs::write(root.join("parts/a.copper"), "A").unwrap();
        assert!(!directory_matches_lock(&root, &root.join("parts"), &entry));
        std::fs::write(root.join("parts/a.copper"), "a").unwrap();
        assert!(directory_matches_lock(&root, &root.join("parts"), &entry));
        std::fs::write(root.join("parts/extra.copper"), "x").unwrap();
        assert!(!directory_matches_lock(&root, &root.join("parts"), &entry));
        std::fs::remove_file(root.join("parts/extra.copper")).unwrap();
        std::fs::remove_file(root.join("parts/a.copper")).unwrap();
        assert!(!directory_matches_lock(&root, &root.join("parts"), &entry));
        // Files the lock does not cover are ignored.
        std::fs::write(root.join("parts/a.copper"), "a").unwrap();
        std::fs::write(root.join("parts/notes.txt"), "n").unwrap();
        assert!(directory_matches_lock(&root, &root.join("parts"), &entry));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_locked_resolution_checks_what_it_reads() {
        let project = scratch("locked");
        let module = "github.com/example/lib";
        let key = &hex(&Sha256::digest(format!("{module}@v1").as_bytes()))[..20];
        let root = project.join(".copper-cache").join("pkg").join(key);
        std::fs::create_dir_all(root.join("parts")).unwrap();
        std::fs::create_dir_all(root.join("unused")).unwrap();
        std::fs::write(root.join("parts/a.copper"), "part A {}\n").unwrap();
        std::fs::write(root.join("parts/a.kicad_mod"), "(footprint A)\n").unwrap();
        std::fs::write(root.join("unused/b.copper"), "part B {}\n").unwrap();
        std::fs::write(project.join("copper.mod"), format!("module example.com/board\n\nrequire {module} v1\n"))
            .unwrap();
        let board = project.join("board.copper");
        std::fs::write(&board, "board B {}\n").unwrap();
        let at = location(&paths::display(&board), 1);
        let package = format!("{module}/parts");
        let asset = format!("{module}/parts/a.kicad_mod");
        // An unlocked resolution inventories the module and writes the lock.
        let written = PackageResolver::for_source(&board, false, true).unwrap().resolve(&package, &at).unwrap();
        let locked = || PackageResolver::for_source(&board, true, true).unwrap();
        let resolved = locked().resolve(&package, &at).unwrap();
        assert_eq!(resolved, written);
        // A file the board does not read may differ: it is not hashed.
        std::fs::write(root.join("unused/b.copper"), "part Changed {}\n").unwrap();
        assert_eq!(locked().resolve(&package, &at).unwrap(), written);
        assert_eq!(locked().resolve_asset(&asset, &at).unwrap().checksum, written.checksum);
        // The package it does read is refused, with the lock mismatch of a full inventory.
        assert_eq!(locked().resolve(&format!("{module}/unused"), &at).unwrap_err().code, "PKG008");
        // So is a changed asset, and a changed or added source in the package directory.
        std::fs::write(root.join("parts/a.kicad_mod"), "(footprint Other)\n").unwrap();
        assert_eq!(locked().resolve_asset(&asset, &at).unwrap_err().code, "PKG008");
        std::fs::write(root.join("parts/a.kicad_mod"), "(footprint A)\n").unwrap();
        std::fs::write(root.join("unused/b.copper"), "part B {}\n").unwrap();
        assert_eq!(locked().resolve(&package, &at).unwrap(), written);
        std::fs::write(root.join("parts/extra.copper"), "part X {}\n").unwrap();
        assert_eq!(locked().resolve(&package, &at).unwrap_err().code, "PKG008");
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn git_module_paths() {
        assert!(is_git_module_path("github.com/andenore/CopperLib"));
        assert!(!is_git_module_path("github.com/a/b/c"));
        assert!(is_git_module_path("gitlab.com/group/sub/repo"));
        assert!(!is_git_module_path("github.com/../b"));
    }
}
