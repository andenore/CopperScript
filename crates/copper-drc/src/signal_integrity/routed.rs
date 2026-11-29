//! Impedance screening of a net's FINAL copper (`verify_routed_impedance`), for the routing-stage requirement
//! verifier.
//!
//! [`screen_impedance`](super::screen_impedance) screens a routing RULE: its declared width on each allowed layer.
//! This screens what was built: every routed track and arc chord of the net, at its own width and on its own layer,
//! with the same closed forms (Hammerstad microstrip, IPC-2141A stripline) against the declared stack-up, and with
//! the reference copper the closed form assumes looked up in the native zone fill of the final board.
//!
//! A routed piece is **exempt** when it is copper of a synthesized antenna (the radiator, not a line) or a breakout
//! neck: narrower than the rule's line width and inside the rule's declared breakout region (both ends within
//! `breakout_length` of one terminal land of the net: the region in which DRC applies `breakout_width` and
//! `breakout_clearance`, [`BreakoutRegions::region`]). Line-width copper inside a breakout region is screened.
//!
//! Every other piece is **evaluable** when the closed form applies to it:
//! - its layer has declared dielectrics on its adjacent sides, each bounded by a copper layer (the reference planes
//!   whose spacing the closed form takes), and the estimate can be computed;
//! - the native fill puts reference copper (the rule's `return_via_net`, else copper of any net) on every reference
//!   layer under the whole conductor and [`RETURN_WINDOW_H`] dielectric heights each side of it, the window inside
//!   which about four fifths of a thin trace's return current flows: the closed form assumes a wide plane;
//! - no zone fill on the piece's own layer lies inside that window: coplanar (grounded-coplanar) copper is not
//!   modelled.
//!
//! The verdict: **fail** when an evaluable piece's estimate is outside the target tolerance; otherwise **blocked**
//! when any checked piece is not evaluable (or there is nothing to check), naming why; otherwise **pass**. A
//! differential rule stays blocked: the pair's coupled geometry is not established from final copper here.
//!
//! A pass is a 2D closed-form screening estimate of width and dielectric against the declared stack-up: it ignores
//! solder mask, roughness, glass weave, etch profile, discrete copper of other nets beside the trace (pads, tracks)
//! and frequency dependence. It is not RF qualification, a field-solver result or the fabricator's impedance
//! control.

use copper_cam::poly::{self, Shapes};
use copper_json::Value;
use copper_pcb::board::{NetRoutingRule, PhysicalBoard, TrackSegment};
use copper_physical::{CopperLayer, Point};
use indexmap::{IndexMap, IndexSet};

use super::{decimal, differential, estimate, mm, ohm, text, tolerance, within};
use crate::breakout::BreakoutRegions;
use crate::emi::defaults::RETURN_WINDOW_H;
use crate::emi::return_path::{PlaneFills, ReturnPathInput};

/// Sagitta bound of a flattened arc, nm (the EMI return-path check's).
const ARC_TOLERANCE_NM: i64 = 5_000;
/// A piece of a difference or intersection smaller than this is rounding of the polygon operations, nm^2 (1 um^2).
const NEGLIGIBLE_AREA_NM2: f64 = 1.0e6;
/// Station lengths below this are rounding, nm.
const NEGLIGIBLE_NM: f64 = 1_000.0;

/// What the screen says the closed form does not cover, for every verdict.
pub const ROUTED_IMPEDANCE_SCOPE: &str = "2D closed-form screening estimate of final track width and layer against \
the declared stack-up (ignores solder mask, roughness, weave, etch profile, discrete neighbouring copper and \
frequency); screening estimate, not sign-off or RF qualification";

/// The verdict of [`verify_routed_impedance`]: `status` is `pass`, `fail` or `blocked`.
#[derive(Clone, Debug)]
pub struct RoutedImpedance {
    pub status: &'static str,
    pub detail: String,
    pub measurements: Vec<Value>,
}

impl RoutedImpedance {
    fn blocked(detail: String, measurements: Vec<Value>) -> RoutedImpedance {
        RoutedImpedance { status: "blocked", detail, measurements }
    }
}

/// One straight piece of the net's routed copper.
struct Piece {
    layer: CopperLayer,
    ends: [Point; 2],
    width_nm: i64,
}

impl Piece {
    fn a(&self) -> [f64; 2] {
        [self.ends[0].x_nm as f64, self.ends[0].y_nm as f64]
    }

    fn length(&self) -> f64 {
        let (a, b) = (self.ends[0], self.ends[1]);
        ((b.x_nm - a.x_nm) as f64).hypot((b.y_nm - a.y_nm) as f64)
    }

    fn unit(&self) -> [f64; 2] {
        let (a, b, length) = (self.ends[0], self.ends[1], self.length().max(1e-9));
        [(b.x_nm - a.x_nm) as f64 / length, (b.y_nm - a.y_nm) as f64 / length]
    }

    /// `half` each side of the centre line, flush at the ends.
    fn strip(&self, half: f64) -> Shapes {
        let (a, d) = (self.a(), self.unit());
        let b = [self.ends[1].x_nm as f64, self.ends[1].y_nm as f64];
        let n = [-d[1] * half, d[0] * half];
        poly::polygon(&[
            (a[0] + n[0], a[1] + n[1]),
            (b[0] + n[0], b[1] + n[1]),
            (b[0] - n[0], b[1] - n[1]),
            (a[0] - n[0], a[1] - n[1]),
        ])
    }

    /// The length of the centre line beside some part of `shapes` (pieces of negligible area left out), and the
    /// vertex of those pieces nearest the centre line: its distance from the line and the point, nm.
    fn stations(&self, shapes: &Shapes) -> (f64, Option<(f64, [f64; 2])>) {
        let (a, d, length) = (self.a(), self.unit(), self.length());
        let mut intervals = Vec::new();
        let mut nearest: Option<(f64, [f64; 2])> = None;
        for shape in shapes.iter().filter(|shape| poly::shape_area(shape).abs() > NEGLIGIBLE_AREA_NM2) {
            let Some(outer) = shape.first() else { continue };
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for p in outer {
                let (x, y) = (p.x as f64 - a[0], p.y as f64 - a[1]);
                let t = (x * d[0] + y * d[1]).clamp(0.0, length);
                (lo, hi) = (lo.min(t), hi.max(t));
                let across = (x * d[1] - y * d[0]).abs();
                if nearest.is_none_or(|(distance, _)| across < distance) {
                    nearest = Some((across, [p.x as f64, p.y as f64]));
                }
            }
            if hi > lo {
                intervals.push((lo, hi));
            }
        }
        intervals.sort_by(|x, y| x.0.total_cmp(&y.0));
        let (mut total, mut end) = (0.0, f64::NEG_INFINITY);
        for (lo, hi) in intervals {
            let start = lo.max(end);
            if hi > start {
                total += hi - start;
            }
            end = end.max(hi);
        }
        (total, nearest)
    }
}

/// The routed pieces of `net` with whether each is synthesized antenna copper.
fn pieces(board: &PhysicalBoard, net: &str) -> copper_pcb::Result<Vec<(Piece, bool)>> {
    let antenna: IndexSet<TrackSegment> = copper_pcb::antenna::antenna_tracks(board)?;
    let mut result = Vec::new();
    for track in board.tracks.iter().filter(|t| t.net == net) {
        let piece = Piece { layer: track.layer, ends: [track.start, track.end], width_nm: track.width_nm };
        result.push((piece, antenna.contains(track)));
    }
    for arc in board.arcs.iter().filter(|a| a.net == net) {
        let geometry = arc.geometry()?;
        for pair in geometry.chords(arc.start, arc.end, ARC_TOLERANCE_NM).windows(2) {
            result.push((Piece { layer: arc.layer, ends: [pair[0], pair[1]], width_nm: arc.width_nm }, false));
        }
    }
    result.retain(|(piece, _)| piece.length() > 0.0);
    Ok(result)
}

/// The reference planes of `layer` as the closed form takes them: per adjacent declared dielectric, the copper layer
/// on its far side and the dielectric's thickness. `Err` names what the declared stack-up lacks.
fn reference_planes(board: &PhysicalBoard, layer: CopperLayer) -> Result<Vec<(CopperLayer, i64)>, String> {
    let layers = &board.stackup.physical_layers;
    let Some(index) = layers.iter().position(|item| item.copper_layer == Some(layer)) else {
        return Err(format!("{} is not a layer of the declared stack-up", layer.value()));
    };
    let mut planes = Vec::new();
    for (near, far) in [(index.checked_sub(1), index.checked_sub(2)), (Some(index + 1), Some(index + 2))] {
        let Some(dielectric) = near.and_then(|i| layers.get(i)) else { continue };
        if dielectric.copper_layer.is_some() || dielectric.relative_permittivity.is_none() {
            return Err(format!("{} has no declared dielectric on one of its sides", layer.value()));
        }
        match far.and_then(|i| layers.get(i)).and_then(|item| item.copper_layer) {
            Some(plane) => planes.push((plane, dielectric.thickness_nm)),
            None => {
                return Err(format!(
                    "the dielectric {} beside {} is not bounded by a copper layer, so its thickness is not the plane \
                     spacing the closed form takes",
                    copper_json::python_str_repr(&dielectric.id),
                    layer.value()
                ));
            }
        }
    }
    if planes.is_empty() {
        return Err(format!("{} has no adjacent declared dielectric", layer.value()));
    }
    Ok(planes)
}

/// The zone-fill copper on `layer` whose net `keep` accepts, clipped to `window` (nm, `[x0, y0, x1, y1]`).
fn fills_on(fills: &PlaneFills, layer: CopperLayer, window: [f64; 4], keep: impl Fn(&str) -> bool) -> Shapes {
    let clip = poly::polygon(&[
        (window[0], window[1]),
        (window[2], window[1]),
        (window[2], window[3]),
        (window[0], window[3]),
    ]);
    let mut all: Shapes = Vec::new();
    for fill in fills.fills.iter().filter(|fill| fill.layer == layer && keep(&fill.net)) {
        for shape in &fill.shapes {
            let (x0, y0, x1, y1) = poly::bounds(shape);
            if (x1 as f64) < window[0] || (x0 as f64) > window[2] || (y1 as f64) < window[1] || (y0 as f64) > window[3]
            {
                continue;
            }
            all.push(shape.clone());
        }
    }
    poly::intersection(&poly::union(&all), &clip)
}

fn int(value: f64) -> Value {
    Value::from(value.round() as i64)
}

fn strings(items: impl IntoIterator<Item = String>) -> Value {
    Value::Array(items.into_iter().map(|item| Value::from(item.as_str())).collect())
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

/// Per layer: what the reference and coplanar checks measured.
#[derive(Default)]
struct LayerRecord {
    length: f64,
    planes: Vec<(CopperLayer, i64)>,
    conductor_uncovered: f64,
    window_uncovered: f64,
    /// The missing reference copper nearest the conductor: distance from its edge and the point, nm.
    window_gap: Option<(f64, [f64; 2])>,
    coplanar: f64,
    coplanar_gap: Option<f64>,
    coplanar_nets: IndexSet<String>,
}

/// Screen the final copper of `net` against its routing rule on `board` (the last rule of the net, as DRC keys
/// them) and the declared stack-up, with the reference copper of `fills` (see the module documentation).
pub fn verify_routed_impedance(
    board: &PhysicalBoard,
    net: &str,
    fills: &ReturnPathInput<'_>,
) -> copper_pcb::Result<RoutedImpedance> {
    let Some(rule) = board.net_routing_rules.iter().rev().find(|rule| rule.net == net) else {
        return Ok(RoutedImpedance::blocked(format!("{net} has no routing rule on the final board"), Vec::new()));
    };
    verify(board, rule, fills)
}

fn verify(
    board: &PhysicalBoard,
    rule: &NetRoutingRule,
    fills: &ReturnPathInput<'_>,
) -> copper_pcb::Result<RoutedImpedance> {
    let net = rule.net.as_str();
    if differential(rule.kind) || rule.differential_partner.is_some() {
        return Ok(RoutedImpedance::blocked(
            "a differential impedance target needs the pair's coupled geometry (gap, symmetry, coupled length) \
             established from final copper; no final-copper pair verifier exists"
                .to_owned(),
            Vec::new(),
        ));
    }
    // Python's `or` treats a zero single-ended target as absent, as `screen_impedance` does.
    let Some(target) = rule.target_single_ended_ohms.filter(|t| *t != 0).or(rule.target_impedance_ohms) else {
        return Ok(RoutedImpedance::blocked("the rule declares no impedance target".to_owned(), Vec::new()));
    };
    let tolerance = tolerance(rule);
    let tolerance_source = if rule.impedance_tolerance_percent.is_some() { "declared" } else { "default" };
    if board.stackup.physical_layers.is_empty() {
        return Ok(RoutedImpedance::blocked(
            format!("{net}: the board has no declared stack-up, so the impedance of its copper cannot be estimated"),
            Vec::new(),
        ));
    }
    let all = pieces(board, net)?;
    if all.is_empty() {
        return Ok(RoutedImpedance::blocked(format!("{net} has no routed track or arc copper"), Vec::new()));
    }
    let regions = rule.breakout_length_nm.map(|_| BreakoutRegions::new(board));
    let line_width = rule.width_nm.filter(|width| *width != 0).unwrap_or(board.rules.default_track_width_nm);
    let (mut breakout, mut antenna) = (0.0, 0.0);
    let mut checked: Vec<Piece> = Vec::new();
    for (piece, radiator) in all {
        if radiator {
            antenna += piece.length();
        } else if piece.width_nm < line_width
            && regions.as_ref().is_some_and(|regions| regions.region(net, &piece.ends).is_some())
        {
            breakout += piece.length();
        } else {
            checked.push(piece);
        }
    }
    let mut measurements = vec![object(vec![
        ("property", Value::from("impedance_exempt")),
        ("breakout_neck_length_nm", int(breakout)),
        ("antenna_length_nm", int(antenna)),
        ("checked_length_nm", int(checked.iter().map(Piece::length).sum())),
    ])];
    if checked.is_empty() {
        return Ok(RoutedImpedance::blocked(
            format!("{net}: every routed piece is a breakout neck or antenna copper; no line copper to screen"),
            measurements,
        ));
    }
    let fills = match fills {
        ReturnPathInput::Fills(fills) => Ok(*fills),
        ReturnPathInput::NotRequested => Err("no native zone fill of the final board was supplied".to_owned()),
        ReturnPathInput::Unavailable(reason) => {
            Err(format!("the native zone fill of the final board failed: {reason}"))
        }
    };
    // Estimates by (layer, width); reference and coplanar records by layer; reasons a piece is not evaluable.
    /// Routed length, impedance, verdict and structure of one (layer, width).
    type Estimate = (f64, Option<copper_units::Decimal>, Option<bool>, String);
    let mut estimates: IndexMap<(CopperLayer, i64), Estimate> = IndexMap::new();
    let mut records: IndexMap<CopperLayer, LayerRecord> = IndexMap::new();
    let mut unevaluable: IndexSet<String> = IndexSet::new();
    let mut failed: Vec<String> = Vec::new();
    let nets = [net.to_owned()];
    for piece in &checked {
        let length = piece.length();
        let record = records.entry(piece.layer).or_default();
        record.length += length;
        let planes = match reference_planes(board, piece.layer) {
            Ok(planes) => planes,
            Err(reason) => {
                unevaluable.insert(reason);
                continue;
            }
        };
        record.planes = planes.clone();
        let found = estimate(&board.stackup, piece.layer, piece.width_nm, None, &nets, Some(target), None, &tolerance);
        let passed = within(found.single_ended_ohms.as_ref(), Some(target), &tolerance);
        let entry = estimates
            .entry((piece.layer, piece.width_nm))
            .or_insert_with(|| (0.0, found.single_ended_ohms.clone(), passed, found.structure.to_owned()));
        entry.0 += length;
        let Some(ohms) = found.single_ended_ohms.as_ref() else {
            unevaluable.insert(format!(
                "{} at {} mm: {}",
                piece.layer.value(),
                mm(piece.width_nm),
                found.validity.join("; ")
            ));
            continue;
        };
        let fills = match &fills {
            Ok(fills) => *fills,
            Err(reason) => {
                unevaluable.insert(format!("reference copper under the routed copper is not verified: {reason}"));
                continue;
            }
        };
        let half = piece.width_nm as f64 / 2.0;
        let mut evaluable = true;
        let mut nearest_height = i64::MAX;
        for (plane, height) in &planes {
            nearest_height = nearest_height.min(*height);
            let window = half + RETURN_WINDOW_H.0 * *height as f64;
            let (a, b) = (piece.ends[0], piece.ends[1]);
            let reach = window + 1.0;
            let bounds = [
                a.x_nm.min(b.x_nm) as f64 - reach,
                a.y_nm.min(b.y_nm) as f64 - reach,
                a.x_nm.max(b.x_nm) as f64 + reach,
                a.y_nm.max(b.y_nm) as f64 + reach,
            ];
            let reference = fills_on(fills, *plane, bounds, |fill| {
                rule.return_via_net.as_deref().is_none_or(|wanted| fill == wanted)
            });
            let (under, _) = piece.stations(&poly::difference(&piece.strip(half), &reference));
            let (beside, gap) = piece.stations(&poly::difference(&piece.strip(window), &reference));
            if let Some((distance, at)) = gap.filter(|_| beside > NEGLIGIBLE_NM) {
                let distance = (distance - half).max(0.0);
                if record.window_gap.is_none_or(|(known, _)| distance < known) {
                    record.window_gap = Some((distance, at));
                }
            }
            record.conductor_uncovered += if under > NEGLIGIBLE_NM { under } else { 0.0 };
            record.window_uncovered += if beside > NEGLIGIBLE_NM { beside } else { 0.0 };
            if under > NEGLIGIBLE_NM || beside > NEGLIGIBLE_NM {
                evaluable = false;
            }
        }
        // Coplanar copper: zone fill of another net on the piece's own layer inside the window of the nearer plane.
        let window = half + RETURN_WINDOW_H.0 * nearest_height as f64;
        let (a, b) = (piece.ends[0], piece.ends[1]);
        let bounds = [
            a.x_nm.min(b.x_nm) as f64 - window - 1.0,
            a.y_nm.min(b.y_nm) as f64 - window - 1.0,
            a.x_nm.max(b.x_nm) as f64 + window + 1.0,
            a.y_nm.max(b.y_nm) as f64 + window + 1.0,
        ];
        let beside = fills_on(fills, piece.layer, bounds, |fill| fill != net);
        let (coplanar, gap) = piece.stations(&poly::intersection(&piece.strip(window), &beside));
        if coplanar > NEGLIGIBLE_NM {
            evaluable = false;
            record.coplanar += coplanar;
            if let Some((gap, _)) = gap {
                let gap = (gap - half).max(0.0);
                record.coplanar_gap = Some(record.coplanar_gap.map_or(gap, |g: f64| g.min(gap)));
            }
            record.coplanar_nets.extend(
                fills
                    .fills
                    .iter()
                    .filter(|fill| fill.layer == piece.layer && fill.net != net)
                    .filter(|fill| !poly::intersection(&piece.strip(window), &fill.shapes).is_empty())
                    .map(|fill| fill.net.clone()),
            );
        }
        if evaluable && passed == Some(false) {
            failed.push(format!(
                "{} mm of {} at {} mm width on {} screens at {} (target {target} ohm ±{}%)",
                mm(length.round() as i64),
                net,
                mm(piece.width_nm),
                piece.layer.value(),
                ohm(ohms),
                text(&tolerance)
            ));
        }
    }
    for ((layer, width), (length, ohms, passed, structure)) in &estimates {
        measurements.push(object(vec![
            ("property", Value::from("impedance")),
            ("layer", Value::from(layer.value())),
            ("structure", Value::from(structure.as_str())),
            ("width_nm", Value::from(*width)),
            ("length_nm", int(*length)),
            ("estimate_ohms", ohms.as_ref().map_or(Value::Null, |value| Value::from(text(value).as_str()))),
            ("target_ohms", Value::from(target)),
            ("tolerance_percent", Value::from(text(&tolerance).as_str())),
            ("tolerance_source", Value::from(tolerance_source)),
            ("passed", passed.map_or(Value::Null, Value::Bool)),
            ("evidence_grade", Value::from("screening")),
        ]));
    }
    let reference_nets = match &rule.return_via_net {
        Some(wanted) => vec![wanted.clone()],
        None => vec!["any".to_owned()],
    };
    for (layer, record) in &records {
        let mut gaps: Vec<String> = Vec::new();
        if record.conductor_uncovered > 0.0 {
            gaps.push(format!(
                "{} mm with no reference copper under the conductor",
                mm(record.conductor_uncovered.round() as i64)
            ));
        }
        if record.window_uncovered > 0.0 && record.window_uncovered > record.conductor_uncovered {
            let nearest = record.window_gap.map_or(String::new(), |(distance, at)| {
                format!(
                    " (nearest missing copper {} mm from the conductor edge at ({}, {}) mm)",
                    mm(distance.round() as i64),
                    mm(at[0].round() as i64),
                    mm(at[1].round() as i64)
                )
            });
            gaps.push(format!(
                "{} mm whose reference copper does not reach {} H ({} mm) each side of the conductor{nearest}",
                mm(record.window_uncovered.round() as i64),
                RETURN_WINDOW_H.0,
                mm((RETURN_WINDOW_H.0 * record.planes.iter().map(|(_, h)| *h).min().unwrap_or(0) as f64).round()
                    as i64)
            ));
        }
        if record.coplanar > 0.0 {
            let nets: Vec<&str> = record.coplanar_nets.iter().map(String::as_str).collect();
            gaps.push(format!(
                "{} mm with coplanar zone copper ({}) within {} H, nearest gap {} mm (grounded-coplanar is not modelled)",
                mm(record.coplanar.round() as i64),
                nets.join(", "),
                RETURN_WINDOW_H.0,
                mm(record.coplanar_gap.unwrap_or(0.0).round() as i64)
            ));
        }
        if !gaps.is_empty() {
            let planes: Vec<&str> = record.planes.iter().map(|(plane, _)| plane.value()).collect();
            unevaluable.insert(format!("{} over {}: {}", layer.value(), planes.join("/"), gaps.join("; ")));
        }
        measurements.push(object(vec![
            ("property", Value::from("impedance_reference")),
            ("layer", Value::from(layer.value())),
            ("length_nm", int(record.length)),
            ("reference_layers", strings(record.planes.iter().map(|(plane, _)| plane.value().to_owned()))),
            ("dielectric_heights_nm", Value::Array(record.planes.iter().map(|(_, h)| Value::from(*h)).collect())),
            ("reference_nets", strings(reference_nets.clone())),
            ("window_heights", Value::from(text(&decimal(RETURN_WINDOW_H.0 as i64)).as_str())),
            ("fill_evaluated", Value::Bool(fills.is_ok())),
            ("conductor_uncovered_length_nm", int(record.conductor_uncovered)),
            ("window_uncovered_length_nm", int(record.window_uncovered)),
            ("nearest_window_gap_nm", record.window_gap.map_or(Value::Null, |(distance, _)| int(distance))),
            ("coplanar_length_nm", int(record.coplanar)),
            ("nearest_coplanar_gap_nm", record.coplanar_gap.map_or(Value::Null, int)),
        ]));
    }
    let exempt = if breakout + antenna > 0.0 {
        format!(
            "; exempt: {} mm breakout neck copper, {} mm antenna copper",
            mm(breakout.round() as i64),
            mm(antenna.round() as i64)
        )
    } else {
        String::new()
    };
    if !failed.is_empty() {
        let detail = format!("impedance: {}{exempt}; {ROUTED_IMPEDANCE_SCOPE}", failed.join("; "));
        return Ok(RoutedImpedance { status: "fail", detail, measurements });
    }
    if !unevaluable.is_empty() {
        let reasons: Vec<&str> = unevaluable.iter().map(String::as_str).collect();
        let detail =
            format!("impedance of {net} cannot be screened on its final copper: {}{exempt}", reasons.join("; "));
        return Ok(RoutedImpedance::blocked(detail, measurements));
    }
    let screened: Vec<String> = estimates
        .iter()
        .map(|((layer, width), (length, ohms, _, structure))| {
            format!(
                "{} mm {structure} on {} at {} mm: {}",
                mm(length.round() as i64),
                layer.value(),
                mm(*width),
                ohms.as_ref().map_or("not screened".to_owned(), ohm)
            )
        })
        .collect();
    let references: Vec<String> = records
        .iter()
        .map(|(layer, record)| {
            let planes: Vec<&str> = record.planes.iter().map(|(plane, _)| plane.value()).collect();
            format!("{} over filled {} on {}", layer.value(), reference_nets.join(","), planes.join("/"))
        })
        .collect();
    let detail = format!(
        "impedance: {} within {target} ohm ±{}% ({tolerance_source} tolerance); {}, reference copper filled {} H each \
         side, no coplanar zone copper{exempt}; {ROUTED_IMPEDANCE_SCOPE}",
        screened.join("; "),
        text(&tolerance),
        references.join("; "),
        RETURN_WINDOW_H.0
    );
    Ok(RoutedImpedance { status: "pass", detail, measurements })
}
