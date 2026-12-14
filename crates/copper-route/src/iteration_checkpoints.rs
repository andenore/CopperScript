//! Iteration records of `route-board` (`pcbir.iteration_checkpoints`): the
//! stage tracker, the error record of a failed run and placement checkpoints.
//!
//! A placement checkpoint lets the next `route-board` run skip placement and
//! global routing (`--reuse-placement`). It is keyed on the physical input
//! board, the placement/global/feedback options and the build identity of the
//! binary that wrote it. Reuse is refused when the board or options differ; a
//! different build is allowed but recorded in the report, because the caller
//! is deliberately holding placement fixed while changing later stages.
//! The board and options digests keep Python's definitions; the build
//! identity is this binary's own (see `crates/copper/build.rs`), so a
//! checkpoint Python wrote always reads as made by a different build.
//!
//! Checkpoints and error records are working artifacts, never evidence.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use copper_drc::work_counters::Tallies;
use copper_json::{Dumps, Object, Value};
use copper_pcb::board::PhysicalBoard;
use copper_place::PlannerOptions;
use copper_state::{StateDocument, StateError, StateValue};
use sha2::{Digest, Sha256};

use crate::Result;
use crate::progress::Progress;
use crate::routeflow::{FeedbackIteration, FeedbackStatus, PlacementRoutingFeedbackOptions, PlacementRoutingResult};
use crate::routing::GlobalRouterOptions;

pub const ERROR_SCHEMA: &str = "copperscript-route-error/v1";
pub const TIMINGS_SCHEMA: &str = "copperscript-route-timings/v1";

/// Artifact references for the existing failed-run report, not a checkpoint.
pub struct PlacementFailureArtifacts {
    pub state_filename: String,
    pub metadata: Object,
}

pub fn write_placement_failure(
    report_path: &Path,
    board: &PhysicalBoard,
    diagnostic: &copper_place::planner::PlacementFailureDiagnostic,
) -> std::io::Result<PlacementFailureArtifacts> {
    let mut shown = diagnostic.physical_rejection.as_ref().map_or_else(|| board.clone(), |r| r.board.clone());
    shown.placements.retain(|pose| diagnostic.accepted.contains_key(&pose.reference));
    for pose in &mut shown.placements {
        *pose = diagnostic.accepted[&pose.reference].clone();
    }
    let mut proposals = Vec::new();
    if let Some(pose) = &diagnostic.proposal
        && !diagnostic.accepted.contains_key(&pose.reference)
    {
        proposals.push(pose.reference.clone());
        shown.placements.push(pose.clone());
    }
    let omitted: Vec<String> = board
        .placements
        .iter()
        .filter(|pose| !diagnostic.accepted.contains_key(&pose.reference) && !proposals.contains(&pose.reference))
        .map(|pose| pose.reference.clone())
        .collect();
    let strings = |values: Vec<String>| Value::Array(values.into_iter().map(Value::Str).collect());
    let mut note = format!(
        "INSPECTION ONLY: failed seed {}; {} held components (not certified), {} unaccepted analytical target(s), {} omitted components. No routing, placement reuse, or manufacturing approval.",
        diagnostic.seed,
        diagnostic.accepted.len(),
        proposals.len(),
        omitted.len()
    );
    if diagnostic.physical_rejection.is_some() {
        note.push_str(" Includes rejected hard-macro trial copper, not accepted routing; every placement seed failed.");
    }
    let mut metadata = Object::from([
        ("stage".to_owned(), Value::from("placement_failure")),
        ("inspection_only".to_owned(), Value::Bool(true)),
        ("seed".to_owned(), Value::Int(diagnostic.seed.into())),
        ("failed_reference".to_owned(), diagnostic.failed_reference.as_deref().map_or(Value::Null, Value::from)),
        ("accepted_references".to_owned(), strings(diagnostic.accepted.keys().cloned().collect())),
        ("unaccepted_target_references".to_owned(), strings(proposals)),
        ("omitted_references".to_owned(), strings(omitted)),
        ("reason".to_owned(), Value::from(diagnostic.reason.as_str())),
        ("note".to_owned(), Value::Str(note)),
    ]);
    if let Some(rejection) = &diagnostic.physical_rejection {
        metadata.insert("rejected_macro_copper".to_owned(), Value::Bool(true));
        metadata.insert(
            "failed_clusters".to_owned(),
            strings(rejection.failed_clusters().iter().map(|c| c.name.clone()).collect()),
        );
        metadata.insert(
            "physical_findings".to_owned(),
            Value::Array(
                rejection
                    .findings
                    .iter()
                    .map(|finding| {
                        Value::Object(Object::from([
                            ("code".to_owned(), Value::from(finding.code.as_str())),
                            ("message".to_owned(), Value::from(finding.message.as_str())),
                            ("objects".to_owned(), strings(finding.objects.clone())),
                            ("nets".to_owned(), strings(finding.nets.clone())),
                            ("layers".to_owned(), strings(finding.layers.clone())),
                            ("positions_nm".to_owned(), finding_positions(&rejection.board, &finding.objects)),
                        ]))
                    })
                    .collect(),
            ),
        );
    }
    if let Some(packing) = &diagnostic.bounded_packing {
        metadata.insert("bounded_packing".to_owned(), packing.clone());
    }
    let state =
        StateDocument::new("pcbir.physical:PhysicalBoard", metadata.clone(), crate::state_codec::encode_board(&shown));
    let path = placement_failure_path(report_path);
    let state_filename = path.file_name().expect("generated sibling filename").to_string_lossy().into_owned();
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    copper_json::text::write_text(&path, &state.to_text())?;
    Ok(PlacementFailureArtifacts { state_filename, metadata })
}

/// Where a rejected-trial finding sits when its objects are not tracks, vias
/// or pads: the outline of each named zone of the trial board, else the
/// anchor of each named macro. A zone overlap names only zones and macros.
fn finding_positions(trial: &PhysicalBoard, objects: &[String]) -> Value {
    let mut points: Vec<copper_physical::Point> = trial
        .zones
        .iter()
        .filter(|zone| objects.contains(&zone.id))
        .flat_map(|zone| zone.outer.iter().copied())
        .collect();
    if points.is_empty() {
        for object in objects {
            let Some(name) = object.strip_prefix("macro:") else { continue };
            let Some(cluster) = trial.rigid_clusters.iter().find(|cluster| cluster.name == name) else { continue };
            points.extend(
                trial
                    .placements
                    .iter()
                    .filter(|pose| pose.reference == cluster.anchor_reference)
                    .map(|pose| pose.position),
            );
        }
    }
    Value::Array(
        points
            .into_iter()
            .map(|point| Value::Array(vec![Value::Int(point.x_nm.into()), Value::Int(point.y_nm.into())]))
            .collect(),
    )
}

fn placement_failure_path(report_path: &Path) -> PathBuf {
    let stem = report_path.file_stem().and_then(|s| s.to_str()).unwrap_or("route-report");
    report_path.with_file_name(format!("{stem}.placement-failure.state.json"))
}

/// Remove only this report's generated inspection sibling after a successful
/// command. Never follow a symlink or delete an unrelated/malformed state file.
/// Callers must not invoke this for argument errors, failed runs or output errors.
pub fn remove_stale_placement_failure(report_path: &Path) -> std::io::Result<bool> {
    let path = placement_failure_path(report_path);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(&path)?;
    let Ok(state) = StateDocument::read(&text) else { return Ok(false) };
    if state.kind != "pcbir.physical:PhysicalBoard"
        || state.metadata.get("stage").and_then(Value::as_str) != Some("placement_failure")
        || state.metadata.get("inspection_only") != Some(&Value::Bool(true))
        || !state.metadata.contains_key("failed_reference")
        || !state.metadata.contains_key("accepted_references")
    {
        return Ok(false);
    }
    std::fs::remove_file(path)?;
    Ok(true)
}

/// `StageTracker`: wraps a progress callback and remembers where a run got to.
pub struct StageTracker<'a> {
    pub callback: Option<&'a mut dyn Progress>,
    pub state: StageState,
}

/// The fields of a `StageTracker` an error record reads.
#[derive(Clone, Debug)]
pub struct StageState {
    pub started: Vec<String>,
    pub finished: Vec<String>,
    pub origin: Instant,
    /// Wall-clock seconds per stage label, summed over repeats, in first-seen order.
    pub timings: Vec<(String, f64)>,
    /// Work counters per stage phase (trials, groups and iterations summed),
    /// in first-seen order.
    pub counters: Vec<(String, Tallies)>,
    /// The thread's work counters when the run began.
    origin_counters: Tallies,
    /// Stages that have started, with their label, start and work counters,
    /// until they finish.
    running: Vec<RunningStage>,
}

#[derive(Clone, Debug)]
struct RunningStage {
    label: String,
    began: Instant,
    counters: Tallies,
}

impl<'a> StageTracker<'a> {
    pub fn new(callback: Option<&'a mut dyn Progress>) -> Self {
        StageTracker {
            callback,
            state: StageState {
                started: Vec::new(),
                finished: Vec::new(),
                origin: Instant::now(),
                timings: Vec::new(),
                counters: Vec::new(),
                origin_counters: Tallies::current(),
                running: Vec::new(),
            },
        }
    }
}

/// The label a stage is timed under: its phase, plus the trial it belongs to
/// when the event names one (`placement_feedback_trial_3`,
/// `placement_global_trial_1_2`), so each trial is reported separately.
fn stage_label(phase: &str, details: &[(&'static str, Value)]) -> String {
    let number = |key: &str| {
        details.iter().find_map(|(name, value)| match value {
            Value::Int(number) if *name == key => Some(number.to_string()),
            _ => None,
        })
    };
    let mut label = phase.to_owned();
    for key in ["index", "iteration", "trial"] {
        if let Some(value) = number(key) {
            label = format!("{label}_{value}");
        }
    }
    label
}

impl StageState {
    /// The timing sidecar: `timings`, the wall-clock seconds per stage plus
    /// the run's `total_s`, and `counters`, the work counters
    /// (`copper_drc::work_counters`) per stage phase plus the run's `total`.
    /// Telemetry only; it is never written into the report, whose digest must
    /// not depend on the clock.
    pub fn timings_document(&self) -> Value {
        let mut timings = Object::new();
        for (label, seconds) in &self.timings {
            timings.insert(label.clone(), Value::Float(crate::progress::round_seconds(*seconds)));
        }
        timings.insert(
            "total_s".to_owned(),
            Value::Float(crate::progress::round_seconds(self.origin.elapsed().as_secs_f64())),
        );
        let mut counters = Object::new();
        for (phase, tallies) in &self.counters {
            counters.insert(phase.clone(), tallies.to_value());
        }
        counters.insert("total".to_owned(), Tallies::current().since(&self.origin_counters).to_value());
        let mut document = Object::new();
        document.insert("schema".to_owned(), Value::from(TIMINGS_SCHEMA));
        document.insert("timings".to_owned(), Value::Object(timings));
        document.insert("counters".to_owned(), Value::Object(counters));
        Value::Object(document)
    }

    pub fn open_stages(&self) -> Vec<String> {
        let mut remaining = self.started.clone();
        for phase in &self.finished {
            if let Some(index) = remaining.iter().position(|item| item == phase) {
                remaining.remove(index);
            }
        }
        remaining
    }
}

impl Progress for StageTracker<'_> {
    fn observe(&mut self, phase: &str, event: &str, details: Vec<(&'static str, Value)>) {
        if event == "started" {
            self.state.started.push(phase.to_owned());
            self.state.running.push(RunningStage {
                label: stage_label(phase, &details),
                began: Instant::now(),
                counters: Tallies::current(),
            });
        } else if ["finished", "reused", "stopped", "blocked", "failed"].contains(&event) {
            self.state.finished.push(phase.to_owned());
            let label = stage_label(phase, &details);
            if let Some(position) = self.state.running.iter().rposition(|running| running.label == label) {
                let RunningStage { label, began, counters } = self.state.running.remove(position);
                let seconds = began.elapsed().as_secs_f64();
                match self.state.timings.iter_mut().find(|(known, _)| *known == label) {
                    Some((_, total)) => *total += seconds,
                    None => self.state.timings.push((label, seconds)),
                }
                let added = Tallies::current().since(&counters);
                match self.state.counters.iter_mut().find(|(known, _)| known == phase) {
                    Some((_, total)) => total.add(&added),
                    None => self.state.counters.push((phase.to_owned(), added)),
                }
            }
        }
        if let Some(callback) = self.callback.as_mut() {
            callback.observe(phase, event, details);
        }
    }
}

/// `re.findall(r"component '([^']+)'", message)`.
fn quoted_components(message: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut rest = message;
    while let Some(index) = rest.find("component '") {
        let after = &rest[index + "component '".len()..];
        match after.find('\'') {
            Some(end) if end > 0 => {
                found.insert(after[..end].to_owned());
                rest = &after[end + 1..];
            }
            _ => rest = after,
        }
    }
    found
}

/// `report_path.with_name(report_path.stem + ".error.json")`.
pub fn error_record_path(report_path: &Path) -> PathBuf {
    let name = report_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = match name.rfind('.') {
        Some(index) if index > 0 && index < name.len() - 1 => &name[..index],
        _ => &name[..],
    };
    report_path.with_file_name(format!("{stem}.error.json"))
}

/// `write_error_record` for an error without a diagnostic board: persist a
/// failed run's message and stage, so `copper issues` can show it.
pub fn write_error_record(
    report_path: &Path,
    board_name: &str,
    error_type: &str,
    message: &str,
    tracker: Option<&StageState>,
    args_summary: Object,
) -> std::io::Result<PathBuf> {
    write_error_record_with_diagnostic(report_path, board_name, error_type, message, tracker, args_summary, None)
}

pub fn write_error_record_with_diagnostic(
    report_path: &Path,
    board_name: &str,
    error_type: &str,
    message: &str,
    tracker: Option<&StageState>,
    args_summary: Object,
    diagnostic: Option<&PlacementFailureArtifacts>,
) -> std::io::Result<PathBuf> {
    let strings = |items: Vec<String>| Value::Array(items.into_iter().map(Value::Str).collect());
    let mut document = Object::new();
    document.insert("schema".to_owned(), Value::from(ERROR_SCHEMA));
    document.insert("status".to_owned(), Value::from("error"));
    document.insert("board".to_owned(), Value::from(board_name));
    document.insert("error_type".to_owned(), Value::from(error_type));
    document.insert("message".to_owned(), Value::Str(message.chars().take(4000).collect()));
    document.insert("components".to_owned(), strings(quoted_components(message).into_iter().collect()));
    let (open, completed, elapsed) = match tracker {
        Some(tracker) => {
            let mut completed: Vec<String> = Vec::new();
            for phase in &tracker.finished {
                if !completed.contains(phase) {
                    completed.push(phase.clone());
                }
            }
            (
                strings(tracker.open_stages()),
                strings(completed),
                Value::Float(crate::progress::round_seconds(tracker.origin.elapsed().as_secs_f64())),
            )
        }
        None => (Value::Null, Value::Null, Value::Null),
    };
    document.insert("open_stages".to_owned(), open);
    document.insert("completed_stages".to_owned(), completed);
    document.insert("elapsed_seconds".to_owned(), elapsed);
    document.insert("options".to_owned(), Value::Object(args_summary));
    document.insert("note".to_owned(), Value::from("Working record of a failed run; not routing or signoff evidence."));
    if let Some(diagnostic) = diagnostic {
        document.insert("diagnostic_state".to_owned(), Value::from(diagnostic.state_filename.as_str()));
        document.insert("placement_failure".to_owned(), Value::Object(diagnostic.metadata.clone()));
        document.insert("note".to_owned(), diagnostic.metadata["note"].clone());
        let components = diagnostic
            .metadata
            .get("failed_reference")
            .and_then(Value::as_str)
            .filter(|reference| !reference.is_empty())
            .map(Value::from)
            .into_iter()
            .collect();
        document.insert("components".to_owned(), Value::Array(components));
    }
    let path = error_record_path(report_path);
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let text = Dumps::new().indent(2).sort_keys(true).dumps(&Value::Object(document)) + "\n";
    copper_json::text::write_text(&path, &text)?;
    Ok(path)
}

/// `_options_digest(placement, global, feedback, None, None)`: SHA-256 of the
/// compact, key-sorted JSON of the encoded options tuple. Sets are already
/// in canonical order and these options hold no mappings.
pub fn options_digest(
    placement: &PlannerOptions,
    global: &GlobalRouterOptions,
    feedback: &PlacementRoutingFeedbackOptions,
) -> String {
    use crate::state_codec::{encode_feedback_options, encode_global_options, encode_planner_options};
    let options = StateValue::Tuple(vec![
        encode_planner_options(placement),
        encode_global_options(global),
        encode_feedback_options(feedback),
        StateValue::Null,
        StateValue::Null,
    ]);
    let body = Dumps::compact().sort_keys(true).dumps(&options.encode());
    let hex: String = Sha256::digest(body.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256:{hex}")
}

/// `placement_key`: what a placement checkpoint applies to. `code` is the
/// build identity of the binary.
pub fn placement_key(
    board: &PhysicalBoard,
    placement: &PlannerOptions,
    global: &GlobalRouterOptions,
    feedback: &PlacementRoutingFeedbackOptions,
    code: &str,
) -> Object {
    Object::from([
        ("stage".to_owned(), Value::from("placement")),
        ("board".to_owned(), Value::from(copper_drc::digest::physical_board_digest(board))),
        ("options".to_owned(), Value::from(options_digest(placement, global, feedback))),
        ("code".to_owned(), Value::from(code)),
    ])
}

/// The file name `--checkpoint-dir` saves the placement under.
pub const PLACEMENT_CHECKPOINT: &str = "placement.state.json";

/// `save_placement_checkpoint`: the file text, with the key and the UTC
/// creation time (`%Y-%m-%dT%H:%M:%SZ`) as metadata.
pub fn placement_checkpoint_text(placement: &PlacementRoutingResult, key: &Object, created_utc: &str) -> String {
    let metadata = Object::from([
        ("key".to_owned(), Value::Object(key.clone())),
        ("created_utc".to_owned(), Value::from(created_utc)),
    ]);
    StateDocument::new(
        "pcbir.routeflow:PlacementRoutingResult",
        metadata,
        crate::state_codec::encode_placement_result(placement),
    )
    .to_text()
}

/// The current UTC time as `%Y-%m-%dT%H:%M:%SZ`.
pub fn created_utc_now() -> String {
    crate::ladder::utc_now_iso().replace("+00:00", "Z")
}

/// The provenance of a reused placement (the report's `placement_reuse`,
/// without `final_candidate`).
#[derive(Clone, Debug, PartialEq)]
pub struct PlacementReuse {
    pub path: String,
    pub content_digest: Value,
    pub created_utc: Value,
    pub code_changed: bool,
    pub candidate: String,
}

impl PlacementReuse {
    pub fn document(&self) -> Object {
        Object::from([
            ("path".to_owned(), Value::from(self.path.as_str())),
            ("content_digest".to_owned(), self.content_digest.clone()),
            ("created_utc".to_owned(), self.created_utc.clone()),
            ("code_changed".to_owned(), Value::Bool(self.code_changed)),
            ("candidate".to_owned(), Value::from(self.candidate.as_str())),
        ])
    }
}

/// Why a checkpoint does not apply: Python's exception class and message.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub error_type: &'static str,
    pub message: String,
}

/// `load_placement_checkpoint`: the saved placement and its provenance, or
/// why it does not apply (`Ok(Err(..))`). `display` is the path as the
/// command line names it. A checkpoint this implementation cannot decode yet (one
/// with package patterns) is not implemented.
pub fn load_placement_checkpoint(
    path: &Path,
    display: &str,
    key: &Object,
) -> Result<std::result::Result<(PlacementRoutingResult, PlacementReuse), Refusal>> {
    let refuse = |error_type: &'static str, message: String| Ok(Err(Refusal { error_type, message }));
    let not_checkpoint = || refuse("ValueError", format!("{display} is not a placement checkpoint"));
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let text = error.to_string();
            let reason = text.rfind(" (os error ").map_or(text.as_str(), |index| &text[..index]);
            return refuse("ValueError", format!("cannot read placement checkpoint {display}: {reason}"));
        }
    };
    let Ok(text) = String::from_utf8(bytes) else { return not_checkpoint() };
    let document = match StateDocument::read(&text) {
        Ok(document) => document,
        Err(StateError::Json(error)) => return refuse("JSONDecodeError", error.python_message(&text)),
        Err(StateError::NotAStateFile) => {
            return refuse("StateError", format!("{display}: not a {} file", copper_state::STATE_SCHEMA));
        }
        Err(StateError::DigestMismatch) => return refuse("StateError", format!("{display}: content digest mismatch")),
        Err(StateError::ForeignType(name)) => return refuse("StateError", StateError::ForeignType(name).to_string()),
        Err(StateError::Malformed(_)) => return not_checkpoint(),
    };
    let saved = match document.metadata.get("key") {
        Some(Value::Object(saved)) => saved.clone(),
        _ => Object::new(),
    };
    let is_placement = matches!(&document.value, StateValue::Dataclass { name, .. }
        if name == "pcbir.routeflow:PlacementRoutingResult");
    if !is_placement || saved.get("stage").and_then(Value::as_str) != Some("placement") {
        return not_checkpoint();
    }
    if saved.get("board") != key.get("board") {
        return refuse(
            "ValueError",
            format!(
                "{display} was made for a different physical board (source, footprints, layers or \
                 fabrication profile changed); run without --reuse-placement"
            ),
        );
    }
    if saved.get("options") != key.get("options") {
        return refuse(
            "ValueError",
            format!(
                "{display} was made with different placement/global/feedback options; run without \
                 --reuse-placement or restore those options"
            ),
        );
    }
    let placement = placement_result(&document.value)?;
    let reuse = PlacementReuse {
        path: display.to_owned(),
        content_digest: copper_json::parse(&text)
            .ok()
            .and_then(|value| value.as_object().and_then(|object| object.get("content_digest").cloned()))
            .unwrap_or(Value::Null),
        created_utc: document.metadata.get("created_utc").cloned().unwrap_or(Value::Null),
        code_changed: saved.get("code") != key.get("code"),
        candidate: placement.placement_candidate.clone(),
    };
    Ok(Ok((placement, reuse)))
}

/// `routeflow.PlacementRoutingResult(**fields)` from its saved dataclass.
pub fn placement_result(value: &StateValue) -> Result<PlacementRoutingResult> {
    use copper_pcb::state_codec::{Fields, boolean, enumeration, integer, items, text};
    let fields = Fields::of(value, "pcbir.routeflow:PlacementRoutingResult")?;
    fields.allow(&[
        "status",
        "board",
        "global_route",
        "placement_candidate",
        "iterations",
        "accepted_moves",
        "full_route_certified",
        "package_patterns",
    ])?;
    let status = enumeration(fields.required("status")?, "FeedbackStatus", |member| match member {
        "pass" => Some(FeedbackStatus::Pass),
        "warning" => Some(FeedbackStatus::Warning),
        _ => None,
    })?;
    let board = copper_pcb::state_codec::board(fields.required("board")?)?;
    let global_route = crate::routing_state::global_routing_result(fields.required("global_route")?)?;
    let placement_candidate = text(fields.required("placement_candidate")?)?;
    let mut iterations = Vec::new();
    for iteration in items(fields.required("iterations")?)? {
        let iteration = Fields::of(iteration, "pcbir.routeflow:FeedbackIteration")?;
        iteration.allow(&[
            "iteration",
            "accepted",
            "movement_nm",
            "trials",
            "unrouted_net_count",
            "total_overflow",
            "maximum_overflow",
            "routing_fingerprint",
        ])?;
        let int = |name: &str| integer(iteration.required(name)?);
        iterations.push(FeedbackIteration {
            iteration: int("iteration")?,
            accepted: boolean(iteration.required("accepted")?)?,
            movement_nm: int("movement_nm")?,
            trials: int("trials")?,
            unrouted_net_count: int("unrouted_net_count")?,
            total_overflow: int("total_overflow")?,
            maximum_overflow: int("maximum_overflow")?,
            routing_fingerprint: text(iteration.required("routing_fingerprint")?)?,
        });
    }
    let accepted_moves = integer(fields.required("accepted_moves")?)?;
    let full_route_certified = boolean(fields.required("full_route_certified")?)?;
    if fields.get("package_patterns").is_some_and(|patterns| !items(patterns).is_ok_and(<[StateValue]>::is_empty)) {
        return copper_pcb::not_implemented("a placement checkpoint with package patterns");
    }
    Ok(PlacementRoutingResult {
        status,
        board,
        global_route,
        placement_candidate,
        iterations,
        accepted_moves,
        full_route_certified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_and_paths() {
        let found = quoted_components("component 'U1' has no pad '3'; component 'C2' and component ''");
        assert_eq!(found.into_iter().collect::<Vec<_>>(), ["C2", "U1"]);
        assert_eq!(error_record_path(Path::new("out/route.json")), Path::new("out/route.error.json"));
        assert_eq!(error_record_path(Path::new("route")), Path::new("route.error.json"));
    }

    #[test]
    fn tracker_open_stages() {
        let mut tracker = StageTracker::new(None);
        tracker.observe("a", "started", Vec::new());
        tracker.observe("b", "started", Vec::new());
        tracker.observe("a", "finished", Vec::new());
        assert_eq!(tracker.state.open_stages(), ["b"]);
    }

    #[test]
    fn tracker_times_each_trial_and_sums_repeats() {
        let trial = |index: i64| vec![("index", crate::progress::int(index))];
        let mut tracker = StageTracker::new(None);
        for index in [1, 2] {
            tracker.observe("placement_feedback_trial", "started", trial(index));
            tracker.observe("placement_feedback_trial", "finished", trial(index));
        }
        for _ in 0..2 {
            tracker.observe("unified_direct", "started", Vec::new());
            tracker.observe("unified_direct", "finished", Vec::new());
        }
        tracker.observe("never_started", "finished", Vec::new());
        let labels: Vec<&str> = tracker.state.timings.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(labels, ["placement_feedback_trial_1", "placement_feedback_trial_2", "unified_direct"]);
        assert!(tracker.state.timings.iter().all(|(_, seconds)| *seconds >= 0.0));
        let document = tracker.state.timings_document();
        let timings = document.get("timings").expect("timings");
        assert!(matches!(timings.get("total_s"), Some(Value::Float(seconds)) if *seconds >= 0.0));
        assert!(timings.get("placement_feedback_trial_2").is_some());
    }

    #[test]
    fn tracker_counts_work_per_phase_and_sums_iterations() {
        use copper_drc::work_counters::{Counter, time};
        let iteration = |index: i64| vec![("iteration", crate::progress::int(index))];
        let mut tracker = StageTracker::new(None);
        tracker.observe("ordinary_area", "started", Vec::new());
        for index in [1, 2, 3] {
            tracker.observe("unified_iteration", "started", iteration(index));
            time(Counter::ClearanceIndex, || ());
            tracker.observe("unified_iteration", "finished", iteration(index));
        }
        time(Counter::PhysicalDrc, || ());
        tracker.observe("ordinary_area", "finished", Vec::new());
        time(Counter::BoardCopy, || ());
        let phases: Vec<&str> = tracker.state.counters.iter().map(|(phase, _)| phase.as_str()).collect();
        assert_eq!(phases, ["unified_iteration", "ordinary_area"]);
        let document = tracker.state.timings_document();
        let counters = document.get("counters").and_then(Value::as_object).expect("counters");
        let tally = |stage: &str, counter: &str| {
            let entry = counters[stage].as_object().expect("stage")[counter].as_object().expect("counter").clone();
            assert!(matches!(entry["seconds"], Value::Float(seconds) if seconds >= 0.0));
            entry["count"].clone()
        };
        // Iterations sum under their phase; stages nest like their timings.
        assert_eq!(tally("unified_iteration", "clearance_index"), Value::Int(3.into()));
        assert_eq!(tally("unified_iteration", "physical_drc"), Value::Int(0.into()));
        assert_eq!(tally("ordinary_area", "clearance_index"), Value::Int(3.into()));
        assert_eq!(tally("ordinary_area", "physical_drc"), Value::Int(1.into()));
        // The run total includes work outside every stage.
        assert_eq!(tally("total", "board_copy"), Value::Int(1.into()));
        assert_eq!(tally("total", "clearance_index"), Value::Int(3.into()));
        let keys: Vec<&str> = counters.keys().map(String::as_str).collect();
        assert_eq!(keys, ["unified_iteration", "ordinary_area", "total"]);
        assert_eq!(counters["total"].as_object().expect("total").len(), Counter::ALL.len());
    }

    #[test]
    fn mechanical_placement_reuse_preserves_intent_and_checks_keys() {
        use crate::test_support_routers::{pad_board, routes::guides};
        use copper_lang::mechanical::assembly::BodyOverhang;
        use copper_physical::BoardEdge;

        let mut board = pad_board(&[("A", &[(3.0, 10.0), (17.0, 10.0)])], 2, vec![]);
        board
            .boundary_edges
            .push(BoardEdge::new("connector_edge", board.outline.vertices[0], board.outline.vertices[1]).unwrap());
        board.body_overhangs.push(BodyOverhang {
            id: "connector_nose".into(),
            reference: board.placements[0].reference.clone(),
            edge: "connector_edge".into(),
            start_nm: 1_000_000,
            end_nm: 2_000_000,
            distance_nm: 500_000,
            reason: "Connector body projects beyond the board edge".into(),
        });
        let placement = PlacementRoutingResult {
            global_route: guides(&board),
            board,
            status: FeedbackStatus::Warning,
            placement_candidate: "mechanical-checkpoint".into(),
            iterations: vec![],
            accepted_moves: 0,
            full_route_certified: false,
        };
        let key = placement_key(
            &placement.board,
            &PlannerOptions::default(),
            &GlobalRouterOptions::default(),
            &PlacementRoutingFeedbackOptions::default(),
            "writer-build",
        );
        let directory = std::env::temp_dir().join(format!("copper-mechanical-checkpoint-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("placement.state.json");
        let saved = placement_checkpoint_text(&placement, &key, "2026-10-30T00:00:00Z");
        std::fs::write(&path, &saved).unwrap();
        let mut current = key.clone();
        current.insert("code".into(), Value::from("reader-build"));
        let (loaded, reuse) = load_placement_checkpoint(&path, "placement.state.json", &current).unwrap().unwrap();
        assert!(reuse.code_changed);
        assert_eq!(loaded.board, placement.board);
        assert_eq!(
            crate::state_codec::encode_placement_result(&loaded),
            crate::state_codec::encode_placement_result(&placement)
        );
        assert_eq!(
            copper_drc::digest::physical_board_digest(&loaded.board),
            copper_drc::digest::physical_board_digest(&placement.board)
        );
        for field in ["board", "options"] {
            let mut changed = current.clone();
            changed.insert(field.into(), Value::from("changed"));
            assert!(load_placement_checkpoint(&path, "placement.state.json", &changed).unwrap().is_err());
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    #[ignore = "requires COPPER_PLACEMENT_CHECKPOINT from a real route-board run"]
    fn saved_consumer_placement_reuses_without_losing_fields() {
        let path = PathBuf::from(std::env::var_os("COPPER_PLACEMENT_CHECKPOINT").expect("checkpoint path"));
        let original = std::fs::read_to_string(&path).unwrap();
        let saved = StateDocument::read(&original).unwrap();
        let mut key = saved.metadata["key"].as_object().unwrap().clone();
        key.insert("code".into(), Value::from("mechanical-decoder-regression-test"));
        let (loaded, reuse) = load_placement_checkpoint(&path, &path.to_string_lossy(), &key).unwrap().unwrap();
        assert!(reuse.code_changed);
        assert!(!loaded.board.body_overhangs.is_empty(), "fixture must exercise the missing overhang support");
        let encoded = crate::state_codec::encode_placement_result(&loaded);
        assert_eq!(encoded, saved.value, "all checkpoint fields must survive decoding");
        assert_eq!(
            copper_state::content_digest(&encoded.encode()),
            copper_state::content_digest(&saved.value.encode())
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }
}
