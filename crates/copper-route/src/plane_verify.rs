//! Native filled-plane verification records (`pcbir.plane_verify`).
//!
//! The data types of a `kicad-cli` verification, as the routing report and the
//! filled-copper feedback read them, running `kicad-cli` itself
//! (`verify_filled_planes`) and the native dangling-copper cleanups
//! (`remove_native_dangling_tracks`, `remove_native_dangling_copper`).
//!
//! In place of a `kicad-cli` path, [`NATIVE_CHECKER`] selects CopperScript's
//! own filler and DRC (`copper-cam`): the export is refilled and checked
//! without KiCad, and the report is written in KiCad's JSON shape, so the
//! evidence, its UUID bindings and the repairs read the same either way.

use copper_json::{Dumps, Object, Value};
use copper_pcb::board::PhysicalBoard;
use copper_pcb::board::{DecouplingLink, PadReference};

/// `NativeCopperItem`: exact export UUID binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeCopperItem {
    pub uuid: String,
    pub kind: String,
    pub net: Option<String>,
    pub component: Option<String>,
    pub pad: Option<String>,
    pub layers: Vec<String>,
    pub positions_nm: Vec<(i64, i64)>,
    pub region: Option<String>,
    pub index: Option<i64>,
}

/// `NativeFinding`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeFinding {
    pub category: String,
    pub kind: String,
    pub description: String,
    pub items: Vec<NativeCopperItem>,
}

/// `NativeFilledRegion`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeFilledRegion {
    pub zone_uuid: String,
    pub fragment_digest: String,
    pub net: String,
    pub layer: String,
    pub vertices_nm: Vec<(i64, i64)>,
}

/// `decoupling_fill.DecouplingFillAssessment`.
#[derive(Clone, Debug, PartialEq)]
pub struct DecouplingFillAssessment {
    pub link: DecouplingLink,
    pub status: String,
    pub supply_connected: Option<bool>,
    pub return_connected: Option<bool>,
    pub return_targets: Vec<PadReference>,
    pub reason: String,
    pub qualification: String,
}

pub const DECOUPLING_FILL_QUALIFICATION: &str = "Physical copper continuity observation only. Local supply/return \
path, loop impedance, component internals and high-frequency performance unqualified.";

/// `PlaneVerification`: one native verification of an exact export.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaneVerification {
    pub passed: bool,
    pub board_digest: String,
    pub export_digest: String,
    pub filled_board_digest: String,
    pub report_digest: String,
    pub kicad_version: String,
    pub unconnected_count: i64,
    pub island_count: i64,
    pub other_violation_count: i64,
    pub findings: Vec<String>,
    pub dangling_track_uuids: Vec<String>,
    /// `track_dangling` findings excluded from the verdict: a feed-net segment
    /// of a synthesized antenna ending inside its region is the radiator's
    /// open end, which KiCad cannot know is deliberate.
    pub expected_antenna_open_ends: Vec<String>,
    /// The same open ends as `(x_mm, y_mm, net, layer)` at the reported
    /// dangling end, which `copper drc --expected-open-ends` reads from the
    /// route report to excuse exactly these findings on the filled board.
    pub expected_open_ends: Vec<(String, String, String, String)>,
    pub native_findings: Vec<NativeFinding>,
    pub artifact_directory: Option<String>,
    pub filled_regions: Vec<NativeFilledRegion>,
    pub decoupling_assessments: Vec<DecouplingFillAssessment>,
}

fn pairs(items: &[(i64, i64)]) -> Value {
    Value::Array(items.iter().map(|(x, y)| Value::Array(vec![Value::from(*x), Value::from(*y)])).collect())
}

fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|item| Value::from(item.as_str())).collect())
}

fn optional_text(value: Option<&String>) -> Value {
    value.map_or(Value::Null, |text| Value::from(text.as_str()))
}

fn pad_reference_document(pad: &PadReference) -> Value {
    let mut document = Object::new();
    document.insert("component".to_owned(), Value::from(pad.component.as_str()));
    document.insert("pad".to_owned(), Value::from(pad.pad.as_str()));
    Value::Object(document)
}

impl NativeCopperItem {
    /// `dataclasses.asdict`.
    pub fn document(&self) -> Value {
        let mut document = Object::new();
        document.insert("uuid".to_owned(), Value::from(self.uuid.as_str()));
        document.insert("kind".to_owned(), Value::from(self.kind.as_str()));
        document.insert("net".to_owned(), optional_text(self.net.as_ref()));
        document.insert("component".to_owned(), optional_text(self.component.as_ref()));
        document.insert("pad".to_owned(), optional_text(self.pad.as_ref()));
        document.insert("layers".to_owned(), strings(&self.layers));
        document.insert("positions_nm".to_owned(), pairs(&self.positions_nm));
        document.insert("region".to_owned(), optional_text(self.region.as_ref()));
        document.insert("index".to_owned(), self.index.map_or(Value::Null, Value::from));
        Value::Object(document)
    }
}

impl PlaneVerification {
    /// `matches(board)`: the evidence is about this exact board and export.
    pub fn matches(&self, board: &PhysicalBoard) -> copper_pcb::Result<bool> {
        if self.board_digest != copper_drc::digest::physical_board_digest(board) {
            return Ok(false);
        }
        let manifest = copper_pcb::kicad_pcb::generate(board)?;
        Ok(self.export_digest == kicad_export_digest(&manifest))
    }

    /// `zone_connectivity_verified(board)`.
    pub fn zone_connectivity_verified(&self, board: &PhysicalBoard) -> copper_pcb::Result<bool> {
        let library = |item: &String| {
            let kind = item.split_once(':').map_or(item.as_str(), |(kind, _)| kind);
            kind == "lib_footprint_issues" || kind == "lib_footprint_mismatch"
        };
        Ok(self.unconnected_count == 0
            && self.island_count == 0
            && self.other_violation_count == self.findings.len() as i64
            && self.findings.iter().all(library)
            && self.matches(board)?)
    }

    /// The `to_json` document.
    pub fn document(&self) -> Value {
        let mut document = Object::new();
        document.insert("schema".to_owned(), Value::from("copperscript-plane-verification/v0.1"));
        document.insert("passed".to_owned(), Value::from(self.passed));
        document.insert("board_digest".to_owned(), Value::from(self.board_digest.as_str()));
        document.insert("export_digest".to_owned(), Value::from(self.export_digest.as_str()));
        document.insert("filled_board_digest".to_owned(), Value::from(self.filled_board_digest.as_str()));
        document.insert("report_digest".to_owned(), Value::from(self.report_digest.as_str()));
        document.insert("kicad_version".to_owned(), Value::from(self.kicad_version.as_str()));
        document.insert("unconnected_count".to_owned(), Value::from(self.unconnected_count));
        document.insert("island_count".to_owned(), Value::from(self.island_count));
        document.insert("other_violation_count".to_owned(), Value::from(self.other_violation_count));
        document.insert("findings".to_owned(), strings(&self.findings));
        document.insert("dangling_track_uuids".to_owned(), strings(&self.dangling_track_uuids));
        document.insert("expected_antenna_open_ends".to_owned(), strings(&self.expected_antenna_open_ends));
        let open_ends = self
            .expected_open_ends
            .iter()
            .map(|(x, y, net, layer)| {
                let mut end = Object::new();
                end.insert("at_mm".to_owned(), Value::Array(vec![Value::from(x.as_str()), Value::from(y.as_str())]));
                end.insert("net".to_owned(), Value::from(net.as_str()));
                end.insert("layer".to_owned(), Value::from(layer.as_str()));
                Value::Object(end)
            })
            .collect();
        document.insert("expected_open_ends".to_owned(), Value::Array(open_ends));
        let native_findings = self
            .native_findings
            .iter()
            .map(|finding| {
                let mut item = Object::new();
                item.insert("category".to_owned(), Value::from(finding.category.as_str()));
                item.insert("type".to_owned(), Value::from(finding.kind.as_str()));
                item.insert("description".to_owned(), Value::from(finding.description.as_str()));
                item.insert(
                    "items".to_owned(),
                    Value::Array(finding.items.iter().map(NativeCopperItem::document).collect()),
                );
                Value::Object(item)
            })
            .collect();
        document.insert("native_findings".to_owned(), Value::Array(native_findings));
        document.insert("artifact_directory".to_owned(), optional_text(self.artifact_directory.as_ref()));
        let regions = self
            .filled_regions
            .iter()
            .map(|region| {
                let mut item = Object::new();
                item.insert("zone_uuid".to_owned(), Value::from(region.zone_uuid.as_str()));
                item.insert("fragment_digest".to_owned(), Value::from(region.fragment_digest.as_str()));
                item.insert("net".to_owned(), Value::from(region.net.as_str()));
                item.insert("layer".to_owned(), Value::from(region.layer.as_str()));
                item.insert("vertices_nm".to_owned(), pairs(&region.vertices_nm));
                Value::Object(item)
            })
            .collect();
        document.insert("filled_regions".to_owned(), Value::Array(regions));
        let assessments = self
            .decoupling_assessments
            .iter()
            .map(|assessment| {
                let mut link = Object::new();
                link.insert("capacitor".to_owned(), pad_reference_document(&assessment.link.capacitor));
                link.insert("target".to_owned(), pad_reference_document(&assessment.link.target));
                link.insert("return_pad".to_owned(), pad_reference_document(&assessment.link.return_pad));
                link.insert("net".to_owned(), Value::from(assessment.link.net.as_str()));
                link.insert("return_net".to_owned(), Value::from(assessment.link.return_net.as_str()));
                let mut item = Object::new();
                item.insert("link".to_owned(), Value::Object(link));
                item.insert("status".to_owned(), Value::from(assessment.status.as_str()));
                item.insert(
                    "supply_connected".to_owned(),
                    assessment.supply_connected.map_or(Value::Null, Value::from),
                );
                item.insert(
                    "return_connected".to_owned(),
                    assessment.return_connected.map_or(Value::Null, Value::from),
                );
                item.insert(
                    "return_targets".to_owned(),
                    Value::Array(assessment.return_targets.iter().map(pad_reference_document).collect()),
                );
                item.insert("reason".to_owned(), Value::from(assessment.reason.as_str()));
                item.insert("qualification".to_owned(), Value::from(assessment.qualification.as_str()));
                Value::Object(item)
            })
            .collect();
        document.insert("decoupling_assessments".to_owned(), Value::Array(assessments));
        Value::Object(document)
    }

    /// `to_json()`.
    pub fn to_json(&self) -> String {
        Dumps::new().indent(2).sort_keys(true).dumps(&self.document()) + "\n"
    }
}

/// `kicad_project.kicad_export_digest(manifest)`: binds verification to every exported asset.
pub fn kicad_export_digest(manifest: &copper_pcb::kicad_pcb::Manifest) -> String {
    use sha2::{Digest, Sha256};
    let hex = |bytes: &[u8]| -> String { Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect() };
    let document = Value::Array(
        manifest
            .artifacts
            .iter()
            .map(|item| Value::Array(vec![Value::from(item.name.as_str()), Value::from(hex(item.content.as_bytes()))]))
            .collect(),
    );
    hex(Dumps::new().separators(",", ":").dumps(&document).as_bytes())
}

// ---------------------------------------------------------------------------
// Running kicad-cli (`native_object_map`, `verify_filled_planes`)

use std::path::{Path, PathBuf};

use indexmap::{IndexMap, IndexSet};

/// An exception `verify_filled_planes` raises, as Python's `str(exc)`:
/// `RuntimeError`, `OSError` (a missing tool is `FileNotFoundError`), or a
/// pipeline error.
#[derive(Debug)]
pub enum NativeError {
    Runtime(String),
    Os { missing: bool, message: String },
    Pcb(copper_pcb::Error),
}

impl std::fmt::Display for NativeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NativeError::Runtime(message) | NativeError::Os { message, .. } => formatter.write_str(message),
            NativeError::Pcb(error) => write!(formatter, "{error}"),
        }
    }
}

impl From<copper_pcb::Error> for NativeError {
    fn from(error: copper_pcb::Error) -> Self {
        NativeError::Pcb(error)
    }
}

/// The checker argument (`--verify-plane-fill native`) that selects
/// CopperScript's own refill and DRC instead of a `kicad-cli` executable.
pub const NATIVE_CHECKER: &str = "native";

/// Whether `checker` names CopperScript's own refill and DRC.
pub fn is_native_checker(checker: &Path) -> bool {
    checker.as_os_str() == NATIVE_CHECKER
}

/// Refill the written board at `pcb_path` natively (when it has zones), save
/// it, check it, and write the report to `report_path` in KiCad's JSON
/// shape: findings with `type`, `description` and `items` carrying UUIDs.
fn native_refill_and_check(pcb_path: &Path, report_path: &Path, refill: bool) -> Result<(), NativeError> {
    let read = |path: &Path| -> Result<String, NativeError> {
        let bytes =
            std::fs::read(path).map_err(|failure| os_error(&failure, Some(&copper_lang::paths::display(path))))?;
        let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).into_owned();
        Ok(text.replace("\r\n", "\n"))
    };
    let failed = |failure: String| NativeError::Runtime(format!("native refill/DRC failed: {failure}"));
    let shown = copper_lang::paths::display(pcb_path);
    let text = read(pcb_path)?;
    let project = read(&pcb_path.with_extension("kicad_pro"))?;
    let custom_path = pcb_path.with_extension("kicad_dru");
    let custom = if custom_path.is_file() { Some(read(&custom_path)?) } else { None };
    let rules = copper_cam::rules::Rules::load(&project, custom.as_deref()).map_err(failed)?;
    let mut board = copper_cam::board::parse_board(&text, &shown).map_err(failed)?;
    if refill {
        let fills = copper_cam::fill::fill_zones(&board, &rules).map_err(failed)?;
        let filled = copper_cam::pcb_write::write_fills(&text, &board, &fills).map_err(failed)?;
        std::fs::write(pcb_path, filled.as_bytes()).map_err(|failure| os_error(&failure, Some(&shown)))?;
        board = copper_cam::board::parse_board(&filled, &shown).map_err(failed)?;
    }
    let report = copper_cam::drc::check(&board, &rules).map_err(failed)?;
    let entries = |list: &[copper_cam::drc::Violation]| {
        Value::Array(
            list.iter()
                .map(|violation| {
                    let mut entry = Object::new();
                    entry.insert("type".to_owned(), Value::from(violation.kind));
                    entry.insert("severity".to_owned(), Value::from("error"));
                    entry.insert("description".to_owned(), Value::from(violation.description.as_str()));
                    let items = violation
                        .uuids
                        .iter()
                        .map(|uuid| {
                            let mut item = Object::new();
                            item.insert("uuid".to_owned(), Value::from(uuid.as_str()));
                            Value::Object(item)
                        })
                        .collect();
                    entry.insert("items".to_owned(), Value::Array(items));
                    Value::Object(entry)
                })
                .collect(),
        )
    };
    let mut document = Object::new();
    document.insert("source".to_owned(), Value::from(shown.as_str()));
    document.insert("violations".to_owned(), entries(&report.violations));
    document.insert("unconnected_items".to_owned(), entries(&report.unconnected));
    document.insert("not_checked".to_owned(), strings(&report.not_checked));
    let json = Dumps::new().indent(2).dumps(&Value::Object(document)) + "\n";
    std::fs::write(report_path, json.as_bytes())
        .map_err(|failure| os_error(&failure, Some(&copper_lang::paths::display(report_path))))
}

fn runtime<T>(message: impl Into<String>) -> Result<T, NativeError> {
    Err(NativeError::Runtime(message.into()))
}

fn os_error(error: &std::io::Error, filename: Option<&str>) -> NativeError {
    NativeError::Os {
        missing: error.kind() == std::io::ErrorKind::NotFound,
        message: copper_json::oserror::python_os_error(error, filename, copper_json::oserror::Call::Os),
    }
}

/// `_stable_uuid`-bound native objects of the export of `board`.
pub fn native_object_map(board: &PhysicalBoard) -> copper_pcb::Result<IndexMap<String, NativeCopperItem>> {
    use copper_physical::footprint::PadKind;
    use copper_physical::{BoardSide, CopperLayer};
    let mut assigned: IndexMap<(&str, &str), &str> = IndexMap::new();
    for net in &board.nets {
        for pad in &net.pads {
            assigned.insert((pad.component.as_str(), pad.pad.as_str()), net.name.as_str());
        }
    }
    let mut objects = IndexMap::new();
    let mut add = |kind: &str, parts: &[&str], item: NativeCopperItem| {
        let mut all = vec![board.name.as_str(), kind];
        all.extend_from_slice(parts);
        let uuid = copper_pcb::kicad_pcb::stable_uuid(&all);
        objects.insert(uuid.clone(), NativeCopperItem { uuid, kind: kind.to_owned(), ..item });
    };
    let blank = || NativeCopperItem {
        uuid: String::new(),
        kind: String::new(),
        net: None,
        component: None,
        pad: None,
        layers: Vec::new(),
        positions_nm: Vec::new(),
        region: None,
        index: None,
    };
    let values = |layers: &[CopperLayer]| layers.iter().map(|l| l.value().to_owned()).collect::<Vec<_>>();
    for pose in &board.placements {
        for (index, pad) in board.footprints[&pose.footprint].pads.iter().enumerate() {
            let position = copper_pcb::transform::transformed_local_point(pose, pad.position);
            let layers = if pad.kind == PadKind::Smd {
                vec![if pose.side == BoardSide::Front { CopperLayer::Front } else { CopperLayer::Back }]
            } else {
                board.stackup.copper_layers.clone()
            };
            let number = index.to_string();
            add(
                "pad",
                &[&pose.reference, &number, &pad.number],
                NativeCopperItem {
                    net: assigned.get(&(pose.reference.as_str(), pad.number.as_str())).map(|n| (*n).to_owned()),
                    component: Some(pose.reference.clone()),
                    pad: Some(pad.number.clone()),
                    layers: values(&layers),
                    positions_nm: vec![(position.x_nm, position.y_nm)],
                    index: Some(index as i64),
                    ..blank()
                },
            );
        }
    }
    for (index, track) in board.tracks.iter().enumerate() {
        add(
            "segment",
            &[&index.to_string()],
            NativeCopperItem {
                net: Some(track.net.clone()),
                layers: vec![track.layer.value().to_owned()],
                index: Some(index as i64),
                positions_nm: vec![(track.start.x_nm, track.start.y_nm), (track.end.x_nm, track.end.y_nm)],
                ..blank()
            },
        );
    }
    // Arched corners (CS-174), named as the export names them.
    for (index, arc) in board.arcs.iter().enumerate() {
        add(
            "arc",
            &[&index.to_string()],
            NativeCopperItem {
                net: Some(arc.net.clone()),
                layers: vec![arc.layer.value().to_owned()],
                index: Some(index as i64),
                positions_nm: [arc.start, arc.mid, arc.end].iter().map(|p| (p.x_nm, p.y_nm)).collect(),
                ..blank()
            },
        );
    }
    let stack = &board.stackup.copper_layers;
    for (index, via) in board.vias.iter().enumerate() {
        let position = |layer| stack.iter().position(|l| *l == layer).expect("via layer");
        let (a, b) = (position(via.from_layer), position(via.to_layer));
        let (first, last) = (a.min(b), a.max(b));
        add(
            "via",
            &[&index.to_string()],
            NativeCopperItem {
                net: Some(via.net.clone()),
                index: Some(index as i64),
                layers: values(&stack[first..=last]),
                positions_nm: vec![(via.position.x_nm, via.position.y_nm)],
                ..blank()
            },
        );
    }
    for zone in &board.zones {
        for layer in &zone.layers {
            add(
                "zone",
                &[&zone.id, layer.value()],
                NativeCopperItem {
                    net: Some(zone.net.clone()),
                    layers: vec![layer.value().to_owned()],
                    region: Some(zone.id.clone()),
                    positions_nm: zone.outer.iter().map(|p| (p.x_nm, p.y_nm)).collect(),
                    ..blank()
                },
            );
        }
    }
    Ok(objects)
}

/// `_filled_regions`: the filled polygons of a native board, bound to source zones.
fn filled_regions(
    pcb_text: &str,
    objects: &IndexMap<String, NativeCopperItem>,
) -> Result<Vec<NativeFilledRegion>, NativeError> {
    use copper_physical::kicad_mod::{atom, children, first, parse_sexpr};
    use sha2::{Digest, Sha256};
    let malformed = || NativeError::Runtime("unsupported or malformed native filled polygons".to_owned());
    let root = parse_sexpr(pcb_text, "native filled board").map_err(|_| malformed())?;
    let mut regions = Vec::new();
    for zone in children(&root, "zone") {
        let uuid = first(zone, "uuid").and_then(|node| atom(node, 1)).map(str::to_owned);
        let binding = uuid.as_ref().and_then(|uuid| objects.get(uuid));
        for polygon in children(zone, "filled_polygon") {
            let Some(binding) = binding.filter(|b| b.kind == "zone" && b.net.is_some()) else {
                return runtime("native filled polygon has no exact source-zone UUID binding");
            };
            let layer = first(polygon, "layer").and_then(|node| atom(node, 1));
            if !layer.is_some_and(|layer| binding.layers.iter().any(|l| l == layer)) {
                return runtime("native filled polygon has an unexpected layer");
            }
            let layer = layer.expect("layer").to_owned();
            let Some(points) = first(polygon, "pts") else {
                return runtime("native filled polygon lacks vertices");
            };
            let mut vertices = Vec::new();
            for point in children(points, "xy") {
                let coordinate = |index| {
                    atom(point, index)
                        .ok_or_else(malformed)
                        .and_then(|text| copper_pcb::nm_from_mm_text(text).map_err(|_| malformed()))
                };
                vertices.push((coordinate(1)?, coordinate(2)?));
            }
            if vertices.len() < 3 {
                return runtime("native filled polygon has insufficient vertices");
            }
            let uuid = uuid.clone().expect("bound uuid");
            let listed: Vec<String> = vertices.iter().map(|(x, y)| format!("({x}, {y})")).collect();
            let text = format!(
                "({}, {}, ({}))",
                copper_json::python_str_repr(&uuid),
                copper_json::python_str_repr(&layer),
                listed.join(", ")
            );
            let digest: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            regions.push(NativeFilledRegion {
                zone_uuid: uuid,
                fragment_digest: digest,
                net: binding.net.clone().expect("zone net"),
                layer,
                vertices_nm: vertices,
            });
        }
    }
    Ok(regions)
}

struct Completed {
    code: i32,
    stdout: String,
    stderr: String,
}

/// `manufacturing._subprocess_runner`: `subprocess.run(text=True, capture_output=True)`.
fn run(command: &[String], cwd: &Path) -> Result<Completed, NativeError> {
    let output = std::process::Command::new(&command[0])
        .args(&command[1..])
        .current_dir(cwd)
        .output()
        .map_err(|failure| os_error(&failure, (!cfg!(windows)).then_some(command[0].as_str())))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n").replace('\r', "\n");
    #[cfg(unix)]
    let code = {
        use std::os::unix::process::ExitStatusExt;
        output.status.code().unwrap_or_else(|| -output.status.signal().unwrap_or(1))
    };
    #[cfg(not(unix))]
    let code = output.status.code().unwrap_or(1);
    Ok(Completed { code, stdout: text(&output.stdout), stderr: text(&output.stderr) })
}

fn strip(text: &str) -> &str {
    text.trim_matches(copper_json::python_isspace)
}

fn violation_type(item: &Value) -> Result<String, NativeError> {
    let Some(object) = item.as_object() else { return runtime("malformed KiCad DRC finding") };
    match object.get("type") {
        None => Ok("unknown".to_owned()),
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => {
            Err(NativeError::Pcb(copper_pcb::Error::NotImplemented("a non-string KiCad DRC finding type".to_owned())))
        }
    }
}

fn description(item: &Value) -> Result<String, NativeError> {
    match item.get("description") {
        None => Ok(String::new()),
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => Err(NativeError::Pcb(copper_pcb::Error::NotImplemented(
            "a non-string KiCad DRC finding description".to_owned(),
        ))),
    }
}

/// `verify_filled_planes`: refill a private KiCad board and require zero
/// DRC/connectivity findings. `artifact_directory` must not exist yet.
pub fn verify_filled_planes(
    board: &PhysicalBoard,
    kicad_cli: &Path,
    qualified_major: i64,
    artifact_directory: Option<&Path>,
) -> Result<PlaneVerification, NativeError> {
    use sha2::{Digest, Sha256};
    let hex = |bytes: &[u8]| -> String { Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect() };
    let (stage, _temporary): (PathBuf, Option<TemporaryDirectory>) = match artifact_directory {
        Some(directory) => {
            let resolved = copper_lang::paths::resolve(directory);
            if resolved.exists() {
                let failure = std::io::Error::from_raw_os_error(17);
                return Err(os_error(&failure, Some(&copper_lang::paths::display(&resolved))));
            }
            std::fs::create_dir_all(&resolved)
                .map_err(|failure| os_error(&failure, Some(&copper_lang::paths::display(&resolved))))?;
            (resolved, None)
        }
        None => {
            let temporary = TemporaryDirectory::new("copperscript-plane-")?;
            (temporary.path.clone(), Some(temporary))
        }
    };
    let cli = copper_lang::paths::display(kicad_cli);
    let native = is_native_checker(kicad_cli);
    let version = if native {
        concat!("copperscript ", env!("CARGO_PKG_VERSION")).to_owned()
    } else {
        let version_result = run(&[cli.clone(), "--version".to_owned()], &stage)?;
        if version_result.code != 0 {
            return runtime(format!("KiCad version query failed: {}", version_result.stderr));
        }
        let version = strip(&version_result.stdout).lines().next().unwrap_or("").to_owned();
        let major: Option<i64> = {
            let digits: String = version.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() { None } else { digits.parse().ok() }
        };
        if major != Some(qualified_major) {
            return runtime(format!(
                "KiCad {} is not the qualified major {qualified_major}",
                copper_json::python_str_repr(&version)
            ));
        }
        version
    };
    let manifest = copper_pcb::kicad_pcb::generate(board)?;
    if manifest.artifacts.len() < 2 {
        return runtime("KiCad backend omitted the same-stem project");
    }
    let pcb_path = stage.join(&manifest.artifacts[0].name);
    copper_pcb::project::write_kicad_project(&manifest, &pcb_path)
        .map_err(|message| NativeError::Pcb(copper_pcb::Error::Value(message)))?;
    if artifact_directory.is_some() {
        let original = stage.join("input");
        std::fs::create_dir(&original)
            .map_err(|failure| os_error(&failure, Some(&copper_lang::paths::display(&original))))?;
        copper_pcb::project::write_kicad_project(&manifest, &original.join(&manifest.artifacts[0].name))
            .map_err(|message| NativeError::Pcb(copper_pcb::Error::Value(message)))?;
    }
    let export_digest = kicad_export_digest(&manifest);
    let report_path = stage.join("drc.json");
    let mut command: Vec<String> = [
        cli.as_str(),
        "pcb",
        "drc",
        "--format",
        "json",
        "--severity-all",
        "--output",
        &copper_lang::paths::display(&report_path),
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    if !board.zones.is_empty() {
        command.extend(["--refill-zones".to_owned(), "--save-board".to_owned()]);
    }
    command.push(copper_lang::paths::display(&pcb_path));
    if native {
        native_refill_and_check(&pcb_path, &report_path, !board.zones.is_empty())?;
    } else {
        let result = run(&command, &stage)?;
        if result.code != 0 || !report_path.is_file() {
            let detail = [strip(&result.stderr), strip(&result.stdout)].into_iter().find(|t| !t.is_empty());
            return runtime(format!("KiCad refill/DRC failed: {}", detail.unwrap_or("no report")));
        }
    }
    let report_bytes = std::fs::read(&report_path)
        .map_err(|failure| os_error(&failure, Some(&copper_lang::paths::display(&report_path))))?;
    let Ok(text) = std::str::from_utf8(report_bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&report_bytes)) else {
        return runtime("KiCad produced an invalid JSON DRC report");
    };
    let Ok(report) = copper_json::parse(text) else { return runtime("KiCad produced an invalid JSON DRC report") };
    let Some(report) = report.as_object() else { return runtime("KiCad produced a non-object DRC report") };
    let (Some(Value::Array(violations)), Some(Value::Array(unconnected))) =
        (report.get("violations"), report.get("unconnected_items"))
    else {
        return runtime("KiCad DRC report lacks violations/unconnected_items");
    };
    let objects = native_object_map(board)?;
    // A synthesized antenna's radiator ends in the open on purpose; KiCad
    // reports that end as dangling. Exclude exactly those findings: a segment
    // whose free end is the synthesized tip, on the radiator's net and layer.
    let tips = antenna_tips(board);
    let mut expected_uuids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut expected_antenna_open_ends = Vec::new();
    let mut expected_open_ends = Vec::new();
    let mut islands = Vec::new();
    let mut others = Vec::new();
    for item in violations {
        if violation_type(item)? == "isolated_copper" {
            islands.push(item);
            continue;
        }
        if violation_type(item)? == "track_dangling"
            && let Some(Value::Array(entries)) = item.get("items")
            && let [entry] = entries.as_slice()
            && let Some(Value::Str(uuid)) = entry.as_object().and_then(|o| o.get("uuid"))
            && let Some(object) = objects.get(uuid)
            && let Some((antenna, (x, y))) = excused_tip(object, &objects, &tips)
        {
            expected_uuids.insert(uuid.clone());
            let mm = |nm: i64| format!("{}", nm as f64 / 1e6);
            expected_open_ends.push((mm(x), mm(y), antenna.net.clone(), antenna.layer.clone()));
            expected_antenna_open_ends.push(format!(
                "{}: {} (antenna {} open end)",
                "track_dangling",
                description(item)?,
                antenna.name
            ));
            continue;
        }
        others.push(item);
    }
    let mut findings = Vec::new();
    for item in unconnected.iter().chain(islands.iter().copied()).chain(others.iter().copied()) {
        findings.push(format!("{}: {}", violation_type(item)?, description(item)?));
    }
    let mut dangling: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for item in &others {
        if violation_type(item)? != "track_dangling" {
            continue;
        }
        if let Some(Value::Array(entries)) = item.get("items") {
            for entry in entries {
                if let Some(Value::Str(uuid)) = entry.as_object().and_then(|o| o.get("uuid")) {
                    dangling.insert(uuid.clone());
                }
            }
        } else if item.get("items").is_some() {
            return Err(NativeError::Pcb(copper_pcb::Error::NotImplemented(
                "non-list KiCad DRC finding items".to_owned(),
            )));
        }
    }
    let mut mapped = Vec::new();
    for (category, entries) in [("unconnected", unconnected), ("violation", violations)] {
        for item in entries {
            let raw = match item.get("items") {
                None => &[][..],
                Some(Value::Array(raw)) => &raw[..],
                Some(_) => return runtime("malformed KiCad DRC objects"),
            };
            let mut bindings = Vec::new();
            if let [entry] = raw
                && entry
                    .as_object()
                    .and_then(|o| o.get("uuid"))
                    .is_some_and(|u| matches!(u, Value::Str(uuid) if expected_uuids.contains(uuid)))
            {
                continue;
            }
            for entry in raw {
                let Some(Value::Str(uuid)) = entry.as_object().and_then(|o| o.get("uuid")) else {
                    return runtime("malformed KiCad DRC object UUID");
                };
                bindings.push(objects.get(uuid).cloned().unwrap_or_else(|| NativeCopperItem {
                    uuid: uuid.clone(),
                    kind: "unknown".to_owned(),
                    net: None,
                    component: None,
                    pad: None,
                    layers: Vec::new(),
                    positions_nm: Vec::new(),
                    region: None,
                    index: None,
                }));
            }
            mapped.push(NativeFinding {
                category: category.to_owned(),
                kind: violation_type(item)?,
                description: description(item)?,
                items: bindings,
            });
        }
    }
    let pcb_bytes = std::fs::read(&pcb_path)
        .map_err(|failure| os_error(&failure, Some(&copper_lang::paths::display(&pcb_path))))?;
    let filled = if board.zones.is_empty() {
        Vec::new()
    } else {
        let Ok(text) = std::str::from_utf8(&pcb_bytes) else {
            return runtime("unsupported or malformed native filled polygons");
        };
        filled_regions(text, &objects)?
    };
    let mut evidence = PlaneVerification {
        passed: findings.is_empty(),
        board_digest: copper_drc::digest::physical_board_digest(board),
        export_digest,
        filled_board_digest: hex(&pcb_bytes),
        report_digest: hex(&report_bytes),
        kicad_version: version,
        unconnected_count: unconnected.len() as i64,
        island_count: islands.len() as i64,
        other_violation_count: others.len() as i64,
        findings,
        dangling_track_uuids: dangling.into_iter().collect(),
        expected_antenna_open_ends,
        expected_open_ends,
        native_findings: mapped,
        artifact_directory: artifact_directory.map(|_| copper_lang::paths::display(&stage)),
        filled_regions: filled,
        decoupling_assessments: Vec::new(),
    };
    evidence.decoupling_assessments = crate::decoupling_fill::assess_decoupling_fill(board, &evidence)?;
    Ok(evidence)
}

/// A synthesized antenna's radiator tip: its feed net, the open end of its
/// recorded path, the radiator's copper layer and the antenna's name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AntennaTip {
    net: String,
    tip: (i64, i64),
    layer: String,
    name: String,
}

/// Every synthesized antenna's tip recorded on the board
/// (`metadata["antenna_synthesis"]`, the last point of `path_nm`). Pixel
/// antennas record no path and have no tip to excuse.
fn antenna_tips(board: &PhysicalBoard) -> Vec<AntennaTip> {
    let coordinate = |value: &Value| match value {
        Value::Int(n) => num_traits::ToPrimitive::to_i64(n),
        _ => None,
    };
    copper_pcb::antenna::recorded_syntheses(board)
        .into_iter()
        .filter_map(|record| {
            let last = record.get("path_nm")?.as_array()?.last()?.as_array()?;
            Some(AntennaTip {
                net: record.get("net")?.as_str()?.to_owned(),
                tip: (coordinate(last.first()?)?, coordinate(last.get(1)?)?),
                layer: copper_physical::CopperLayer::Front.value().to_owned(),
                name: record.get("name")?.as_str()?.to_owned(),
            })
        })
        .collect()
}

/// The antenna tip a dangling segment ends at, when that is all it is: a
/// segment on the radiator's net and layer whose free end (an endpoint no
/// other copper of the net touches) lies on the recorded tip, within a
/// micron. Any other dangling copper of the feed net stays a finding.
fn excused_tip<'a>(
    object: &NativeCopperItem,
    objects: &IndexMap<String, NativeCopperItem>,
    tips: &'a [AntennaTip],
) -> Option<(&'a AntennaTip, (i64, i64))> {
    if object.kind != "segment" {
        return None;
    }
    let shared = |point: &(i64, i64)| {
        objects
            .values()
            .any(|other| other.uuid != object.uuid && other.net == object.net && other.positions_nm.contains(point))
    };
    tips.iter().find_map(|tip| {
        if object.net.as_deref() != Some(tip.net.as_str()) || !object.layers.contains(&tip.layer) {
            return None;
        }
        object
            .positions_nm
            .iter()
            .find(|p| !shared(p) && (p.0 - tip.tip.0).abs() <= 1_000 && (p.1 - tip.tip.1).abs() <= 1_000)
            .map(|p| (tip, *p))
    })
}

/// `tempfile.TemporaryDirectory(prefix=...)`, removed on drop.
struct TemporaryDirectory {
    path: PathBuf,
}

impl TemporaryDirectory {
    fn new(prefix: &str) -> Result<Self, NativeError> {
        let base = std::env::temp_dir();
        for attempt in 0..100u32 {
            let nanos =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
            let path = base.join(format!("{prefix}{:x}{attempt}", nanos ^ std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(TemporaryDirectory { path }),
                Err(failure) if failure.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(failure) => return Err(os_error(&failure, Some(&copper_lang::paths::display(&path)))),
            }
        }
        runtime("cannot create a temporary directory")
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// `Counter(a) | Counter(b)`: the larger count of each object.
fn counter_union<T: Clone + Eq + std::hash::Hash>(
    first: &mut crate::dependency_reroute::Multiset<T>,
    second: &crate::dependency_reroute::Multiset<T>,
) {
    for (item, count) in second {
        let entry = first.entry(item.clone()).or_insert(0);
        *entry = (*entry).max(*count);
    }
}

/// The nets of exactly mapped native opens, or None (`opens` and
/// `filled_feedback._open_nets`).
pub fn mapped_open_nets(evidence: &PlaneVerification) -> Option<IndexSet<String>> {
    let entries: Vec<_> = evidence.native_findings.iter().filter(|f| f.category == "unconnected").collect();
    if entries.len() as i64 != evidence.unconnected_count
        || entries.iter().any(|finding| {
            finding.kind != "unconnected_items"
                || finding.items.is_empty()
                || finding.items.iter().any(|item| item.net.is_none() || item.kind == "unknown")
        })
    {
        return None;
    }
    Some(entries.iter().flat_map(|f| f.items.iter().filter_map(|item| item.net.clone())).collect())
}

/// `remove_native_dangling_copper`: clean exact disposable ordinary native
/// ends inside a repair transaction, each removal proven by a fresh refill
/// (`verifier`).
pub fn remove_native_dangling_copper(
    board: &PhysicalBoard,
    evidence: &PlaneVerification,
    protected_tracks: &crate::dependency_reroute::Multiset<copper_pcb::board::TrackSegment>,
    protected_vias: &crate::dependency_reroute::Multiset<copper_pcb::board::Via>,
    eligible_nets: &std::collections::BTreeSet<String>,
    verifier: &mut dyn FnMut(&PhysicalBoard) -> Result<PlaneVerification, NativeError>,
) -> Result<(PhysicalBoard, PlaneVerification), NativeError> {
    use crate::dependency_reroute::{multiset, subtract};
    let unchanged = || Ok((board.clone(), evidence.clone()));
    if !evidence.matches(board).map_err(NativeError::Pcb)? || evidence.island_count != 0 {
        return unchanged();
    }
    let findings: Vec<&NativeFinding> = evidence.native_findings.iter().filter(|f| f.category == "violation").collect();
    if findings.is_empty()
        || findings.len() > 64
        || findings.len() as i64 != evidence.other_violation_count
        || findings.iter().any(|f| f.kind != "track_dangling" && f.kind != "via_dangling")
    {
        return unchanged();
    }
    let mut blocked = copper_pcb::zones::distribution_zone_nets(board);
    blocked.extend(
        board
            .net_routing_rules
            .iter()
            .filter(|rule| rule.kind != copper_pcb::board::RouteKind::General)
            .map(|rule| rule.net.clone()),
    );
    let mut tracks = protected_tracks.clone();
    let mut vias = protected_vias.clone();
    let pad_vias = crate::pad_via_arrays::via_in_pad_array_vias(board, None).map_err(NativeError::Pcb)?;
    counter_union(&mut vias, &multiset(&pad_vias));
    let placements: indexmap::IndexMap<String, copper_pcb::board::Placement> =
        board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect();
    let (mut macro_tracks, mut macro_vias) =
        (crate::dependency_reroute::Multiset::new(), crate::dependency_reroute::Multiset::new());
    for hard in &board.hard_macros {
        if board.materialized_macros.contains(&hard.cluster) {
            let geometry =
                copper_pcb::hard_macros::resolved_macro_geometry(board, hard, &placements).map_err(NativeError::Pcb)?;
            for track in &geometry.tracks {
                *macro_tracks.entry(track.clone()).or_insert(0) += 1;
            }
            for via in &geometry.vias {
                *macro_vias.entry(via.clone()).or_insert(0) += 1;
            }
        }
    }
    counter_union(&mut tracks, &macro_tracks);
    counter_union(&mut vias, &macro_vias);
    let objects = native_object_map(board).map_err(NativeError::Pcb)?;
    let (mut segments, mut via_indices) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    let mut affected: IndexSet<String> = IndexSet::new();
    for finding in &findings {
        let kind = if finding.kind == "track_dangling" { "segment" } else { "via" };
        if finding.items.len() != 1 {
            return unchanged();
        }
        let item = &finding.items[0];
        let Some(index) = item.index else { return unchanged() };
        if objects.get(&item.uuid) != Some(item)
            || item.kind != kind
            || item.net.as_ref().is_none_or(|net| !eligible_nets.contains(net) || blocked.contains(net))
        {
            return unchanged();
        }
        if kind == "segment" {
            segments.insert(index)
        } else {
            via_indices.insert(index)
        };
        affected.insert(item.net.clone().expect("net"));
    }
    let removed_tracks = multiset(segments.iter().map(|&i| &board.tracks[i as usize]));
    let removed_vias = multiset(via_indices.iter().map(|&i| &board.vias[i as usize]));
    if !subtract(&removed_tracks, &subtract(&multiset(&board.tracks), &tracks)).is_empty()
        || !subtract(&removed_vias, &subtract(&multiset(&board.vias), &vias)).is_empty()
    {
        return unchanged();
    }
    let mut candidate = board.clone();
    candidate.tracks = board
        .tracks
        .iter()
        .enumerate()
        .filter(|(i, _)| !segments.contains(&(*i as i64)))
        .map(|(_, t)| t.clone())
        .collect();
    candidate.vias = board
        .vias
        .iter()
        .enumerate()
        .filter(|(i, _)| !via_indices.contains(&(*i as i64)))
        .map(|(_, v)| v.clone())
        .collect();
    for current in [board, &candidate] {
        let graph = copper_drc::connectivity::explicit_copper_connectivity(
            current,
            copper_drc::connectivity::Candidate { only_nets: Some(&affected), ..Default::default() },
        )
        .map_err(|error| NativeError::Pcb(copper_pcb::Error::Value(error.to_string())))?;
        if !board.nets.iter().filter(|net| affected.contains(&net.name)).all(|net| graph.net_connected(net)) {
            return unchanged();
        }
    }
    let Some(old_opens) = mapped_open_nets(evidence) else { return unchanged() };
    let checked = verifier(&candidate)?;
    let new_opens = mapped_open_nets(&checked);
    if checked.matches(&candidate).map_err(NativeError::Pcb)?
        && checked.island_count == 0
        && checked.other_violation_count == 0
        && new_opens.is_some_and(|new| new.is_subset(&old_opens))
        && checked.unconnected_count <= evidence.unconnected_count
    {
        return Ok((candidate, checked));
    }
    unchanged()
}

/// `remove_native_dangling_tracks`: trim native ordinary dead ends; via
/// removal needs explicit ownership guards. All rounds stay inside one
/// transaction: only a fresh geometry-bound improvement commits. The flag is whether
/// the cleaned board was accepted.
pub fn remove_native_dangling_tracks(
    board: &PhysicalBoard,
    evidence: &PlaneVerification,
    protected: &crate::dependency_reroute::Multiset<copper_pcb::board::TrackSegment>,
    protected_vias: Option<&crate::dependency_reroute::Multiset<copper_pcb::board::Via>>,
    kicad_cli: &Path,
    artifact_directory: Option<&Path>,
    diagnostics: &mut Vec<Value>,
) -> Result<(PhysicalBoard, PlaneVerification, bool), NativeError> {
    let result = cleanup_native_dead_ends(
        board,
        evidence,
        protected,
        protected_vias,
        None,
        kicad_cli,
        artifact_directory,
        diagnostics,
    )?;
    Ok((result.board, result.verification, result.changed))
}

/// Atomic final cleanup, with optional generated-prefix retirement authority.
/// Historical stage boards/witnesses are not rewritten into new certificates.
#[derive(Clone, Debug)]
pub struct NativeCleanupResult {
    pub board: PhysicalBoard,
    pub verification: PlaneVerification,
    pub changed: bool,
    pub retained_prefix: Option<crate::fixed_prefix::AdmittedFixedPrefix>,
    pub protected_tracks: crate::dependency_reroute::Multiset<copper_pcb::board::TrackSegment>,
    pub protected_vias: Option<crate::dependency_reroute::Multiset<copper_pcb::board::Via>>,
    pub dependency_renewal: Option<Value>,
}

/// Share the existing four-round bound between disposable cleanup and optional
/// retirement. Every rejected candidate rolls back all copper and ownership.
#[allow(clippy::too_many_arguments)]
pub fn cleanup_native_dead_ends(
    board: &PhysicalBoard,
    evidence: &PlaneVerification,
    protected: &crate::dependency_reroute::Multiset<copper_pcb::board::TrackSegment>,
    protected_vias: Option<&crate::dependency_reroute::Multiset<copper_pcb::board::Via>>,
    prefix: Option<&crate::fixed_prefix::AdmittedFixedPrefix>,
    kicad_cli: &Path,
    artifact_directory: Option<&Path>,
    diagnostics: &mut Vec<Value>,
) -> Result<NativeCleanupResult, NativeError> {
    use crate::dependency_reroute::{multiset, subtract};
    let mut current = NativeCleanupResult {
        board: board.clone(),
        verification: evidence.clone(),
        changed: false,
        retained_prefix: prefix.cloned(),
        protected_tracks: protected.clone(),
        protected_vias: protected_vias.cloned(),
        dependency_renewal: None,
    };
    // Supplying retirement authority never weakens the prefix's mandatory
    // protection, even if a caller omits those occurrences from its guards.
    if let Some(prefix) = prefix {
        for (track, count) in multiset(&prefix.board().tracks) {
            let guard = current.protected_tracks.entry(track).or_default();
            *guard = (*guard).max(count);
        }
        if let Some(guards) = &mut current.protected_vias {
            for (via, count) in multiset(&prefix.board().vias) {
                let guard = guards.entry(via).or_default();
                *guard = (*guard).max(count);
            }
        }
    }
    let mut excluded = std::collections::BTreeSet::new();
    let mut dependencies = None;
    // The unadopted trial of the previous round, and whether it retires prefix
    // copper (true) or only trims disposable copper (false).
    let mut tentative: Option<(NativeCleanupResult, bool)> = None;
    let mut tentative_rejections = std::collections::BTreeSet::new();
    for index in 0..4 {
        let trial = tentative.take();
        let retiring = trial.as_ref().is_some_and(|(_, retiring)| *retiring);
        let trimming = trial.is_some() && !retiring;
        let working = trial.as_ref().map_or(&current, |(trial, _)| trial);
        let disposable = if !retiring {
            crate::native_stub_cleanup::disposable_stub_candidate(
                &working.board,
                &working.verification,
                &working.protected_tracks,
                working.protected_vias.as_ref(),
                &excluded,
                diagnostics,
            )?
        } else {
            None
        };
        if trimming && disposable.is_none() {
            excluded.extend(tentative_rejections.iter().cloned());
            diagnostics
                .push(Value::Object(Object::from([("reason".into(), Value::from("rollback_unfinished_trim_chain"))])));
            continue;
        }
        let (candidate, fresh, mut nets) = if let Some(candidate) = disposable {
            (candidate, None, std::collections::BTreeSet::new())
        } else if let (Some(prefix), Some(vias)) = (&working.retained_prefix, &working.protected_vias) {
            let Some((candidate, fresh, nets)) = crate::native_stub_cleanup::ordinary_retirement_candidate(
                &working.board,
                &working.verification,
                &working.protected_tracks,
                vias,
                prefix,
                &excluded,
                diagnostics,
            )?
            else {
                if trial.is_some() {
                    excluded.extend(tentative_rejections.iter().cloned());
                    diagnostics.push(Value::Object(Object::from([(
                        "reason".into(),
                        Value::from("rollback_unfinished_retirement_chain"),
                    )])));
                    continue;
                }
                break;
            };
            (candidate, Some(fresh), nets)
        } else {
            break;
        };
        // A tentative via removal is never the new source of ownership or
        // dependency authority. Re-admit the complete delta from the incumbent.
        let fresh = if fresh.is_some() {
            match current
                .retained_prefix
                .as_ref()
                .expect("retirement authority")
                .readmit_ordinary_retirement(&current.board, &candidate)
            {
                Ok(prefix) => Some(prefix),
                Err(error) => {
                    diagnostics.push(Value::Object(Object::from([(
                        "reason".into(),
                        Value::from(format!("retirement_chain_readmission_rejected: {error}")),
                    )])));
                    excluded.extend(nets);
                    continue;
                }
            }
        } else {
            None
        };
        for (track, _) in subtract(&multiset(&current.board.tracks), &multiset(&candidate.tracks))
            .into_iter()
            .chain(subtract(&multiset(&candidate.tracks), &multiset(&current.board.tracks)))
        {
            nets.insert(track.net);
        }
        for (via, _) in subtract(&multiset(&current.board.vias), &multiset(&candidate.vias)) {
            nets.insert(via.net);
        }
        let renewed = if fresh.is_some() {
            if dependencies.is_none() {
                dependencies = Some(crate::decoupling_paths::retirement_dependencies(&current.board)?);
            }
            let changed = nets.iter().cloned().collect();
            let (renewed, rejected) = crate::decoupling_paths::renew_retirement_dependencies(
                &current.board,
                &candidate,
                dependencies.as_ref().expect("fresh snapshot"),
                &changed,
            )?;
            if renewed.is_none() {
                diagnostics.push(Value::Object(Object::from([
                    ("reason".into(), Value::from("retirement_dependency_revalidation_rejected")),
                    ("nets".into(), Value::Array(rejected.iter().map(|n| Value::from(n.as_str())).collect())),
                ])));
                if rejected.is_empty() {
                    break;
                }
                excluded.extend(rejected);
                continue;
            }
            renewed
        } else {
            None
        };
        let stage = artifact_directory.map(|d| d.join(format!("round-{:03}", index + 1)));
        let checked = verify_filled_planes(&candidate, kicad_cli, 10, stage.as_deref())?;
        let outcome = crate::filled_feedback::native_cleanup_trial_outcome(
            &current.board,
            &current.verification,
            &candidate,
            &checked,
        )?;
        diagnostics.push(Value::Object(Object::from([
            ("round".into(), Value::from((index + 1) as i64)),
            ("native_guard_outcome".into(), Value::from(outcome)),
            ("optional_prefix_trial".into(), Value::Bool(fresh.is_some())),
        ])));
        if outcome != "accepted" {
            if fresh.is_none() {
                // Trimming the end of a bent stub exposes the leg before it.
                // Follow such a chain without adopting it: the finished trim is
                // judged against the incumbent. Nets that do not finish, or
                // that fail for another reason, are left out of the last trial.
                let on_trial = |finding: &&NativeFinding| {
                    finding.items.iter().any(|item| item.net.as_ref().is_some_and(|net| nets.contains(net)))
                };
                let implicated: Vec<&NativeFinding> = checked.native_findings.iter().filter(on_trial).collect();
                let rejected: std::collections::BTreeSet<String> = implicated
                    .iter()
                    .flat_map(|finding| &finding.items)
                    .filter_map(|item| item.net.clone())
                    .filter(|net| nets.contains(net))
                    .collect();
                if rejected.is_empty() {
                    break;
                }
                let chain = index < 2
                    && outcome == "native_new_violations"
                    && checked.unconnected_count == 0
                    && checked.island_count == 0
                    && implicated
                        .iter()
                        .all(|finding| matches!(finding.kind.as_str(), "track_dangling" | "via_dangling"));
                diagnostics.push(Value::Object(Object::from([
                    (
                        "reason".into(),
                        Value::from(if chain {
                            "follow_exposed_legs_without_adoption"
                        } else {
                            "rollback_trimmed_nets"
                        }),
                    ),
                    ("nets".into(), Value::Array(rejected.iter().map(|n| Value::from(n.as_str())).collect())),
                ])));
                if chain {
                    let mut pending = current.clone();
                    pending.board = candidate;
                    pending.verification = checked;
                    tentative_rejections.extend(rejected);
                    tentative = Some((pending, false));
                } else {
                    excluded.extend(rejected);
                }
                continue;
            }
            // Roll back whole net groups implicated by the rejected native
            // result, including an exposed old launch leg. These names only
            // remove trial authority; they never authorize deletion.
            let rejected: std::collections::BTreeSet<_> = checked
                .native_findings
                .iter()
                .flat_map(|f| &f.items)
                .filter_map(|i| i.net.as_ref())
                .filter(|net| nets.contains(*net))
                .cloned()
                .collect();
            if rejected.is_empty() {
                break;
            }
            let findings: Vec<_> = checked
                .native_findings
                .iter()
                .filter(|finding| {
                    finding.items.iter().any(|item| item.net.as_ref().is_some_and(|net| nets.contains(net)))
                })
                .collect();
            diagnostics.push(Value::Object(Object::from([
                ("candidate_not_adopted".into(), Value::Bool(true)),
                ("candidate_board_digest".into(), Value::from(checked.board_digest.as_str())),
                (
                    "artifact_directory".into(),
                    checked.artifact_directory.as_ref().map_or(Value::Null, |path| Value::from(path.as_str())),
                ),
                (
                    "findings_on_trial_nets".into(),
                    Value::Array(
                        findings
                            .iter()
                            .take(16)
                            .map(|finding| {
                                Value::Object(Object::from([
                                    ("type".into(), Value::from(finding.kind.as_str())),
                                    ("category".into(), Value::from(finding.category.as_str())),
                                    (
                                        "items".into(),
                                        Value::Array(finding.items.iter().map(NativeCopperItem::document).collect()),
                                    ),
                                ]))
                            })
                            .collect(),
                    ),
                ),
                ("omitted_findings".into(), Value::from(findings.len().saturating_sub(16) as i64)),
            ])));
            if index < 3
                && checked.unconnected_count == 0
                && checked.island_count == 0
                && checked.matches(&candidate)?
                && checked.native_findings.iter().all(|finding| {
                    finding.category != "violation"
                        || matches!(finding.kind.as_str(), "track_dangling" | "via_dangling" | "lib_footprint_issues")
                })
            {
                let mut pending = current.clone();
                pending.board = candidate;
                pending.verification = checked;
                pending.retained_prefix = fresh;
                // Keep exact newly shortened prefix occurrences guarded while
                // considering only newly native-reported owned launch legs.
                if let Some(prefix) = &pending.retained_prefix {
                    for (track, count) in multiset(&prefix.board().tracks) {
                        let guard = pending.protected_tracks.entry(track).or_default();
                        *guard = (*guard).max(count);
                    }
                    if let Some(guards) = &mut pending.protected_vias {
                        for (via, count) in multiset(&prefix.board().vias) {
                            let guard = guards.entry(via).or_default();
                            *guard = (*guard).max(count);
                        }
                    }
                }
                tentative_rejections.extend(rejected.iter().cloned());
                diagnostics.push(Value::Object(Object::from([(
                    "reason".into(),
                    Value::from("trial_owned_exposed_legs_without_adoption"),
                )])));
                tentative = Some((pending, true));
                continue;
            }
            diagnostics.push(Value::Object(Object::from([
                ("reason".into(), Value::from("rollback_native_implicated_groups")),
                ("nets".into(), Value::Array(rejected.iter().map(|n| Value::from(n.as_str())).collect())),
            ])));
            excluded.extend(rejected);
            continue;
        }
        if let Some(fresh) = fresh {
            for (track, count) in subtract(&multiset(&current.board.tracks), &multiset(&candidate.tracks)) {
                if let Some(guard) = current.protected_tracks.get_mut(&track) {
                    *guard = (*guard - count).max(0);
                }
            }
            current.protected_tracks.retain(|_, count| *count > 0);
            for (track, count) in subtract(&multiset(&candidate.tracks), &multiset(&current.board.tracks)) {
                *current.protected_tracks.entry(track).or_default() += count;
            }
            if let Some(guards) = &mut current.protected_vias {
                for (via, count) in subtract(&multiset(&current.board.vias), &multiset(&candidate.vias)) {
                    if let Some(guard) = guards.get_mut(&via) {
                        *guard = (*guard - count).max(0);
                    }
                }
                guards.retain(|_, count| *count > 0);
            }
            let ledger = renewed.expect("fresh retirement dependencies");
            let mut record = Object::from([
                (
                    "before_board_digest".into(),
                    Value::from(dependencies.as_ref().expect("fresh snapshot").board_digest.as_str()),
                ),
                ("after_board_digest".into(), Value::from(ledger.board_digest.as_str())),
                ("verified_associations".into(), Value::from(ledger.witnesses.len() as i64)),
                ("verified_surface_feeds".into(), Value::from(ledger.surface_feeds.len() as i64)),
                ("unresolved_associations".into(), Value::from(ledger.unresolved.len() as i64)),
                (
                    "qualification".into(),
                    Value::from(
                        "Fresh cross-layer supply/return paths; same-surface supply feeds only, with unchanged return copper and non-increasing feed length; unresolved associations and electrical performance remain unqualified",
                    ),
                ),
                (
                    "pending".into(),
                    Value::Array(
                        ledger
                            .unresolved
                            .iter()
                            .map(|(link, reason)| {
                                Value::Object(Object::from([
                                    ("capacitor".into(), Value::from(link.capacitor.to_string())),
                                    ("target".into(), Value::from(link.target.to_string())),
                                    ("reason".into(), Value::from(reason.as_str())),
                                ]))
                            })
                            .collect(),
                    ),
                ),
            ]);
            if let Some(stage) = &stage {
                let path = stage.join("retirement.state.json");
                std::fs::write(
                    &path,
                    crate::state_codec::retirement_state_text(
                        &candidate,
                        &fresh,
                        &ledger.witnesses,
                        &ledger.surface_feeds,
                    ),
                )
                .map_err(|e| os_error(&e, path.to_str()))?;
                record.insert("state_path".into(), Value::from(path.to_string_lossy().into_owned()));
            }
            current.dependency_renewal = Some(Value::Object(record));
            current.retained_prefix = Some(fresh);
            current.board = candidate;
            current.verification = checked;
            current.changed = true;
            // A later copper mutation would need another path renewal.
            break;
        };
        current.board = candidate;
        current.verification = checked;
        current.changed = true;
        if current.verification.passed {
            break;
        }
    }
    Ok(current)
}

#[cfg(test)]
mod antenna_tip_tests {
    use super::*;

    fn segment(uuid: &str, net: &str, layer: &str, from: (i64, i64), to: (i64, i64)) -> NativeCopperItem {
        NativeCopperItem {
            uuid: uuid.to_owned(),
            kind: "segment".to_owned(),
            net: Some(net.to_owned()),
            component: None,
            pad: None,
            layers: vec![layer.to_owned()],
            positions_nm: vec![from, to],
            region: None,
            index: None,
        }
    }

    #[test]
    fn only_the_synthesized_tip_is_excused() {
        let front = copper_physical::CopperLayer::Front.value();
        let back = copper_physical::CopperLayer::Back.value();
        let tips = vec![AntennaTip {
            net: "FEED".into(),
            tip: (20_000_000, 1_000_000),
            layer: front.into(),
            name: "a".into(),
        }];
        let mut objects = IndexMap::new();
        // The radiator: feed (5, 1) to a bend (10, 1), then on to the tip (20, 1).
        objects.insert("r1".into(), segment("r1", "FEED", front, (5_000_000, 1_000_000), (10_000_000, 1_000_000)));
        objects.insert("r2".into(), segment("r2", "FEED", front, (10_000_000, 1_000_000), (20_000_000, 1_000_000)));
        // An unintended stub off the bend, inside the antenna region.
        objects.insert("stub".into(), segment("stub", "FEED", front, (10_000_000, 1_000_000), (10_000_000, 3_000_000)));
        let tip = excused_tip(&objects["r2"], &objects, &tips).expect("the radiator's tip");
        assert_eq!(tip.1, (20_000_000, 1_000_000));
        assert!(excused_tip(&objects["stub"], &objects, &tips).is_none(), "an unintended branch stays a finding");
        // The same tip point on the back layer is not the radiator.
        let mut other = IndexMap::new();
        other.insert("back".into(), segment("back", "FEED", back, (18_000_000, 1_000_000), (20_000_000, 1_000_000)));
        assert!(excused_tip(&other["back"], &other, &tips).is_none(), "the wrong layer stays a finding");
    }
}
