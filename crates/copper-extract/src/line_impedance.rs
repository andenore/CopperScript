//! The characteristic impedance of routed lines on their FINAL copper, by two-dimensional field solutions of the
//! cross-sections the board really has.
//!
//! **Method.** Each routed track and arc chord of a net with an impedance target is cut across at regular stations.
//! A cut collects, on every copper layer it can see, the intervals of zone fill and routed copper; the layers above
//! and below are taken in turn until one is filled across the whole window. The section goes to
//! [`crate::capacitance`]: with `C` and `C0` the capacitance per metre with and without the dielectrics,
//! `Z = 1 / (c sqrt(C C0))`. Ground pours beside a line, partial planes and planes one layer further away are therefore
//! in the result rather than assumptions about it. A pair is driven in its odd mode (`+1/2 V`, `-1/2 V`) wherever its
//! partner runs beside it; where it does not, the pair's impedance is twice the single line's.
//!
//! **What it is valid for.** Quasi-static screening of uniform lines. All copper other than the line's own is held at
//! AC ground, whatever its net. Pads, via barrels, the line's own neighbouring turns, roughness, etch profile and
//! dispersion are not in it. The impedance of a stretch much shorter than a signal's edge is not what the signal
//! sees, so the result gives lengths outside the target and leaves the judgement to the reader.

use copper_cam::poly::{self, Shapes};
use copper_drc::emi::return_path::PlaneFills;
use copper_pcb::board::{NetRoutingRule, PhysicalBoard, RouteKind};
use copper_physical::{CopperLayer, Point};
use indexmap::{IndexMap, IndexSet};

use crate::capacitance::{Patch, Rect, SPEED_OF_LIGHT, Section, SectionMesh, Slab, Wall};

/// Distance between stations, nm.
const STEP_NM: f64 = 250_000.0;
/// Half the window: the larger of this many heights to the nearest copper layer and [`MIN_REACH_NM`].
const REACH_HEIGHTS: f64 = 6.0;
const MIN_REACH_NM: f64 = 800_000.0;
/// Air above or below an outer layer, nm.
const AIR_NM: f64 = 2_000_000.0;
/// Copper edges are rounded to this near the line and to the coarser step far from it, nm: a rounding well below
/// etch tolerance that lets equal cross-sections share one solution.
const NEAR_STEP_NM: f64 = 5_000.0;
const FAR_STEP_NM: f64 = 50_000.0;
const NEAR_NM: f64 = 400_000.0;
/// Two directions closer than this cosine are parallel.
const PARALLEL: f64 = 0.94;
/// One cell size at every copper edge, whatever the thinnest feature (the copper's own thickness would set it
/// otherwise); `the_mesh_is_fine_enough` measures what it leaves.
const MESH: SectionMesh = SectionMesh {
    fine_fraction: 1.0,
    fine_min: 8e-6,
    fine_max: 8e-6,
    growth: 1.4,
    coarse_fraction: 0.08,
    extrapolate: true,
};
const ARC_TOLERANCE_NM: i64 = 5_000;
const TOLERANCE_PERCENT: f64 = 10.0;

/// Solder mask over the outer layers, which a stack-up does not declare: it is printed liquid, so it is thicker on the
/// laminate between the copper than on the copper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mask {
    pub over_copper_nm: f64,
    pub over_laminate_nm: f64,
    pub er: f64,
}

/// One cut of a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub net: String,
    pub layer: CopperLayer,
    pub at: Point,
    pub length_nm: f64,
    pub width_nm: i64,
    /// The gap to the partner, for a station whose partner runs beside it.
    pub pair_gap_nm: Option<f64>,
    /// `None` when the section could not be solved.
    pub ohms: Option<f64>,
    /// Whether the nearest copper layer above and below (those that exist) is filled under the whole conductor.
    pub covered: bool,
    /// Nets of the copper the conductor's centre faces, nearest above and below.
    pub reference: Vec<(CopperLayer, String)>,
    piece: usize,
}

/// A layer change of a line and its return path.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub net: String,
    pub at: Point,
    pub layers: Vec<CopperLayer>,
    /// Centre distance to the nearest via of the return net, nm.
    pub return_via_nm: Option<f64>,
    pub limit_nm: Option<i64>,
}

/// The profile of one net or pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub nets: Vec<String>,
    pub target_ohms: f64,
    pub tolerance_percent: f64,
    pub stations: Vec<Station>,
    pub transitions: Vec<Transition>,
    /// The longest connected stretch outside the tolerance, nm, and its middle station's place and impedance.
    pub worst_run: Option<(f64, Point, CopperLayer, f64)>,
}

/// Length of `stations`, nm (`0.0`, not the `-0.0` of an empty sum).
fn total<'a>(stations: impl Iterator<Item = &'a Station>) -> f64 {
    stations.fold(0.0, |sum, s| sum + s.length_nm)
}

impl Line {
    pub fn length_nm(&self) -> f64 {
        self.stations.iter().map(|s| s.length_nm).sum()
    }

    fn outside(&self, station: &Station) -> bool {
        station.ohms.is_none_or(|z| (z / self.target_ohms - 1.0).abs() * 100.0 > self.tolerance_percent)
    }

    pub fn outside_nm(&self) -> f64 {
        total(self.stations.iter().filter(|s| self.outside(s)))
    }

    pub fn uncoupled_nm(&self) -> f64 {
        if self.nets.len() < 2 {
            return 0.0;
        }
        total(self.stations.iter().filter(|s| s.pair_gap_nm.is_none()))
    }

    pub fn uncovered_nm(&self) -> f64 {
        total(self.stations.iter().filter(|s| !s.covered))
    }

    /// The impedance below which `fraction` of the solved length lies.
    pub fn quantile(&self, fraction: f64) -> Option<f64> {
        let mut values: Vec<(f64, f64)> =
            self.stations.iter().filter_map(|s| s.ohms.map(|z| (z, s.length_nm))).collect();
        values.sort_by(|a, b| a.0.total_cmp(&b.0));
        let total: f64 = values.iter().map(|v| v.1).sum();
        let mut sum = 0.0;
        for (z, length) in &values {
            sum += length;
            if sum >= fraction * total {
                return Some(*z);
            }
        }
        values.last().map(|v| v.0)
    }
}

struct Piece {
    net: String,
    layer: CopperLayer,
    a: [f64; 2],
    b: [f64; 2],
    ends: [Point; 2],
    width: f64,
}

impl Piece {
    fn length(&self) -> f64 {
        (self.b[0] - self.a[0]).hypot(self.b[1] - self.a[1])
    }

    fn unit(&self) -> [f64; 2] {
        let length = self.length();
        [(self.b[0] - self.a[0]) / length, (self.b[1] - self.a[1]) / length]
    }

    fn corners(&self) -> [[f64; 2]; 4] {
        let (d, h) = (self.unit(), self.width / 2.0);
        let n = [-d[1] * h, d[0] * h];
        [
            [self.a[0] + n[0], self.a[1] + n[1]],
            [self.b[0] + n[0], self.b[1] + n[1]],
            [self.b[0] - n[0], self.b[1] - n[1]],
            [self.a[0] - n[0], self.a[1] - n[1]],
        ]
    }
}

fn pieces(board: &PhysicalBoard) -> copper_pcb::Result<Vec<Piece>> {
    let piece = |net: &str, layer, a: Point, b: Point, width: i64| Piece {
        net: net.to_owned(),
        layer,
        a: [a.x_nm as f64, a.y_nm as f64],
        b: [b.x_nm as f64, b.y_nm as f64],
        ends: [a, b],
        width: width as f64,
    };
    let mut all: Vec<Piece> = board.tracks.iter().map(|t| piece(&t.net, t.layer, t.start, t.end, t.width_nm)).collect();
    for arc in &board.arcs {
        for pair in arc.geometry()?.chords(arc.start, arc.end, ARC_TOLERANCE_NM).windows(2) {
            all.push(piece(&arc.net, arc.layer, pair[0], pair[1], arc.width_nm));
        }
    }
    all.retain(|p| p.length() > 0.0);
    Ok(all)
}

/// A cut: the line through `at` along `across`, `reach` each way.
#[derive(Clone, Copy)]
struct Cut {
    at: [f64; 2],
    across: [f64; 2],
    reach: f64,
}

impl Cut {
    /// Where the edge `p -> q` crosses the cut.
    fn crossing(&self, p: [f64; 2], q: [f64; 2]) -> Option<f64> {
        let side = |v: [f64; 2]| (v[0] - self.at[0]) * self.across[1] - (v[1] - self.at[1]) * self.across[0];
        let along = |v: [f64; 2]| (v[0] - self.at[0]) * self.across[0] + (v[1] - self.at[1]) * self.across[1];
        let (s, t) = (side(p), side(q));
        ((s < 0.0) != (t < 0.0)).then(|| along(p) + (along(q) - along(p)) * s / (s - t))
    }

    /// The intervals of a set of closed rings (even-odd) on the cut.
    fn intervals(&self, mut crossings: Vec<f64>) -> Vec<[f64; 2]> {
        crossings.sort_by(f64::total_cmp);
        crossings
            .chunks_exact(2)
            .map(|c| [c[0].max(-self.reach), c[1].min(self.reach)])
            .filter(|c| c[1] > c[0])
            .collect()
    }

    fn shapes(&self, shapes: &Shapes) -> Vec<[f64; 2]> {
        let mut found = Vec::new();
        for shape in shapes {
            let (x0, y0, x1, y1) = poly::bounds(shape);
            let (dx, dy) = (self.across[0].abs() * self.reach, self.across[1].abs() * self.reach);
            if (x1 as f64) < self.at[0] - dx
                || (x0 as f64) > self.at[0] + dx
                || (y1 as f64) < self.at[1] - dy
                || (y0 as f64) > self.at[1] + dy
            {
                continue;
            }
            let mut crossings = Vec::new();
            for ring in shape {
                for (i, p) in ring.iter().enumerate() {
                    let q = ring[(i + 1) % ring.len()];
                    crossings.extend(self.crossing([p.x as f64, p.y as f64], [q.x as f64, q.y as f64]));
                }
            }
            found.extend(self.intervals(crossings));
        }
        found
    }

    fn piece(&self, piece: &Piece) -> Option<[f64; 2]> {
        let c = piece.corners();
        let crossings = (0..4).filter_map(|i| self.crossing(c[i], c[(i + 1) % 4])).collect();
        self.intervals(crossings).first().copied()
    }
}

/// Whether the bounds of `piece` come within reach of `cut`.
fn near_cut(cut: &Cut, piece: &Piece) -> bool {
    let far = cut.reach + piece.width;
    [0, 1]
        .iter()
        .all(|&i| piece.a[i].min(piece.b[i]) <= cut.at[i] + far && piece.a[i].max(piece.b[i]) >= cut.at[i] - far)
}

/// Sorted intervals with touching ones (closer than the near rounding) joined.
fn merged(mut intervals: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    intervals.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut result: Vec<[f64; 2]> = Vec::new();
    for item in intervals {
        match result.last_mut() {
            Some(last) if item[0] <= last[1] + NEAR_STEP_NM => last[1] = last[1].max(item[1]),
            _ => result.push(item),
        }
    }
    result
}

/// Copper as a section needs it: gaps and strips narrower than a quarter of their distance from the line and its
/// partner carry next to none of the field, so gaps close and strips go.
fn simplified(intervals: &[[f64; 2]], signals: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let away =
        |x: &[f64; 2]| signals.iter().map(|s| (x[0] - s[1]).max(s[0] - x[1]).max(0.0)).fold(f64::INFINITY, f64::min);
    let mut result: Vec<[f64; 2]> = Vec::new();
    for item in intervals {
        match result.last_mut() {
            Some(last) if item[0] - last[1] < away(&[last[1], item[0]]) / 4.0 => last[1] = item[1],
            _ => result.push(*item),
        }
    }
    result.retain(|x| x[1] - x[0] >= away(x) / 4.0);
    result
}

fn number(value: &copper_units::Decimal) -> f64 {
    value.to_sci_string().parse().unwrap_or(f64::NAN)
}

fn rounded(value: f64) -> f64 {
    let step = if value.abs() < NEAR_NM { NEAR_STEP_NM } else { FAR_STEP_NM };
    (value / step).round() * step
}

/// Height range of every physical layer, bottom of the board at 0, nm; top layer first like the stack-up.
struct Heights {
    /// `(copper layer, bottom, top)`.
    copper: Vec<(CopperLayer, f64, f64)>,
    slabs: Vec<(f64, f64, f64)>,
}

fn heights(board: &PhysicalBoard) -> Result<Heights, String> {
    let layers = &board.stackup.physical_layers;
    let copper_total = layers.iter().filter(|l| l.copper_layer.is_some()).count();
    if copper_total == 0 {
        return Err("the board has no declared stack-up".to_owned());
    }
    let er: Vec<Option<f64>> = layers.iter().map(|l| l.relative_permittivity.as_ref().map(number)).collect();
    let mut top: f64 = layers.iter().map(|l| l.thickness_nm as f64).sum();
    let mut result = Heights { copper: Vec::new(), slabs: Vec::new() };
    for (i, layer) in layers.iter().enumerate() {
        let bottom = top - layer.thickness_nm as f64;
        if let Some(copper) = layer.copper_layer {
            result.copper.push((copper, bottom, top));
            // Between the copper of an inner layer is resin: the lower permittivity of the two neighbours.
            if let (Some(Some(above)), Some(Some(below))) = (i.checked_sub(1).map(|i| er[i]), er.get(i + 1).copied()) {
                result.slabs.push((bottom, top, above.min(below)));
            }
        } else {
            let er = er[i].ok_or_else(|| format!("the dielectric {} declares no permittivity", layer.id))?;
            result.slabs.push((bottom, top, er));
        }
        top = bottom;
    }
    Ok(result)
}

/// A cross-section with rounded edges: what is solved, and the key equal ones share. Lengths in nm.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    layer: usize,
    /// The line, then its partner.
    signals: Vec<[i64; 2]>,
    /// Grounded copper by layer index.
    grounds: Vec<(usize, Vec<[i64; 2]>)>,
    reach: i64,
}

fn solve(key: &Key, heights: &Heights, mask: Option<Mask>, mesh: SectionMesh) -> Option<f64> {
    const M: f64 = 1e-9;
    let pair = key.signals.len() == 2;
    let rect = |layer: usize, x: &[i64; 2], group| Rect {
        x0: x[0] as f64 * M,
        x1: x[1] as f64 * M,
        z0: heights.copper[layer].1 * M,
        z1: heights.copper[layer].2 * M,
        group,
    };
    let mut conductors = vec![];
    for (group, signal) in key.signals.iter().enumerate() {
        conductors.push(rect(key.layer, signal, group));
    }
    let ground = key.signals.len();
    for (layer, intervals) in &key.grounds {
        conductors.extend(intervals.iter().map(|x| rect(*layer, x, ground)));
    }
    // The box ends at a layer filled across the window, else outside the board.
    let full = |layer: &usize| {
        key.grounds.iter().any(|(on, xs)| on == layer && xs.iter().any(|x| x[0] <= -key.reach && x[1] >= key.reach))
    };
    let above = (0..key.layer).rev().find(full);
    let below = (key.layer + 1..heights.copper.len()).find(full);
    let board_top = heights.copper[0].2;
    let top = above.map_or(board_top + AIR_NM, |on| heights.copper[on].2);
    let bottom = below.map_or(-AIR_NM, |on| heights.copper[on].1);
    let mut slabs: Vec<Slab> = heights
        .slabs
        .iter()
        .filter(|s| s.1 > bottom && s.0 < top)
        .map(|s| Slab { bottom: s.0 * M, top: s.1 * M, er: s.2 })
        .collect();
    let mut patches = Vec::new();
    if let Some(mask) = mask {
        let outer = [(above.is_none(), 0, 1.0), (below.is_none(), heights.copper.len() - 1, -1.0)];
        for (_, layer, outwards) in outer.into_iter().filter(|o| o.0) {
            let (_, low, high) = heights.copper[layer];
            let (laminate, copper) = if outwards > 0.0 { (low, high) } else { (high, low) };
            let range = |from: f64, to: f64| (from.min(to) * M, from.max(to) * M);
            let (z0, z1) = range(laminate, laminate + outwards * mask.over_laminate_nm);
            slabs.push(Slab { bottom: z0, top: z1, er: mask.er });
            let (z0, z1) = range(laminate, copper + outwards * mask.over_copper_nm);
            let on_layer = conductors.iter().filter(|c| c.z0 == low * M && c.z1 == high * M);
            patches.extend(on_layer.map(|c| Patch {
                x0: c.x0 - mask.over_copper_nm * M,
                x1: c.x1 + mask.over_copper_nm * M,
                z0,
                z1,
                er: mask.er,
            }));
        }
    }
    let reach = key.reach as f64 * M;
    let section = Section {
        conductors,
        slabs,
        patches,
        bounds: [-reach, bottom * M, reach, top * M],
        sides: Wall::Open,
        ends: Wall::Grounded,
        mesh,
    };
    let capacitance = |section: &Section| -> Option<f64> {
        let mut potentials = vec![0.0; ground + 1];
        potentials[0] = if pair { 0.5 } else { 1.0 };
        if pair {
            potentials[1] = -0.5;
        }
        potentials.truncate(section.group_count());
        let q = section.solve(&potentials).ok()?.groups;
        Some(if pair { (q[0] - q[1]) / 2.0 } else { q[0] })
    };
    let (c, c0) = (capacitance(&section)?, capacitance(&section.in_vacuum())?);
    (c > 0.0 && c0 > 0.0).then(|| 1.0 / (SPEED_OF_LIGHT * (c * c0).sqrt()))
}

struct Pending {
    station: Station,
    key: Key,
    line: usize,
}

/// The profiles of every net and pair of `board` with an impedance target (`target_impedance_ohms`, or the
/// single-ended one of a net without a partner), on the filled copper `fills`.
pub fn routed_lines(board: &PhysicalBoard, fills: &PlaneFills, mask: Option<Mask>) -> Result<Vec<Line>, String> {
    let heights = heights(board)?;
    let index_of: IndexMap<CopperLayer, usize> = heights.copper.iter().enumerate().map(|(i, c)| (c.0, i)).collect();
    let all = pieces(board).map_err(|error| error.to_string())?;
    let antenna = copper_pcb::antenna::antenna_tracks(board).map_err(|error| error.to_string())?;
    let mut by_layer: Vec<Vec<usize>> = vec![Vec::new(); heights.copper.len()];
    for (i, piece) in all.iter().enumerate() {
        let layer =
            index_of.get(&piece.layer).ok_or_else(|| format!("{} is not in the stack-up", piece.layer.value()))?;
        by_layer[*layer].push(i);
    }
    let mut lines: Vec<Line> = Vec::new();
    let mut pending: Vec<Pending> = Vec::new();
    let mut rules: Vec<&NetRoutingRule> = Vec::new();
    for rule in board.net_routing_rules.iter().rev() {
        if !rules.iter().any(|known| known.net == rule.net) {
            rules.push(rule);
        }
    }
    rules.reverse();
    for rule in rules {
        let partner = rule.differential_partner.as_deref();
        let single = (!matches!(rule.kind, RouteKind::Differential)).then_some(rule.target_single_ended_ohms).flatten();
        let Some(target) = single.or(rule.target_impedance_ohms).filter(|t| *t > 0) else { continue };
        if partner.is_some_and(|p| lines.iter().any(|l| l.nets[0] == p)) {
            continue;
        }
        let nets: Vec<String> = [Some(rule.net.as_str()), partner].into_iter().flatten().map(str::to_owned).collect();
        let line = lines.len();
        for (id, piece) in all.iter().enumerate().filter(|(_, p)| nets.contains(&p.net)) {
            if antenna.iter().any(|t| t.net == piece.net && t.layer == piece.layer && [t.start, t.end] == piece.ends) {
                continue;
            }
            let other = nets.iter().find(|n| **n != piece.net).map(String::as_str);
            let count = (piece.length() / STEP_NM).ceil().max(1.0) as usize;
            for k in 0..count {
                let share = (k as f64 + 0.5) / count as f64;
                let at = [0, 1].map(|i| piece.a[i] + (piece.b[i] - piece.a[i]) * share);
                pending.push(station(
                    line,
                    (id, piece),
                    (at, piece.length() / count as f64),
                    other,
                    &Copper { all: &all, by_layer: &by_layer, fills, heights: &heights, layer: index_of[&piece.layer] },
                ));
            }
        }
        lines.push(Line {
            transitions: transitions(board, &nets, rule),
            nets,
            target_ohms: target as f64,
            tolerance_percent: rule.impedance_tolerance_percent.as_ref().map_or(TOLERANCE_PERCENT, number),
            stations: Vec::new(),
            worst_run: None,
        });
    }
    let solved = solve_all(&pending, &heights, mask);
    for item in pending {
        let factor = if lines[item.line].nets.len() == 2 && item.key.signals.len() == 1 { 2.0 } else { 1.0 };
        let ohms = solved.get(&item.key).copied().flatten().map(|z| z * factor);
        lines[item.line].stations.push(Station { ohms, ..item.station });
    }
    for line in &mut lines {
        line.worst_run = worst_run(line, &all);
    }
    Ok(lines)
}

struct Copper<'a> {
    all: &'a [Piece],
    by_layer: &'a [Vec<usize>],
    fills: &'a PlaneFills,
    heights: &'a Heights,
    layer: usize,
}

fn station(
    line: usize,
    (id, piece): (usize, &Piece),
    (at, length): ([f64; 2], f64),
    partner: Option<&str>,
    copper: &Copper<'_>,
) -> Pending {
    let (d, half) = (piece.unit(), piece.width / 2.0);
    let levels = &copper.heights.copper;
    let layer = copper.layer;
    let gap_to = |other: usize| {
        if other < layer { levels[other].1 - levels[layer].2 } else { levels[layer].1 - levels[other].2 }
    };
    let height = [layer.checked_sub(1), Some(layer + 1).filter(|i| *i < levels.len())]
        .into_iter()
        .flatten()
        .map(gap_to)
        .fold(f64::INFINITY, f64::min);
    let reach = if height.is_finite() { (REACH_HEIGHTS * height).max(MIN_REACH_NM) } else { MIN_REACH_NM };
    let cut = Cut { at, across: [-d[1], d[0]], reach: rounded(reach) };
    let near = |p: &Piece| near_cut(&cut, p);
    // The partner beside this station: its nearest parallel copper on the layer.
    let mate = partner.and_then(|partner| {
        copper.by_layer[layer]
            .iter()
            .map(|i| &copper.all[*i])
            .filter(|p| p.net == partner && near(p))
            .filter(|p| (p.unit()[0] * d[0] + p.unit()[1] * d[1]).abs() > PARALLEL)
            .filter_map(|p| cut.piece(p))
            .filter(|x| x[0] > half || x[1] < -half)
            .min_by(|a, b| {
                let distance = |x: &[f64; 2]| x[0].abs().min(x[1].abs());
                distance(a).total_cmp(&distance(b))
            })
    });
    let signals: Vec<[f64; 2]> = [Some([-half, half]), mate].into_iter().flatten().collect();
    // The window reaches as far beyond the partner as beyond the line.
    let cut = Cut { reach: rounded(cut.reach + mate.map_or(0.0, |x| x[0].abs().max(x[1].abs()))), ..cut };
    let near = |p: &Piece| near_cut(&cut, p);
    let intervals = |on: usize| -> Vec<([f64; 2], &str)> {
        let name = levels[on].0;
        let mut found: Vec<([f64; 2], &str)> = Vec::new();
        for fill in copper.fills.fills.iter().filter(|f| f.layer == name) {
            found.extend(cut.shapes(&fill.shapes).into_iter().map(|x| (x, fill.net.as_str())));
        }
        for i in &copper.by_layer[on] {
            let p = &copper.all[*i];
            let own = on == layer && (p.net == piece.net || Some(p.net.as_str()) == partner);
            if !own && near(p) {
                found.extend(cut.piece(p).map(|x| (x, p.net.as_str())));
            }
        }
        found
    };
    let whole =
        |xs: &[[f64; 2]], lo: f64, hi: f64| xs.iter().any(|x| x[0] <= lo + NEAR_STEP_NM && x[1] >= hi - NEAR_STEP_NM);
    let mut grounds: Vec<(usize, Vec<[f64; 2]>)> = Vec::new();
    // Beside the line: whatever does not overlap a signal (copper touching it there is its own land or a fault of DRC's).
    let beside: Vec<[f64; 2]> = merged(intervals(layer).into_iter().map(|x| x.0).collect())
        .into_iter()
        .filter(|x| signals.iter().all(|s| x[0] > s[1] || x[1] < s[0]))
        .collect();
    if !beside.is_empty() {
        grounds.push((layer, beside));
    }
    let (mut covered, mut reference) = (true, Vec::new());
    for upwards in [true, false] {
        let order: Vec<usize> = if upwards { (0..layer).rev().collect() } else { (layer + 1..levels.len()).collect() };
        let mut faced = false;
        for (depth, on) in order.into_iter().enumerate() {
            let found = intervals(on);
            if !faced && let Some((_, net)) = found.iter().find(|(x, _)| x[0] <= 0.0 && x[1] >= 0.0) {
                faced = true;
                reference.push((levels[on].0, (*net).to_owned()));
            }
            let found = merged(found.into_iter().map(|x| x.0).collect());
            if depth == 0 && !whole(&found, -half, half) {
                covered = false;
            }
            let stop = whole(&found, -cut.reach, cut.reach);
            if !found.is_empty() {
                grounds.push((on, found));
            }
            if stop {
                break;
            }
        }
    }
    grounds.sort_by_key(|g| g.0);
    let key = Key {
        layer,
        signals: signals
            .iter()
            .map(|x| [x[0], x[1]].map(|v| (v / NEAR_STEP_NM).round() as i64 * NEAR_STEP_NM as i64))
            .collect(),
        grounds: grounds
            .into_iter()
            .map(|(on, xs)| {
                (
                    on,
                    simplified(&xs, &signals)
                        .iter()
                        .map(|x| x.map(|v| rounded(v) as i64))
                        .filter(|x| x[1] > x[0])
                        .collect::<Vec<_>>(),
                )
            })
            .filter(|(_, xs)| !xs.is_empty())
            .collect(),
        reach: cut.reach as i64,
    };
    let station = Station {
        net: piece.net.clone(),
        layer: piece.layer,
        at: Point { x_nm: at[0].round() as i64, y_nm: at[1].round() as i64 },
        length_nm: length,
        width_nm: piece.width as i64,
        pair_gap_nm: mate.map(|x| if x[0] > half { x[0] - half } else { -half - x[1] }),
        ohms: None,
        covered,
        reference,
        piece: id,
    };
    Pending { station, key, line }
}

/// Every distinct section once, over the machine's cores.
fn solve_all(pending: &[Pending], heights: &Heights, mask: Option<Mask>) -> IndexMap<Key, Option<f64>> {
    let mut keys: Vec<&Key> = Vec::new();
    let mut seen = IndexSet::new();
    for item in pending {
        if seen.insert(&item.key) {
            keys.push(&item.key);
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    while let Some(key) = keys.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        done.push(((*key).clone(), solve(key, heights, mask, MESH)));
                    }
                    done
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("a section solve does not panic")).collect()
    })
}

/// The longest stretch of touching out-of-tolerance stations of one net. Pieces touch where their ends meet, on any
/// layer: a via between two such pieces does not end a stretch.
fn worst_run(line: &Line, all: &[Piece]) -> Option<(f64, Point, CopperLayer, f64)> {
    let mut parent: Vec<usize> = (0..line.stations.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut ends: IndexMap<(&str, Point), Vec<usize>> = IndexMap::new();
    let count = line.stations.len();
    for (i, station) in line.stations.iter().enumerate() {
        let piece = &all[station.piece];
        if i == 0 || line.stations[i - 1].piece != station.piece {
            ends.entry((&piece.net, piece.ends[0])).or_default().push(i);
        } else if line.outside(station) && line.outside(&line.stations[i - 1]) {
            let (a, b) = (root(&mut parent, i), root(&mut parent, i - 1));
            parent[a] = b;
        }
        if i + 1 == count || line.stations[i + 1].piece != station.piece {
            ends.entry((&piece.net, piece.ends[1])).or_default().push(i);
        }
    }
    for touching in ends.values() {
        let out: Vec<usize> = touching.iter().copied().filter(|i| line.outside(&line.stations[*i])).collect();
        for pair in out.windows(2) {
            let (a, b) = (root(&mut parent, pair[0]), root(&mut parent, pair[1]));
            parent[a] = b;
        }
    }
    let mut runs: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
    for i in (0..count).filter(|i| line.outside(&line.stations[*i])) {
        let r = root(&mut parent, i);
        runs.entry(r).or_default().push(i);
    }
    let length = |run: &[usize]| run.iter().map(|i| line.stations[*i].length_nm).sum::<f64>();
    let run = runs.values().max_by(|a, b| length(a).total_cmp(&length(b)))?;
    let worst = run.iter().map(|i| &line.stations[*i]).max_by(|a, b| {
        let off = |s: &Station| s.ohms.map_or(f64::INFINITY, |z| (z / line.target_ohms).ln().abs());
        off(a).total_cmp(&off(b))
    })?;
    Some((length(run), worst.at, worst.layer, worst.ohms.unwrap_or(f64::NAN)))
}

fn transitions(board: &PhysicalBoard, nets: &[String], rule: &NetRoutingRule) -> Vec<Transition> {
    let back = rule.return_via_net.as_deref().unwrap_or("GND");
    let mut found = Vec::new();
    for via in board.vias.iter().filter(|v| nets.contains(&v.net)) {
        let mut layers: Vec<CopperLayer> = board
            .tracks
            .iter()
            .filter(|t| t.net == via.net && (t.start == via.position || t.end == via.position))
            .map(|t| t.layer)
            .collect();
        layers.sort_by_key(|l| board.stackup.copper_layers.iter().position(|x| x == l));
        layers.dedup();
        let distance = |a: Point, b: Point| ((a.x_nm - b.x_nm) as f64).hypot((a.y_nm - b.y_nm) as f64);
        found.push(Transition {
            net: via.net.clone(),
            at: via.position,
            layers,
            return_via_nm: board
                .vias
                .iter()
                .filter(|v| v.net == back)
                .map(|v| distance(v.position, via.position))
                .min_by(f64::total_cmp),
            limit_nm: rule.maximum_return_via_distance_nm,
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capacitance::closed_form;

    /// Three layers: signal on top of 0.1 mm over a plane, with the plane below optional.
    fn stack() -> Heights {
        Heights {
            copper: vec![
                (CopperLayer::Front, 300_000.0, 300_000.0),
                (CopperLayer::In1, 200_000.0, 200_000.0),
                (CopperLayer::Back, 0.0, 0.0),
            ],
            slabs: vec![(200_000.0, 300_000.0, 4.1), (0.0, 200_000.0, 4.1)],
        }
    }

    fn key(signals: Vec<[i64; 2]>, grounds: Vec<(usize, Vec<[i64; 2]>)>) -> Key {
        Key { layer: 0, signals, grounds, reach: 1_000_000 }
    }

    const PLANE: [i64; 2] = [-1_000_000, 1_000_000];

    #[test]
    fn a_plain_microstrip_matches_hammerstad_and_jensen() {
        let z = solve(&key(vec![[-100_000, 100_000]], vec![(1, vec![PLANE])]), &stack(), None, MESH).unwrap();
        let expected = closed_form::microstrip_z_vacuum(2.0) / closed_form::microstrip_effective_er(2.0, 4.1).sqrt();
        assert!((z / expected - 1.0).abs() < 0.015, "{z} {expected}");
    }

    #[test]
    fn ground_beside_a_line_and_mask_lower_it_and_a_missing_plane_raises_it() {
        let line = vec![[-85_000, 85_000]];
        let plain = solve(&key(line.clone(), vec![(1, vec![PLANE])]), &stack(), None, MESH).unwrap();
        let sides = vec![[-1_000_000, -185_000], [185_000, 1_000_000]];
        let coplanar = solve(&key(line.clone(), vec![(0, sides), (1, vec![PLANE])]), &stack(), None, MESH).unwrap();
        let mask = Mask { over_copper_nm: 15_000.0, over_laminate_nm: 30_000.0, er: 3.8 };
        let masked = solve(&key(line.clone(), vec![(1, vec![PLANE])]), &stack(), Some(mask), MESH).unwrap();
        let far = solve(&key(line, vec![(2, vec![PLANE])]), &stack(), None, MESH).unwrap();
        assert!(coplanar < plain - 0.5 && coplanar > 0.85 * plain, "{coplanar} {plain}");
        assert!(masked < plain - 0.5 && masked > 0.9 * plain, "{masked} {plain}");
        assert!(far > 1.4 * plain, "{far} {plain}");
    }

    #[test]
    fn a_pair_far_apart_is_twice_the_single_line_and_a_close_one_is_less() {
        let single = solve(&key(vec![[-50_000, 50_000]], vec![(1, vec![PLANE])]), &stack(), None, MESH).unwrap();
        let pair = |gap: i64| {
            solve(
                &key(vec![[-50_000, 50_000], [50_000 + gap, 150_000 + gap]], vec![(1, vec![PLANE])]),
                &stack(),
                None,
                MESH,
            )
            .unwrap()
        };
        assert!((pair(700_000) / (2.0 * single) - 1.0).abs() < 0.02, "{} {single}", pair(700_000));
        assert!(pair(100_000) < 0.95 * 2.0 * single);
    }

    #[test]
    fn the_mesh_is_fine_enough() {
        let mut heights = stack();
        for copper in &mut heights.copper {
            copper.2 += 15_000.0;
        }
        let fine = SectionMesh {
            fine_fraction: 1.0,
            fine_min: 1.5e-6,
            fine_max: 1.5e-6,
            growth: 1.15,
            ..SectionMesh::default()
        };
        let sides = vec![[-1_000_000, -165_000], [365_000, 1_000_000]];
        for key in [
            key(vec![[-50_000, 50_000], [150_000, 250_000]], vec![(0, sides), (1, vec![PLANE])]),
            key(vec![[-85_000, 85_000]], vec![(1, vec![[-1_000_000, 20_000]]), (2, vec![PLANE])]),
        ] {
            let (z, reference) =
                (solve(&key, &heights, None, MESH).unwrap(), solve(&key, &heights, None, fine).unwrap());
            println!("{z} {reference}");
            assert!((z / reference - 1.0).abs() < 0.01, "{z} {reference}");
        }
    }

    /// JLCPCB's calculator gives 50 ohm for a coated grounded-coplanar 0.142 mm track with 0.201 mm gaps over 0.0994 mm
    /// of er 4.1 and 0.035 mm copper (read for a six-layer board, JLC06161H-3313).
    #[test]
    fn a_coated_coplanar_line_agrees_with_a_fabricator() {
        let heights = Heights {
            copper: vec![(CopperLayer::Front, 99_400.0, 134_400.0), (CopperLayer::Back, -15_200.0, 0.0)],
            slabs: vec![(0.0, 99_400.0, 4.1)],
        };
        let grounds = vec![(0, vec![[-1_000_000, -272_000], [272_000, 1_000_000]]), (1, vec![PLANE])];
        let key = key(vec![[-71_000, 71_000]], grounds);
        let mask = Mask { over_copper_nm: 15_000.0, over_laminate_nm: 30_000.0, er: 3.8 };
        let (bare, coated) =
            (solve(&key, &heights, None, MESH).unwrap(), solve(&key, &heights, Some(mask), MESH).unwrap());
        println!("bare {bare} coated {coated}");
        assert!((coated / 50.0 - 1.0).abs() < 0.05, "{coated}");
    }

    /// Tracks of a working board (IO-SDR 1.1: 0.1163 mm of er 4.1, 0.0102 mm mask) drawn for 90 and 100 ohm pairs.
    #[test]
    fn the_pairs_of_a_working_board_come_out_at_their_targets() {
        let heights = Heights {
            copper: vec![(CopperLayer::Front, 116_332.0, 151_384.0), (CopperLayer::Back, -15_240.0, 0.0)],
            slabs: vec![(0.0, 116_332.0, 4.1)],
        };
        let mask = Mask { over_copper_nm: 10_160.0, over_laminate_nm: 20_000.0, er: 3.8 };
        for (width, target) in [(181_610, 90.0), (142_240, 100.0)] {
            let half = width / 2;
            let mate = [half + 203_000, half + 203_000 + width];
            let key = key(vec![[-half, half], mate], vec![(1, vec![PLANE])]);
            let z = solve(&key, &heights, Some(mask), MESH).unwrap();
            assert!((z / target - 1.0).abs() < 0.03, "{z} {target}");
        }
    }

    #[test]
    fn a_line_whose_planes_are_missing_sees_the_far_one() {
        let far = solve(&key(vec![[-50_000, 50_000]], vec![(2, vec![PLANE])]), &stack(), None, MESH).unwrap();
        let none = solve(&key(vec![[-50_000, 50_000]], vec![]), &stack(), None, MESH).unwrap();
        assert!(none > far && far > 90.0, "{none} {far}");
    }

    #[test]
    fn a_cut_reads_the_copper_across_it() {
        let ring = poly::polygon(&[(-500.0, -500.0), (500.0, -500.0), (500.0, 500.0), (-500.0, 500.0)]);
        let cut = Cut { at: [0.0, 100.0], across: [1.0, 0.0], reach: 300.0 };
        assert_eq!(cut.shapes(&ring), vec![[-300.0, 300.0]]);
        let hole = poly::polygon(&[(-100.0, 0.0), (100.0, 0.0), (100.0, 200.0), (-100.0, 200.0)]);
        assert_eq!(cut.shapes(&poly::difference(&ring, &hole)), vec![[-300.0, -100.0], [100.0, 300.0]]);
        assert_eq!(merged(vec![[10_000.0, 20_000.0], [0.0, 9_000.0]]), vec![[0.0, 20_000.0]]);
    }
}
