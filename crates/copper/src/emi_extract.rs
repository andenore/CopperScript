//! `copper emi-check --extract`: the quasi-static partial-element extraction of each buck or boost cell's hot loop
//! (`copper-extract`) from the real filled copper, attached to the cell's `EMI-HOT-LOOP` finding as
//! `measures.extract` and an `extract:` line, with an `EMI-EXTRACT:<cell>` coverage entry. Never part of the default
//! run: it fills the board's zones and solves a dense system, which takes seconds to minutes.

use copper_drc::emi::loop_model::{LoopId, LoopKind};
use copper_drc::emi::{EmiCheckReport, EmiFinding, ExtractedConnections, emi_check_with_connections};
use copper_drc::{Coverage, CoverageStatus};
use copper_extract::board::{BoardModel, board_model};
use copper_extract::hotloop::{HotLoopExtraction, HotLoopOptions, extract_hot_loop_with_progress};
use copper_fullwave::hotloop::{HotLoopInput, find_switch_pad};
use copper_json::{Object, Value};
use copper_lang::emi::EmiModel;
use copper_lang::model::FlatElectricalView;
use copper_pcb::board::PhysicalBoard;

/// What the command line chose.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The most filaments the dense inductance matrix is allowed (`--extract-budget`).
    pub budget_filaments: Option<usize>,
    /// Window margin around the loop, millimetres (`--extract-margin`).
    pub margin_mm: Option<f64>,
    /// Fine pitch, millimetres (`--extract-cell`).
    pub cell_mm: Option<f64>,
    /// Requested cells across loop copper in the standard mesh (`--extract-width-cells`).
    pub width_cells: Option<usize>,
    /// One mesh only: no second mesh, so no numerical sensitivity.
    pub single_mesh: bool,
    /// Between the pad centres, without the bar across the switch.
    pub no_switch_bar: bool,
    pub ideal_capacitors: bool,
    /// Also run the independent reference solver and compare it with the extraction (`--extract-reference`).
    pub reference: bool,
    /// Keep the current distribution of each hot loop (for `--plot-current`); it is not part of the report.
    pub current_map: bool,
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

fn floats(items: &[f64], digits: i32) -> Value {
    Value::Array(items.iter().map(|v| Value::from(round(*v, digits))).collect())
}

/// The parameters the result depends on and the board does not fix, named (not numerical sensitivity, not omissions).
fn parameter_assumptions(r: &HotLoopExtraction) -> Vec<String> {
    let mut list = Vec::new();
    if r.flags.iter().any(|f| f == "assumed_stackup") {
        list.push(
            "stack-up undeclared: the copper layers are spread over the board thickness (the distance to the planes sets the loop inductance)"
                .to_owned(),
        );
    }
    if r.flags.iter().any(|f| f == "assumed_copper_thickness") {
        list.push("copper thickness undeclared: 35 um".to_owned());
    }
    list.push("via plating 25 um (the export does not carry it)".to_owned());
    list.push(format!(
        "window of {:.1} x {:.1} mm: the planes end at its edge and the loop is returned only through the copper inside it",
        r.window_mm[2] - r.window_mm[0],
        r.window_mm[3] - r.window_mm[1]
    ));
    list.push("resistivity of annealed copper at 20 C (1.72e-8 ohm m)".to_owned());
    list
}

/// `measures.extract` of a finding.
fn result_value(
    r: &HotLoopExtraction,
    closed_form_nh: Option<f64>,
    fullwave_nh: Option<f64>,
    mesh: &HotLoopOptions,
) -> Value {
    let mut o = Object::new();
    put(&mut o, "status", Value::from(r.status));
    put(&mut o, "status_reasons", strings(&r.status_reasons));
    put(
        &mut o,
        "frequencies_mhz",
        Value::Array(r.frequencies_hz.iter().map(|f| Value::from(round(f * 1e-6, 3))).collect()),
    );
    put(&mut o, "inductance_nh", floats(&r.inductance_nh, 3));
    put(
        &mut o,
        "resistance_mohm",
        Value::Array(r.resistance_ohm.iter().map(|v| Value::from(round(v * 1e3, 3))).collect()),
    );
    put(&mut o, "closed_form_nh", closed_form_nh.map_or(Value::Null, |v| Value::from(round(v, 3))));
    put(
        &mut o,
        "ratio_to_closed_form",
        match closed_form_nh {
            Some(c) if c > 0.0 => Value::Array(r.inductance_nh.iter().map(|l| Value::from(round(l / c, 3))).collect()),
            _ => Value::Null,
        },
    );
    put(&mut o, "fullwave_nh", fullwave_nh.map_or(Value::Null, |v| Value::from(round(v, 3))));
    put(
        &mut o,
        "ratio_to_fullwave",
        match fullwave_nh {
            Some(c) if c > 0.0 => Value::Array(r.inductance_nh.iter().map(|l| Value::from(round(l / c, 3))).collect()),
            _ => Value::Null,
        },
    );
    // Numerical sensitivity: the difference of two meshes; null with the reason for a single mesh. Parameter
    // sensitivity: the inputs the board does not fix. Omissions: `not_modelled`.
    if r.mesh_difference_pct.is_empty() {
        put(&mut o, "numerical_sensitivity_pct", Value::Null);
        put(&mut o, "numerical_sensitivity_unavailable", Value::from("a single mesh was run"));
    } else {
        put(&mut o, "numerical_sensitivity_pct", floats(&r.mesh_difference_pct, 2));
        put(&mut o, "numerical_sensitivity_unavailable", Value::Null);
    }
    put(
        &mut o,
        "numerical_sensitivity_basis",
        Value::from(
            "relative difference of the inductance of the two finest of three meshes of the same window (pitch ratio 1.5), per frequency; two meshes that agree do not bound the discretisation error: the earlier step is in numerical_sensitivity_earlier_pct and the mesh series in the documentation shows how far the inductance of the board cases still moves with the pitch",
        ),
    );
    put(
        &mut o,
        "numerical_sensitivity_earlier_pct",
        if r.earlier_difference_pct.is_empty() { Value::Null } else { floats(&r.earlier_difference_pct, 2) },
    );
    put(&mut o, "convergence_threshold_pct", Value::from(copper_extract::hotloop::CONVERGENCE_THRESHOLD_PCT));
    put(&mut o, "numerical_sensitivity_established", Value::from(r.convergence.established));
    put(&mut o, "convergence", convergence_value(r));
    put(&mut o, "reference", reference_value(r));
    put(&mut o, "port_labels", strings(&r.port_labels));
    if r.flags.iter().any(|f| f == "external_contact_network") {
        put(&mut o, "scalar_port_index", Value::from(r.selected_port as i64));
        put(
            &mut o,
            "scalar_boundary",
            Value::from(
                "unit current at scalar_port_index, all other port currents zero; not aggregate converter impedance",
            ),
        );
        put(
            &mut o,
            "resistance_matrix_ohm",
            r.meshes.first().map_or(Value::Null, |m| {
                Value::Array(
                    m.resistance_matrix_ohm
                        .iter()
                        .map(|f| Value::Array(f.iter().map(|row| floats(row, 9)).collect()))
                        .collect(),
                )
            }),
        );
    }
    put(&mut o, "not_used_in_conducted", not_used(r).map_or(Value::Null, Value::from));
    put(
        &mut o,
        "unconnected_capacitors",
        Value::Array(
            r.unconnected_capacitors
                .iter()
                .map(|u| {
                    let mut uo = Object::new();
                    put(&mut uo, "capacitor", Value::from(u.capacitor.as_str()));
                    put(&mut uo, "pads_not_joined", strings(&u.pads));
                    Value::Object(uo)
                })
                .collect(),
        ),
    );
    put(
        &mut o,
        "inductance_matrix_nh",
        Value::Array(
            r.inductance_matrix_nh.iter().map(|f| Value::Array(f.iter().map(|row| floats(row, 4)).collect())).collect(),
        ),
    );
    put(&mut o, "parameter_assumptions", strings(&parameter_assumptions(r)));
    put(&mut o, "not_modelled", strings(&r.not_modelled));
    put(&mut o, "flags", strings(&r.flags));
    put(&mut o, "notes", strings(&r.notes));
    put(&mut o, "port", Value::from(r.port_description.as_str()));
    put(&mut o, "nets", strings(&r.nets));
    put(&mut o, "other_nets", strings(&r.other_nets));
    put(&mut o, "window_mm", floats(&r.window_mm, 3));
    put(
        &mut o,
        "layers",
        Value::Array(
            r.layers
                .iter()
                .map(|(n, z)| {
                    let mut l = Object::new();
                    put(&mut l, "name", Value::from(n.as_str()));
                    put(&mut l, "z_mm", Value::from(round(*z, 4)));
                    Value::Object(l)
                })
                .collect(),
        ),
    );
    let meshes = r
        .meshes
        .iter()
        .map(|m| {
            let mut mo = Object::new();
            put(&mut mo, "role", Value::from(m.role));
            put(&mut mo, "fine_pitch_mm", Value::from(round(m.cell_nm as f64 * 1e-6, 3)));
            put(&mut mo, "coarse_pitch_mm", Value::from(round(m.coarse_nm as f64 * 1e-6, 3)));
            put(&mut mo, "loop_width_cells", Value::from(m.width_cells as i64));
            put(&mut mo, "defect_cell_floor_mm", Value::from(round(m.defect_cell_nm as f64 * 1e-6, 6)));
            put(&mut mo, "loop_cell_floor_mm", Value::from(round(m.loop_cell_nm as f64 * 1e-6, 6)));
            put(&mut mo, "filaments", Value::from(m.filaments as i64));
            put(&mut mo, "nodes", Value::from(m.nodes as i64));
            put(&mut mo, "loops", Value::from(m.loops as i64));
            put(&mut mo, "barrels", Value::from(m.barrels as i64));
            put(&mut mo, "coarsen_steps", Value::from(m.coarsen_steps as i64));
            put(&mut mo, "dropped_bars", Value::from(m.dropped_bars as i64));
            put(&mut mo, "gap_bars_dropped", Value::from(m.gap_bars_dropped as i64));
            put(&mut mo, "refine_rounds", Value::from(m.refine_rounds as i64));
            put(&mut mo, "refinements_applied", Value::from(m.refinements_applied as i64));
            put(&mut mo, "refinements_skipped", Value::from(m.refinements_skipped as i64));
            put(&mut mo, "unresolved_gaps", Value::from(m.unresolved_gap_count as i64));
            put(&mut mo, "copper_components", Value::from(m.copper_components as i64));
            put(&mut mo, "mesh_components", Value::from(m.mesh_components as i64));
            put(&mut mo, "inductance_nh", floats(&m.inductance_nh, 3));
            put(
                &mut mo,
                "resistance_mohm",
                Value::Array(m.resistance_ohm.iter().map(|v| Value::from(round(v * 1e3, 3))).collect()),
            );
            put(&mut mo, "seconds", Value::from(round(m.seconds, 1)));
            Value::Object(mo)
        })
        .collect();
    put(&mut o, "meshes", Value::Array(meshes));
    let mut topology = Object::new();
    put(&mut topology, "copper_components", Value::from(r.copper_components as i64));
    put(&mut topology, "mesh_components", Value::from(r.mesh_components as i64));
    put(&mut topology, "unmeshed_pieces", Value::from(r.unmeshed_pieces as i64));
    put(&mut topology, "mismatches", strings(&r.topology_mismatches));
    put(
        &mut topology,
        "terminals_joining_pieces",
        Value::Array(
            r.terminals_joining_pieces
                .iter()
                .map(|(name, count)| {
                    let mut o = Object::new();
                    put(&mut o, "terminal", Value::from(name.as_str()));
                    put(&mut o, "pieces", Value::from(*count as i64));
                    Value::Object(o)
                })
                .collect(),
        ),
    );
    put(&mut topology, "unresolved_gap_count", Value::from(r.unresolved_gap_count as i64));
    put(&mut topology, "unresolved_gaps", strings(&r.unresolved_gaps));
    put(
        &mut topology,
        "definition",
        Value::from(
            "the connected components of the copper polygons (joined by vias) against those of the meshed network: they agree when mismatches is empty; unresolved_gaps are slots, openings or gaps between pieces of copper narrower than the smallest cell the mesher uses, which no filament bridges",
        ),
    );
    put(&mut o, "topology", Value::Object(topology));
    put(
        &mut o,
        "synthesized_connection_legs",
        Value::Array(
            r.synthesized_legs
                .iter()
                .map(|l| {
                    let mut lo = Object::new();
                    put(&mut lo, "capacitor", Value::from(l.capacitor.as_str()));
                    put(&mut lo, "pad", Value::from(l.pad.as_str()));
                    put(&mut lo, "net", Value::from(l.net.as_str()));
                    put(&mut lo, "to", Value::from(l.to.as_str()));
                    put(&mut lo, "length_mm", Value::from(round(l.length_mm, 3)));
                    Value::Object(lo)
                })
                .collect(),
        ),
    );
    let vias = r
        .via_currents
        .iter()
        .map(|list| {
            Value::Array(
                list.iter()
                    .take(12)
                    .map(|v| {
                        let mut vo = Object::new();
                        put(&mut vo, "via", Value::from(v.name.as_str()));
                        put(&mut vo, "net", Value::from(v.net.as_str()));
                        put(&mut vo, "x_mm", Value::from(round(v.x_mm, 3)));
                        put(&mut vo, "y_mm", Value::from(round(v.y_mm, 3)));
                        put(&mut vo, "current_per_ampere", Value::from(round(v.current_a, 4)));
                        put(&mut vo, "share_of_net", Value::from(round(v.share_of_net, 4)));
                        Value::Object(vo)
                    })
                    .collect(),
            )
        })
        .collect();
    put(&mut o, "via_currents", Value::Array(vias));
    put(
        &mut o,
        "via_currents_definition",
        Value::from(
            "per frequency, the vias that carry at least 1 % of the port current, with the current per ampere into the port and the share |I| / sum |I| among the vias of the same net (magnitudes, so the shares add to 1 whatever the phases)",
        ),
    );
    let mut copper = Object::new();
    put(&mut copper, "tracks", Value::from(r.tracks as i64));
    put(&mut copper, "pads", Value::from(r.pads as i64));
    put(&mut copper, "fill_shapes", Value::from(r.fill_shapes as i64));
    put(&mut copper, "vias", Value::from(r.vias as i64));
    put(&mut copper, "zone_fills", Value::from(r.zone_fills as i64));
    put(&mut copper, "islands_removed", Value::from(r.islands_removed as i64));
    put(&mut copper, "fill_seconds", Value::from(round(r.fill_seconds, 2)));
    put(&mut o, "copper", Value::Object(copper));
    put(&mut o, "seconds", Value::from(round(r.seconds, 1)));
    put(&mut o, "filament_budget", Value::from(mesh.mesh.max_filaments as i64));
    put(
        &mut o,
        "method",
        Value::from(
            "magneto-quasi-static partial-element (PEEC) extraction: rectangular filaments on an adaptive per-layer partition of the filled copper, Hoer-Love partial inductances, loop analysis of R + jwL; screening evidence",
        ),
    );
    Value::Object(o)
}

fn matrices(changes: &[Vec<Vec<f64>>]) -> Value {
    Value::Array(changes.iter().map(|f| Value::Array(f.iter().map(|row| floats(row, 3)).collect())).collect())
}

fn worst_value(w: &Option<copper_extract::convergence::Worst>) -> Value {
    let Some(w) = w else { return Value::Null };
    let mut o = Object::new();
    put(&mut o, "matrix", Value::from(w.matrix));
    put(&mut o, "row", Value::from(w.row.as_str()));
    put(&mut o, "column", Value::from(w.col.as_str()));
    put(&mut o, "frequency_mhz", Value::from(round(w.frequency_hz * 1e-6, 3)));
    put(&mut o, "change_pct", Value::from(round(w.pct, 3)));
    put(&mut o, "text", Value::from(w.text()));
    Value::Object(o)
}

/// `measures.extract.convergence`: the change of every entry of the L and R matrices between meshes.
fn convergence_value(r: &HotLoopExtraction) -> Value {
    let c = &r.convergence;
    let mut o = Object::new();
    put(&mut o, "definition", Value::from(c.definition));
    put(&mut o, "ports", strings(&r.port_labels));
    put(
        &mut o,
        "frequencies_mhz",
        Value::Array(r.frequencies_hz.iter().map(|f| Value::from(round(f * 1e-6, 3))).collect()),
    );
    put(&mut o, "l_threshold_pct", Value::from(c.l_threshold_pct));
    put(&mut o, "r_threshold_pct", Value::from(c.r_threshold_pct));
    put(&mut o, "established", Value::from(c.established));
    put(&mut o, "crowding_length_um", floats(&c.crowding_length_um, 3));
    put(&mut o, "reasons_not_established", strings(&c.reasons_not_established));
    for (key, step) in [("finest_vs_next", &c.finest_vs_next), ("next_vs_earlier", &c.next_vs_earlier)] {
        put(
            &mut o,
            key,
            match step {
                None => Value::Null,
                Some(s) => {
                    let mut so = Object::new();
                    put(&mut so, "comparable", Value::from(s.comparable));
                    put(&mut so, "comparability", strings(&s.comparability));
                    put(&mut so, "l_change_pct", matrices(&s.l_pct));
                    put(&mut so, "r_change_pct", matrices(&s.r_pct));
                    Value::Object(so)
                }
            },
        );
    }
    put(&mut o, "not_contracting", strings(&c.not_contracting));
    put(&mut o, "worst_l", worst_value(&c.worst_l));
    put(&mut o, "worst_r", worst_value(&c.worst_r));
    Value::Object(o)
}

fn matrix_values(m: &[Vec<f64>], digits: i32) -> Value {
    Value::Array(
        m.iter()
            .map(|row| {
                Value::Array(
                    row.iter()
                        .map(|v| if v.is_finite() { Value::from(round(*v, digits)) } else { Value::Null })
                        .collect(),
                )
            })
            .collect(),
    )
}

/// `measures.extract.reference`: the independent reference solver beside the extraction (null when not asked for).
fn reference_value(r: &HotLoopExtraction) -> Value {
    let mut o = Object::new();
    if let Some(e) = &r.reference_error {
        put(&mut o, "status", Value::from("failed"));
        put(&mut o, "error", Value::from(e.as_str()));
        return Value::Object(o);
    }
    let Some(c) = &r.reference else { return Value::Null };
    let x = &c.reference;
    put(
        &mut o,
        "method",
        Value::from(
            "independent raster solver from the same layout: uniform pixels per layer, flood-fill connectivity (4-neighbours, vias, terminals, shorts), finite-difference sheet conduction by conjugate gradient, DC inductance from the field energy of the resulting current (FFT convolution; sheets at the layer heights, via barrels as filaments); shares no code with the mesher, the network or the partial elements",
        ),
    );
    put(&mut o, "pitch_mm", Value::from(round(x.pitch_nm as f64 * 1e-6, 4)));
    put(
        &mut o,
        "grid",
        Value::Array(vec![Value::from(x.grid.0 as i64), Value::from(x.grid.1 as i64), Value::from(x.grid.2 as i64)]),
    );
    put(&mut o, "cells", Value::from(x.cells as i64));
    put(&mut o, "components", Value::from(x.components as i64));
    put(&mut o, "extraction_components", Value::from(c.peec_components as i64));
    put(&mut o, "port_open", Value::Array(x.port_open.iter().map(|b| Value::from(*b)).collect()));
    put(&mut o, "ports", strings(&r.port_labels));
    put(&mut o, "frequency_hz", Value::from(c.frequency_hz));
    put(&mut o, "reference_resistance_ohm", matrix_values(&x.resistance_ohm, 9));
    put(&mut o, "reference_inductance_nh", matrix_values(&x.inductance_nh, 4));
    put(&mut o, "extraction_resistance_ohm", matrix_values(&c.peec_r_ohm, 9));
    put(&mut o, "extraction_inductance_nh", matrix_values(&c.peec_l_nh, 4));
    put(&mut o, "difference_resistance_pct", matrix_values(&c.difference_r_pct, 2));
    put(&mut o, "difference_inductance_pct", matrix_values(&c.difference_l_pct, 2));
    put(&mut o, "limit_pct", Value::from(c.limit_pct));
    put(&mut o, "disagreements", strings(&c.disagreements));
    put(&mut o, "reference_sensitivity_resistance_pct", matrix_values(&c.sensitivity_r_pct, 2));
    put(&mut o, "reference_sensitivity_inductance_pct", matrix_values(&c.sensitivity_l_pct, 2));
    put(
        &mut o,
        "coarse_pitch_mm",
        c.coarse_reference.as_ref().map_or(Value::Null, |x| Value::from(round(x.pitch_nm as f64 * 1e-6, 4))),
    );
    put(&mut o, "reference_not_converged", strings(&c.reference_not_converged));
    put(&mut o, "topology_disagreements", strings(&c.topology_disagreements));
    put(&mut o, "terminals_snapped", strings(&x.terminals_snapped));
    put(&mut o, "notes", strings(&x.notes));
    put(&mut o, "seconds", Value::from(round(x.seconds, 1)));
    put(
        &mut o,
        "definition",
        Value::from(
            "difference = reference minus extraction, percent: a diagonal entry of the extraction's value, an off-diagonal entry of the geometric mean of the two extraction diagonals; the reference is the DC limit (current distributed by resistance) and does not know skin effect, proximity effect or the inductive redistribution of current at frequency, so it validates the geometry (topology, copper, vias, terminals) and the mesh, not the frequency dependence; each layer is a sheet (thickness only in the conductance), which makes its inductance about 1 to 2 % higher than the thick bar's",
        ),
    );
    Value::Object(o)
}

fn text_line(r: &HotLoopExtraction, closed_form_nh: Option<f64>, fullwave_nh: Option<f64>) -> String {
    let freq = |f: f64| format!("{:.0} MHz", f * 1e-6);
    let at: Vec<String> = r
        .frequencies_hz
        .iter()
        .zip(r.inductance_nh.iter().zip(&r.resistance_ohm))
        .map(|(f, (l, res))| format!("{:.2} nH, {:.1} mohm at {}", l, res * 1e3, freq(*f)))
        .collect();
    let mut text =
        format!("hot-loop interconnect impedance (quasi-static extraction of the filled copper): {}", at.join("; "));
    match r.mesh_difference_pct.get(1.min(r.mesh_difference_pct.len().saturating_sub(1))) {
        Some(d) => text.push_str(&format!(
            "; the two finest meshes differ by {d:.1} % at {} (a numerical sensitivity, not an accuracy)",
            freq(r.frequencies_hz[1.min(r.frequencies_hz.len() - 1)])
        )),
        None => text.push_str("; single mesh: no numerical sensitivity"),
    }
    if !r.convergence.established && r.meshes.len() > 1 {
        text.push_str(&format!(
            "; NOT established as convergence ({})",
            r.convergence.reasons_not_established.join("; ")
        ));
    }
    if let (Some(l), Some(rr)) = (&r.convergence.worst_l, &r.convergence.worst_r) {
        text.push_str(&format!("; every entry of L and R judged, worst: {}; {}", l.text(), rr.text()));
    }
    if let Some(c) = closed_form_nh {
        text.push_str(&format!("; closed form {c:.2} nH"));
    }
    if let Some(f) = fullwave_nh {
        text.push_str(&format!("; full wave {f:.2} nH"));
    }
    text.push_str(&format!(
        "; {} filaments, {:.0} s; status {}{}; the displacement current, the skin effect and the components are not modelled; screening evidence",
        r.meshes[0].filaments,
        r.seconds,
        r.status,
        if r.status_reasons.is_empty() { String::new() } else { format!(" ({})", r.status_reasons.join("; ")) },
    ));
    if let Some(reason) = not_used(r) {
        text.push_str(&format!("; NOT used in EMI-CONDUCTED: {reason}"));
    }
    text
}

/// The statement that sets the extraction's value at 100 MHz beside the full wave's at the lowest frequency of its
/// analysis band, with both numerical sensitivities, and what the pair says.
pub struct CrossCheck {
    pub value: Value,
    pub statement: String,
}

/// `None` unless a full-wave result with a value at its lowest frequency is on the finding.
pub fn cross_check(r: &HotLoopExtraction, fullwave: Option<&Object>) -> Option<CrossCheck> {
    let fw = fullwave?;
    let fw_l = number(fw.get("inductance_lowest_nh"))?;
    let fw_f = number(fw.get("lowest_frequency_mhz"))?;
    let at = r
        .frequencies_hz
        .iter()
        .position(|f| (f - 100e6).abs() < 1e6)
        .unwrap_or_else(|| r.frequencies_hz.len().saturating_sub(1));
    let ex_l = *r.inductance_nh.get(at)?;
    let ex_f = r.frequencies_hz[at] * 1e-6;
    let ex_s = r.mesh_difference_pct.get(at).copied();
    let indicative = fw.get("status").and_then(Value::as_str) == Some("indicative");
    let fw_s = number(fw.get("mesh_sensitivity_pct"));
    let diff = 100.0 * (ex_l - fw_l) / fw_l;
    let mut o = Object::new();
    put(&mut o, "extract_nh", Value::from(round(ex_l, 3)));
    put(&mut o, "extract_frequency_mhz", Value::from(round(ex_f, 3)));
    put(&mut o, "extract_numerical_sensitivity_pct", ex_s.map_or(Value::Null, |v| Value::from(round(v, 2))));
    put(&mut o, "fullwave_nh", Value::from(round(fw_l, 3)));
    put(&mut o, "fullwave_frequency_mhz", Value::from(round(fw_f, 3)));
    put(&mut o, "fullwave_numerical_sensitivity_pct", fw_s.map_or(Value::Null, |v| Value::from(round(v, 2))));
    put(&mut o, "difference_pct_of_fullwave", Value::from(round(diff, 2)));
    let head = format!(
        "cross-check of the two models: the extraction reads {ex_l:.2} nH at {ex_f:.0} MHz and the full wave {fw_l:.2} nH at {fw_f:.0} MHz, the lowest frequency of its band; the extraction is {diff:+.1} % of the full-wave value"
    );
    let (relation, tail) = match (indicative, ex_s, fw_s) {
        (true, _, _) => (
            "not_stated",
            "; the full-wave value is indicative only (no converged record or accepted ring-down fit, no mesh sensitivity), so no statement of agreement is made".to_owned(),
        ),
        (false, Some(e), Some(f)) => {
            let sum = e + f;
            if diff.abs() <= sum {
                (
                    "within_sensitivities",
                    format!("; the numerical sensitivities are {e:.1} % (extraction, two finest meshes) and {f:.1} % (full wave, mesh), {sum:.1} % together: the two values agree within their numerical sensitivities"),
                )
            } else {
                (
                    "beyond_sensitivities",
                    format!("; the numerical sensitivities are {e:.1} % (extraction, two finest meshes) and {f:.1} % (full wave, mesh), {sum:.1} % together: the two values disagree by more than their numerical sensitivities, so the difference is not mesh noise; the models also omit different things (not_modelled of each)"),
                )
            }
        }
        (false, None, _) => (
            "not_stated",
            "; the extraction ran one mesh and has no numerical sensitivity, so no statement of agreement is made".to_owned(),
        ),
        (false, _, None) => (
            "not_stated",
            "; the full wave has no mesh sensitivity here, so no statement of agreement is made".to_owned(),
        ),
    };
    put(&mut o, "relation", Value::from(relation));
    let statement = format!("{head}{tail}; a comparison of two screening numbers, not a pass or fail");
    put(&mut o, "statement", Value::from(statement.as_str()));
    Some(CrossCheck { value: Value::Object(o), statement })
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Float(f)) => Some(*f),
        Some(Value::Int(i)) => i.to_string().parse().ok(),
        _ => None,
    }
}

fn attach(finding: &mut EmiFinding, result: &HotLoopExtraction, mesh: &HotLoopOptions) {
    let external = result.flags.iter().any(|f| f == "external_rail_return_contour");
    let closed = (!external).then(|| number(finding.measures.get("loop_inductance_nh"))).flatten();
    let fullwave =
        finding.measures.get("fullwave").and_then(Value::as_object).and_then(|f| number(f.get("inductance_nh")));
    let fullwave = if external { None } else { fullwave };
    let cross =
        if external { None } else { cross_check(result, finding.measures.get("fullwave").and_then(Value::as_object)) };
    let mut value = result_value(result, closed, fullwave, mesh);
    let mut text = text_line(result, closed, fullwave);
    if let (Value::Object(o), Some(c)) = (&mut value, &cross) {
        put(o, "cross_check", c.value.clone());
        text.push_str(&format!(" {}", c.statement));
    }
    finding.measures.insert("extract".to_owned(), value);
    finding.measures.insert("extract_text".to_owned(), Value::from(text));
}

/// Run the extraction for every `EMI-HOT-LOOP` finding of `report`.
pub fn apply(
    board: &PhysicalBoard,
    view: &FlatElectricalView,
    model: &EmiModel,
    report: &mut EmiCheckReport,
    options: &Options,
    progress: &mut dyn std::io::Write,
) -> Vec<(String, HotLoopExtraction)> {
    let mut maps: Vec<(String, HotLoopExtraction)> = Vec::new();
    let external_inputs: Vec<HotLoopInput> = report
        .findings
        .iter()
        .filter(|f| f.finding.code == "EMI-HOT-LOOP")
        .filter(|f| {
            report.cells.iter().any(|c| {
                Some(&c.controller) == f.cell.as_ref()
                    && c.value.get("topology").and_then(Value::as_str) == Some("buck_boost")
            })
        })
        .filter_map(|f| HotLoopInput::from_finding(f, "buck_boost").ok())
        .collect();
    let mut joint_results: std::collections::BTreeMap<String, Result<HotLoopExtraction, String>> =
        std::collections::BTreeMap::new();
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
    let mut hot = HotLoopOptions { series: !options.single_mesh, ..HotLoopOptions::default() };
    if let Some(n) = options.budget_filaments {
        hot.mesh.max_filaments = n;
    }
    if let Some(n) = options.width_cells {
        hot.mesh.across = n;
    }
    if let Some(mm) = options.margin_mm {
        hot.board.margin_nm = (mm * 1e6).round() as i64;
    }
    if let Some(mm) = options.cell_mm {
        hot.mesh.cell_nm = (mm * 1e6).round() as i64;
        hot.mesh.coarse_nm = hot.mesh.cell_nm * 5;
    }
    hot.board.switch_bar = !options.no_switch_bar;
    if options.reference {
        hot.reference = Some(copper_extract::reference::ReferenceOptions::default());
    }
    hot.current_map = options.current_map;
    let mut new_coverage = Vec::new();
    let mut extracted: Vec<ExtractedConnections> = Vec::new();
    let mut model_fill: Option<Result<BoardModel, String>> = None;
    let mut seen = 0;
    for finding in report.findings.iter_mut().filter(|f| f.finding.code == "EMI-HOT-LOOP") {
        seen += 1;
        let Some(cell) = finding.cell.clone() else { continue };
        let topology = topologies.iter().find(|(c, _)| *c == cell).map(|(_, t)| t.clone()).unwrap_or_default();
        let id = match LoopId::from_finding(finding) {
            Ok(id) => id,
            Err(detail) => {
                new_coverage.push(Coverage {
                    check: format!("EMI-EXTRACT:{cell}"),
                    status: CoverageStatus::Failed,
                    required: false,
                    detail,
                });
                continue;
            }
        };
        let key = |status, detail: String| {
            let name = id.key();
            Coverage { check: format!("EMI-EXTRACT:{name}"), status, required: false, detail }
        };
        let external = topology == "buck_boost" && id.kind != LoopKind::Standard;
        if !external && (id.kind != LoopKind::Standard || !supported_topology(&topology)) {
            new_coverage.push(key(CoverageStatus::Unsupported, unsupported_message(&topology)));
            continue;
        }
        let mut input = match HotLoopInput::from_finding(finding, &topology) {
            Ok(mut input) => {
                if !external && let Some((_, nets)) = switch_nets.iter().find(|(c, _)| *c == cell) {
                    input.switch_pad = find_switch_pad(board, &input, nets);
                }
                input
            }
            Err(error) => {
                let status = if matches!(error, copper_fullwave::Error::NotSupported(_)) {
                    CoverageStatus::Unsupported
                } else {
                    CoverageStatus::Failed
                };
                new_coverage.push(key(status, error.to_string()));
                continue;
            }
        };
        let requested_contact = input.pads.get(1).cloned();
        // The joint input/output network when it can be built; otherwise this loop's contour alone, with the coupling
        // to the other loop reported as not evaluated.
        let mut joint_declined: Option<String> = None;
        if external && let Some(peer) = external_inputs.iter().find(|p| p.cell == cell && p.loop_kind != id.kind) {
            let (mut primary, secondary) =
                if id.kind == LoopKind::Input { (input.clone(), peer) } else { (peer.clone(), &input) };
            primary.external_peer = secondary.external_contour.clone();
            primary.polygon_mm.extend(secondary.polygon_mm.iter().copied());
            match primary.external_network() {
                Ok(_) => input = primary,
                Err(error) => {
                    let _ = writeln!(
                        progress,
                        "extract: loop {}: joint input/output network declined ({error}); extracting this loop alone",
                        id.key()
                    );
                    joint_declined = Some(error.to_string());
                }
            }
        }
        let coupling_not_evaluated = |scope: &mut Object| {
            if let Some(why) = &joint_declined {
                put(
                    scope,
                    "inter_loop_coupling",
                    Value::from(format!(
                        "not_evaluated: the joint input/output network was declined ({why}); this loop's contour alone"
                    )),
                );
            }
        };
        let network = match input.external_network() {
            Ok(network) => network,
            Err(error) => {
                new_coverage.push(key(CoverageStatus::Unsupported, error.to_string()));
                continue;
            }
        };
        let reported_port = network
            .as_ref()
            .and_then(|n| {
                n.ports.iter().position(|&(a, _)| {
                    requested_contact
                        .as_ref()
                        .is_some_and(|p| p.0 == n.contacts[a].component && p.1 == n.contacts[a].pad)
                })
            })
            .unwrap_or(0);
        if let Some(network) = &network {
            let Value::Object(mut scope) = network.scope_value() else { unreachable!() };
            put(&mut scope, "loop_id", id.to_value());
            coupling_not_evaluated(&mut scope);
            if options.ideal_capacitors {
                put(
                    &mut scope,
                    "capacitor_boundary",
                    Value::from(
                        "explicit ideal terminal shorts: no capacitor body conductor, magnetic field, ESR or ESL",
                    ),
                );
                put(
                    &mut scope,
                    "other_loop_boundary",
                    Value::from("selected capacitors ideally shorted; other components open"),
                );
            }
            finding.measures.insert("extract_scope".to_owned(), Value::Object(scope));
        }
        let model_ref = model_fill.get_or_insert_with(|| {
            let _ = writeln!(progress, "extract: exporting the board and filling its zones natively");
            board_model(board)
        });
        let model_ref = match model_ref {
            Ok(m) => m,
            Err(error) => {
                new_coverage.push(key(CoverageStatus::Failed, error.clone()));
                continue;
            }
        };
        let _ = writeln!(progress, "extract: loop {}, filament budget {}", id.key(), hot.mesh.max_filaments);
        // The other capacitors of the cell's input network that hang on the hot node get a port each.
        let others: Vec<String> = model
            .cells
            .iter()
            .find(|c| c.controller == cell)
            .map(|c| {
                c.hot_capacitors
                    .iter()
                    .filter(|h| h.component != input.capacitor)
                    .map(|h| h.component.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut hot_cell = hot.clone();
        // The other capacitors' ports exist for the conducted model's connection inductances, which is a buck model.
        if !external && topology != "boost" {
            hot_cell.board.capacitor_ports = others;
        }
        if external {
            hot_cell.board.switch_bar = false;
            hot_cell.board.ideal_capacitors = options.ideal_capacitors;
        }
        let mut solve = || {
            extract_hot_loop_with_progress(model_ref, board, &input, &hot_cell, |role, stage| {
                use copper_extract::extract::Progress;
                match stage {
                    Progress::Meshed { filaments, topology_mismatches, unresolved_gaps, .. } => {
                        let _ = writeln!(
                            progress,
                            "extract: {cell}, {role}: {filaments} filaments, {topology_mismatches} topology mismatches, {unresolved_gaps} unresolved gaps"
                        );
                    }
                    Progress::Assembled { loops, seconds } => {
                        let _ = writeln!(
                            progress,
                            "extract: {cell}, {role}: assembled {loops} loop equations in {seconds:.1} s"
                        );
                    }
                    Progress::Solved { frequency_hz, seconds } => {
                        let frequency = copper_units::Decimal::parse(&frequency_hz.to_string())
                            .ok()
                            .and_then(|f| {
                                copper_units::Quantity::from_base(copper_units::Dimension::Frequency, f, "MHz").ok()
                            })
                            .map(|f| f.to_string())
                            .unwrap_or_else(|| format!("{frequency_hz} Hz"));
                        let _ = writeln!(progress, "extract: {cell}, {role}: solved {frequency} in {seconds:.1} s");
                    }
                }
            })
        };
        let result = if input.external_peer.is_some() {
            joint_results
                .entry(cell.clone())
                .or_insert_with(&mut solve)
                .clone()
                .and_then(|r| r.select_port(reported_port))
        } else {
            solve()
        };
        match result {
            Ok(result) => {
                attach(finding, &result, &hot);
                if let Some(network) = &network {
                    let Value::Object(mut scope) = network.scope_value() else { unreachable!() };
                    put(&mut scope, "loop_id", id.to_value());
                    if network.contours.len() == 2 {
                        put(&mut scope, "inter_loop_coupling", Value::from("evaluated_in_joint_matrix"));
                    }
                    coupling_not_evaluated(&mut scope);
                    if options.ideal_capacitors {
                        put(
                            &mut scope,
                            "other_loop_boundary",
                            Value::from("selected capacitors ideally shorted; other components open"),
                        );
                        put(
                            &mut scope,
                            "capacitor_boundary",
                            Value::from(
                                "explicit ideal terminal shorts: no capacitor body conductor, magnetic field, ESR or ESL",
                            ),
                        );
                    }
                    put(&mut scope, "reported_port", Value::from(reported_port as i64));
                    put(
                        &mut scope,
                        "scalar_and_current_map",
                        Value::from(
                            "unit current at reported_port; all other port currents zero; no aggregate converter impedance",
                        ),
                    );
                    put(&mut scope, "executed", Value::Bool(true));
                    put(&mut scope, "usable", Value::Bool(result.status == "ok"));
                    put(
                        &mut scope,
                        "reason_code",
                        Value::from(if result.status == "ok" {
                            "passive_only"
                        } else {
                            "passive_result_not_qualified"
                        }),
                    );
                    finding.measures.insert("extract_scope".to_owned(), Value::Object(scope));
                }
                match connections_of(&cell, &result) {
                    Some(connections) => extracted.push(connections),
                    None => {
                        let _ = writeln!(
                            progress,
                            "extract: cell {cell}: {}",
                            not_used(&result).unwrap_or_else(|| "the port matrix is missing".to_owned())
                        );
                    }
                }
                let closed = (!external).then(|| number(finding.measures.get("loop_inductance_nh"))).flatten();
                let fullwave = finding
                    .measures
                    .get("fullwave")
                    .and_then(Value::as_object)
                    .and_then(|f| number(f.get("inductance_nh")));
                let fullwave = if external { None } else { fullwave };
                let cross = (!external)
                    .then(|| cross_check(&result, finding.measures.get("fullwave").and_then(Value::as_object)))
                    .flatten()
                    .map_or(String::new(), |c| format!(" {}", c.statement));
                new_coverage.push(key(
                    CoverageStatus::Executed,
                    format!(
                        "{}{cross}; port: {}; approximations: {}",
                        text_line(&result, closed, fullwave),
                        result.port_description,
                        result.not_modelled.join("; ")
                    ),
                ));
                if result.currents.is_some() {
                    maps.push((id.key(), result));
                }
            }
            Err(error) => new_coverage.push(key(CoverageStatus::Failed, error)),
        }
    }
    if seen == 0 {
        report.coverage.push(Coverage {
            check: "EMI-EXTRACT:none".to_owned(),
            status: CoverageStatus::NotApplicable,
            required: false,
            detail: "no EMI-HOT-LOOP finding: no hot loop could be built".to_owned(),
        });
    }
    report.coverage.extend(new_coverage);
    if !extracted.is_empty() {
        replace_conducted(board, view, model, report, &extracted);
    }
    maps
}

/// The topologies of a standard hot loop the extraction is defined for: buck (asynchronous and synchronous, and a
/// cell of unknown topology, which `emi-check` treats as a buck) and boost (asynchronous and synchronous).
pub fn supported_topology(topology: &str) -> bool {
    matches!(topology, "buck" | "boost" | "")
}

/// The coverage detail of a loop the extraction is not defined for.
pub fn unsupported_message(topology: &str) -> String {
    format!(
        "the hot-loop extraction is defined for buck and boost cells (asynchronous and synchronous); this loop belongs to a {} cell",
        if topology.is_empty() { "cell of unknown topology".to_owned() } else { topology.to_owned() }
    )
}

/// The inductance matrix of a cell's input network from the finest mesh at the second frequency (10 MHz), when it
/// can be the inductance matrix of coupled inductors: symmetric, positive definite.
#[allow(clippy::needless_range_loop)]
fn connections_of(cell: &str, result: &HotLoopExtraction) -> Option<ExtractedConnections> {
    not_used(result).is_none().then(|| connections_unchecked(cell, result)).flatten()
}

/// Why the extraction's matrix is not used in `EMI-CONDUCTED` (`None`: it is used).
fn not_used(result: &HotLoopExtraction) -> Option<String> {
    if result.flags.iter().any(|f| f == "boost_cell") {
        return Some("the conducted model is a buck model and a boost cell's EMI-CONDUCTED is not applicable: no connection inductance is substituted".to_owned());
    }
    if result.flags.iter().any(|f| f == "external_rail_return_contour") {
        return Some("passive external contour only: no converter waveform, package termination or buck conducted-model substitution".to_owned());
    }
    if result.status == "error" {
        let first = result.topology_mismatches.first().map_or(String::new(), |m| format!(" (first: {m})"));
        return Some(format!(
            "the mesh does not have the copper's connectivity: {} mismatch(es) between the copper pieces and the meshed network{first}; {} unresolved gap(s); the numbers are not the board's, so the connection inductances of EMI-CONDUCTED stay the estimates; `--extract-budget N` (more filaments, up to 32768) gives the mesher room to refine them",
            result.topology_mismatches.len(),
            result.unresolved_gap_count
        ));
    }
    let at = 1.min(result.frequencies_hz.len().saturating_sub(1));
    let Some(matrix_nh) = result.inductance_matrix_nh.get(at) else {
        return Some(
            "the extraction has no port matrix; the connection inductances of EMI-CONDUCTED stay the estimates"
                .to_owned(),
        );
    };
    if matrix_nh.is_empty() || result.port_labels.len() != matrix_nh.len() {
        return Some(
            "the port matrix does not match the ports; the connection inductances of EMI-CONDUCTED stay the estimates"
                .to_owned(),
        );
    }
    let h: Vec<Vec<f64>> = matrix_nh.iter().map(|row| row.iter().map(|v| v * 1e-9).collect()).collect();
    if !positive_definite(&h) {
        return Some("the port matrix is not positive definite (not realisable as coupled inductors); the connection inductances of EMI-CONDUCTED stay the estimates".to_owned());
    }
    None
}

#[allow(clippy::needless_range_loop)]
fn connections_unchecked(cell: &str, result: &HotLoopExtraction) -> Option<ExtractedConnections> {
    let at = 1.min(result.frequencies_hz.len().checked_sub(1)?);
    let matrix_nh = result.inductance_matrix_nh.get(at)?;
    let n = matrix_nh.len();
    if n == 0 || result.port_labels.len() != n {
        return None;
    }
    let mut h: Vec<Vec<f64>> = matrix_nh.iter().map(|row| row.iter().map(|v| v * 1e-9).collect()).collect();
    // The matrix of a reciprocal network is symmetric; the solver's two triangles agree to rounding. Use the mean.
    for i in 0..n {
        for j in (i + 1)..n {
            let mean = 0.5 * (h[i][j] + h[j][i]);
            h[i][j] = mean;
            h[j][i] = mean;
        }
    }
    if !positive_definite(&h) {
        // Not realisable as coupled inductors: the connection inductances stay the estimates.
        return None;
    }
    let mut synthesized: Vec<String> = result.synthesized_legs.iter().map(|l| l.capacitor.clone()).collect();
    synthesized.dedup();
    Some(ExtractedConnections {
        controller: cell.to_owned(),
        labels: result.port_labels.iter().map(|l| if l == "hot loop" { copper_drc::emi::HOT_LOOP_PORT.to_owned() } else { l.clone() }).collect(),
        inductance_h: h,
        frequency_hz: result.frequencies_hz[at],
        synthesized,
        unconnected: result.unconnected_capacitors.iter().map(|u| (u.capacitor.clone(), u.pads.join(", "))).collect(),
        status: result.status.to_owned(),
        reasons: result.status_reasons.clone(),
        notes: vec![
            "capacitors on the supply side of an input filter are not ports of the extraction (the node they hang on has no copper closure in the extracted window): their connection inductance stays the estimate of section 10".to_owned(),
        ],
    })
}

/// Cholesky: all pivots positive.
fn positive_definite(m: &[Vec<f64>]) -> bool {
    let n = m.len();
    let mut l = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let sum: f64 = (0..j).map(|k| l[i][k] * l[j][k]).sum();
            if i == j {
                let d = m[i][i] - sum;
                if d.is_nan() || d <= 0.0 {
                    return false;
                }
                l[i][i] = d.sqrt();
            } else {
                l[i][j] = (m[i][j] - sum) / l[j][j];
            }
        }
    }
    true
}

/// The frequency scenario of an `EMI-CONDUCTED` finding (a part with a frequency range has one per bound).
fn scenario_of(finding: &EmiFinding) -> Option<&str> {
    finding.tags.iter().map(String::as_str).find(|t| t.starts_with("frequency_scenario_"))
}

/// Recompute `EMI-CONDUCTED` with the extracted connection inductances and put the result in the place of the
/// default findings and coverage entries of the cells that have an extraction.
fn replace_conducted(
    board: &PhysicalBoard,
    view: &FlatElectricalView,
    model: &EmiModel,
    report: &mut EmiCheckReport,
    extracted: &[ExtractedConnections],
) {
    let again = emi_check_with_connections(board, view, model, extracted);
    let of_cell = |cell: Option<&str>| extracted.iter().any(|e| Some(e.controller.as_str()) == cell);
    let mut replacements: Vec<EmiFinding> = again
        .findings
        .into_iter()
        .filter(|f| f.finding.code == "EMI-CONDUCTED" && of_cell(f.cell.as_deref()))
        .collect();
    for slot in report.findings.iter_mut().filter(|f| f.finding.code == "EMI-CONDUCTED" && of_cell(f.cell.as_deref())) {
        if let Some(position) =
            replacements.iter().position(|r| r.cell == slot.cell && scenario_of(r) == scenario_of(slot))
        {
            *slot = replacements.remove(position);
        }
    }
    report.findings.extend(replacements);
    let coverage_of = |check: &str| {
        extracted.iter().any(|e| {
            check == format!("EMI-CONDUCTED:{}", e.controller)
                || check.starts_with(&format!("EMI-CONDUCTED:{}@", e.controller))
        })
    };
    let new: Vec<_> = again.coverage.into_iter().filter(|c| coverage_of(&c.check)).collect();
    report.coverage.retain(|c| !coverage_of(&c.check));
    report.coverage.extend(new);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_boost_extraction_is_never_used_in_the_buck_conducted_model_and_says_so() {
        let mut result = extraction(false);
        assert!(not_used(&result).is_none(), "a buck extraction of a sound mesh is used");
        result.flags.push("boost_cell".to_owned());
        let reason = not_used(&result).expect("a boost extraction is not used");
        assert!(reason.contains("buck model") && reason.contains("not applicable"), "{reason}");
        assert!(connections_of("U1", &result).is_none());
        assert!(text_line(&result, None, None).contains("NOT used in EMI-CONDUCTED"));
    }

    #[test]
    fn the_extraction_is_defined_for_buck_and_boost_cells_only() {
        for topology in ["buck", "boost", ""] {
            assert!(supported_topology(topology), "{topology:?}");
        }
        for topology in ["buck_boost", "inverting", "flyback", "charge_pump"] {
            assert!(!supported_topology(topology), "{topology:?}");
            let message = unsupported_message(topology);
            assert!(message.contains("buck and boost cells") && message.contains(topology), "{message}");
        }
        assert!(unsupported_message("").contains("unknown topology"));
    }

    fn extraction(single: bool) -> HotLoopExtraction {
        let mesh = |role, l: f64| copper_extract::hotloop::MeshRun {
            width_cells: 2,
            defect_cell_nm: 50_000,
            loop_cell_nm: 50_000,
            role,
            cell_nm: 340_000,
            coarse_nm: 1_690_000,
            filaments: 1900,
            nodes: 1000,
            loops: 900,
            barrels: 2,
            coarsen_steps: 2,
            inductance_nh: vec![l, l * 0.95, l * 0.94],
            resistance_ohm: vec![0.01, 0.012, 0.013],
            inductance_matrix_nh: vec![vec![vec![l]], vec![vec![l * 0.95]], vec![vec![l * 0.94]]],
            resistance_matrix_ohm: vec![vec![vec![0.01]], vec![vec![0.012]], vec![vec![0.013]]],
            dropped_bars: 0,
            gap_bars_dropped: 0,
            refine_rounds: 0,
            refinements_applied: 0,
            refinements_skipped: 0,
            unresolved_gap_count: 0,
            copper_components: 1,
            mesh_components: 1,
            topology_mismatches: 0,
            seconds: 3.0,
            assemble_seconds: 2.0,
            solve_seconds: 1.0,
        };
        HotLoopExtraction {
            selected_port: 0,
            port_observations: Vec::new(),
            cell: "U1".to_owned(),
            frequencies_hz: vec![1e6, 1e7, 1e8],
            inductance_nh: vec![4.2, 4.0, 3.95],
            resistance_ohm: vec![0.01, 0.012, 0.013],
            meshes: if single {
                vec![mesh("standard", 4.2)]
            } else {
                vec![mesh("standard", 4.2), mesh("refined", 4.3)]
            },
            mesh_difference_pct: if single { Vec::new() } else { vec![2.3, 2.4, 2.4] },
            status: "indicative",
            status_reasons: vec!["the mesh was coarsened".to_owned()],
            flags: vec!["assumed_stackup".to_owned(), "coarsened".to_owned()],
            notes: Vec::new(),
            not_modelled: vec!["skin effect".to_owned()],
            nets: vec!["GND".to_owned()],
            other_nets: Vec::new(),
            window_mm: [10.0, 10.0, 20.0, 20.0],
            layers: vec![("F.Cu".to_owned(), 0.0)],
            tracks: 1,
            pads: 2,
            fill_shapes: 3,
            vias: 4,
            islands_removed: 0,
            zone_fills: 1,
            fill_seconds: 0.2,
            via_currents: vec![Vec::new(), Vec::new(), Vec::new()],
            seconds: 7.0,
            port_description: "port".to_owned(),
            port_labels: vec!["hot loop".to_owned()],
            inductance_matrix_nh: vec![vec![vec![4.2]], vec![vec![4.0]], vec![vec![3.95]]],
            matrix_difference_pct: 0.0,
            connection_legs: false,
            synthesized_legs: Vec::new(),
            convergence: copper_extract::convergence::assess(&[], &[], &[], 35e-6),
            unconnected_capacitors: Vec::new(),
            terminals_joining_pieces: Vec::new(),
            reference: None,
            reference_error: None,
            copper_components: 1,
            mesh_components: 1,
            unmeshed_pieces: 0,
            topology_mismatches: Vec::new(),
            unresolved_gaps: Vec::new(),
            unresolved_gap_count: 0,
            currents: None,
            earlier_difference_pct: if single { Vec::new() } else { vec![3.0, 3.1, 3.1] },
        }
    }

    #[test]
    fn the_numerical_sensitivity_parameter_assumptions_and_omissions_are_separate_keys() {
        let value = result_value(&extraction(false), Some(4.97), Some(4.84), &HotLoopOptions::default());
        assert_eq!(
            value.get("numerical_sensitivity_pct"),
            Some(&Value::Array(vec![Value::Float(2.3), Value::Float(2.4), Value::Float(2.4)]))
        );
        assert!(value.get("parameter_assumptions").and_then(Value::as_array).is_some_and(|a| a.len() >= 3));
        assert_eq!(value.get("not_modelled").and_then(Value::as_array).map(<[Value]>::len), Some(1));
        assert_eq!(value.get("fullwave_nh"), Some(&Value::Float(4.84)));
        let text = text_line(&extraction(false), Some(4.97), Some(4.84));
        assert!(
            text.contains("not an accuracy") && text.contains("closed form 4.97") && text.contains("full wave 4.84"),
            "{text}"
        );
        assert!(!text.contains("+-"), "{text}");
    }

    #[test]
    fn an_extraction_that_does_not_have_the_coppers_connectivity_is_not_used_and_a_synthesized_leg_is_passed_on() {
        let mut ok = extraction(false);
        ok.status = "ok";
        ok.port_labels = vec!["hot loop".to_owned(), "CIN2".to_owned()];
        ok.inductance_matrix_nh = vec![vec![vec![4.2, 0.3], vec![0.3, 1.5]]; 3];
        let used = connections_of("U1", &ok).expect("a positive definite matrix of a sound extraction is used");
        assert!(used.synthesized.is_empty());
        // A straight bar closed CIN2's port: the connection says so, so that its value stays the estimate.
        let mut synth = ok.clone();
        synth.synthesized_legs = vec![copper_extract::board::SynthesizedLeg {
            capacitor: "CIN2".to_owned(),
            pad: "CIN2.1".to_owned(),
            net: "VIN".to_owned(),
            to: "CIN supply CIN.1".to_owned(),
            length_mm: 2.0,
        }];
        assert_eq!(connections_of("U1", &synth).expect("used").synthesized, vec!["CIN2".to_owned()]);
        // The mesh cut the copper apart (or joined what is not joined): the numbers are not the board's.
        let mut bad = ok.clone();
        bad.status = "error";
        bad.topology_mismatches = vec!["copper that is one piece is cut into 2 pieces by the mesh".to_owned()];
        assert!(connections_of("U1", &bad).is_none());
        let value = result_value(&bad, None, None, &HotLoopOptions::default());
        assert_eq!(value.get("status").and_then(Value::as_str), Some("error"));
        let topology = value.get("topology").and_then(Value::as_object).expect("topology");
        assert_eq!(topology.get("mismatches").and_then(Value::as_array).map(<[Value]>::len), Some(1));
    }

    #[test]
    fn a_single_mesh_has_no_numerical_sensitivity_and_says_so() {
        let value = result_value(&extraction(true), None, None, &HotLoopOptions::default());
        assert_eq!(value.get("numerical_sensitivity_pct"), Some(&Value::Null));
        assert_eq!(
            value.get("numerical_sensitivity_unavailable").and_then(Value::as_str),
            Some("a single mesh was run")
        );
        assert_eq!(value.get("closed_form_nh"), Some(&Value::Null));
        assert!(text_line(&extraction(true), None, None).contains("single mesh"));
    }

    fn fullwave(l: f64, status: &str, sensitivity: Option<f64>) -> Object {
        let mut o = Object::new();
        put(&mut o, "inductance_lowest_nh", Value::from(l));
        put(&mut o, "lowest_frequency_mhz", Value::from(30.0));
        put(&mut o, "status", Value::from(status));
        put(&mut o, "mesh_sensitivity_pct", sensitivity.map_or(Value::Null, Value::from));
        o
    }

    #[test]
    fn the_cross_check_states_agreement_or_disagreement_against_the_two_numerical_sensitivities() {
        let r = extraction(false);
        // 3.95 nH at 100 MHz against 3.99 nH: 1.0 % apart, sensitivities 2.4 and 4 %.
        let near = cross_check(&r, Some(&fullwave(3.99, "ok", Some(4.0)))).expect("cross-check");
        assert_eq!(near.value.get("relation").and_then(Value::as_str), Some("within_sensitivities"));
        assert!(near.statement.contains("agree within their numerical sensitivities"), "{}", near.statement);
        assert!(
            near.statement.contains("2.4 %") && near.statement.contains("4.0 %") && near.statement.contains("30 MHz")
        );
        // 3.95 against 4.84: 18 % apart.
        let far = cross_check(&r, Some(&fullwave(4.84, "ok", Some(4.0)))).expect("cross-check");
        assert_eq!(far.value.get("relation").and_then(Value::as_str), Some("beyond_sensitivities"));
        assert!(far.statement.contains("disagree by more than their numerical sensitivities"), "{}", far.statement);
        // No verdict words, ever.
        for c in [&near, &far] {
            assert!(c.statement.contains("not a pass or fail") && !c.statement.contains("PASS"), "{}", c.statement);
        }
    }

    #[test]
    fn the_cross_check_makes_no_statement_without_a_sensitivity_on_either_side() {
        let indicative =
            cross_check(&extraction(false), Some(&fullwave(7.3, "indicative", None))).expect("cross-check");
        assert_eq!(indicative.value.get("relation").and_then(Value::as_str), Some("not_stated"));
        assert!(indicative.statement.contains("indicative only"), "{}", indicative.statement);
        let single = cross_check(&extraction(true), Some(&fullwave(4.8, "ok", Some(4.0)))).expect("cross-check");
        assert_eq!(single.value.get("relation").and_then(Value::as_str), Some("not_stated"));
        assert!(single.statement.contains("one mesh"), "{}", single.statement);
        assert!(cross_check(&extraction(false), None).is_none());
    }
}
