//! `copper emi-check --fullwave`: the region full-wave model of each buck or boost cell's hot loop
//! (`copper-fullwave`), attached to the cell's `EMI-HOT-LOOP` finding as `measures.fullwave`
//! and a `fullwave:` line, with an `EMI-FULLWAVE:<cell>` coverage entry. Never part of the default
//! run: one solver run per cell takes tens of seconds to minutes.

use std::io::Write;

use copper_drc::emi::loop_model::{LoopId, LoopKind};
use copper_drc::emi::{EmiCheckReport, EmiFinding};
use copper_drc::{Coverage, CoverageStatus};
use copper_fullwave::hotloop::{
    HotLoopInput, HotLoopOptions, HotLoopResult, MESH_SENSITIVITY_FLOOR_PCT, extract_hot_loop, find_switch_pad,
};
use copper_fullwave::solve::PartialRun;
use copper_fullwave::{Budget, Fidelity};
use copper_json::{Object, Value};
use copper_pcb::board::PhysicalBoard;

/// What the command line chose.
#[derive(Clone, Debug)]
pub struct Options {
    pub fidelity: Fidelity,
    /// The longest estimated run, seconds; a larger model is refused.
    pub budget_seconds: Option<f64>,
    /// Window margin around the loop, millimetres.
    pub margin_mm: Option<f64>,
    /// Explicit external capacitor PEC fixture height, millimetres.
    pub capacitor_height_mm: Option<f64>,
    pub source_height_mm: Option<f64>,
    /// Run one mesh only (no convergence estimate).
    pub single_mesh: bool,
    /// Pours from the zone outlines minus clearances instead of the native fill.
    pub zone_outline: bool,
}

fn put(object: &mut Object, key: &str, value: Value) {
    object.insert(key.to_owned(), value);
}

fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.as_str())).collect())
}

fn round(value: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (value * k).round() / k
}

/// `measures.fullwave.ring_fit`: the evidence for the ring-down fit of an undecayed record, and the limits
/// it was held to. `null` when the record decayed (no fit was needed).
fn ring_fit_value(check: Option<&copper_fullwave::fit::FitCheck>) -> Value {
    use copper_fullwave::fit::{GROWTH_LIMIT, HOLDOUT_ERROR_LIMIT, HOLDOUT_FRACTION, PASSIVITY_LIMIT, SPREAD_LIMIT};
    let Some(c) = check else { return Value::Null };
    let mut o = Object::new();
    put(&mut o, "accepted", Value::Bool(c.accepted()));
    put(&mut o, "withheld_fraction", Value::from(HOLDOUT_FRACTION));
    let hold = c.holdout.as_ref();
    put(&mut o, "withheld_ns", hold.map_or(Value::Null, |h| Value::from(round(h.held_s * 1e9, 3))));
    put(&mut o, "withheld_error_pct", hold.map_or(Value::Null, |h| Value::from(round(100.0 * h.error(), 3))));
    put(&mut o, "withheld_error_current_pct", hold.map_or(Value::Null, |h| Value::from(round(100.0 * h.error_i, 3))));
    put(&mut o, "withheld_error_voltage_pct", hold.map_or(Value::Null, |h| Value::from(round(100.0 * h.error_v, 3))));
    put(&mut o, "orders_spread_pct", Value::from(round(100.0 * c.spread, 3)));
    put(&mut o, "unstable_poles", Value::from(c.unstable_poles as i64));
    put(&mut o, "max_pole_growth", Value::from(round(c.max_growth, 4)));
    put(&mut o, "min_re_z_over_abs_z", Value::from(round(c.min_re_z_ratio, 4)));
    put(&mut o, "limit_withheld_error_pct", Value::from(100.0 * HOLDOUT_ERROR_LIMIT));
    put(&mut o, "limit_orders_spread_pct", Value::from(100.0 * SPREAD_LIMIT));
    put(&mut o, "limit_pole_growth", Value::from(GROWTH_LIMIT));
    put(&mut o, "limit_re_z_over_abs_z", Value::from(-PASSIVITY_LIMIT));
    put(&mut o, "violations", strings(&c.violations));
    Value::Object(o)
}

/// `measures.fullwave` of a finding.
fn result_value(r: &HotLoopResult) -> Value {
    let mut o = Object::new();
    put(&mut o, "inductance_nh", Value::from(round(r.inductance_nh, 3)));
    put(&mut o, "closed_form_nh", r.closed_form_nh.map_or(Value::Null, Value::from));
    put(&mut o, "ratio", r.ratio.map_or(Value::Null, |v| Value::from(round(v, 3))));
    put(&mut o, "band_mhz", Value::Array(vec![Value::from(r.band_mhz[0]), Value::from(r.band_mhz[1])]));
    put(&mut o, "flatness", Value::from(round(r.flatness, 4)));
    put(&mut o, "inductance_500mhz_nh", r.inductance_500mhz_nh.map_or(Value::Null, |v| Value::from(round(v, 3))));
    put(&mut o, "resonance_mhz", r.resonance_mhz.map_or(Value::Null, |v| Value::from(round(v, 1))));
    put(&mut o, "resistance_ohm", r.resistance_ohm.map_or(Value::Null, |v| Value::from(round(v, 4))));
    put(&mut o, "cells", Value::from(r.cells as i64));
    put(&mut o, "steps", Value::from(r.steps as i64));
    put(&mut o, "seconds", Value::from(round(r.seconds, 1)));
    put(&mut o, "converged", Value::Bool(r.converged));
    put(&mut o, "fidelity", Value::from(r.fidelity.name()));
    put(&mut o, "margin_mm", Value::from(round(r.margin_mm, 2)));
    put(&mut o, "flags", strings(&r.flags));
    put(&mut o, "solver", Value::from(r.solver.as_str()));
    put(&mut o, "port", Value::from(r.port.as_str()));
    put(&mut o, "notes", strings(&r.notes));
    let model: Vec<String> = r.description.lines().map(str::to_owned).collect();
    put(&mut o, "model", strings(&model));
    // Numerical sensitivity (mesh), named as such: the difference between the two meshes run, and the sensitivity
    // built from it and the observed scatter floor. The sensitivity is null, with the reason, for a record that did
    // not decay and was not completed by a stable fit. The model's own omissions are `not_modelled`.
    put(&mut o, "status", Value::from(r.status.name()));
    put(&mut o, "status_reasons", strings(&r.status_reasons));
    put(&mut o, "inductance_lowest_nh", r.inductance_lowest_nh.map_or(Value::Null, |v| Value::from(round(v, 3))));
    put(&mut o, "lowest_frequency_mhz", Value::from(round(r.lowest_frequency_mhz, 3)));
    put(&mut o, "ring_fit", ring_fit_value(r.fit_check.as_ref()));
    put(&mut o, "mesh_difference_pct", r.mesh_difference_pct.map_or(Value::Null, |v| Value::from(round(v, 2))));
    put(&mut o, "mesh_sensitivity_pct", r.mesh_sensitivity_pct.map_or(Value::Null, |v| Value::from(round(v, 1))));
    put(
        &mut o,
        "mesh_sensitivity_unavailable",
        r.mesh_sensitivity_unavailable.as_deref().map_or(Value::Null, Value::from),
    );
    put(&mut o, "mesh_sensitivity_floor_pct", Value::from(MESH_SENSITIVITY_FLOOR_PCT));
    put(
        &mut o,
        "mesh_sensitivity_basis",
        Value::from(
            "larger of the difference between the two meshes run and the floor, the scatter of L over eleven mesh variants of the placed emi_buck loop; a sensitivity of the number to the discretisation, not an accuracy",
        ),
    );
    put(&mut o, "not_modelled", strings(&r.not_modelled));
    put(&mut o, "inductance_static_nh", r.inductance_static_nh.map_or(Value::Null, |v| Value::from(round(v, 3))));
    put(&mut o, "flatness_static", r.flatness_static.map_or(Value::Null, |v| Value::from(round(v, 4))));
    put(&mut o, "port_strap_nh", r.port_strap_nh.map_or(Value::Null, |v| Value::from(round(v, 3))));
    let meshes = r
        .meshes
        .iter()
        .map(|m| {
            let mut mo = Object::new();
            put(&mut mo, "role", Value::from(m.role));
            put(&mut mo, "refine_cell_mm", Value::from(round(m.refine_cell_mm, 3)));
            put(&mut mo, "cells", Value::from(m.cells as i64));
            put(&mut mo, "steps", Value::from(m.steps as i64));
            put(&mut mo, "expected_steps", Value::from(m.expected_steps as i64));
            put(&mut mo, "seconds", Value::from(round(m.seconds, 1)));
            put(&mut mo, "converged", Value::Bool(m.converged));
            put(&mut mo, "inductance_nh", Value::from(round(m.inductance_nh, 3)));
            Value::Object(mo)
        })
        .collect();
    put(&mut o, "meshes", Value::Array(meshes));
    put(&mut o, "smallest_cell_mm", Value::from(round(r.smallest_cell_mm, 3)));
    put(&mut o, "max_grading_ratio", Value::from(round(r.max_grading_ratio, 2)));
    put(&mut o, "grading_ratio_violations", Value::from(r.ratio_violations as i64));
    Value::Object(o)
}

/// `measures.fullwave` of a finding whose run the wall-clock guard stopped.
fn exceeded_value(p: &PartialRun) -> Value {
    let mut o = Object::new();
    put(&mut o, "status", Value::from("budget_exceeded"));
    put(&mut o, "inductance_nh", Value::Null);
    put(&mut o, "cells", Value::from(p.cells as i64));
    put(&mut o, "steps", Value::from(p.steps as i64));
    put(&mut o, "expected_steps", Value::from(p.expected_steps as i64));
    put(&mut o, "simulated_ns", Value::from(round(p.simulated_ns, 3)));
    put(&mut o, "seconds", Value::from(round(p.seconds, 1)));
    put(&mut o, "limit_seconds", Value::from(round(p.limit_seconds, 1)));
    put(&mut o, "energy_db", Value::from(round(p.energy_db, 1)));
    put(&mut o, "flags", strings(&["budget_exceeded".to_owned()]));
    Value::Object(o)
}

fn text_line(r: &HotLoopResult) -> String {
    let mut text = format!(
        "hot-loop inductance {:.2} nH over {:.0}-{:.0} MHz (flat to {:.1} %)",
        r.inductance_nh,
        r.band_mhz[0],
        r.band_mhz[1],
        100.0 * r.flatness
    );
    match r.mesh_sensitivity_pct {
        Some(s) => text.push_str(&format!(
            ", mesh sensitivity {s:.0} % (a sensitivity to the mesh, not an accuracy; the omissions are listed in not_modelled)"
        )),
        None => text.push_str(&format!(
            ", INDICATIVE only: {}",
            r.mesh_sensitivity_unavailable.as_deref().unwrap_or("no mesh sensitivity is stated")
        )),
    }
    match r.mesh_difference_pct {
        Some(e) => text.push_str(&format!(" (two meshes differ by {e:.1} %, from {} meshes)", r.meshes.len())),
        None => text.push_str(" (single mesh: no mesh difference)"),
    }
    if let Some(l) = r.inductance_static_nh {
        text.push_str(&format!(", static inductance (resonance factor removed) {l:.2} nH"));
    }
    if let Some(l) = r.port_strap_nh {
        text.push_str(&format!(", port strap bias {l:.2} nH"));
    }
    match (r.closed_form_nh, r.ratio) {
        (Some(c), Some(ratio)) => {
            text.push_str(&format!(", closed form {c:.2} nH (full wave / closed form {ratio:.2})"))
        }
        _ => text.push_str(", no closed-form value to compare"),
    }
    if let Some(f) = r.resonance_mhz {
        text.push_str(&format!(", first resonance {f:.0} MHz"));
    }
    text.push_str(&format!(
        "; {} cells, {} steps, {:.0} s, {} fidelity, window margin {:.1} mm; capacitor and diode shorted, switch is the port; flags: {}; screening evidence",
        r.cells,
        r.steps,
        r.seconds,
        r.fidelity.name(),
        r.margin_mm,
        r.flags.join(", ")
    ));
    text
}

fn cover(report: &mut EmiCheckReport, cell: &str, status: CoverageStatus, detail: String) {
    report.coverage.push(Coverage { check: format!("EMI-FULLWAVE:{cell}"), status, required: false, detail });
}

/// Run the full-wave extraction for every `EMI-HOT-LOOP` finding of `report`.
pub fn apply(board: &PhysicalBoard, report: &mut EmiCheckReport, options: &Options, progress: &mut dyn Write) {
    apply_external(board, report, options, progress);
    let topologies: Vec<(String, String)> = report
        .cells
        .iter()
        .map(|c| (c.controller.clone(), c.value.get("topology").and_then(Value::as_str).unwrap_or("").to_owned()))
        .collect();
    let switch_nets: Vec<(String, Vec<String>)> = report
        .cells
        .iter()
        .map(|c| {
            let nets = c
                .value
                .get("switch_nets")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            (c.controller.clone(), nets)
        })
        .collect();
    let mut new_coverage = Vec::new();
    let mut seen_loops = 0;
    for finding in report.findings.iter_mut().filter(|f| f.finding.code == "EMI-HOT-LOOP") {
        seen_loops += 1;
        let Some(cell) = finding.cell.clone() else { continue };
        let topology = topologies.iter().find(|(c, _)| *c == cell).map(|(_, t)| t.clone()).unwrap_or_default();
        if topology == "buck_boost" {
            continue;
        }
        let id = match LoopId::from_finding(finding) {
            Ok(id) => id,
            Err(detail) => {
                new_coverage.push(Coverage {
                    check: format!("EMI-FULLWAVE:{cell}"),
                    status: CoverageStatus::Failed,
                    required: false,
                    detail,
                });
                continue;
            }
        };
        let key = |status, detail: String| {
            let name = id.key();
            Coverage { check: format!("EMI-FULLWAVE:{name}"), status, required: false, detail }
        };
        // The elevated fixtures are an assumption of the external buck-boost network only; a buck or boost loop runs
        // with its standard fixture and says so.
        let heights_note = (options.capacitor_height_mm.is_some() || options.source_height_mm.is_some()).then(|| {
            format!(
                "; --fullwave-capacitor-height and --fullwave-source-height apply only to the external buck-boost network: this {} loop used its standard fixture",
                if topology == "boost" { "boost" } else { "buck" }
            )
        });
        if id.kind != LoopKind::Standard || !supported_topology(&topology) {
            new_coverage.push(key(CoverageStatus::Unsupported, unsupported_message(&topology)));
            continue;
        }
        let input = match HotLoopInput::from_finding(finding, &topology) {
            Ok(mut input) => {
                // A synchronous cell's four-pad loop does not name the switch pad; the port needs it.
                if let Some((_, nets)) = switch_nets.iter().find(|(c, _)| *c == cell) {
                    input.switch_pad = find_switch_pad(board, &input, nets);
                }
                input
            }
            Err(error) => {
                new_coverage.push(key(CoverageStatus::Failed, error.to_string()));
                continue;
            }
        };
        let mut hot = HotLoopOptions {
            fidelity: options.fidelity,
            convergence: !options.single_mesh,
            native_fills: !options.zone_outline,
            ..HotLoopOptions::default()
        };
        if let Some(seconds) = options.budget_seconds {
            hot.budget = Budget { max_seconds: seconds, ..Budget::default() };
        }
        if let Some(mm) = options.margin_mm {
            hot.margin_nm = (mm * 1e6).round() as i64;
        }
        let _ = writeln!(
            progress,
            "full-wave: cell {cell}, {} fidelity ({})",
            options.fidelity.name(),
            if options.single_mesh { "one mesh" } else { "two meshes when the budget allows" }
        );
        match extract_hot_loop(board, &input, &hot) {
            Ok(result) => {
                attach(finding, &result);
                new_coverage.push(key(
                    CoverageStatus::Executed,
                    format!(
                        "{}; port: {}; approximations: {}{}",
                        text_line(&result),
                        result.port,
                        result.notes.join("; "),
                        heights_note.as_deref().unwrap_or("")
                    ),
                ));
            }
            Err(copper_fullwave::Error::NotSupported(reason)) => {
                new_coverage.push(key(CoverageStatus::Unsupported, reason));
            }
            Err(copper_fullwave::Error::BudgetExceeded(partial)) => {
                finding.measures.insert("fullwave".to_owned(), exceeded_value(&partial));
                new_coverage.push(key(CoverageStatus::Failed, partial.to_string()));
            }
            Err(error) => {
                new_coverage.push(key(CoverageStatus::Failed, error.to_string()));
            }
        }
    }
    if seen_loops == 0 {
        cover(
            report,
            "none",
            CoverageStatus::NotApplicable,
            "no EMI-HOT-LOOP finding: no hot loop could be built".to_owned(),
        );
    }
    report.coverage.extend(new_coverage);
}

/// The topologies of a standard hot loop the full-wave model is defined for: buck (asynchronous and synchronous, and a
/// cell of unknown topology, which `emi-check` treats as a buck) and boost (asynchronous and synchronous).
pub fn supported_topology(topology: &str) -> bool {
    matches!(topology, "buck" | "boost" | "")
}

/// The coverage detail of a loop the full-wave model is not defined for.
pub fn unsupported_message(topology: &str) -> String {
    format!(
        "the full-wave hot-loop extraction is defined for buck and boost cells (asynchronous and synchronous); this loop belongs to a {} cell",
        if topology.is_empty() { "cell of unknown topology".to_owned() } else { topology.to_owned() }
    )
}

/// External networks use native validated geometry and their own report contract;
/// neither the buck port builder nor its calibrated sensitivity floor applies.
fn apply_external(board: &PhysicalBoard, report: &mut EmiCheckReport, options: &Options, progress: &mut dyn Write) {
    use copper_extract::{board::board_model, fullwave};
    let cells: Vec<_> = report
        .cells
        .iter()
        .filter(|c| c.value.get("topology").and_then(Value::as_str) == Some("buck_boost"))
        .map(|c| c.controller.clone())
        .collect();
    let inputs: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.finding.code == "EMI-HOT-LOOP" && f.cell.as_ref().is_some_and(|c| cells.contains(c)))
        .map(|f| (f.cell.clone().expect("cell"), HotLoopInput::from_finding(f, "buck_boost")))
        .collect();
    let mut filled = None;
    let mut results: std::collections::BTreeMap<String, std::result::Result<fullwave::Result, copper_fullwave::Error>> =
        std::collections::BTreeMap::new();
    let mut coverage = Vec::new();
    for finding in report
        .findings
        .iter_mut()
        .filter(|f| f.finding.code == "EMI-HOT-LOOP" && f.cell.as_ref().is_some_and(|c| cells.contains(c)))
    {
        let cell = finding.cell.clone().expect("cell");
        let id = match LoopId::from_finding(finding) {
            Ok(id) => id,
            Err(error) => {
                coverage.push(Coverage {
                    check: format!("EMI-FULLWAVE:{cell}"),
                    status: CoverageStatus::Failed,
                    required: false,
                    detail: error,
                });
                continue;
            }
        };
        let key = format!("EMI-FULLWAVE:{}", id.key());
        let mut input = match HotLoopInput::from_finding(finding, "buck_boost") {
            Ok(input) => input,
            Err(error) => {
                coverage.push(Coverage {
                    check: key,
                    status: CoverageStatus::Unsupported,
                    required: false,
                    detail: error.to_string(),
                });
                continue;
            }
        };
        let requested = input.pads[1].clone();
        let mut joint_declined: Option<String> = None;
        if let Some(peer) =
            inputs.iter().filter_map(|(_, r)| r.as_ref().ok()).find(|p| p.cell == cell && p.loop_kind != id.kind)
        {
            let (mut primary, secondary) =
                if id.kind == LoopKind::Input { (input.clone(), peer) } else { (peer.clone(), &input) };
            primary.external_peer = secondary.external_contour.clone();
            primary.polygon_mm.extend(secondary.polygon_mm.iter().copied());
            // The joint input/output network when it can be built; otherwise this loop's contour alone.
            match primary.external_network() {
                Ok(_) => input = primary,
                Err(error) => {
                    let _ = writeln!(
                        progress,
                        "full-wave: loop {}: joint input/output network declined ({error}); this loop alone",
                        id.key()
                    );
                    joint_declined = Some(error.to_string());
                }
            }
        }
        let network = match input.external_network() {
            Ok(Some(n)) => n,
            other => {
                coverage.push(Coverage {
                    check: key,
                    status: CoverageStatus::Unsupported,
                    required: false,
                    detail: format!("no validated external network: {other:?}"),
                });
                continue;
            }
        };
        let Some(port) = network
            .ports
            .iter()
            .position(|&(a, _)| network.contacts[a].component == requested.0 && network.contacts[a].pad == requested.1)
        else {
            coverage.push(Coverage {
                check: key,
                status: CoverageStatus::Unsupported,
                required: false,
                detail: format!(
                    "the loop's rail contact {}.{} is not the positive terminal of any port of the external network",
                    requested.0, requested.1
                ),
            });
            continue;
        };
        let Value::Object(mut scope) = network.scope_value() else { unreachable!() };
        scope.insert("loop_id".to_owned(), id.to_value());
        if let Some(why) = &joint_declined {
            scope.insert(
                "inter_loop_coupling".to_owned(),
                Value::from(format!(
                    "not_evaluated: the joint input/output network was declined ({why}); this loop's contour alone"
                )),
            );
        }
        scope.insert("model".to_owned(), Value::from("external_gap_ports_fdtd/v1"));
        scope.insert("source_boundary".to_owned(),Value::from(if options.source_height_mm.is_some() {
            "explicit elevated gap and rectangular PEC terminal posts; includes fixture fields; package parasitics unknown"
        } else { "contained rectangular contact patches with an explicit in-plane source gap; no package straps; includes gap fields, unlike PEEC partial inductance" }));
        scope.insert("source_fixture_height_mm".to_owned(), options.source_height_mm.map_or(Value::Null, Value::from));
        scope.insert("voltage_convention".to_owned(), Value::from("average over transverse lumped-element columns"));
        scope.insert("reported_port".to_owned(), Value::from(port as i64));
        scope.insert("capacitor_fixture".to_owned(), Value::from(if options.capacitor_height_mm.is_some() {
            "explicit raised PEC fixture; terminal posts and bridge fields included; capacitor ESR/ESL and dielectric excluded"
        } else { "checked coplanar copper fixture" }));
        scope.insert(
            "capacitor_fixture_height_mm".to_owned(),
            options.capacitor_height_mm.map_or(Value::Null, Value::from),
        );
        scope.insert(
            "budget_scope".to_owned(),
            Value::from("shared across every port column and mesh of this controller"),
        );
        // A joint network is shared by both loops of the controller; a loop extracted alone has its own.
        let result_key = if input.external_peer.is_some() { cell.clone() } else { id.key() };
        let result = results.entry(result_key).or_insert_with(|| {
            let model = filled
                .get_or_insert_with(|| board_model(board))
                .as_ref()
                .map_err(|e| copper_fullwave::Error::Invalid(e.clone()))?;
            let _ = writeln!(
                progress,
                "full-wave: external network {cell}, {} columns, shared time budget",
                network.ports.len()
            );
            fullwave::extract(
                model,
                board,
                &input,
                &fullwave::Options {
                    margin_nm: (options.margin_mm.unwrap_or(3.0) * 1e6).round() as i64,
                    cell_nm: if options.fidelity == copper_fullwave::spec::Fidelity::Fine { 100_000 } else { 200_000 },
                    meshes: if options.single_mesh { 1 } else { 2 },
                    budget_seconds: options.budget_seconds.unwrap_or(300.0),
                    capacitor_height_nm: options.capacitor_height_mm.map(|h| (h * 1e6).round() as i64),
                    source_height_nm: options.source_height_mm.map(|h| (h * 1e6).round() as i64),
                    ..fullwave::Options::default()
                },
            )
        });
        match result {
            Ok(result) => {
                if network.contours.len() == 2 {
                    scope.insert("inter_loop_coupling".to_owned(), Value::from("evaluated_in_joint_matrix"));
                }
                scope.insert("executed".to_owned(), Value::Bool(true));
                scope.insert("usable".to_owned(), Value::Bool(result.status_reasons.is_empty()));
                let mut value = Object::new();
                value.insert(
                    "status".to_owned(),
                    Value::from(if result.status_reasons.is_empty() { "ok" } else { "indicative" }),
                );
                value.insert(
                    "status_reasons".to_owned(),
                    Value::Array(result.status_reasons.iter().map(|s| Value::from(s.as_str())).collect()),
                );
                value.insert(
                    "frequencies_hz".to_owned(),
                    Value::Array(result.frequencies_hz.iter().copied().map(Value::from).collect()),
                );
                value.insert(
                    "port_labels".to_owned(),
                    Value::Array(result.labels.iter().map(|s| Value::from(s.as_str())).collect()),
                );
                value.insert(
                    "impedance_ohm".to_owned(),
                    Value::Array(
                        result
                            .impedance_ohm
                            .iter()
                            .map(|m| {
                                Value::Array(
                                    m.iter()
                                        .map(|r| {
                                            Value::Array(
                                                r.iter()
                                                    .map(|z| Value::Array(z.iter().copied().map(Value::from).collect()))
                                                    .collect(),
                                            )
                                        })
                                        .collect(),
                                )
                            })
                            .collect(),
                    ),
                );
                value.insert(
                    "mesh_difference_pct".to_owned(),
                    result.mesh_difference_pct.map_or(Value::Null, Value::from),
                );
                value.insert("seconds".to_owned(), Value::from(result.seconds));
                value.insert("columns_executed".to_owned(), Value::from(result.runs.len() as i64));
                value.insert(
                    "approximations".to_owned(),
                    Value::Array(result.approximations.iter().map(|s| Value::from(s.as_str())).collect()),
                );
                value.insert(
                    "runs".to_owned(),
                    Value::Array(
                        result
                            .runs
                            .iter()
                            .map(|r| {
                                let mut run = Object::new();
                                run.insert("port".to_owned(), Value::from(r.excited as i64));
                                run.insert("cells".to_owned(), Value::from(r.cells as i64));
                                run.insert("steps".to_owned(), Value::from(r.steps as i64));
                                run.insert("seconds".to_owned(), Value::from(r.seconds));
                                run.insert("energy_converged".to_owned(), Value::Bool(r.converged));
                                run.insert("stopped_by_fit".to_owned(), Value::Bool(r.stopped_by_fit));
                                run.insert(
                                    "warnings".to_owned(),
                                    Value::Array(r.warnings.iter().map(|s| Value::from(s.as_str())).collect()),
                                );
                                Value::Object(run)
                            })
                            .collect(),
                    ),
                );
                value.insert(
                    "source_patches_nm".to_owned(),
                    Value::Array(
                        result
                            .patches_nm
                            .iter()
                            .map(|(a, b)| {
                                Value::Array(vec![
                                    Value::Array(a.iter().copied().map(Value::from).collect()),
                                    Value::Array(b.iter().copied().map(Value::from).collect()),
                                ])
                            })
                            .collect(),
                    ),
                );
                finding.measures.insert("fullwave_external".to_owned(), Value::Object(value));
                let detail = format!(
                    "external FDTD matrix: {} ports, {} runs; reported port {port}; {}",
                    result.labels.len(),
                    result.runs.len(),
                    if result.status_reasons.is_empty() {
                        "converged for this explicit source-gap model".to_owned()
                    } else {
                        result.status_reasons.join("; ")
                    }
                );
                finding.measures.insert("fullwave_text".to_owned(), Value::from(detail.as_str()));
                coverage.push(Coverage { check: key, status: CoverageStatus::Executed, required: false, detail });
            }
            Err(error) => coverage.push(Coverage {
                check: key,
                status: if matches!(error, copper_fullwave::Error::NotSupported(_)) {
                    CoverageStatus::Unsupported
                } else {
                    CoverageStatus::Failed
                },
                required: false,
                detail: error.to_string(),
            }),
        }
        finding.measures.insert("fullwave_scope".to_owned(), Value::Object(scope));
    }
    report.coverage.extend(coverage);
}

fn attach(finding: &mut EmiFinding, result: &HotLoopResult) {
    finding.measures.insert("fullwave".to_owned(), result_value(result));
    finding.measures.insert("fullwave_text".to_owned(), Value::from(text_line(result)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use copper_fullwave::hotloop::HotLoopStatus;

    #[test]
    fn the_full_wave_model_is_defined_for_buck_and_boost_cells_only() {
        for topology in ["buck", "boost", ""] {
            assert!(supported_topology(topology), "{topology:?}");
        }
        for topology in ["buck_boost", "inverting", "flyback"] {
            assert!(!supported_topology(topology), "{topology:?}");
            let message = unsupported_message(topology);
            assert!(message.contains("buck and boost cells") && message.contains(topology), "{message}");
        }
    }

    fn result(record_failed: bool, difference: Option<f64>) -> HotLoopResult {
        let (sensitivity, unavailable) = copper_fullwave::hotloop::mesh_sensitivity(difference, record_failed);
        HotLoopResult {
            cell: "U1".to_owned(),
            inductance_nh: 7.289,
            closed_form_nh: Some(9.889),
            ratio: Some(0.737),
            band_mhz: [50.0, 150.0],
            flatness: 0.517,
            inductance_500mhz_nh: None,
            resonance_mhz: Some(314.0),
            resistance_ohm: None,
            cells: 5_190_000,
            steps: 114_982,
            seconds: 1879.0,
            converged: !record_failed,
            fidelity: Fidelity::Coarse,
            margin_mm: 5.0,
            flags: vec!["energy_not_converged".to_owned(), "assumed_stackup".to_owned()],
            notes: Vec::new(),
            solver: "ems".to_owned(),
            description: String::new(),
            port: String::new(),
            mesh_difference_pct: difference,
            meshes: Vec::new(),
            smallest_cell_mm: 0.05,
            max_grading_ratio: 1.4,
            ratio_violations: 0,
            port_strap_nh: Some(1.78),
            inductance_static_nh: None,
            flatness_static: None,
            mesh_sensitivity_pct: sensitivity,
            mesh_sensitivity_unavailable: unavailable,
            status: if record_failed { HotLoopStatus::Indicative } else { HotLoopStatus::Ok },
            not_modelled: copper_fullwave::hotloop::not_modelled(&["assumed_stackup".to_owned()], Some(1.78)),
            fit_check: None,
            status_reasons: if record_failed { vec!["the record did not decay".to_owned()] } else { Vec::new() },
            inductance_lowest_nh: Some(7.1),
            lowest_frequency_mhz: 30.0,
        }
    }

    #[test]
    fn a_converged_result_states_its_mesh_sensitivity_and_its_omissions_separately() {
        let value = result_value(&result(false, Some(0.6)));
        assert_eq!(value.get("status").and_then(Value::as_str), Some("ok"));
        assert_eq!(value.get("mesh_difference_pct"), Some(&Value::Float(0.6)));
        assert_eq!(value.get("mesh_sensitivity_pct"), Some(&Value::Float(4.0)));
        assert_eq!(value.get("mesh_sensitivity_unavailable"), Some(&Value::Null));
        let omissions = value.get("not_modelled").and_then(Value::as_array).expect("not_modelled");
        assert!(omissions.iter().filter_map(Value::as_str).any(|m| m.contains("zone fills")));
        // The renamed keys are gone: nothing presents the floor as an uncertainty or the difference as an error.
        assert!(value.get("inductance_uncertainty_pct").is_none() && value.get("mesh_error_estimate_pct").is_none());
        let text = text_line(&result(false, Some(0.6)));
        assert!(
            text.contains("mesh sensitivity 4 %") && text.contains("not an accuracy") && !text.contains("+-"),
            "{text}"
        );
    }

    #[test]
    fn a_rejected_ring_down_fit_is_reported_with_its_evidence_and_its_violations() {
        use copper_fullwave::fit::{FitCheck, TailPrediction};
        let check = FitCheck {
            holdout: Some(TailPrediction {
                fraction: 0.3,
                held_s: 2.4e-9,
                error_i: 0.31,
                error_v: 0.12,
                head_spread: 0.01,
                ring_hz: Some(4.0e8),
            }),
            spread: 0.012,
            unstable_poles: 1,
            max_growth: 1.4,
            min_re_z_ratio: -0.2,
            violations: vec!["the fit of the first 70 % of the tail predicts the withheld 2.4 ns to 31.0 %".to_owned()],
        };
        let mut r = result(true, Some(0.4));
        r.fit_check = Some(check);
        r.status_reasons
            .push("the fit of the first 70 % of the tail predicts the withheld 2.4 ns to 31.0 %".to_owned());
        let value = result_value(&r);
        assert_eq!(value.get("status").and_then(Value::as_str), Some("indicative"));
        let fit = value.get("ring_fit").and_then(Value::as_object).expect("ring_fit");
        assert_eq!(fit.get("accepted"), Some(&Value::Bool(false)));
        assert_eq!(fit.get("withheld_error_pct"), Some(&Value::Float(31.0)));
        assert_eq!(fit.get("unstable_poles"), Some(&Value::from(1_i64)));
        assert_eq!(fit.get("limit_withheld_error_pct"), Some(&Value::Float(10.0)));
        assert_eq!(fit.get("violations").and_then(Value::as_array).map(<[Value]>::len), Some(1));
        let reasons = value.get("status_reasons").and_then(Value::as_array).expect("status_reasons");
        assert!(reasons.len() >= 2, "{reasons:?}");
        // A record that decayed has no fit to report.
        assert_eq!(result_value(&result(false, Some(0.6))).get("ring_fit"), Some(&Value::Null));
    }

    #[test]
    fn an_undecayed_unfitted_record_is_indicative_with_a_null_sensitivity_and_the_reason() {
        let r = result(true, Some(0.4));
        let value = result_value(&r);
        assert_eq!(value.get("status").and_then(Value::as_str), Some("indicative"));
        assert_eq!(value.get("mesh_sensitivity_pct"), Some(&Value::Null), "the old code reported 4 % here");
        let reason = value.get("mesh_sensitivity_unavailable").and_then(Value::as_str).expect("reason");
        assert!(reason.contains("energy_not_converged") && reason.contains("ring_fitted"), "{reason}");
        let text = text_line(&r);
        assert!(text.contains("INDICATIVE only") && !text.contains("mesh sensitivity 4"), "{text}");
    }
}
