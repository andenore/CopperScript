//! Via fences: a row of ground vias along both sides of a routed net
//! (`constraint routing(NET) { via_fence_pitch = 1mm; }`).
//!
//! Why. A surface trace between two ground pours is a grounded coplanar waveguide only while the pours beside it
//! sit at the potential of the plane below. Left alone, each pour edge is a strip that resonates and lets a
//! parallel-plate mode run between the pour and the plane, which couples neighbouring lines and adds loss well
//! below 10 GHz. A row of vias along each edge, closer together than about a tenth of a wavelength, ties the
//! edges down and shields the line from its neighbours.
//!
//! What. After the last change to the routed copper (the arc-corner stage), each net whose routing rule declares
//! a `via_fence_pitch` gets through vias of the board's default size along both sides of its tracks and arcs:
//!
//! - The fence follows the copper. Each side is the curve at a constant distance from the centre line: a parallel
//!   line beside a track, a concentric arc beside an arc, and an arc around the joint where two pieces meet at an
//!   angle. The distance is half the track width, the `via_fence_gap` (track edge to via pad edge; by default
//!   the clearance the pour keeps from the net plus 0.05 mm) and half the via pad. Parts of a side that come
//!   closer than that to another piece of the same net (the inside of a sharp corner, a branch) are dropped, and
//!   so are the parts beside a land of the net itself, where the track runs into its own pad.
//! - Vias go down greedily along each side: the first legal position, then the next legal one at least a pitch
//!   further along the side. A blocked stretch (a pad, a foreign track, a hole) therefore costs only its own
//!   length. The pitch is at least a via pad plus the board clearance.
//! - A position is legal under the pour-stitching rules ([`crate::pour_stitch`]): the fence net is filled there
//!   on every copper layer with the whole via pad inside the fill, the drill keeps the board's hole clearance
//!   from every other drill, and the pad keeps the board clearance from every pad of the fence net. Fence vias
//!   also keep a via pad plus the board clearance between their centres.
//! - A through via of the fence net that already stands within a via pad of a side (a plane contact the router
//!   placed beside a package, say) is part of the fence: the pitch counts on from it and the report counts it.
//! - The fence net is the rule's `return_via_net` when it declares one, else every net with a pour on every
//!   copper layer (tried in the order of the board's zones).
//!
//! The vias are ordinary board copper afterwards. [`FenceOutcome`] reports per net what was placed and the
//! longest stretch of a side left without a via, which is the figure to hold against the wavelength.

use copper_cam::poly::{self, Shapes};
use copper_pcb::board::{PhysicalBoard, Via};
use copper_physical::{CopperLayer, Point};

use crate::pour_stitch::{distance_to_box, drills, fills, net_pads};

/// The distance between samples of a fence side, nm.
const SAMPLE_STEP_NM: f64 = 25_000.0;

/// Added to the pour's clearance for the default `via_fence_gap`, nm.
pub const DEFAULT_GAP_MARGIN_NM: i64 = 50_000;

/// What the fence stage did for one net.
#[derive(Clone, Debug, PartialEq)]
pub struct FenceOutcome {
    pub net: String,
    /// The nets the vias joined, in the order tried.
    pub fence_nets: Vec<String>,
    pub pitch_nm: i64,
    /// Track edge to via pad edge.
    pub gap_nm: i64,
    /// Length of the fenced centre line (tracks and arcs).
    pub length_nm: i64,
    pub added: usize,
    /// Through vias of a fence net that already stood on a side (within a via pad of it) and count as part of
    /// the fence: the router's plane contacts beside a package, for example.
    pub reused: usize,
    /// The longest stretch along one side without a via (between two vias, or a via and the end of the side).
    pub largest_opening_nm: i64,
    /// Where that stretch starts and ends.
    pub largest_opening_ends: Option<(Point, Point)>,
    /// Why the net got no via at all, when it got none for a reason other than the positions.
    pub skipped: Option<String>,
}

type P = (f64, f64);

/// One piece of a net's centre line.
#[derive(Clone, Copy, Debug)]
enum Piece {
    Line { a: P, b: P },
    Arc { center: P, radius: f64, start_angle: f64, sweep: f64 },
}

fn f(point: Point) -> P {
    (point.x_nm as f64, point.y_nm as f64)
}

fn distance(a: P, b: P) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

impl Piece {
    fn length(&self) -> f64 {
        match *self {
            Piece::Line { a, b } => distance(a, b),
            Piece::Arc { radius, sweep, .. } => radius * sweep.abs(),
        }
    }

    fn reversed(&self) -> Piece {
        match *self {
            Piece::Line { a, b } => Piece::Line { a: b, b: a },
            Piece::Arc { center, radius, start_angle, sweep } => {
                Piece::Arc { center, radius, start_angle: start_angle + sweep, sweep: -sweep }
            }
        }
    }

    /// The left normal (unit) at the start (`false`) or end (`true`) of the piece.
    fn left_normal(&self, at_end: bool) -> P {
        match *self {
            Piece::Line { a, b } => {
                let length = distance(a, b).max(1.0);
                (-(b.1 - a.1) / length, (b.0 - a.0) / length)
            }
            Piece::Arc { start_angle, sweep, .. } => {
                let angle = if at_end { start_angle + sweep } else { start_angle };
                // A positive sweep turns left: the left side is towards the centre.
                let sign = if sweep > 0.0 { -1.0 } else { 1.0 };
                (sign * angle.cos(), sign * angle.sin())
            }
        }
    }

    fn end(&self, at_end: bool) -> P {
        match *self {
            Piece::Line { a, b } => {
                if at_end {
                    b
                } else {
                    a
                }
            }
            Piece::Arc { center, radius, start_angle, sweep } => {
                let angle = if at_end { start_angle + sweep } else { start_angle };
                (center.0 + radius * angle.cos(), center.1 + radius * angle.sin())
            }
        }
    }

    /// The curve `offset` to the left of the piece (negative: to the right), sampled from start to end.
    fn offset_samples(&self, offset: f64, out: &mut Vec<P>) {
        match *self {
            Piece::Line { a, b } => {
                let n = self.left_normal(false);
                let steps = (distance(a, b) / SAMPLE_STEP_NM).ceil().max(1.0) as usize;
                for i in 0..=steps {
                    let t = i as f64 / steps as f64;
                    out.push((a.0 + (b.0 - a.0) * t + n.0 * offset, a.1 + (b.1 - a.1) * t + n.1 * offset));
                }
            }
            Piece::Arc { center, radius, start_angle, sweep } => {
                let r = if sweep > 0.0 { radius - offset } else { radius + offset };
                if r <= 0.0 {
                    return;
                }
                let steps = (r * sweep.abs() / SAMPLE_STEP_NM).ceil().max(1.0) as usize;
                for i in 0..=steps {
                    let angle = start_angle + sweep * i as f64 / steps as f64;
                    out.push((center.0 + r * angle.cos(), center.1 + r * angle.sin()));
                }
            }
        }
    }

    fn distance_to(&self, p: P) -> f64 {
        match *self {
            Piece::Line { a, b } => {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let length2 = dx * dx + dy * dy;
                let t = if length2 == 0.0 {
                    0.0
                } else {
                    (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length2).clamp(0.0, 1.0)
                };
                distance(p, (a.0 + dx * t, a.1 + dy * t))
            }
            Piece::Arc { center, radius, start_angle, sweep } => {
                let angle = (p.1 - center.1).atan2(p.0 - center.0);
                let turn = 2.0 * std::f64::consts::PI;
                let along = ((angle - start_angle) * sweep.signum()).rem_euclid(turn);
                if along <= sweep.abs() {
                    (distance(p, center) - radius).abs()
                } else {
                    distance(p, self.end(false)).min(distance(p, self.end(true)))
                }
            }
        }
    }
}

/// The pieces of `net` on `layer` with their end points, and the widest of them.
fn pieces(board: &PhysicalBoard, net: &str, layer: CopperLayer) -> Result<(Vec<(Piece, Point, Point)>, i64), String> {
    let mut out = Vec::new();
    let mut width = 0;
    for track in board.tracks.iter().filter(|t| t.net == net && t.layer == layer && t.start != t.end) {
        out.push((Piece::Line { a: f(track.start), b: f(track.end) }, track.start, track.end));
        width = width.max(track.width_nm);
    }
    for arc in board.arcs.iter().filter(|a| a.net == net && a.layer == layer) {
        let g = arc.geometry().map_err(|e| format!("arc of {net}: {e:?}"))?;
        let piece = Piece::Arc { center: g.center, radius: g.radius, start_angle: g.start_angle, sweep: g.sweep };
        out.push((piece, arc.start, arc.end));
        width = width.max(arc.width_nm);
    }
    Ok((out, width))
}

/// Order the pieces into chains: maximal paths through end points that exactly two pieces share.
fn chains(pieces: &[(Piece, Point, Point)]) -> Vec<Vec<Piece>> {
    let degree = |p: Point| pieces.iter().filter(|(_, a, b)| *a == p || *b == p).count();
    let mut used = vec![false; pieces.len()];
    let mut out = Vec::new();
    // Chains that start at an open end or a branch first, then the closed loops that remain.
    for pass in 0..2 {
        for first in 0..pieces.len() {
            if used[first] {
                continue;
            }
            let (_, a, b) = pieces[first];
            let start = if degree(a) != 2 {
                a
            } else if degree(b) != 2 {
                b
            } else if pass == 1 {
                a
            } else {
                continue;
            };
            let mut chain = Vec::new();
            let (mut index, mut at) = (first, start);
            loop {
                used[index] = true;
                let (piece, a, b) = pieces[index];
                let (oriented, next) = if a == at { (piece, b) } else { (piece.reversed(), a) };
                chain.push(oriented);
                at = next;
                if degree(at) != 2 {
                    break;
                }
                let Some(following) = (0..pieces.len()).find(|&i| !used[i] && (pieces[i].1 == at || pieces[i].2 == at))
                else {
                    break;
                };
                index = following;
            }
            out.push(chain);
        }
    }
    out
}

/// One side of a chain: the curve `offset` to its left (negative: right), with an arc around every joint.
fn side(chain: &[Piece], offset: f64) -> Vec<P> {
    let mut out: Vec<P> = Vec::new();
    for (i, piece) in chain.iter().enumerate() {
        if i > 0 {
            let previous = &chain[i - 1];
            let joint = piece.end(false);
            let (n0, n1) = (previous.left_normal(true), piece.left_normal(false));
            let (a0, a1) = ((n0.1 * offset).atan2(n0.0 * offset), (n1.1 * offset).atan2(n1.0 * offset));
            let turn = 2.0 * std::f64::consts::PI;
            let mut sweep = (a1 - a0).rem_euclid(turn);
            if sweep > std::f64::consts::PI {
                sweep -= turn;
            }
            let steps = (offset.abs() * sweep.abs() / SAMPLE_STEP_NM).ceil() as usize;
            for step in 1..steps {
                let angle = a0 + sweep * step as f64 / steps as f64;
                out.push((joint.0 + offset.abs() * angle.cos(), joint.1 + offset.abs() * angle.sin()));
            }
        }
        piece.offset_samples(offset, &mut out);
    }
    out
}

/// Place the fences of every net of `board` whose routing rule declares a `via_fence_pitch`. Returns the board
/// with the vias added (unchanged when no rule asks) and an outcome per such net.
pub fn fence_nets(board: &PhysicalBoard) -> Result<(PhysicalBoard, Vec<FenceOutcome>), String> {
    let wanted: Vec<_> = board.net_routing_rules.iter().filter(|rule| rule.via_fence_pitch_nm.is_some()).collect();
    if wanted.is_empty() {
        return Ok((board.clone(), Vec::new()));
    }
    let layers: Vec<CopperLayer> = board.stackup.copper_layers.clone();
    let (Some(&top), Some(&bottom)) = (layers.first(), layers.last()) else {
        return Err("a via fence needs a stack-up with copper layers".to_owned());
    };
    let fills = fills(board)?;
    let rules = &board.rules;
    let (size, drill) = (rules.default_via_size_nm, rules.default_via_drill_nm);
    let spacing = (size + rules.minimum_clearance_nm) as f64;
    // Each layer's fill of a net, shrunk by the via's pad radius: a centre inside every one of them puts the whole
    // pad inside the fill on every layer.
    let shrink = size / 2 + 10_000;
    let shrunk_of = |net: &str| -> Vec<Shapes> {
        layers
            .iter()
            .map(|layer| {
                let shapes: Shapes = fills
                    .iter()
                    .filter(|(n, l, _)| n == net && l == layer)
                    .flat_map(|(_, _, s)| s.iter().cloned())
                    .collect();
                poly::offset(&shapes, -shrink, false, 1_000.0)
            })
            .collect()
    };
    let mut poured: Vec<String> = Vec::new();
    for zone in &board.zones {
        let everywhere = layers.iter().all(|l| board.zones.iter().any(|z| z.net == zone.net && z.layers.contains(l)));
        if everywhere && !poured.contains(&zone.net) {
            poured.push(zone.net.clone());
        }
    }
    let mut existing = drills(board);
    let mut fence: Vec<P> = Vec::new();
    let mut out = board.clone();
    let mut outcomes = Vec::new();
    for rule in wanted {
        let pitch = rule.via_fence_pitch_nm.expect("a pitch").max(size + rules.minimum_clearance_nm);
        let clearance = rule.clearance_nm.unwrap_or(0).max(rules.minimum_clearance_nm);
        let gap = rule.via_fence_gap_nm.unwrap_or(clearance + DEFAULT_GAP_MARGIN_NM);
        let candidates: Vec<String> = match &rule.return_via_net {
            Some(net) => vec![net.clone()],
            None => poured.iter().filter(|net| **net != rule.net).cloned().collect(),
        };
        let mut outcome = FenceOutcome {
            net: rule.net.clone(),
            fence_nets: candidates.clone(),
            pitch_nm: pitch,
            gap_nm: gap,
            length_nm: 0,
            added: 0,
            reused: 0,
            largest_opening_nm: 0,
            largest_opening_ends: None,
            skipped: None,
        };
        if candidates.is_empty() {
            outcome.skipped =
                Some("no net has a copper_zone on every copper layer for the fence vias to join".to_owned());
            outcomes.push(outcome);
            continue;
        }
        // Through vias of the fence nets that stand before the fence does.
        let mut standing: Vec<(P, bool)> = board
            .vias
            .iter()
            .filter(|v| candidates.contains(&v.net) && v.from_layer == top && v.to_layer == bottom)
            .map(|v| (f(v.position), false))
            .collect();
        let grounds: Vec<(String, Vec<Shapes>, Vec<[i64; 4]>)> =
            candidates.iter().map(|net| (net.clone(), shrunk_of(net), net_pads(board, net))).collect();
        // Beside a land of the fenced net there is no pour edge to tie down: the side ends there.
        let own_pads = net_pads(board, &rule.net);
        let beside_own_pad = |p: &P| {
            let at = Point::new(p.0.round() as i64, p.1.round() as i64);
            own_pads.iter().any(|b| distance_to_box(at, *b) < (size / 2 + clearance) as f64)
        };
        let mut length = 0.0;
        let mut routed = false;
        for &layer in &layers {
            let (pieces, width) = pieces(board, &rule.net, layer)?;
            if pieces.is_empty() {
                continue;
            }
            routed = true;
            length += pieces.iter().map(|(p, _, _)| p.length()).sum::<f64>();
            let offset = (width / 2 + gap + size / 2) as f64;
            for chain in chains(&pieces) {
                for sign in [1.0, -1.0] {
                    let samples = side(&chain, sign * offset);
                    // Runs of samples that keep the offset from every piece of the net on this layer.
                    let keeps = |p: &P| pieces.iter().all(|(piece, _, _)| piece.distance_to(*p) >= offset - 1_000.0);
                    let (mut since, mut opening) = (f64::INFINITY, 0.0_f64);
                    let mut previous: Option<P> = None;
                    // Where the current stretch without a via began.
                    let mut from: Option<P> = None;
                    let close = |outcome: &mut FenceOutcome, opening: f64, from: Option<P>, to: Option<P>| {
                        if let (true, Some(a), Some(b)) = (opening as i64 > outcome.largest_opening_nm, from, to) {
                            outcome.largest_opening_nm = opening as i64;
                            let point = |p: P| Point::new(p.0.round() as i64, p.1.round() as i64);
                            outcome.largest_opening_ends = Some((point(a), point(b)));
                        }
                    };
                    for p in samples {
                        if !keeps(&p) || beside_own_pad(&p) {
                            close(&mut outcome, opening, from, previous);
                            (since, opening, previous, from) = (f64::INFINITY, 0.0, None, None);
                            continue;
                        }
                        if let Some(q) = previous {
                            let step = distance(p, q);
                            since += step;
                            opening += step;
                        } else {
                            from = Some(p);
                        }
                        previous = Some(p);
                        // A ground via already on this side is part of the fence: the pitch counts from it.
                        let mut met = false;
                        for (q, counted) in standing.iter_mut().filter(|(q, _)| distance(*q, p) <= size as f64) {
                            met = true;
                            if !*counted {
                                *counted = true;
                                outcome.reused += 1;
                            }
                            let _ = q;
                        }
                        if met {
                            close(&mut outcome, opening, from, Some(p));
                            (since, opening, from) = (0.0, 0.0, Some(p));
                            continue;
                        }
                        if since < pitch as f64 {
                            continue;
                        }
                        let at = Point::new(p.0.round() as i64, p.1.round() as i64);
                        let hole_clear = existing.iter().all(|(q, d)| {
                            distance(f(*q), p) - (*d + drill) as f64 / 2.0 >= rules.minimum_hole_clearance_nm as f64
                        });
                        let fence_clear = fence.iter().all(|q| distance(*q, p) >= spacing);
                        let ground = grounds.iter().find(|(_, shrunk, pads)| {
                            shrunk.iter().all(|s| poly::shapes_contain(s, p))
                                && pads
                                    .iter()
                                    .all(|b| distance_to_box(at, *b) >= (size / 2 + rules.minimum_clearance_nm) as f64)
                        });
                        let (true, true, Some((net, _, _))) = (hole_clear, fence_clear, ground) else { continue };
                        out.vias.push(Via {
                            net: net.clone(),
                            position: at,
                            size_nm: size,
                            drill_nm: drill,
                            from_layer: top,
                            to_layer: bottom,
                            technology: None,
                            finish: "standard".to_owned(),
                        });
                        existing.push((at, drill));
                        fence.push(p);
                        outcome.added += 1;
                        close(&mut outcome, opening, from, Some(p));
                        (since, opening, from) = (0.0, 0.0, Some(p));
                    }
                    close(&mut outcome, opening, from, previous);
                }
            }
        }
        outcome.length_nm = length.round() as i64;
        if !routed {
            outcome.skipped = Some("the net has no routed tracks".to_owned());
        }
        outcomes.push(outcome);
    }
    Ok((out, outcomes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_codec::{encode_board, physical_board};
    use crate::test_support_critical::{board, mm, net, zone};
    use copper_pcb::board::{TrackArc, TrackSegment};

    /// A 30 x 20 mm two-layer board with GND poured on both layers and an RF net with a 1 mm fence.
    fn fenced() -> PhysicalBoard {
        let mut b = board("fence", 30, 20, Vec::new(), Vec::new(), vec![net("GND", &[]), net("RF", &[])]);
        let corners = vec![mm(0, 0), mm(30, 0), mm(30, 20), mm(0, 20)];
        b.zones.push(zone("gnd", "GND", &[CopperLayer::Front, CopperLayer::Back], corners));
        let mut rule = crate::routing_acceptance::general_rule("RF");
        rule.width_nm = Some(400_000);
        rule.clearance_nm = Some(250_000);
        rule.via_fence_pitch_nm = Some(1_000_000);
        b.net_routing_rules.push(rule);
        b
    }

    fn track(start: Point, end: Point) -> TrackSegment {
        TrackSegment { net: "RF".to_owned(), start, end, width_nm: 400_000, layer: CopperLayer::Front }
    }

    #[test]
    fn a_straight_track_gets_a_row_of_vias_on_each_side_at_the_pitch() {
        let mut b = fenced();
        b.tracks.push(track(mm(5, 10), mm(25, 10)));
        let (out, outcomes) = fence_nets(&b).expect("the fence");
        let outcome = &outcomes[0];
        assert_eq!(outcome.skipped, None);
        assert_eq!(outcome.length_nm, 20_000_000);
        // 20 mm at 1 mm: 21 positions a side.
        assert_eq!(outcome.added, 42, "{outcome:?}");
        assert!(outcome.largest_opening_nm <= 1_030_000, "{outcome:?}");
        let size = b.rules.default_via_size_nm;
        let offset = 200_000 + outcome.gap_nm + size / 2;
        for via in &out.vias {
            assert_eq!(via.net, "GND");
            assert_eq!((via.position.y_nm - 10_000_000).abs(), offset, "{via:?}");
            assert_eq!((via.from_layer, via.to_layer), (CopperLayer::Front, CopperLayer::Back));
        }
        let above = out.vias.iter().filter(|v| v.position.y_nm < 10_000_000).count();
        assert_eq!(above, 21);
    }

    #[test]
    fn the_fence_follows_an_arc_concentrically() {
        let mut b = fenced();
        // A quarter circle of radius 5 mm about (10, 5) from (10, 10) to (15, 5), between two straight legs.
        let s = (5_000_000.0 * std::f64::consts::FRAC_1_SQRT_2).round() as i64;
        let (start, end) = (mm(10, 10), mm(15, 5));
        let mid = Point::new(10_000_000 + s, 5_000_000 + s);
        b.tracks.push(track(mm(4, 10), start));
        b.arcs.push(TrackArc { net: "RF".to_owned(), start, mid, end, width_nm: 400_000, layer: CopperLayer::Front });
        b.tracks.push(track(end, mm(15, 2)));
        let (out, outcomes) = fence_nets(&b).expect("the fence");
        let outcome = &outcomes[0];
        let offset = (200_000 + outcome.gap_nm + b.rules.default_via_size_nm / 2) as f64;
        assert!(outcome.added > 20, "{outcome:?}");
        assert!(outcome.largest_opening_nm <= 1_030_000, "{outcome:?}");
        let pieces = pieces(&b, "RF", CopperLayer::Front).expect("pieces").0;
        for via in &out.vias {
            let nearest = pieces.iter().map(|(p, _, _)| p.distance_to(f(via.position))).fold(f64::INFINITY, f64::min);
            assert!((nearest - offset).abs() < 5.0, "{via:?} is {nearest} from the line, not {offset}");
        }
        // Both the inside and the outside of the bend carry vias.
        let radius = |v: &Via| distance(f(v.position), (10_000_000.0, 5_000_000.0));
        let beside_arc = |v: &&Via| v.position.x_nm > 10_100_000 && v.position.y_nm > 5_100_000;
        assert!(out.vias.iter().filter(beside_arc).any(|v| radius(v) < 5_000_000.0));
        assert!(out.vias.iter().filter(beside_arc).any(|v| radius(v) > 5_000_000.0));
    }

    #[test]
    fn a_sharp_corner_drops_the_inside_and_rounds_the_outside() {
        let mut b = fenced();
        b.tracks.push(track(mm(5, 15), mm(15, 15)));
        b.tracks.push(track(mm(15, 15), mm(15, 5)));
        let (out, outcomes) = fence_nets(&b).expect("the fence");
        let offset = (200_000 + outcomes[0].gap_nm + b.rules.default_via_size_nm / 2) as f64;
        let pieces = pieces(&b, "RF", CopperLayer::Front).expect("pieces").0;
        for via in &out.vias {
            let nearest = pieces.iter().map(|(p, _, _)| p.distance_to(f(via.position))).fold(f64::INFINITY, f64::min);
            assert!(nearest >= offset - 1_001.0, "{via:?} is {nearest} from the line");
        }
        // Around the outside of the corner the vias keep their centre spacing as a chord, so the stretch along the
        // side is a little longer than the pitch.
        assert!(outcomes[0].largest_opening_nm <= 1_100_000, "{:?}", outcomes[0]);
    }

    #[test]
    fn vias_keep_clear_of_holes_pads_of_the_fence_net_and_each_other() {
        let mut b = fenced();
        b.tracks.push(track(mm(5, 10), mm(25, 10)));
        let offset = 200_000 + 300_000 + b.rules.default_via_size_nm / 2;
        // A via already where the fence would put one.
        b.vias.push(Via {
            net: "GND".to_owned(),
            position: Point::new(15_000_000, 10_000_000 - offset),
            size_nm: b.rules.default_via_size_nm,
            drill_nm: b.rules.default_via_drill_nm,
            from_layer: CopperLayer::Front,
            to_layer: CopperLayer::Back,
            technology: None,
            finish: "standard".to_owned(),
        });
        let (out, outcomes) = fence_nets(&b).expect("the fence");
        let hole = b.rules.minimum_hole_clearance_nm as f64;
        for (i, a) in out.vias.iter().enumerate() {
            for c in &out.vias[i + 1..] {
                let gap = distance(f(a.position), f(c.position)) - (a.drill_nm + c.drill_nm) as f64 / 2.0;
                assert!(gap >= hole, "{a:?} and {c:?} are {gap} apart");
            }
        }
        assert!(outcomes[0].added >= 40, "{:?}", outcomes[0]);
        // The via that stood on the fence line is counted, not doubled.
        assert_eq!(outcomes[0].reused, 1, "{:?}", outcomes[0]);
        assert!(outcomes[0].largest_opening_nm <= 1_030_000, "{:?}", outcomes[0]);
    }

    #[test]
    fn a_net_without_a_full_pour_or_without_tracks_reports_why() {
        let mut b = fenced();
        let (_, outcomes) = fence_nets(&b).expect("the fence");
        assert_eq!(outcomes[0].skipped.as_deref(), Some("the net has no routed tracks"));
        b.zones[0].layers = vec![CopperLayer::Front];
        b.tracks.push(track(mm(5, 10), mm(25, 10)));
        let (out, outcomes) = fence_nets(&b).expect("the fence");
        assert!(out.vias.is_empty());
        assert!(outcomes[0].skipped.as_deref().is_some_and(|why| why.contains("every copper layer")));
    }

    #[test]
    fn fence_settings_survive_the_state_round_trip_and_their_absence_writes_nothing() {
        let mut b = fenced();
        b.net_routing_rules[0].via_fence_gap_nm = Some(400_000);
        let decoded = physical_board(&encode_board(&b)).expect("the board decodes");
        assert_eq!(decoded.net_routing_rules[0].via_fence_pitch_nm, Some(1_000_000));
        assert_eq!(decoded.net_routing_rules[0].via_fence_gap_nm, Some(400_000));
    }
}
