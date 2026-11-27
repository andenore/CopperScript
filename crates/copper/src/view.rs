//! `copper view TARGET (--issue ID | --net NET... | --pad REF.PAD | --component REF
//! | --window X0,Y0,X1,Y1) [--highlight NET]... [--layers LAYERS] [--margin MM]
//! [--cluster-mm MM] [--filled] [--emi-field [--field-height MM]] [--reference PCB --align REF[:REF]]
//! [--groups] [-o OUTPUT] [--json]`.

use std::io::Write;

use copper_json::oserror::{Call, python_os_error};
use copper_json::{Dumps, Object, Value, python_isspace, text};
use copper_report::issues::{
    Run, clusters, find_issue, is_state_file, load_run, run_issues, scene_from_kicad_pcb, scene_of_state,
};
use copper_report::paths;
use copper_report::py::{self, Py, PyErr};
use copper_report::scene::{Point, Scene, SceneArea, python_float};
use copper_report::view::{
    EMI_LOOP, GROUP_BOX, GROUP_INTRUDER, REPEAT_CHANNEL, REPEAT_ROW, SVG_NOTE, ViewRequest, Window, align_reference,
    inside, layers_in_window, legend, net_colors, segment_hits, svg_with_loop, window_around,
};

use crate::issues::report_failure;
use crate::option_parser::{self, flag, python_float as argument_float, short_value, value};
use crate::pypath;

const USAGE: &str = "usage: copper view [-h] (--issue ISSUE | --net NET | --pad PAD | --component COMPONENT | \
--window WINDOW) [--highlight HIGHLIGHT] [--layers LAYERS] [--margin MARGIN] [--cluster-mm CLUSTER_MM] [--filled] \
[--reference REFERENCE] [--align ALIGN] [--groups] [-o OUTPUT] [--json] target";

const PICKS: [&str; 5] = ["--issue", "--net", "--pad", "--component", "--window"];

struct Options {
    target: String,
    issue: Option<String>,
    nets: Vec<String>,
    pad: Option<String>,
    component: Option<String>,
    window: Option<String>,
    highlight: Vec<String>,
    layers: String,
    margin: f64,
    cluster_mm: f64,
    filled: bool,
    emi_field: bool,
    field_height_mm: f64,
    reference: Option<String>,
    align: Option<String>,
    groups: bool,
    output: Option<String>,
}

/// One placement group as `--groups` draws it, in millimetres.
struct GroupOverlay {
    name: String,
    source: String,
    members: i64,
    fill_ppm: i64,
    bounds: Window,
    intruders: Vec<(String, Window)>,
}

/// The inferred repeat structure as `--groups` draws it, in millimetres.
#[derive(Default)]
struct RepeatOverlay {
    /// `(label, box)` of each repeat-class row set.
    rows: Vec<(String, Window)>,
    /// `(label, box)` of each channel.
    channels: Vec<(String, Window)>,
    /// One legend line per class.
    classes: Vec<String>,
    replica_sets: usize,
}

impl RepeatOverlay {
    fn corners(&self) -> Vec<Point> {
        self.rows.iter().chain(&self.channels).flat_map(|(_, bounds)| rectangle(bounds)).collect()
    }
}

/// The legend line of one repeat class.
fn class_line(index: usize, members: &[String], footprint: &str, value: &str, rows: &[(i64, i64)]) -> String {
    let shown: Vec<&str> = members.iter().take(4).map(String::as_str).collect();
    let more = if members.len() > shown.len() { ", ..." } else { "" };
    let defect: i64 = rows.iter().map(|r| r.0).sum();
    let mix: i64 = rows.iter().map(|r| r.1).sum();
    format!(
        "  class c{index}: {} x {footprint}{} ({}{more}): {} row set(s), defect {} mm, {mix} off-orientation",
        members.len(),
        if value.is_empty() { String::new() } else { format!(" {value}") },
        shown.join(", "),
        rows.len(),
        copper_report::scene::fixed(defect as f64 / 1_000_000.0, 3),
    )
}

fn channel_label(members: &[String], replica_set: Option<usize>) -> String {
    match replica_set {
        Some(set) => format!("{} (r{set})", members[0]),
        None => members[0].clone(),
    }
}

/// The repeat overlay of a report's `structure.repeats` section (absent in older reports).
fn report_repeats(repeats: Option<&Value>) -> Py<RepeatOverlay> {
    let Some(repeats) = repeats else { return Ok(RepeatOverlay::default()) };
    let malformed = || PyErr::value_error("malformed structure.repeats section in the layout report");
    let integer = |value: Option<&Value>| match value {
        Some(Value::Int(number)) => number.to_string().parse::<i64>().map_err(|_| malformed()),
        _ => Err(malformed()),
    };
    let bounds = |value: Option<&Value>| -> Py<Window> {
        let items = value.and_then(Value::as_array).filter(|items| items.len() == 4).ok_or_else(malformed)?;
        Ok(mm_box((integer(items.first())?, integer(items.get(1))?, integer(items.get(2))?, integer(items.get(3))?)))
    };
    let label = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned).ok_or_else(malformed);
    let list = |value: Option<&Value>| -> Py<Vec<String>> {
        value.and_then(Value::as_array).ok_or_else(malformed)?.iter().map(|v| label(Some(v))).collect()
    };
    let mut overlay = RepeatOverlay::default();
    for (index, class) in repeats.get("classes").and_then(Value::as_array).ok_or_else(malformed)?.iter().enumerate() {
        let mut rows = Vec::new();
        for row in class.get("rows").and_then(Value::as_array).ok_or_else(malformed)? {
            overlay.rows.push((format!("c{index}"), bounds(row.get("bounds_nm"))?));
            rows.push((integer(row.get("defect_nm"))?, integer(row.get("orientation_mix"))?));
        }
        overlay.classes.push(class_line(
            index,
            &list(class.get("members"))?,
            &label(class.get("footprint"))?,
            &label(class.get("value"))?,
            &rows,
        ));
    }
    for channel in repeats.get("channels").and_then(Value::as_array).ok_or_else(malformed)? {
        let members = list(channel.get("members"))?;
        let set = match channel.get("replica_set") {
            Some(Value::Null) | None => None,
            value => Some(integer(value)? as usize),
        };
        if let Some(Value::Array(_)) = channel.get("bounds_nm")
            && !members.is_empty()
        {
            overlay.channels.push((channel_label(&members, set), bounds(channel.get("bounds_nm"))?));
        }
    }
    overlay.replica_sets = repeats.get("replica_sets").and_then(Value::as_array).map_or(0, |sets| sets.len());
    Ok(overlay)
}

/// The repeat overlay measured on a placement.
fn measured_repeats(repeats: &copper_place::structure::RepeatMetrics) -> RepeatOverlay {
    let mut overlay = RepeatOverlay::default();
    for (index, class) in repeats.classes.iter().enumerate() {
        let rows: Vec<(i64, i64)> = class.rows.iter().map(|r| (r.set.defect_nm, r.set.orientation_mix)).collect();
        overlay.rows.extend(class.rows.iter().map(|r| (format!("c{index}"), mm_box(r.bounds_nm))));
        overlay.classes.push(class_line(index, &class.members, &class.footprint, &class.value, &rows));
    }
    for channel in &repeats.channels {
        if let Some(bounds) = channel.bounds_nm {
            overlay.channels.push((channel_label(&channel.members, channel.replica_set), mm_box(bounds)));
        }
    }
    overlay.replica_sets = repeats.replica_sets.len();
    overlay
}

fn mm_box(bounds: (i64, i64, i64, i64)) -> Window {
    let mm = |nm: i64| nm as f64 / 1_000_000.0;
    [mm(bounds.0), mm(bounds.1), mm(bounds.2), mm(bounds.3)]
}

/// The group overlays of a run's layout report (`structure.groups`).
fn report_groups(groups: &[Value]) -> Py<Vec<GroupOverlay>> {
    let malformed = || PyErr::value_error("malformed structure section in the layout report");
    let integer = |value: Option<&Value>| match value {
        Some(Value::Int(number)) => number.to_string().parse::<i64>().map_err(|_| malformed()),
        _ => Err(malformed()),
    };
    let bounds = |value: Option<&Value>| -> Py<Window> {
        let items = value.and_then(Value::as_array).filter(|items| items.len() == 4).ok_or_else(malformed)?;
        Ok(mm_box((integer(items.first())?, integer(items.get(1))?, integer(items.get(2))?, integer(items.get(3))?)))
    };
    let label = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned).ok_or_else(malformed);
    let mut result = Vec::new();
    for group in groups {
        let mut intruders = Vec::new();
        for intruder in group.get("intruders").and_then(Value::as_array).ok_or_else(malformed)? {
            intruders.push((label(intruder.get("reference"))?, bounds(intruder.get("bounds_nm"))?));
        }
        result.push(GroupOverlay {
            name: label(group.get("name"))?,
            source: label(group.get("source"))?,
            members: integer(group.get("member_count"))?,
            fill_ppm: integer(group.get("fill_ppm"))?,
            bounds: bounds(group.get("bounds_nm"))?,
            intruders,
        });
    }
    Ok(result)
}

/// `--groups`: the placement groups and inferred repeat structure of the run's
/// layout report, or measured on a saved `PhysicalBoard` (a state file, or a
/// run's `final-board.state.json`). A KiCad board alone carries neither.
fn group_overlays(target: &str, run: Option<&mut Run>) -> Py<(Vec<GroupOverlay>, RepeatOverlay)> {
    if let Some(run) = run
        && run.report_path.is_some()
    {
        let report = run.report()?;
        if let Some(structure) = report.get("structure")
            && let Some(groups) = structure.get("groups").and_then(Value::as_array)
        {
            return Ok((report_groups(groups)?, report_repeats(structure.get("repeats"))?));
        }
    }
    let board = crate::emi_check::routed_board(target).map_err(|message| {
        PyErr::value_error(format!(
            "--groups needs a plan-layout report with a structure section or a saved PhysicalBoard: {message}"
        ))
    })?;
    let scene = copper_place::scene::Scene::new(&board, copper_place::PlannerOptions::default().policy());
    let poses = copper_pcb::keepouts::placement_map(&board);
    let structure = copper_place::structure::structure_metrics(&scene, &poses);
    let groups = structure
        .groups
        .iter()
        .map(|g| GroupOverlay {
            name: g.name.clone(),
            source: g.source.clone(),
            members: g.member_count,
            fill_ppm: g.fill_ppm,
            bounds: mm_box(g.bounds_nm),
            intruders: g.intruders.iter().map(|i| (i.reference.clone(), mm_box(i.bounds_nm))).collect(),
        })
        .collect();
    Ok((groups, measured_repeats(&structure.repeats)))
}

fn rectangle(bounds: &Window) -> Vec<Point> {
    let [x0, y0, x1, y1] = *bounds;
    vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

fn hits(bounds: &Window, window: &Window) -> bool {
    bounds[0] <= window[2] && window[0] <= bounds[2] && bounds[1] <= window[3] && window[1] <= bounds[3]
}

/// Draw the group overlays on every copper layer (each intruder once per
/// layer) and describe the groups in the window.
fn add_group_overlays(
    scene: &mut Scene,
    (groups, repeats): &(Vec<GroupOverlay>, RepeatOverlay),
    window: &Window,
) -> Vec<String> {
    for layer in scene.copper_layers.clone() {
        for (kind, boxes) in [(REPEAT_CHANNEL, &repeats.channels), (REPEAT_ROW, &repeats.rows)] {
            for (label, bounds) in boxes {
                scene.areas.push(SceneArea {
                    net: label.clone(),
                    layer: layer.clone(),
                    outer: rectangle(bounds),
                    holes: Vec::new(),
                    kind,
                });
            }
        }
    }
    let mut lines = group_lines(scene, groups, window);
    if !repeats.classes.is_empty() {
        let rows = repeats.rows.iter().filter(|(_, bounds)| hits(bounds, window)).count();
        let channels = repeats.channels.iter().filter(|(_, bounds)| hits(bounds, window)).count();
        lines.push(format!(
            "inferred repeats (green boxes are row sets of a repeat class cN; orange dotted boxes are channels, rN their replica set): {} class(es), {} of {} row set(s) and {} of {} channel(s) in window, {} replica set(s)",
            repeats.classes.len(),
            rows,
            repeats.rows.len(),
            channels,
            repeats.channels.len(),
            repeats.replica_sets
        ));
        let limit = 14;
        lines.extend(repeats.classes.iter().take(limit).cloned());
        if repeats.classes.len() > limit {
            lines.push(format!("  ... {} more classes", repeats.classes.len() - limit));
        }
    }
    lines
}

/// Draw the group boxes and intruders and describe the groups in the window.
fn group_lines(scene: &mut Scene, groups: &[GroupOverlay], window: &Window) -> Vec<String> {
    let mut intruders: Vec<(&str, &Window)> = Vec::new();
    for group in groups {
        for (reference, bounds) in &group.intruders {
            if !intruders.iter().any(|(seen, _)| *seen == reference) {
                intruders.push((reference, bounds));
            }
        }
    }
    for layer in scene.copper_layers.clone() {
        for (reference, bounds) in &intruders {
            scene.areas.push(SceneArea {
                net: (*reference).to_owned(),
                layer: layer.clone(),
                outer: rectangle(bounds),
                holes: Vec::new(),
                kind: GROUP_INTRUDER,
            });
        }
        for group in groups {
            scene.areas.push(SceneArea {
                net: group.name.clone(),
                layer: layer.clone(),
                outer: rectangle(&group.bounds),
                holes: Vec::new(),
                kind: GROUP_BOX,
            });
        }
    }
    let visible: Vec<&GroupOverlay> = groups.iter().filter(|g| hits(&g.bounds, window)).collect();
    let count: usize = visible.iter().map(|g| g.intruders.len()).sum();
    let mut lines = vec![format!(
        "placement groups (blue dashed boxes; red boxes are intruding courtyards): {} of {} in window, {count} intrusion(s)",
        visible.len(),
        groups.len()
    )];
    let limit = 14;
    for group in visible.iter().take(limit) {
        let names: Vec<&str> = group.intruders.iter().map(|(r, _)| r.as_str()).collect();
        let shown = if names.is_empty() { String::new() } else { format!(": {}", names.join(", ")) };
        lines.push(format!(
            "  group {} ({}): {} members, fill {}%, {} intruder(s){shown}",
            group.name,
            group.source,
            group.members,
            copper_report::scene::fixed(group.fill_ppm as f64 / 10_000.0, 1),
            names.len()
        ));
    }
    if visible.len() > limit {
        lines.push(format!("  ... {} more groups", visible.len() - limit));
    }
    lines
}

/// `_focus(points)`: frame the densest group when markers spread wider than
/// a readable window.
fn focus(points: &[Point]) -> Py<(Vec<Point>, Option<String>)> {
    let (limit_mm, cluster_mm) = (40.0, 5.0);
    let extent = |values: Vec<f64>| {
        let max = values[1..].iter().fold(values[0], |best, v| if *v > best { *v } else { best });
        let min = values[1..].iter().fold(values[0], |best, v| if *v < best { *v } else { best });
        max - min
    };
    let (width, height) = (extent(points.iter().map(|p| p.0).collect()), extent(points.iter().map(|p| p.1).collect()));
    if width <= limit_mm && height <= limit_mm {
        return Ok((points.to_vec(), None));
    }
    let groups = clusters(points, |p| Ok(vec![*p]), cluster_mm)?;
    let best = groups[0].clone();
    let note = format!(
        "note: markers span {} x {} mm; showing the densest of {} groups ({} of {} markers); use --window to look elsewhere",
        copper_report::scene::fixed(width, 0),
        copper_report::scene::fixed(height, 0),
        groups.len(),
        best.len(),
        points.len()
    );
    Ok((best, Some(note)))
}

/// Length/skew findings concern whole routes; their positions are diagnostic
/// markers, not a sufficient frame for a detour or a distributed match group.
fn budget_frame(scene: &Scene, issue: &copper_report::issues::RunIssue) -> Option<Vec<Point>> {
    if issue.stage != "review"
        || !["DRC-MAX-LENGTH", "DRC-DIFF-SKEW", "DRC-LENGTH-MATCH"].iter().any(|code| py::eq_str(&issue.code, code))
    {
        return None;
    }
    let wanted = |name: &str| issue.nets.iter().any(|net| py::eq_str(net, name));
    let mut points = issue.points.clone();
    for pad in scene.pads.iter().filter(|pad| wanted(&pad.net)) {
        points.push(pad.center);
        points.extend(pad.polygon.iter().copied());
    }
    for track in scene.tracks.iter().filter(|track| wanted(&track.net)) {
        let radius = track.width / 2.0;
        for (x, y) in [track.start, track.end] {
            points.extend([(x - radius, y - radius), (x + radius, y + radius)]);
        }
    }
    for via in scene.vias.iter().filter(|via| wanted(&via.net)) {
        let (x, y) = via.center;
        let radius = via.size / 2.0;
        points.extend([(x - radius, y - radius), (x + radius, y + radius)]);
    }
    (!points.is_empty()).then_some(points)
}

/// `_nets_in_window(scene, window)`.
fn nets_in_window(scene: &Scene, window: &Window) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut add = |net: &str| {
        if !found.iter().any(|seen| seen == net) {
            found.push(net.to_owned());
        }
    };
    scene.pads.iter().filter(|p| inside(p.center, window)).for_each(|p| add(&p.net));
    scene.vias.iter().filter(|v| inside(v.center, window)).for_each(|v| add(&v.net));
    scene.tracks.iter().filter(|t| segment_hits(t.start, t.end, window)).for_each(|t| add(&t.net));
    found
}

/// `_safe_label(label)`.
fn safe_label(label: &str) -> String {
    let mut safe = String::new();
    let mut in_run = false;
    for character in label.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-') {
            safe.push(character);
            in_run = false;
        } else if !in_run {
            safe.push('_');
            in_run = true;
        }
    }
    let safe: String = safe.chars().take(80).collect();
    if safe.is_empty() { "view".to_owned() } else { safe }
}

/// `Path.mkdir(parents=True, exist_ok=True)`.
fn make_directories(path: &str) -> Py<()> {
    match std::fs::create_dir(std::path::Path::new(path)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = paths::parent(path);
            if parent != path {
                make_directories(&parent)?;
            }
            std::fs::create_dir(std::path::Path::new(path))
                .or_else(|error| if paths::is_dir(path) { Ok(()) } else { Err(error) })
                .map_err(|error| PyErr::new("OSError", python_os_error(&error, Some(path), Call::Os)))
        }
        Err(_) if paths::is_dir(path) => Ok(()),
        Err(error) => Err(PyErr::new("OSError", python_os_error(&error, Some(path), Call::Os))),
    }
}

/// `Path.with_suffix(".svg")`.
fn with_svg_suffix(path: &str) -> Py<String> {
    let name = paths::name(path);
    if name.is_empty() || name == "." {
        return Err(PyErr::value_error(format!(
            "{}('{path}') has an empty name",
            if cfg!(windows) { "WindowsPath" } else { "PosixPath" }
        )));
    }
    let stem = paths::stem(path);
    Ok(paths::with_name(path, &format!("{stem}.svg")))
}

fn values(items: &[String]) -> Vec<Value> {
    items.iter().map(|item| Value::from(item.as_str())).collect()
}

/// `list(dict.fromkeys(values))`.
fn unique(values: Vec<Value>) -> Py<Vec<Value>> {
    let mut kept: Vec<Value> = Vec::new();
    for value in values {
        py::hashable(&value)?;
        if !kept.iter().any(|seen| py::eq(seen, &value)) {
            kept.push(value);
        }
    }
    Ok(kept)
}

/// `--emi-field`: the near-field map of the hot loop behind `issue`, in place of the layer panels.
fn emi_field_view(
    run: &mut Run,
    scene: &Scene,
    issue: &copper_report::issues::RunIssue,
    options: &Options,
) -> Py<(String, Vec<String>)> {
    let fail = |message: String| PyErr::value_error(message);
    if issue.stage != "emi" || !py::eq_str(&issue.code, "EMI-HOT-LOOP") {
        return Err(fail(format!(
            "--emi-field needs an EMI-HOT-LOOP issue; {} is {} (list them with `copper issues RUN --stage emi`)",
            issue.id,
            py::text(&issue.code)
        )));
    }
    let report = run.report()?;
    let section = report.get("emi").ok_or_else(|| fail("the report has no emi section".to_owned()))?;
    let finding = copper_report::issues::emi_finding(report, &issue.id)
        .ok_or_else(|| fail(format!("issue {} is not in the report's emi section", issue.id)))?;
    let map = copper_report::emi_field::hot_loop_field(
        finding,
        section,
        scene,
        options.field_height_mm,
        copper_report::emi_field::DEFAULT_STEP_MM,
    )
    .map_err(fail)?;
    let svg = copper_report::emi_field::field_svg(&issue.id, &[copper_report::emi_field::field_picture(&map)]);
    let output = match &options.output {
        Some(output) => output.clone(),
        None => paths::join(&paths::join("build", "views"), &format!("{}_field.svg", safe_label(&issue.id))),
    };
    make_directories(&paths::parent(&output))?;
    let output = with_svg_suffix(&output)?;
    copper_json::text::write_text(std::path::Path::new(&output), &svg)
        .map_err(|error| paths::os_error(&error, &output))?;
    let mut lines = vec![
        format!("issue {}: {}", issue.id, py::text(&issue.title)),
        format!(
            "emi near-field map of the hot loop of {}: |H| in dB(uA/m) {} mm above the top copper, maximum {:.1} dB(uA/m), {} cells of {:.2} mm; screening estimate, not a field prediction",
            map.cell,
            copper_report::scene::fixed(map.height_mm, 2),
            map.max_db,
            map.grid.nx * map.grid.ny,
            map.grid.step * 1e3
        ),
        "quasi-static, hot-loop current only (one static current: the finding's own amplitude, I_out + dI/2 at a declared operating point or the current limit, or per ampere when undeclared; the scenario is named on the map); the inductor's own field is NOT included (coverage unsupported EMI-FIELD:inductor); ideal ground plane by images".to_owned(),
    ];
    for victim in map.victims.iter().take(8) {
        lines.push(format!(
            "field at {} pad {}: {:.1} dB(uA/m), {:.1} mm from the loop",
            victim.name, victim.pad, victim.level_db, victim.distance_mm
        ));
    }
    Ok((output, lines))
}

fn view(options: &Options) -> Py<(String, Vec<String>)> {
    let target = &options.target;
    let as_run = (paths::is_dir(target) || paths::suffix(target) == ".json") && !is_state_file(target);
    let mut run: Option<Run> = if as_run { Some(load_run(target)?) } else { None };
    if options.margin < 0.0 {
        return Err(PyErr::value_error("--margin must be zero or positive"));
    }
    let mut notes: Vec<String> = Vec::new();
    if let Some(run) = &mut run
        && run.report_path.is_some()
    {
        let report = run.report()?;
        if report.get("placement_failure").is_some() {
            if let Some(note) = report.get("note").and_then(Value::as_str) {
                notes.push(note.to_owned());
            }
        }
    }
    if options.filled && run.as_ref().is_some_and(|run| run.filled_board_path.is_none()) {
        notes.push("note: no refilled native board in this run; showing saved geometry without refill".to_owned());
    }
    let mut scene = match run.as_mut() {
        Some(run) => run.scene(options.filled)?,
        None if paths::suffix(target) == ".kicad_pcb" => scene_from_kicad_pcb(target)?,
        None => scene_of_state(target)?,
    };
    let mut nets: Vec<Value> = values(&options.nets);
    let mut markers: Vec<Point> = Vec::new();
    let mut issue_layers: Vec<Value> = Vec::new();
    let window: Window;
    let label: String;
    let mut emi_loop: Option<copper_report::view::EmiLoop> = None;
    let groups = if options.groups { Some(group_overlays(target, run.as_mut())?) } else { None };
    if let Some(issue_id) = &options.issue {
        let Some(run) = run.as_mut() else {
            return Err(PyErr::value_error("--issue needs a run directory or report"));
        };
        let issues = run_issues(run, options.cluster_mm)?;
        let issue = find_issue(&issues, issue_id)?;
        if options.emi_field {
            return emi_field_view(run, &scene, issue, options);
        }
        if issue.stage == "native" && run.filled_board_path.is_some() && !options.filled {
            // Native findings describe the refilled board.
            scene = run.scene(true)?;
            notes.push("note: native finding drawn on the run's refilled board".to_owned());
        }
        // An outline (an EMI hot loop) is drawn as an area; its vertices are no markers.
        markers = if issue.outline.is_empty() { issue.points.clone() } else { Vec::new() };
        let route_frame =
            budget_frame(&scene, issue).or_else(|| (!issue.outline.is_empty()).then(|| issue.outline.clone()));
        if markers.is_empty() && route_frame.is_none() {
            if issue.nets.len() > 8 {
                return Err(PyErr::value_error(format!(
                    "issue {} has no position and {} nets; view one with --net, e.g. --net {}",
                    issue.id,
                    issue.nets.len(),
                    py::text(&issue.nets[0])
                )));
            }
            for net in &issue.nets {
                py::hashable(net)?;
            }
            markers = scene
                .pads
                .iter()
                .filter(|p| issue.nets.iter().any(|n| py::eq_str(n, &p.net)))
                .map(|p| p.center)
                .collect();
        }
        if markers.is_empty() && route_frame.is_none() {
            return Err(PyErr::value_error(format!(
                "issue {} has no position; try --net with one of its nets",
                issue.id
            )));
        }
        let (framed, spread) = match route_frame {
            Some(points) => (points, None),
            None => focus(&markers)?,
        };
        notes.extend(spread);
        window = window_around(&framed, options.margin)?;
        let present = nets_in_window(&scene, &window);
        let mut shown = Vec::new();
        for net in &issue.nets {
            py::hashable(net)?;
            if present.iter().any(|candidate| py::eq_str(net, candidate)) {
                shown.push(net.clone());
            }
        }
        shown.truncate(8);
        nets = if shown.is_empty() { issue.nets.iter().take(8).cloned().collect() } else { shown };
        issue_layers = issue
            .layers
            .iter()
            .filter(|layer| scene.copper_layers.iter().any(|c| py::eq_str(layer, c)))
            .cloned()
            .collect();
        // The traced path of an EMI hot loop is drawn solid or dashed per layer; a run whose section predates the
        // stored path keeps the filled pad-centre outline.
        if !issue.outline.is_empty() && issue.stage == "emi" {
            emi_loop = run
                .report()
                .ok()
                .and_then(|report| copper_report::issues::emi_finding(report, &issue.id))
                .and_then(|finding| copper_report::view::EmiLoop::from_finding(finding, &scene));
            if emi_loop.is_some() {
                notes.push("emi hot loop (screening estimate of the traced loop, not EMC qualification): solid on the component layer, dashed on another layer, circles are vias".to_owned());
            }
        }
        if !issue.outline.is_empty() && emi_loop.is_none() {
            let drawn: Vec<&String> = if issue.layers.is_empty() {
                scene.copper_layers.iter().collect()
            } else {
                scene.copper_layers.iter().filter(|c| issue.layers.iter().any(|l| py::eq_str(l, c))).collect()
            };
            let drawn = if drawn.is_empty() { scene.copper_layers.iter().collect() } else { drawn };
            for layer in drawn {
                scene.areas.push(SceneArea {
                    net: String::new(),
                    layer: layer.clone(),
                    outer: issue.outline.clone(),
                    holes: Vec::new(),
                    kind: EMI_LOOP,
                });
            }
        }
        notes.insert(0, format!("issue {}: {}", issue.id, py::text(&issue.title)));
        label = issue.id.clone();
    } else if let Some(text) = &options.window {
        let mut parsed = Vec::new();
        for piece in text.split(',') {
            parsed.push(python_float(piece).ok_or_else(|| {
                PyErr::value_error(format!("could not convert string to float: {}", pypath::repr(piece)))
            })?);
        }
        if parsed.len() != 4 || parsed[2] <= parsed[0] || parsed[3] <= parsed[1] {
            return Err(PyErr::value_error("--window needs x0,y0,x1,y1 with x1 > x0 and y1 > y0"));
        }
        window = [parsed[0], parsed[1], parsed[2], parsed[3]];
        label = "window".to_owned();
    } else if let Some(pad) = &options.pad {
        let (reference, number) = pad.rsplit_once('.').unwrap_or(("", pad));
        let pads = scene.pad(reference, number);
        if pads.is_empty() {
            return Err(PyErr::value_error(format!("no pad {pad} in {}", scene.source)));
        }
        let corners: Vec<Point> = pads.iter().flat_map(|p| p.polygon.iter().copied()).collect();
        window = window_around(&corners, options.margin)?;
        label = pad.clone();
        if nets.is_empty() {
            nets = pads.iter().filter(|p| !p.net.is_empty()).map(|p| Value::from(p.net.as_str())).collect();
        }
    } else if let Some(component) = &options.component {
        let pads: Vec<_> = scene.pads.iter().filter(|p| &p.reference == component).collect();
        if pads.is_empty() {
            return Err(PyErr::value_error(format!("no component {component} in {}", scene.source)));
        }
        let corners: Vec<Point> = pads.iter().flat_map(|p| p.polygon.iter().copied()).collect();
        window = window_around(&corners, options.margin)?;
        label = component.clone();
    } else if let Some((groups, repeats)) = groups.as_ref().filter(|_| options.nets.is_empty()) {
        let mut corners: Vec<Point> = groups.iter().flat_map(|g| rectangle(&g.bounds)).collect();
        corners.extend(repeats.corners());
        if corners.is_empty() {
            return Err(PyErr::value_error(format!(
                "no placement group with two or more placed members and no inferred repeat structure in {target}"
            )));
        }
        window = window_around(&corners, options.margin)?;
        label = "groups".to_owned();
    } else {
        let wanted = &options.nets;
        let mut points: Vec<Point> = scene.pads.iter().filter(|p| wanted.contains(&p.net)).map(|p| p.center).collect();
        points.extend(scene.tracks.iter().filter(|t| wanted.contains(&t.net)).map(|t| t.start));
        if points.is_empty() {
            return Err(PyErr::value_error(format!("no copper on net(s) {}", wanted.join(", "))));
        }
        window = window_around(&points, options.margin)?;
        label = wanted.join("_");
    }
    nets.extend(values(&options.highlight));
    let nets = unique(nets)?;
    let layers: Vec<String> = match options.layers.as_str() {
        "auto" => {
            let auto = layers_in_window(&scene, &window, &nets)?;
            scene
                .copper_layers
                .iter()
                .filter(|layer| auto.contains(layer) || issue_layers.iter().any(|value| py::eq_str(value, layer)))
                .cloned()
                .collect()
        }
        "all" => scene.copper_layers.clone(),
        listed => {
            let layers: Vec<String> = listed
                .split(',')
                .map(|item| item.trim_matches(python_isspace).to_owned())
                .filter(|item| !item.is_empty())
                .collect();
            if layers.is_empty() {
                return Err(PyErr::value_error("--layers needs auto, all or at least one copper layer"));
            }
            let unknown: Vec<&str> =
                layers.iter().filter(|layer| !scene.copper_layers.contains(layer)).map(String::as_str).collect();
            if !unknown.is_empty() {
                return Err(PyErr::value_error(format!(
                    "unknown layer(s) {}; board has {}",
                    unknown.join(", "),
                    scene.copper_layers.join(", ")
                )));
            }
            layers
        }
    };
    let mut reference_overlay = None;
    if let Some(reference) = &options.reference {
        let Some(align) = options.align.as_deref().filter(|align| !align.is_empty()) else {
            return Err(PyErr::value_error("--reference needs --align REF[:REF_IN_REFERENCE]"));
        };
        let (ours, theirs) = align.split_once(':').unwrap_or((align, ""));
        let reference_scene = scene_from_kicad_pcb(reference)?;
        let alignment = align_reference(&reference_scene, if theirs.is_empty() { ours } else { theirs }, &scene, ours)?;
        reference_overlay = Some((reference_scene, alignment));
    }
    let output = match &options.output {
        Some(output) => output.clone(),
        None => paths::join(&paths::join("build", "views"), &format!("{}.svg", safe_label(&label))),
    };
    let group_lines = match &groups {
        Some(groups) => add_group_overlays(&mut scene, groups, &window),
        None => Vec::new(),
    };
    let request = ViewRequest { window, layers, highlight: nets, markers };
    let colors = net_colors(&request.highlight)?;
    let mut lines = legend(&scene, &request, &colors, reference_overlay.as_ref().map(|(_, alignment)| alignment));
    lines.extend(group_lines);
    make_directories(&paths::parent(&output))?;
    let output = with_svg_suffix(&output)?;
    copper_json::text::write_text(
        std::path::Path::new(&output),
        &svg_with_loop(
            &scene,
            &request,
            &colors,
            reference_overlay.as_ref().map(|(scene, alignment)| (scene, alignment)),
            emi_loop.as_ref(),
        ),
    )
    .map_err(|error| paths::os_error(&error, &output))?;
    lines.push(SVG_NOTE.to_owned());
    let lines = if options.issue.is_some() {
        let mut ordered: Vec<String> = notes.iter().take(1).cloned().collect();
        ordered.extend(lines);
        ordered.extend(notes.iter().skip(1).cloned());
        ordered
    } else {
        lines.extend(notes);
        lines
    };
    Ok((output, lines))
}

pub fn run(arguments: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let usage_error = |err: &mut dyn Write, message: &str| {
        let _ = writeln!(err, "{USAGE}\ncopper view: error: {message}");
        2
    };
    let options = [
        value("--issue"),
        value("--net"),
        value("--pad"),
        value("--component"),
        value("--window"),
        value("--highlight"),
        value("--layers"),
        value("--margin"),
        value("--cluster-mm"),
        flag("--filled"),
        flag("--emi-field"),
        value("--field-height"),
        value("--reference"),
        value("--align"),
        flag("--groups"),
        short_value("--output", "-o"),
        flag("--json"),
    ];
    let parsed = match option_parser::parse_report(arguments, &options) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            let _ = writeln!(
                out,
                "{USAGE}\n\nrender a board window per copper layer: an issue, net, pad, component or explicit window\n\nWrites SVG. --filled selects the run's saved native board; it does not refill.\nSaved fills are translucent; unfilled zones are dashed outlines. Rule-area keepouts are not shown.\n--reference overlays aligned copper in magenta, matching KiCad layer names; stackup roles and side swaps are not inferred.\n--groups draws each placement group's bounding box and marks intruding courtyards, and draws the inferred repeat structure (row sets of repeat classes in green, channels dotted in orange), from a plan-layout report or a saved PhysicalBoard; alone it frames all of them."
            );
            crate::help::options(out, "view");
            return 0;
        }
        Err(message) => return usage_error(err, &message),
    };
    // The picks are mutually exclusive and one is required; --net may repeat.
    let mut picked: Vec<&str> = Vec::new();
    for (name, _) in &parsed.options {
        if PICKS.contains(name) && !picked.contains(name) {
            picked.push(name);
        }
    }
    match picked.as_slice() {
        [] if parsed.flag("--groups") => {}
        [] => return usage_error(err, &format!("one of the arguments {} is required", PICKS.join(" "))),
        [_] => {}
        [first, second, ..] => {
            return usage_error(err, &format!("argument {second}: not allowed with argument {first}"));
        }
    }
    let number = |name: &str, default: f64| -> Result<f64, String> {
        match parsed.value(name) {
            None => Ok(default),
            Some(value) => {
                argument_float(value).ok_or_else(|| format!("argument {name}: invalid float value: '{value}'"))
            }
        }
    };
    let (margin, cluster_mm) = match (number("--margin", 1.5), number("--cluster-mm", 3.0)) {
        (Ok(margin), Ok(cluster)) => (margin, cluster),
        (Err(message), _) | (_, Err(message)) => return usage_error(err, &message),
    };
    let field_height_mm = match parsed.value("--field-height") {
        None => copper_report::emi_field::DEFAULT_HEIGHT_MM,
        Some(_) if !parsed.flag("--emi-field") => {
            return usage_error(err, "argument --field-height: needs --emi-field");
        }
        Some(text) => match text
            .trim()
            .strip_suffix("mm")
            .unwrap_or(text.trim())
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            Some(height) => height,
            None => return usage_error(err, &format!("argument --field-height: invalid length: '{text}' (e.g. 1mm)")),
        },
    };
    if parsed.flag("--emi-field") && parsed.value("--issue").is_none() {
        return usage_error(err, "argument --emi-field: needs --issue ID (an EMI-HOT-LOOP issue of a run)");
    }
    let target = match parsed.positionals.as_slice() {
        [target] => pypath::display(target),
        [] => return usage_error(err, "the following arguments are required: target"),
        [_, extra, ..] => return usage_error(err, &format!("unrecognized arguments: {extra}")),
    };
    let nets = parsed.owned_values("--net");
    let options = Options {
        target,
        issue: parsed.value("--issue").map(str::to_owned),
        nets,
        pad: parsed.value("--pad").map(str::to_owned),
        component: parsed.value("--component").map(str::to_owned),
        window: parsed.value("--window").map(str::to_owned),
        highlight: parsed.owned_values("--highlight"),
        layers: parsed.value("--layers").unwrap_or("auto").to_owned(),
        margin,
        cluster_mm,
        filled: parsed.flag("--filled"),
        emi_field: parsed.flag("--emi-field"),
        field_height_mm,
        reference: parsed.value("--reference").map(pypath::display),
        align: parsed.value("--align").map(str::to_owned),
        groups: parsed.flag("--groups"),
        output: parsed.value("--output").map(pypath::display),
    };
    match view(&options) {
        Ok((image, lines)) => {
            let rendered = if parsed.flag("--json") {
                let document = Object::from([
                    ("image".to_owned(), Value::from(image)),
                    ("legend".to_owned(), Value::Array(lines.into_iter().map(Value::from).collect())),
                ]);
                Dumps::compact().dumps(&Value::Object(document))
            } else {
                format!("image: {image}\n{}", lines.join("\n"))
            };
            let _ = text::print(out, &rendered);
            0
        }
        Err(error) => report_failure(out, err, "view", "VIEW ERROR", &error, &["OSError", "ValueError", "KeyError"]),
    }
}
