//! `copper place BOARD --operations FILE`: run physical-editor operations
//! without a server.
//!
//! The file is a JSON array of editor operations (`move`, `move_many`,
//! `save_lock`, `save_placement`, ...) without their `revision`. A move that
//! is hard legal is applied; one that is not is refused and reported. A source
//! edit is saved with `--write`; without it the edit is validated, its diff is
//! reported and the source is left unchanged.

use std::io::Write;
use std::path::PathBuf;

use copper_editor::project::{BuildSettings, Session, document_session};
use copper_json::{Dumps, Object, Value, text};

use crate::option_parser::{self, python_int};
use crate::pypath;

const USAGE: &str = "usage: copper place [-h] --operations OPERATIONS [--write] [--json]
                    [--locked] [--offline] [--footprint-root FOOTPRINT_ROOT]
                    [--layers {2,4,6}]
                    [--fab-profile {generic,jlcpcb-four-layer,jlcpcb-six-layer}]
                    [--allow-proxy-footprints]
                    board";

const PROFILES: [&str; 3] = ["generic", "jlcpcb-four-layer", "jlcpcb-six-layer"];
pub const SCHEMA: &str = "copperscript.place/v1";

fn object(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

fn revision(scene: &Object) -> Value {
    scene.get("revision").cloned().unwrap_or(Value::Null)
}

/// The messages of a scene's placement problems and unmet relative rules.
fn messages(scene: &Object, section: &str, list: &str) -> Vec<Value> {
    scene
        .get(section)
        .and_then(|section| section.get(list))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|item| item.get("message").cloned()).collect())
        .unwrap_or_default()
}

/// A stable code for a placement problem, from its message.
fn problem_code(message: &str) -> &'static str {
    if message.contains("maximum distance") || message.contains("alignment") {
        "PLACEMENT-RELATIVE"
    } else if message.contains("clearance conflict") || message.contains("violates courtyard") {
        "PLACEMENT-CLEARANCE"
    } else if message.contains("board material") || message.contains("intersects hole") {
        "PLACEMENT-BOARD"
    } else if message.contains("region/keepout") {
        "PLACEMENT-KEEPOUT"
    } else {
        "PLACEMENT"
    }
}

/// The scene's placement problems as records shaped like those of
/// `copper issues` (`id`, `stage`, `code`, `title`, `count`, `objects`,
/// `window_mm`), so a viewer can list and frame them the same way.
fn issue_records(scene: &Object) -> Vec<Value> {
    let courtyards: Vec<(&str, &[Value])> = scene
        .get("components")
        .and_then(Value::as_array)
        .map(|components| {
            components
                .iter()
                .filter_map(|c| Some((c.get("reference")?.as_str()?, c.get("courtyard")?.as_array()?)))
                .collect()
        })
        .unwrap_or_default();
    let millimetres = |value: &Value| match value {
        Value::Int(n) => i64::try_from(n).ok().map(|nm| nm as f64 / 1e6),
        _ => None,
    };
    let mut records: Vec<Value> = Vec::new();
    for (section, list) in [("placement_validation", "issues"), ("placement_constraints", "violations")] {
        let Some(items) = scene.get(section).and_then(|s| s.get(list)).and_then(Value::as_array) else { continue };
        for item in items {
            let Some(message) = item.get("message").and_then(Value::as_str) else { continue };
            if records.iter().any(|known| known.get("title").and_then(Value::as_str) == Some(message)) {
                continue;
            }
            let references: Vec<&str> = item
                .get("references")
                .and_then(Value::as_array)
                .map(|references| references.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let points: Vec<(f64, f64)> = courtyards
                .iter()
                .filter(|(reference, _)| references.contains(reference))
                .flat_map(|(_, courtyard)| courtyard.iter())
                .filter_map(|point| {
                    let point = point.as_array()?;
                    Some((millimetres(point.first()?)?, millimetres(point.get(1)?)?))
                })
                .collect();
            // The parts' frame in mm with a 1.5 mm margin, at least 4 mm a side,
            // as `copper issues` frames its markers.
            let window = if points.is_empty() {
                Value::Null
            } else {
                let span = |values: Vec<f64>| {
                    let (low, high) = values.iter().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
                    let (mut low, mut high) = (low - 1.5, high + 1.5);
                    if high - low < 4.0 {
                        let centre = (low + high) / 2.0;
                        (low, high) = (centre - 2.0, centre + 2.0);
                    }
                    ((low * 1000.0).round() / 1000.0, (high * 1000.0).round() / 1000.0)
                };
                let (x0, x1) = span(points.iter().map(|p| p.0).collect());
                let (y0, y1) = span(points.iter().map(|p| p.1).collect());
                Value::Array([x0, y0, x1, y1].into_iter().map(Value::Float).collect())
            };
            records.push(object(vec![
                ("id", Value::from(format!("P{}", records.len() + 1))),
                ("stage", Value::from("placement")),
                ("code", Value::from(problem_code(message))),
                ("title", Value::from(message)),
                ("count", Value::from(1i64)),
                ("nets", Value::Array(Vec::new())),
                ("layers", Value::Array(Vec::new())),
                ("objects", Value::Array(references.iter().map(|r| Value::from(*r)).collect())),
                ("window_mm", window),
                ("markers", Value::from(references.len() as i64)),
            ]));
        }
    }
    records
}

/// Counts that describe the layout without its geometry.
fn summary(scene: &Object) -> Value {
    let components = scene.get("components").and_then(Value::as_array).unwrap_or_default();
    let locked = components.iter().filter(|c| c.get("source_position_locked") == Some(&Value::from(true))).count();
    let airwires = scene.get("ratsnest").and_then(Value::as_array).unwrap_or_default();
    let unrouted_mm: f64 = airwires
        .iter()
        .filter_map(|edge| match edge.get("distance_squared_nm") {
            Some(Value::Int(n)) => n.to_string().parse::<f64>().ok(),
            Some(Value::Str(text)) => text.parse::<f64>().ok(),
            _ => None,
        })
        .map(|squared| squared.sqrt() / 1e6)
        .sum();
    object(vec![
        ("components", Value::from(components.len() as i64)),
        ("source_locked", Value::from(locked as i64)),
        ("airwires", Value::from(airwires.len() as i64)),
        ("unrouted_mm", Value::Float((unrouted_mm * 1000.0).round() / 1000.0)),
    ])
}

/// One operation at the session's current revision.
fn operate(session: &mut Session, mut request: Object, at: &mut Value) -> copper_editor::Result<Object> {
    request.insert("revision".to_owned(), at.clone());
    let response = session.operation(&request);
    let scene = match &response {
        Ok(response) => match response.get("preview").or_else(|| response.get("scene")) {
            Some(Value::Object(scene)) => Some(revision(scene)),
            _ => None,
        },
        Err(_) => None,
    };
    *at = match scene {
        Some(next) => next,
        None => revision(&session.scene()?),
    };
    response
}

fn action(name: &str) -> Object {
    [("action".to_owned(), Value::from(name))].into_iter().collect()
}

pub fn run(arguments: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let usage_error = |err: &mut dyn Write, message: &str| {
        let _ = writeln!(err, "{USAGE}\ncopper place: error: {message}");
        2
    };
    let options = [
        option_parser::value("--operations"),
        option_parser::flag("--write"),
        option_parser::flag("--json"),
        option_parser::flag("--locked"),
        option_parser::flag("--offline"),
        option_parser::value("--footprint-root"),
        option_parser::value("--layers"),
        option_parser::value("--fab-profile"),
        option_parser::flag("--allow-proxy-footprints"),
    ];
    // The board's `build` block supplies the fabrication preset unless one is given here.
    let arguments = &crate::source_build::with_source_options(arguments, &options, |arguments, specs| {
        option_parser::parse_report(arguments, specs).ok().flatten()
    });
    let parsed = match option_parser::parse_report(arguments, &options) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            let _ = writeln!(
                out,
                "{USAGE}\n\nrun physical-editor operations from a file and report legality and the source diff"
            );
            crate::help::options(out, "place");
            return 0;
        }
        Err(message) => return usage_error(err, &message),
    };
    let layers = match parsed.value("--layers") {
        None => None,
        Some(value) => match python_int(value) {
            Some(count) if [2, 4, 6].contains(&count) => Some(count),
            _ => return usage_error(err, &format!("argument --layers: invalid choice: '{value}'")),
        },
    };
    let profile = parsed.value("--fab-profile").unwrap_or("generic").to_owned();
    if !PROFILES.contains(&profile.as_str()) {
        return usage_error(err, &format!("argument --fab-profile: invalid choice: '{profile}'"));
    }
    let board = match parsed.positionals.as_slice() {
        [board] => PathBuf::from(pypath::display(board)),
        [] => return usage_error(err, "the following arguments are required: board"),
        [_, extra, ..] => return usage_error(err, &format!("unrecognized arguments: {extra}")),
    };
    let Some(operations) = parsed.value("--operations") else {
        return usage_error(err, "the following arguments are required: --operations");
    };
    let operations = match std::fs::read_to_string(pypath::display(operations)) {
        Ok(text) => match copper_json::parse(&text) {
            Ok(Value::Array(items)) if items.iter().all(|item| matches!(item, Value::Object(_))) => items,
            Ok(_) => return usage_error(err, "--operations must hold a JSON array of operation objects"),
            Err(error) => return usage_error(err, &format!("--operations is not JSON: {error}")),
        },
        Err(error) => return usage_error(err, &format!("cannot read --operations: {error}")),
    };
    let (write, json) = (parsed.flag("--write"), parsed.flag("--json"));
    let settings = BuildSettings {
        footprint_roots: parsed
            .owned_values("--footprint-root")
            .iter()
            .map(|path| PathBuf::from(pypath::display(path)))
            .collect(),
        layers,
        fab_profile: profile,
        templates: None,
        macros: Vec::new(),
        allow_proxy: parsed.flag("--allow-proxy-footprints"),
    };
    let outcome = (|| -> copper_editor::Result<(Vec<Value>, Object, bool)> {
        copper_editor::dependencies::prepare_editor_dependencies(
            &board,
            parsed.flag("--offline"),
            parsed.flag("--locked"),
            None,
            &mut |_| {},
        )?;
        let mut session = document_session(&board, &settings, None, None)?;
        let mut at = revision(&session.scene()?);
        let mut results = Vec::new();
        let mut refused = false;
        for operation in operations {
            let Value::Object(mut request) = operation else { unreachable!("checked above") };
            let name = request.get("action").and_then(Value::as_str).unwrap_or("").to_owned();
            // Without --write a save is validated and shown, never written.
            if !write && ["save_lock", "save_placement"].contains(&name.as_str()) {
                request.insert("review".to_owned(), Value::from(true));
            }
            let mut record = vec![("action", Value::from(name.as_str()))];
            if let Some(reference) = request.get("reference") {
                record.push(("reference", reference.clone()));
            }
            match operate(&mut session, request, &mut at) {
                Err(copper_editor::Error::Value(message) | copper_editor::Error::Stale(message)) => {
                    refused = true;
                    record.extend([("status", Value::from("refused")), ("message", Value::from(message))]);
                }
                Err(error) => return Err(error),
                Ok(response) => {
                    if let Some(Value::Object(preview)) = response.get("preview") {
                        // A move: apply it when the hard rules hold, as the page does.
                        // A move is applied when it adds no placement problem, as the page does.
                        let applicable =
                            preview.get("placement_applicable").or_else(|| preview.get("placement_hard_legal"));
                        if applicable == Some(&Value::from(true)) {
                            operate(&mut session, action("apply"), &mut at)?;
                            record.push(("status", Value::from("applied")));
                        } else {
                            refused = true;
                            record.extend([
                                ("status", Value::from("refused")),
                                (
                                    "problems",
                                    match preview.get("placement_added_problems") {
                                        Some(Value::Array(added)) if !added.is_empty() => Value::Array(added.clone()),
                                        _ => Value::Array(messages(preview, "placement_validation", "issues")),
                                    },
                                ),
                            ]);
                            operate(&mut session, action("discard"), &mut at)?;
                        }
                    } else if let Some(review) = response
                        .get("scene")
                        .and_then(|scene| scene.get("source_review"))
                        .filter(|review| !matches!(review, Value::Null))
                    {
                        record.push(("diff", review.get("diff").cloned().unwrap_or(Value::Null)));
                        if write {
                            let mut save = action("save_source");
                            save.insert("review_id".to_owned(), review.get("id").cloned().unwrap_or(Value::Null));
                            operate(&mut session, save, &mut at)?;
                            record.push(("status", Value::from("saved")));
                        } else {
                            operate(&mut session, action("discard_source"), &mut at)?;
                            record.push(("status", Value::from("would_save")));
                        }
                    } else {
                        let saved = response.contains_key("placement_saved") || name == "save_lock";
                        record.push(("status", Value::from(if saved { "saved" } else { "applied" })));
                        if let Some(saved) = response.get("placement_saved") {
                            record.push(("saved", saved.clone()));
                        }
                    }
                }
            }
            results.push(object(record));
        }
        Ok((results, session.scene()?, refused))
    })();
    let (results, scene, refused) = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = text::print(out, &format!("PLACE ERROR: {error}"));
            return 2;
        }
    };
    let problems = messages(&scene, "placement_validation", "issues");
    let violations = messages(&scene, "placement_constraints", "violations");
    if json {
        let report = object(vec![
            ("schema", Value::from(SCHEMA)),
            ("board", scene.get("board").cloned().unwrap_or(Value::Null)),
            ("write", Value::from(write)),
            ("operations", Value::Array(results)),
            ("placement_legal", scene.get("placement_legal").cloned().unwrap_or(Value::Null)),
            ("placement_hard_legal", scene.get("placement_hard_legal").cloned().unwrap_or(Value::Null)),
            ("placement_unsaved", scene.get("placement_unsaved").cloned().unwrap_or(Value::Null)),
            ("summary", summary(&scene)),
            ("problems", Value::Array(problems)),
            ("constraint_violations", Value::Array(violations)),
            ("issues", Value::Array(issue_records(&scene))),
        ]);
        let _ = text::print(out, &Dumps::new().indent(2).dumps(&report));
    } else {
        for result in &results {
            let field = |name: &str| result.get(name).and_then(Value::as_str).unwrap_or("").to_owned();
            let subject = match field("reference") {
                reference if reference.is_empty() => field("action"),
                reference => format!("{} {reference}", field("action")),
            };
            let detail = match result.get("problems").and_then(Value::as_array) {
                Some(problems) => {
                    let texts: Vec<&str> = problems.iter().filter_map(Value::as_str).collect();
                    format!(": {}", texts.join("; "))
                }
                None if !field("message").is_empty() => format!(": {}", field("message")),
                None => String::new(),
            };
            let _ = text::print(out, &format!("{subject}: {}{detail}", field("status")));
            if let Some(diff) = result.get("diff").and_then(Value::as_str) {
                let _ = text::print(out, diff.trim_end());
            }
        }
        let legal = scene.get("placement_legal") == Some(&Value::from(true));
        let _ = text::print(
            out,
            &format!(
                "Placement {}; {} problem(s), {} unmet relative rule(s).{}",
                if legal { "legal" } else { "not legal" },
                problems.len(),
                violations.len(),
                if write { "" } else { " Source unchanged (no --write)." }
            ),
        );
        for message in problems.iter().chain(&violations).filter_map(Value::as_str) {
            let _ = text::print(out, &format!("  {message}"));
        }
    }
    u8::from(refused)
}
