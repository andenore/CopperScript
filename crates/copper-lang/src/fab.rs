//! Fabricator files: what a board manufacturer offers, as data.
//!
//! One JSON file describes one fabricator: its processes (a layer count and
//! the design rules that go with it) and its named stack-ups, each with the
//! page it was read from. A board selects a process with
//! `build { fab_profile = "<fab>-<process>"; }` and may take a stack-up by
//! name with `mechanical { stackup "<fab>/<name>"; }`; its own `rules` and
//! `stackup` blocks still apply on top (see docs/fab-profiles.md).
//!
//! The files in `assets/fabs` are built into the compiler. A project adds its
//! own, or replaces a built-in one of the same name, with `fabs/NAME.json`
//! beside the board file.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use copper_json::{Object, Value, python_str_repr as repr};
use copper_physical::CopperLayer;
use indexmap::IndexMap;

use crate::mechanical::stackup::{StackupLayer, length_nm, lower_stackup};
use crate::syntax::{Attributes, Location, Scalar, StackupDecl, StackupLayerDecl};

/// The schema every fab file names.
pub const SCHEMA: &str = "copperscript-fab/v1";

/// The profile of a board with no fabricator: the compiler's own defaults.
pub const GENERIC: &str = "generic";

/// The design rules a process may set, as a `mechanical { rules { ... } }`
/// block names them. A rule a process leaves out keeps its generic default.
pub const RULES: [&str; 9] = [
    "minimum_clearance",
    "minimum_hole_clearance",
    "minimum_track_width",
    "default_track_width",
    "default_via_size",
    "default_via_drill",
    "minimum_slot_width",
    "minimum_via_size",
    "minimum_via_drill",
];

const BUILT_IN: [(&str, &str); 1] = [("jlcpcb", include_str!("../assets/fabs/jlcpcb.json"))];

/// Whether a process makes filled and capped vias (via-in-pad).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilledCappedVias {
    /// Part of the process at no extra step.
    Included,
    /// Sold as an option of the process.
    Option,
}

/// A page a value was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub url: String,
    /// The date it was read (`YYYY-MM-DD`), when it was.
    pub read: Option<String>,
    pub note: Option<String>,
}

/// One process of a fabricator: a layer count and its design rules.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub name: String,
    pub layers: i64,
    /// Rule name with an `_nm` suffix to its value in nanometres.
    pub rules: IndexMap<String, i64>,
    pub filled_capped_vias: Option<FilledCappedVias>,
    /// A key of the fab's `sources`.
    pub source: Option<String>,
}

/// One named stack-up of a fabricator.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedStackup {
    pub name: String,
    pub layers: Vec<StackupLayer>,
    /// The nominal finished thickness the fabricator sells it as.
    pub nominal_thickness_nm: Option<i64>,
    pub source: Option<String>,
}

impl NamedStackup {
    pub fn copper_layers(&self) -> usize {
        self.layers.iter().filter(|layer| layer.copper_layer.is_some()).count()
    }
}

/// One fabricator file.
#[derive(Clone, Debug, PartialEq)]
pub struct Fab {
    pub name: String,
    pub title: String,
    /// `built-in`, or the path of the project file.
    pub origin: String,
    pub sources: IndexMap<String, Source>,
    pub processes: IndexMap<String, Process>,
    pub stackups: IndexMap<String, NamedStackup>,
}

/// A fabrication profile: one process of one fabricator.
#[derive(Clone, Debug)]
pub struct Profile {
    /// `<fab>-<process>`.
    pub name: String,
    pub fab: Arc<Fab>,
    process: String,
}

impl Profile {
    pub fn process(&self) -> &Process {
        &self.fab.processes[&self.process]
    }

    /// Whether filled and capped vias are part of this process at no extra step.
    pub fn includes_filled_capped_vias(&self) -> bool {
        self.process().filled_capped_vias == Some(FilledCappedVias::Included)
    }
}

type Loaded<T> = std::result::Result<T, String>;

fn object<'a>(value: &'a Value, what: &str) -> Loaded<&'a Object> {
    value.as_object().ok_or_else(|| format!("{what} must be an object"))
}

fn known_keys(object: &Object, allowed: &[&str], what: &str) -> Loaded<()> {
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(format!("{what} has an unknown key {}; expected {}", repr(key), allowed.join(", "))),
        None => Ok(()),
    }
}

fn text(object: &Object, key: &str, what: &str) -> Loaded<Option<String>> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Str(text)) if !text.trim().is_empty() => Ok(Some(text.clone())),
        Some(_) => Err(format!("{what} {key} must be a nonempty string")),
    }
}

fn required_text(object: &Object, key: &str, what: &str) -> Loaded<String> {
    text(object, key, what)?.ok_or_else(|| format!("{what} requires {key}"))
}

/// A lowercase name of letters, digits and single hyphens.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|part| {
            !part.is_empty()
                && part.chars().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
        })
}

/// `0.09mm` as the scalar the source parser gives for it.
fn quantity(value: &Value, what: &str) -> Loaded<Scalar> {
    let Value::Str(written) = value else { return Err(format!("{what} must be a length such as \"0.2mm\"")) };
    let written = written.trim();
    let split = written.find(|character: char| character.is_alphabetic()).unwrap_or(written.len());
    let (number, unit) = written.split_at(split);
    if number.is_empty() || unit.is_empty() {
        return Err(format!("{what} must be a length such as \"0.2mm\""));
    }
    Ok(Scalar::Quantity { value: number.trim().to_owned(), unit: unit.to_owned() })
}

fn length(value: &Value, what: &str) -> Loaded<i64> {
    length_nm(&quantity(value, what)?).map_err(|reason| format!("{what} {reason}"))
}

fn sources(value: Option<&Value>) -> Loaded<IndexMap<String, Source>> {
    let Some(value) = value else { return Ok(IndexMap::new()) };
    let mut sources = IndexMap::new();
    for (name, entry) in object(value, "sources")? {
        let what = format!("source {}", repr(name));
        let entry = object(entry, &what)?;
        known_keys(entry, &["url", "read", "note"], &what)?;
        sources.insert(
            name.clone(),
            Source {
                url: required_text(entry, "url", &what)?,
                read: text(entry, "read", &what)?,
                note: text(entry, "note", &what)?,
            },
        );
    }
    Ok(sources)
}

fn source_key(entry: &Object, sources: &IndexMap<String, Source>, what: &str) -> Loaded<Option<String>> {
    let key = text(entry, "source", what)?;
    match &key {
        Some(key) if !sources.contains_key(key) => Err(format!("{what} source {} is not in sources", repr(key))),
        _ => Ok(key),
    }
}

fn process(name: &str, value: &Value, sources: &IndexMap<String, Source>) -> Loaded<Process> {
    let what = format!("process {}", repr(name));
    if !plain_name(name) {
        return Err(format!("{what} must be named with lowercase letters, digits and hyphens"));
    }
    let entry = object(value, &what)?;
    known_keys(entry, &["layers", "rules", "filled_capped_vias", "source"], &what)?;
    let maximum = CopperLayer::ALL.len() as i64;
    let layers = match entry.get("layers") {
        Some(Value::Int(count)) => i64::try_from(count).ok(),
        _ => None,
    }
    .filter(|count| (2..=maximum).contains(count) && count % 2 == 0)
    .ok_or_else(|| format!("{what} layers must be an even count from 2 to {maximum}"))?;
    let mut rules = IndexMap::new();
    if let Some(value) = entry.get("rules") {
        for (rule, value) in object(value, &format!("{what} rules"))? {
            if !RULES.contains(&rule.as_str()) {
                return Err(format!("{what} has an unknown rule {}; expected {}", repr(rule), RULES.join(", ")));
            }
            rules.insert(format!("{rule}_nm"), length(value, &format!("{what} rule {rule}"))?);
        }
    }
    let filled_capped_vias = match text(entry, "filled_capped_vias", &what)?.as_deref() {
        None => None,
        Some("included") => Some(FilledCappedVias::Included),
        Some("option") => Some(FilledCappedVias::Option),
        Some(_) => return Err(format!("{what} filled_capped_vias must be \"included\" or \"option\"")),
    };
    Ok(Process { name: name.to_owned(), layers, rules, filled_capped_vias, source: source_key(entry, sources, &what)? })
}

fn stackup(name: &str, value: &Value, sources: &IndexMap<String, Source>, origin: &str) -> Loaded<NamedStackup> {
    let what = format!("stackup {}", repr(name));
    if name.is_empty() || name.contains('/') || name.trim() != name {
        return Err(format!("{what} needs a name without '/' or outer spaces"));
    }
    let entry = object(value, &what)?;
    known_keys(entry, &["layers", "thickness", "source"], &what)?;
    let rows = entry.get("layers").and_then(Value::as_array).ok_or_else(|| format!("{what} requires a layers list"))?;
    let location = Location { filename: Arc::from(origin), offset: 0, line: 1, column: 1 };
    let mut layers = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let what = format!("{what} layer {}", index + 1);
        let row = object(row, &what)?;
        let kind = match (row.contains_key("copper"), row.contains_key("dielectric")) {
            (true, false) => "copper",
            (false, true) => "dielectric",
            _ => return Err(format!("{what} must name either copper or dielectric")),
        };
        let mut parameters = Attributes::new();
        for (key, value) in row {
            let scalar = match (key.as_str(), value) {
                (key, _) if key == kind => continue,
                ("thickness", value) => quantity(value, &format!("{what} thickness"))?,
                (_, Value::Str(text)) => Scalar::Str(text.clone()),
                (_, Value::Int(number)) => Scalar::Int(number.clone()),
                (_, Value::Float(number)) => Scalar::Float(*number),
                _ => return Err(format!("{what} {key} must be a string or a number")),
            };
            parameters.insert(key.clone(), scalar);
        }
        layers.push(StackupLayerDecl {
            location: location.clone(),
            kind: kind.to_owned(),
            name: required_text(row, kind, &what)?,
            parameters,
        });
    }
    // The same checks a `stackup` block in a board file gets.
    let lowered = lower_stackup(&StackupDecl { location, layers, preset: None })
        .map_err(|failure| format!("{what}: {}", failure.message))?;
    Ok(NamedStackup {
        name: name.to_owned(),
        layers: lowered.layers,
        nominal_thickness_nm: entry
            .get("thickness")
            .map(|value| length(value, &format!("{what} thickness")))
            .transpose()?,
        source: source_key(entry, sources, &what)?,
    })
}

/// The fabricator a file's `text` describes. `origin` names the file in
/// messages; `expected_name`, when given, is the name the file must declare.
pub fn parse_fab(text: &str, origin: &str, expected_name: Option<&str>) -> Loaded<Fab> {
    let document = copper_json::parse(text).map_err(|failure| failure.python_message(text))?;
    let root = object(&document, "a fab file")?;
    known_keys(root, &["schema", "name", "title", "sources", "processes", "stackups"], "a fab file")?;
    if root.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(format!("schema must be {}", repr(SCHEMA)));
    }
    let name = required_text(root, "name", "a fab file")?;
    if !plain_name(&name) || name == GENERIC {
        return Err(format!(
            "name {} must use lowercase letters, digits and hyphens, and not be 'generic'",
            repr(&name)
        ));
    }
    if expected_name.is_some_and(|expected| expected != name) {
        return Err(format!("name {} must match the file name", repr(&name)));
    }
    let sources = sources(root.get("sources"))?;
    let mut processes = IndexMap::new();
    if let Some(value) = root.get("processes") {
        for (process_name, value) in object(value, "processes")? {
            processes.insert(process_name.clone(), process(process_name, value, &sources)?);
        }
    }
    let mut stackups = IndexMap::new();
    if let Some(value) = root.get("stackups") {
        for (stackup_name, value) in object(value, "stackups")? {
            stackups.insert(stackup_name.clone(), stackup(stackup_name, value, &sources, origin)?);
        }
    }
    Ok(Fab { title: text_or(root, "title", &name)?, name, origin: origin.to_owned(), sources, processes, stackups })
}

fn text_or(object: &Object, key: &str, fallback: &str) -> Loaded<String> {
    Ok(text(object, key, "a fab file")?.unwrap_or_else(|| fallback.to_owned()))
}

struct Registry {
    fabs: IndexMap<String, Arc<Fab>>,
    /// Project directories already read.
    projects: Vec<PathBuf>,
    /// One line for each project file that could not be used.
    errors: Vec<String>,
}

fn registry() -> &'static RwLock<Registry> {
    static REGISTRY: OnceLock<RwLock<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let fabs = BUILT_IN
            .iter()
            .map(|(name, text)| {
                let fab = parse_fab(text, &format!("built-in fabs/{name}.json"), Some(name))
                    .unwrap_or_else(|reason| panic!("built-in fab file {name}.json: {reason}"));
                ((*name).to_owned(), Arc::new(fab))
            })
            .collect();
        RwLock::new(Registry { fabs, projects: Vec::new(), errors: Vec::new() })
    })
}

/// Read the fab files of the project in `directory` (`fabs/*.json`), once.
/// A file replaces a fabricator of the same name; a file that cannot be
/// used is reported by [`project_errors`].
pub fn load_project(directory: &Path) {
    let directory = crate::paths::resolve(directory);
    if registry().read().expect("fab registry").projects.contains(&directory) {
        return;
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory.join("fabs"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut loaded = Vec::new();
    let mut errors = Vec::new();
    for path in files {
        let shown = crate::paths::display(&path);
        let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
        match std::fs::read_to_string(&path).map_err(|failure| failure.to_string()) {
            Ok(text) => match parse_fab(&text, &shown, Some(&stem)) {
                Ok(fab) => loaded.push(fab),
                Err(reason) => errors.push(format!("{shown}: {reason}")),
            },
            Err(reason) => errors.push(format!("{shown}: {reason}")),
        }
    }
    let mut registry = registry().write().expect("fab registry");
    if registry.projects.contains(&directory) {
        return;
    }
    registry.projects.push(directory);
    for fab in loaded {
        registry.fabs.insert(fab.name.clone(), Arc::new(fab));
    }
    registry.errors.extend(errors);
}

/// [`load_project`] for the directory of the source file `filename`, when
/// that is an absolute path.
pub fn load_project_of(filename: &str) {
    let path = Path::new(filename);
    if path.is_absolute()
        && let Some(directory) = path.parent()
    {
        load_project(directory);
    }
}

/// The project fab files that could not be used, one line each.
pub fn project_errors() -> Vec<String> {
    registry().read().expect("fab registry").errors.clone()
}

/// Every fabricator known: the built-in ones and the loaded projects'.
pub fn fabs() -> Vec<Arc<Fab>> {
    registry().read().expect("fab registry").fabs.values().cloned().collect()
}

/// Every fabrication profile name: `generic`, then `<fab>-<process>`.
pub fn profiles() -> Vec<String> {
    let mut names = vec![GENERIC.to_owned()];
    for fab in fabs() {
        for process in fab.processes.keys() {
            let name = format!("{}-{process}", fab.name);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The profile `name`; `None` for `generic` and for unknown names.
pub fn profile(name: &str) -> Option<Profile> {
    fabs().into_iter().find_map(|fab| {
        let process = name.strip_prefix(fab.name.as_str())?.strip_prefix('-')?;
        fab.processes.contains_key(process).then(|| Profile {
            name: name.to_owned(),
            process: process.to_owned(),
            fab: fab.clone(),
        })
    })
}

/// Whether `name` is `generic` or a known profile.
pub fn is_profile(name: &str) -> bool {
    name == GENERIC || profile(name).is_some()
}

/// The stack-up `reference` (`<fab>/<name>`) names, or why there is none.
pub fn named_stackup(reference: &str) -> Loaded<NamedStackup> {
    let Some((fab_name, name)) = reference.split_once('/') else {
        return Err(format!(
            "stackup {} must be written \"<fab>/<name>\", such as \"jlcpcb/JLC06161H-3313\"",
            repr(reference)
        ));
    };
    let known = fabs();
    let Some(fab) = known.iter().find(|fab| fab.name == fab_name) else {
        let names: Vec<&str> = known.iter().map(|fab| fab.name.as_str()).collect();
        return Err(format!("unknown fabricator {}; expected one of {}", repr(fab_name), names.join(", ")));
    };
    fab.stackups.get(name).cloned().ok_or_else(|| {
        let names: Vec<&str> = fab.stackups.keys().map(String::as_str).collect();
        let hint = crate::close_match(name, &names).map(|close| format!(" (did you mean {}?)", repr(&close)));
        format!(
            "{} has no stackup {}{}; it has {}",
            fab.title,
            repr(name),
            hint.unwrap_or_default(),
            if names.is_empty() { "none".to_owned() } else { names.join(", ") }
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_profiles_keep_their_names_and_rules() {
        let names = profiles();
        assert_eq!(&names[..4], ["generic", "jlcpcb-four-layer", "jlcpcb-six-layer", "jlcpcb-eight-layer"]);
        for (name, layers) in [("jlcpcb-four-layer", 4), ("jlcpcb-six-layer", 6), ("jlcpcb-eight-layer", 8)] {
            let profile = profile(name).expect(name);
            let process = profile.process();
            assert_eq!(process.layers, layers);
            // The values the compiler's hardcoded JLCPCB profiles had.
            let rules: Vec<(&str, i64)> = process.rules.iter().map(|(rule, value)| (rule.as_str(), *value)).collect();
            assert_eq!(
                rules,
                [
                    ("minimum_clearance_nm", 90_000),
                    ("minimum_track_width_nm", 90_000),
                    ("default_track_width_nm", 200_000),
                    ("minimum_via_size_nm", 450_000),
                    ("minimum_via_drill_nm", 200_000),
                ]
            );
        }
        assert!(!profile("jlcpcb-four-layer").unwrap().includes_filled_capped_vias());
        assert!(profile("jlcpcb-six-layer").unwrap().includes_filled_capped_vias());
        assert!(profile("generic").is_none() && is_profile("generic"));
        assert!(!is_profile("jlcpcb") && !is_profile("jlcpcb-two-layer"));
    }

    #[test]
    fn every_built_in_stackup_has_a_source_and_a_plausible_thickness() {
        for fab in fabs().iter().filter(|fab| fab.origin.starts_with("built-in")) {
            assert!(!fab.stackups.is_empty());
            for stackup in fab.stackups.values() {
                let source = &fab.sources[stackup.source.as_ref().expect("a source")];
                assert!(source.url.starts_with("https://") && source.read.is_some(), "{}", stackup.name);
                let total: i64 = stackup.layers.iter().map(|layer| layer.thickness_nm).sum();
                let nominal = stackup.nominal_thickness_nm.expect("a nominal thickness");
                assert!((total - nominal).abs() * 10 <= nominal, "{}: {total} nm of {nominal} nm", stackup.name);
            }
        }
        let six = named_stackup("jlcpcb/JLC06161H-3313").unwrap();
        assert_eq!(six.copper_layers(), 6);
        assert_eq!(six.layers[1].thickness_nm, 99_400);
        assert_eq!(named_stackup("jlcpcb/JLC08161H-2116").unwrap().copper_layers(), 8);
    }

    #[test]
    fn unknown_stackups_name_what_exists() {
        assert!(named_stackup("JLC06161H-3313").unwrap_err().contains("\"<fab>/<name>\""));
        assert!(named_stackup("acme/x").unwrap_err().contains("unknown fabricator 'acme'"));
        let missing = named_stackup("jlcpcb/JLC06161H-3314").unwrap_err();
        assert!(missing.contains("did you mean 'JLC06161H-3313'?"), "{missing}");
    }

    #[test]
    fn a_fab_file_is_checked() {
        let fab = |body: &str| parse_fab(&format!("{{\"schema\":\"{SCHEMA}\",{body}}}"), "acme.json", Some("acme"));
        let ok = fab(r#""name":"acme","processes":{"two-layer":{"layers":2,"rules":{"default_via_size":"0.6mm"}}},
               "stackups":{"std":{"layers":[{"copper":"F.Cu","thickness":"35um"},
               {"dielectric":"CORE","thickness":"1.5mm","er":4.5},{"copper":"B.Cu","thickness":"35um"}]}}"#)
        .unwrap();
        assert_eq!(ok.title, "acme");
        assert_eq!(ok.processes["two-layer"].rules["default_via_size_nm"], 600_000);
        assert_eq!(ok.stackups["std"].layers[1].thickness_nm, 1_500_000);
        for (body, expected) in [
            (r#""name":"other""#, "must match the file name"),
            (r#""name":"generic""#, "not be 'generic'"),
            (r#""name":"acme","extra":1"#, "unknown key 'extra'"),
            (r#""name":"acme","processes":{"p":{"layers":3}}"#, "even count from 2 to"),
            (r#""name":"acme","processes":{"p":{"layers":2,"rules":{"via":"1mm"}}}"#, "unknown rule 'via'"),
            (r#""name":"acme","processes":{"p":{"layers":2,"rules":{"default_via_size":0.6}}}"#, "must be a length"),
            (r#""name":"acme","processes":{"p":{"layers":2,"source":"web"}}"#, "is not in sources"),
            (
                r#""name":"acme","stackups":{"s":{"layers":[{"copper":"F.Cu","thickness":"35um"}]}}"#,
                "stackup copper layers must be F.Cu",
            ),
        ] {
            let failure = fab(body).unwrap_err();
            assert!(failure.contains(expected), "{body}: {failure}");
        }
        let schema = parse_fab(r#"{"schema":"x","name":"acme"}"#, "acme.json", None).unwrap_err();
        assert!(schema.contains("schema must be"), "{schema}");
    }

    #[test]
    fn a_project_file_adds_a_fabricator_and_a_bad_one_is_reported() {
        let directory = std::env::temp_dir().join(format!("copper-fab-project-{}", std::process::id()));
        std::fs::create_dir_all(directory.join("fabs")).unwrap();
        std::fs::write(
            directory.join("fabs/testfab.json"),
            format!(r#"{{"schema":"{SCHEMA}","name":"testfab","processes":{{"ten-layer":{{"layers":10}}}}}}"#),
        )
        .unwrap();
        std::fs::write(directory.join("fabs/brokenfab.json"), "{").unwrap();
        load_project_of(&crate::paths::display(&directory.join("board.copper")));
        assert_eq!(profile("testfab-ten-layer").expect("the project profile").process().layers, 10);
        assert!(profiles().contains(&"testfab-ten-layer".to_owned()));
        assert!(project_errors().iter().any(|line| line.contains("brokenfab.json")));
        std::fs::remove_dir_all(&directory).ok();
    }
}
