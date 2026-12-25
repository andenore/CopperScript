//! Bounded paired terminal transitions plus a joint single-layer middle
//! route (`pcbir.pair_vias`).
//!
//! Short surface collars widen to manufacturing-legal matched through-vias;
//! the other signal layer tapers back to the declared pair spacing. Both
//! lanes are searched together. This is not arbitrary 3-D maze routing or SI
//! signoff. Return vias (`require_return_vias`) report not implemented.

use indexmap::{IndexMap, IndexSet};

use copper_pcb::board::{NetRoutingRule, PadReference, PhysicalBoard, TrackSegment, Via};
use copper_physical::footprint::PadKind;
use copper_physical::geometry::shapes_clear;
use copper_physical::pyfloat::{hypot, round_int};
use copper_physical::{CopperLayer, Point, RoundedConvexShape};

use crate::Result;
use crate::pair_search::{
    Continuation, HEADS, PORT_LENGTHS_NM, PairSearchCandidate, PairSearchStats, PairTransitionExample,
    PairTransitionInventory, Port, PortRequest, SearchBounds, SpineSearch, can_depart, legal, normal,
    paired_terminal_outward, remaining_states, shift, tracks,
};
use crate::pair_terminals::{contains_all, terminal_copper_layers, terminal_partners, without_copper};
use crate::pin_access::{LocalAccessBounds, LocalAccessStats, local_access_path};
use crate::routing::GlobalNetRoute;
use crate::routing_clearance::RoutingClearanceIndex;
use crate::routing_layers::{routing_layers, signal_layer_preferences};
use crate::surface_path::via_inside_board;

pub(crate) mod field_plan;

/// A caller's rank of a transition's signal and return vias: `None` drops
/// it, lower ranks come first.
pub type SiteRank<'a> = &'a dyn Fn(&[Via]) -> Option<i64>;

/// `paired_via_candidates`' `layers` (the middle layers allowed, a planned
/// crossing), `site_rank` and `terminal_completion`.
#[derive(Clone, Copy, Default)]
pub struct ViaRestriction<'a> {
    pub layers: Option<&'a [CopperLayer]>,
    pub site_rank: Option<SiteRank<'a>>,
    pub completion: crate::pair_terminals::Completion<'a>,
}

/// `_Transition`: a collar, its signal vias, return vias and site rank.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub port: Port,
    pub vias: Vec<Via>,
    pub returns: Vec<Via>,
    pub rank: i64,
    pub outer: bool,
}

/// `_TransitionTrace`: finite diagnostic samples, with no influence on admission.
#[derive(Default)]
pub struct TransitionTrace {
    pub counts: IndexMap<String, i64>,
    pub examples: Vec<PairTransitionExample>,
}

impl TransitionTrace {
    fn count(&mut self, stage: &str, by: i64) {
        *self.counts.entry(stage.to_owned()).or_default() += by;
    }

    /// `record`: count a stage and keep at most two examples of it (16 in all).
    pub(crate) fn record(
        &mut self,
        stage: &str,
        positions: &[Point],
        index: Option<&RoutingClearanceIndex<'_>>,
        vias: &[Via],
        tracks: &[TrackSegment],
        local: Option<&LocalAccessStats>,
    ) -> Result<()> {
        self.count(stage, 1);
        if self.examples.len() >= 16 || self.examples.iter().filter(|item| item.stage == stage).count() >= 2 {
            return Ok(());
        }
        let mut blockers: IndexMap<(String, String), crate::routing_clearance::RoutingBlocker> = IndexMap::new();
        if let Some(index) = index {
            for via in vias {
                for blocker in index.via_blocker_records(via)? {
                    blockers.entry((blocker.identity.clone(), blocker.occurrence.clone())).or_insert(blocker);
                }
            }
            for track in tracks {
                for blocker in index.track_blocker_records(track)? {
                    blockers.entry((blocker.identity.clone(), blocker.occurrence.clone())).or_insert(blocker);
                }
            }
        }
        self.examples.push(PairTransitionExample {
            stage: stage.to_owned(),
            positions: positions.to_vec(),
            blockers: blockers.into_values().take(8).collect(),
            local_expanded_states: local.map_or(0, |stats| stats.expanded_states),
            local_discovered_nodes: local.map_or(0, |stats| stats.discovered_nodes),
        });
        Ok(())
    }

    /// `tuple(sorted(trace.counts.items()))`.
    fn sorted_counts(&self) -> Vec<(String, i64)> {
        let mut counts: Vec<(String, i64)> = self.counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
        counts.sort();
        counts
    }
}

fn clearance_of(board: &PhysicalBoard, first: &NetRoutingRule, second: &NetRoutingRule) -> i64 {
    board.rules.minimum_clearance_nm.max(first.clearance_nm.unwrap_or(0)).max(second.clearance_nm.unwrap_or(0))
}

fn width_of(board: &PhysicalBoard, rule: &NetRoutingRule) -> i64 {
    rule.width_nm.filter(|w| *w != 0).unwrap_or(board.rules.default_track_width_nm)
}

/// `transition_spacing`: via pads and drills need wider spacing than the
/// coupled trace pitch (a breakout pair's vias keep its pair gap).
pub fn transition_spacing(board: &PhysicalBoard, first: &NetRoutingRule, second: &NetRoutingRule) -> i64 {
    let mut clearance = clearance_of(board, first, second);
    if (first.breakout_length_nm.is_some() || second.breakout_length_nm.is_some())
        && let (Some(a), Some(b)) = (first.pair_gap_nm, second.pair_gap_nm)
    {
        clearance = clearance.max(a).max(b);
    }
    let width = width_of(board, first);
    (width + first.pair_gap_nm.unwrap_or(0))
        .max(board.rules.default_via_size_nm + clearance + 4)
        .max(board.rules.default_via_drill_nm + board.rules.minimum_hole_clearance_nm + 4)
}

/// `_reserve_vias`: each via inside the board and clear, then locked.
fn reserve_vias(board: &PhysicalBoard, index: &mut RoutingClearanceIndex<'_>, vias: &[Via]) -> Result<bool> {
    for via in vias {
        if !via_inside_board(board, via.position, via.size_nm)?
            || !index.can_via(
                &via.net,
                via.position,
                via.size_nm,
                via.from_layer,
                via.to_layer,
                Some(via.drill_nm),
                false,
                None,
            )?
        {
            return Ok(false);
        }
        index.add_via(via.clone(), true, None)?;
    }
    Ok(true)
}

/// `_signal_drills_outside_smd`: no open signal drill in a solderable SMD land of its net.
pub(crate) fn signal_drills_outside_smd(board: &PhysicalBoard, pair: &[Via]) -> Result<bool> {
    let mut assigned: IndexMap<PadReference, &str> = IndexMap::new();
    for net in &board.nets {
        for pad in &net.pads {
            assigned.insert(pad.clone(), &net.name);
        }
    }
    for placement in &board.placements {
        for pad in &board.footprints[&placement.footprint].pads {
            if pad.kind != PadKind::Smd {
                continue;
            }
            let net = assigned.get(&PadReference::new(&placement.reference, &pad.number)).copied();
            for via in pair {
                if net != Some(via.net.as_str()) {
                    continue;
                }
                let position = copper_pcb::transform::transformed_local_point(placement, pad.position);
                let shape = copper_pcb::transform::placed_pad_shape(position, pad, placement);
                let drill = RoundedConvexShape::new(vec![via.position], via.drill_nm.div_euclid(2))?;
                if !shapes_clear(&shape, &drill, 0) {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

fn via(board: &PhysicalBoard, net: &str, position: Point, span: (CopperLayer, CopperLayer, Option<String>)) -> Via {
    Via {
        net: net.to_owned(),
        position,
        size_nm: board.rules.default_via_size_nm,
        drill_nm: board.rules.default_via_drill_nm,
        from_layer: span.0,
        to_layer: span.1,
        technology: span.2,
        finish: "standard".to_owned(),
    }
}

fn with_copper(board: &PhysicalBoard, tracks: &[TrackSegment], vias: &[Via]) -> PhysicalBoard {
    let mut copy = crate::counted_copy(board);
    copy.tracks.extend(tracks.iter().cloned());
    copy.vias.extend(vias.iter().cloned());
    copy
}

/// `_circle_sites`: continuous circle intersections; rounded sites are only
/// proposals, never proof.
fn circle_sites(first: Point, first_radius: i64, second: Point, second_radius: i64) -> Vec<(f64, f64)> {
    let (dx, dy) = ((second.x_nm - first.x_nm) as f64, (second.y_nm - first.y_nm) as f64);
    let distance = hypot(dx, dy);
    let (r1, r2) = (first_radius as f64, second_radius as f64);
    if distance == 0.0 || distance > r1 + r2 || distance < (first_radius - second_radius).abs() as f64 {
        return Vec::new();
    }
    let along =
        ((first_radius * first_radius - second_radius * second_radius) as f64 + distance * distance) / (2.0 * distance);
    let mut height_squared = (first_radius * first_radius) as f64 - along * along;
    if height_squared < 0.0 {
        // Floating cancellation at a tangent must not authorize geometry.
        if height_squared < -1.0 {
            return Vec::new();
        }
        height_squared = 0.0;
    }
    let height = height_squared.sqrt();
    let (x, y) = (first.x_nm as f64 + along * dx / distance, first.y_nm as f64 + along * dy / distance);
    vec![
        (x - height * dy / distance, y + height * dx / distance),
        (x + height * dy / distance, y - height * dx / distance),
    ]
}

/// `_via_separation`: copper, drill-to-copper and drill spacing.
fn via_separation(board: &PhysicalBoard, returned: &Via, signal: &Via, clearance: i64) -> i64 {
    let hole = board.rules.minimum_hole_clearance_nm;
    let half = |value: i64| value.div_euclid(2);
    (half(returned.size_nm) + half(signal.size_nm) + clearance)
        .max(half(returned.drill_nm) + half(signal.drill_nm) + hole)
        .max(half(returned.drill_nm) + half(signal.size_nm) + hole)
        .max(half(returned.size_nm) + half(signal.drill_nm) + hole)
}

/// `_return_positions`: the old axial/lattice slots still possible, with the
/// futile ones replaced by bounded actual circle/ring sites.
pub(crate) fn return_positions(
    board: &PhysicalBoard,
    port: &Port,
    pair: &[Via],
    rules: (&NetRoutingRule, &NetRoutingRule),
    net: &str,
    limit: i64,
) -> Vec<Point> {
    let (dx, dy) = HEADS[port.heading];
    let mut legacy: IndexSet<Point> = IndexSet::new();
    for amount in [800_000, 1_000_000, 1_250_000, 1_500_000, 2_000_000] {
        for sign in [1, -1] {
            legacy.insert(Point::new(port.center.x_nm + sign * dx * amount, port.center.y_nm + sign * dy * amount));
        }
    }
    let step = 125_000;
    let mut lattice: Vec<(i64, i64)> = (-16..=16).flat_map(|x| (-16..=16).map(move |y| (x, y))).collect();
    lattice.sort_by_key(|&(x, y)| (x * x + y * y, -(x * dx + y * dy), (x, y)));
    for (x, y) in lattice.into_iter().filter(|&(x, y)| x != 0 || y != 0) {
        legacy.insert(Point::new(port.center.x_nm + x * step, port.center.y_nm + y * step));
    }
    let legacy: Vec<Point> = legacy.into_iter().collect();
    let returned = Via { net: net.to_owned(), ..pair[0].clone() };
    let required: Vec<i64> =
        pair.iter().map(|signal| via_separation(board, &returned, signal, board.rules.minimum_clearance_nm)).collect();
    let scalar_legal = |position: Point| {
        pair.iter().zip(&required).all(|(via, minimum)| {
            let (x, y) = (i128::from(position.x_nm - via.position.x_nm), i128::from(position.y_nm - via.position.y_nm));
            let distance = x * x + y * y;
            i128::from(*minimum) * i128::from(*minimum) <= distance && distance <= i128::from(limit) * i128::from(limit)
        })
    };
    let retained: Vec<Point> = legacy.iter().copied().filter(|p| scalar_legal(*p)).collect();
    let allowance = legacy.len() - retained.len();
    if allowance == 0 {
        return retained;
    }
    let return_clearance =
        board.net_routing_rules.iter().find(|r| r.net == net).and_then(|r| r.clearance_nm).unwrap_or(0);
    let mut radii: Vec<Vec<i64>> = Vec::new();
    for (signal, rule) in pair.iter().zip([rules.0, rules.1]) {
        let clearance = board.rules.minimum_clearance_nm.max(rule.clearance_nm.unwrap_or(0)).max(return_clearance);
        let minimum = via_separation(board, &returned, signal, clearance);
        let ring: IndexSet<i64> = [(minimum + limit).div_euclid(2), minimum + 4, limit - 4, minimum, limit]
            .into_iter()
            .filter(|radius| minimum <= *radius && *radius <= limit)
            .collect();
        radii.push(ring.into_iter().collect());
    }
    let mut sites: Vec<(f64, f64)> = Vec::new();
    for a in &radii[0] {
        for b in &radii[1] {
            sites.extend(circle_sites(pair[0].position, *a, pair[1].position, *b));
        }
    }
    // Circle tangencies along the actual pair axes also cover wide/unequal rings.
    let (vx, vy) = (
        (pair[1].position.x_nm - pair[0].position.x_nm) as f64,
        (pair[1].position.y_nm - pair[0].position.y_nm) as f64,
    );
    let length = hypot(vx, vy);
    if length != 0.0 {
        let axes = [(vx / length, vy / length), (-vy / length, vx / length)];
        for (signal, ring) in pair.iter().zip(&radii) {
            for radius in ring {
                for axis in axes {
                    for sign in [1.0, -1.0] {
                        let r = *radius as f64;
                        sites.push((
                            signal.position.x_nm as f64 + sign * r * axis.0,
                            signal.position.y_nm as f64 + sign * r * axis.1,
                        ));
                    }
                }
            }
        }
    }
    let mut derived: Vec<Point> = Vec::new();
    let mut seen: IndexSet<Point> = retained.iter().copied().collect();
    // One-nanometre neighbours handle integer rounding at a true tangent.
    let nudges = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];
    'sites: for (x, y) in sites {
        for (nx, ny) in nudges {
            let position = Point::new(round_int(x) + nx, round_int(y) + ny);
            if seen.contains(&position) || !scalar_legal(position) {
                continue;
            }
            seen.insert(position);
            derived.push(position);
            if derived.len() == allowance {
                break 'sites;
            }
        }
    }
    // The established axial preferences, then exact boundary proposals, then
    // every still-possible old lattice point.
    let axial: IndexSet<Point> = legacy[..10.min(legacy.len())].iter().copied().collect();
    let mut ordered: Vec<Point> = retained.iter().copied().filter(|p| axial.contains(p)).collect();
    ordered.extend(derived);
    ordered.extend(retained.iter().copied().filter(|p| !axial.contains(p)));
    ordered
}

/// `_return_via`: the return vias of a paired transition, or none when no
/// legal site within the profile's distance exists.
#[allow(clippy::too_many_arguments)]
pub(crate) fn return_via(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    port: &Port,
    pair: &[Via],
    (first, second): (&NetRoutingRule, &NetRoutingRule),
    surface: CopperLayer,
    layer: CopperLayer,
    trace: &mut TransitionTrace,
    mut completion: Option<&mut dyn FnMut(&[Via]) -> Result<bool>>,
) -> Result<Option<Vec<Via>>> {
    // `() if completion is None or completion(()) else None`.
    let none_needed = |completion: &mut Option<&mut dyn FnMut(&[Via]) -> Result<bool>>| -> Result<Option<Vec<Via>>> {
        let accepted = match completion {
            Some(complete) => complete(&[])?,
            None => true,
        };
        Ok(accepted.then(Vec::new))
    };
    if !(first.require_return_vias || second.require_return_vias) {
        return none_needed(&mut completion);
    }
    let span = crate::routing_vias::physical_via_span(board, surface, layer);
    let contract = span.as_ref().is_some_and(|span| {
        pair.len() == 2
            && pair[0].net == first.net
            && pair[1].net == second.net
            && pair.iter().all(|v| (v.from_layer, v.to_layer, v.technology.clone()) == *span && v.finish == "standard")
            && [first, second].iter().all(|r| {
                let layers = routing_layers(board, &r.net, Some(r));
                layers.contains(&surface) && layers.contains(&layer)
            })
    });
    if !contract {
        trace.record("return_invalid_signal_contract", &[], None, &[], &[], None)?;
        return Ok(None);
    }
    // The caller may reserve additional collars/vias, but not use an index
    // bound to old source, rules, placements or missing occurrence geometry.
    let stale = !std::ptr::eq(index.board, board)
        && (without_copper(index.board) != without_copper(board)
            || !contains_all(&index.board.tracks, &board.tracks)
            || !contains_all(&index.board.vias, &board.vias));
    if stale || !index.candidate_vias_clear(pair)? {
        trace.record("return_invalid_index_or_signal_geometry", &[], None, &[], &[], None)?;
        return Ok(None);
    }
    let points: Vec<Point> = pair.iter().map(|v| v.position).collect();
    if crate::return_paths::shared_reference_plane(board, first, second, &[surface, layer], &points)?.is_some() {
        return none_needed(&mut completion);
    }
    let requested: Vec<&NetRoutingRule> = [first, second].into_iter().filter(|r| r.require_return_vias).collect();
    let nets: IndexSet<&Option<String>> = requested.iter().map(|r| &r.return_via_net).collect();
    if nets.len() != 1 {
        return Ok(None);
    }
    let Some(net) = requested[0].return_via_net.clone() else { return Ok(None) };
    if !board.nets.iter().any(|item| item.name == net) {
        return Ok(None);
    }
    let Some(limit) = requested.iter().map(|r| r.maximum_return_via_distance_nm).min().flatten() else {
        return Ok(None);
    };
    for position in return_positions(board, port, pair, (first, second), &net, limit) {
        trace.count("return_sites_sampled", 1);
        let via = Via { net: net.clone(), position, ..pair[0].clone() };
        let mut all = pair.to_vec();
        all.push(via.clone());
        if via_inside_board(board, position, via.size_nm)? && index.candidate_vias_clear(&all)? {
            let accepted = match completion.as_mut() {
                Some(complete) => complete(std::slice::from_ref(&via))?,
                None => true,
            };
            if accepted {
                return Ok(Some(vec![via]));
            }
            trace.record("return_support_completion_rejected", &[position], None, &[], &[], None)?;
            continue;
        }
        trace.record("return_site_blocked", &[position], Some(index), &[via], &[], None)?;
    }
    Ok(None)
}

/// `_local_via_ports`: the finite recessed-land fallback choosing legal vias
/// before searching collars.
#[allow(clippy::too_many_arguments)]
pub(crate) fn local_via_ports(
    board: &PhysicalBoard,
    first: &NetRoutingRule,
    second: &NetRoutingRule,
    a: Point,
    b: Point,
    component: &str,
    second_component: &str,
    surface: CopperLayer,
    layer: CopperLayer,
    trace: &mut TransitionTrace,
) -> Result<Vec<Port>> {
    let Some(span) = crate::routing_vias::physical_via_span(board, surface, layer) else { return Ok(Vec::new()) };
    let width = width_of(board, first);
    let clearance = clearance_of(board, first, second);
    let offset = (transition_spacing(board, first, second) + 1).div_euclid(2);
    let middle = Point::new((a.x_nm + b.x_nm).div_euclid(2), (a.y_nm + b.y_nm).div_euclid(2));
    let pitch = (a.x_nm - b.x_nm).abs().max((a.y_nm - b.y_nm).abs());
    let outward = paired_terminal_outward(board, a, b, component, second_component)?;
    let mut headings = vec![0usize, 2, 4, 6];
    headings.sort_by_key(|h| (-(HEADS[*h].0 * outward.x_nm + HEADS[*h].1 * outward.y_nm), *h));
    let base = RoutingClearanceIndex::new(board)?;
    let mut results = Vec::new();
    let (mut sites, mut calls) = (0, 0);
    let lengths =
        [500_000, 750_000, 1_000_000, 1_500_000, 2_000_000, 3_000_000, 4_000_000, 4_500_000, 5_000_000, 6_000_000];
    let transverses = [0, -pitch.div_euclid(2), pitch.div_euclid(2), -pitch, pitch];
    'product: for &heading_index in &headings {
        for &distance in &lengths {
            for &transverse in &transverses {
                for sign in [-1, 1] {
                    if sites >= 16 || calls >= 32 || results.len() >= 8 {
                        break 'product;
                    }
                    let (dx, dy) = HEADS[heading_index];
                    let center = Point::new(
                        middle.x_nm + dx * distance - dy * transverse,
                        middle.y_nm + dy * distance + dx * transverse,
                    );
                    let lane_normal = normal(heading_index, offset);
                    let targets = [shift(center, lane_normal, sign), shift(center, lane_normal, -sign)];
                    let pair = vec![
                        via(board, &first.net, targets[0], span.clone()),
                        via(board, &second.net, targets[1], span.clone()),
                    ];
                    trace.count("local_sites_sampled", 1);
                    if !signal_drills_outside_smd(board, &pair)? {
                        trace.record("local_signal_drill_in_smd", &targets, None, &[], &[], None)?;
                        continue;
                    }
                    let mut reserved = RoutingClearanceIndex::new(board)?;
                    if !reserve_vias(board, &mut reserved, &pair)? {
                        trace.record("local_via_clearance", &targets, Some(&base), &pair, &[], None)?;
                        continue;
                    }
                    sites += 1;
                    trace.count("local_legal_via_sites", 1);
                    let approaches = targets.map(|p| Point::new(p.x_nm - dx * 125_000, p.y_nm - dy * 125_000));
                    let tails = [
                        tracks(&first.net, &[approaches[0], targets[0]], width, surface, Some(&base.breakout)),
                        tracks(&second.net, &[approaches[1], targets[1]], width, surface, Some(&base.breakout)),
                    ];
                    if !legal(board, &base, &tails[0], &tails[1], clearance)? {
                        let mut both = tails[0].clone();
                        both.extend(tails[1].iter().cloned());
                        trace.record("local_tail_clearance", &targets, Some(&base), &[], &both, None)?;
                        continue;
                    }
                    for order in [[0usize, 1], [1, 0]] {
                        let mut copper = tails[0].clone();
                        copper.extend(tails[1].iter().cloned());
                        let held = with_copper(board, &copper, &pair);
                        let mut index = RoutingClearanceIndex::new(&held)?;
                        index.pair_access = true;
                        let mut lanes: [Option<Vec<TrackSegment>>; 2] = [None, None];
                        for member in order {
                            if calls >= 32 {
                                break;
                            }
                            calls += 1;
                            let mut local =
                                LocalAccessStats { outcome: "not_started".to_owned(), ..Default::default() };
                            let (name, land) = if member == 0 { (&first.net, a) } else { (&second.net, b) };
                            let bounds =
                                LocalAccessBounds { step_nm: 25_000, detour_nm: 500_000, maximum_states: 2400 };
                            let path = local_access_path(
                                &held,
                                &index,
                                name,
                                land,
                                approaches[member],
                                surface,
                                width,
                                bounds,
                                Some(&mut local),
                                None,
                            )?;
                            trace.record(
                                &format!("local_path_{}", local.outcome),
                                &[land, approaches[member]],
                                None,
                                &[],
                                &[],
                                Some(&local),
                            )?;
                            let sign_text = sign.to_string();
                            trace.count(
                                &format!(
                                    "local_{}_member{member}_heading{heading_index}_sign{sign_text}",
                                    local.outcome
                                ),
                                1,
                            );
                            let Some(path) = path else { break };
                            let mut lane = path.clone();
                            lane.extend(tails[member].iter().cloned());
                            lanes[member] = Some(lane);
                            for track in path {
                                index.add_track(track, true, None)?;
                            }
                        }
                        if let [Some(first_lane), Some(second_lane)] = &lanes {
                            let check = RoutingClearanceIndex::new(&held)?;
                            if legal(board, &check, first_lane, second_lane, clearance)? {
                                results.push(Port {
                                    center,
                                    heading: heading_index,
                                    sign,
                                    first: first_lane.clone(),
                                    second: second_lane.clone(),
                                    preference: 8,
                                });
                                trace.count("local_collars", 1);
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    trace.count("local_path_calls", calls);
    trace.count("local_site_limit_reached", i64::from(sites >= 16));
    trace.count("local_call_limit_reached", i64::from(calls >= 32));
    Ok(results)
}

/// The greatest squared distance between the two vias of a field dogbone
/// pair: diagonal neighbours on the cell-centre lattice.
fn field_reach(pitch_nm: i64) -> i128 {
    let reach = i128::from(pitch_nm) + 4;
    2 * reach * reach
}

/// Whether `a` and `b` are the per-ball dogbone vias of one pair: each stands
/// on a cell centre beside a land of its own net in the same ball grid, no
/// further apart than diagonal neighbours. Such a transition is matched by
/// construction although its vias are not at the transition spacing.
pub(crate) fn field_dogbone_pair(board: &PhysicalBoard, a: &Via, b: &Via) -> Result<bool> {
    let lands = |net: &str| -> Vec<&PadReference> {
        board.nets.iter().filter(|item| item.name == net).flat_map(|item| item.pads.iter()).collect()
    };
    let (first, second) = (lands(&a.net), lands(&b.net));
    let components: IndexSet<&str> = first
        .iter()
        .map(|pad| pad.component.as_str())
        .filter(|component| second.iter().any(|pad| pad.component == *component))
        .collect();
    for component in components {
        let array = match crate::package_patterns::ball_grid(board, component) {
            Ok(Some(array)) => array,
            Ok(None) | Err(crate::unified_error::Error::Value(_)) => continue,
            Err(error) => return copper_pcb::not_implemented(&error.crash_line()),
        };
        let Some(pose) = board.placements.iter().find(|pose| pose.reference == component) else { continue };
        let half = array.pitch_nm.div_euclid(2);
        let beside = |via: &Via, pads: &[&PadReference]| {
            board.footprints[&pose.footprint].pads.iter().any(|pad| {
                array.balls.contains(&pad.number)
                    && pads.iter().any(|land| land.component == component && land.pad == pad.number)
                    && [(1, 1), (1, -1), (-1, 1), (-1, -1)].iter().any(|(dx, dy)| {
                        copper_pcb::transform::transformed_local_point(
                            pose,
                            Point::new(pad.position.x_nm + dx * half, pad.position.y_nm + dy * half),
                        ) == via.position
                    })
            })
        };
        let (vx, vy) = (i128::from(a.position.x_nm - b.position.x_nm), i128::from(a.position.y_nm - b.position.y_nm));
        if vx * vx + vy * vy <= field_reach(array.pitch_nm) && beside(a, &first) && beside(b, &second) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The most field collars offered for one terminal pair.
const FIELD_COLLARS: usize = 8;

/// The preference of a jointly planned via site pair or lane: ahead of every other.
const PLANNED_PREFERENCE: i64 = -20;

/// The per-ball dogbone site pairs of two lands of one ball grid, nearest
/// via separation first and then furthest out of the package. Empty unless
/// both lands are balls of `component`'s grid (mounted on `surface`, when given).
fn field_site_choices(
    board: &PhysicalBoard,
    positions: (Point, Point),
    component: &str,
    second_component: &str,
    surface: Option<CopperLayer>,
) -> Result<Vec<(Point, Point)>> {
    if component != second_component {
        return Ok(Vec::new());
    }
    let array = match crate::package_patterns::ball_grid(board, component) {
        Ok(Some(array)) => array,
        Ok(None) | Err(crate::unified_error::Error::Value(_)) => return Ok(Vec::new()),
        Err(error) => return copper_pcb::not_implemented(&error.crash_line()),
    };
    let Some(pose) = board.placements.iter().find(|pose| pose.reference == component) else {
        return Ok(Vec::new());
    };
    let mounted = if pose.side == copper_physical::BoardSide::Front { CopperLayer::Front } else { CopperLayer::Back };
    if surface.is_some_and(|surface| surface != mounted) {
        return Ok(Vec::new());
    }
    let footprint = &board.footprints[&pose.footprint];
    let land = |position: Point| {
        footprint.pads.iter().find(|pad| {
            array.balls.contains(&pad.number)
                && copper_pcb::transform::transformed_local_point(pose, pad.position) == position
        })
    };
    let (Some(a), Some(b)) = (land(positions.0), land(positions.1)) else { return Ok(Vec::new()) };
    let half = array.pitch_nm.div_euclid(2);
    let site = |local: Point, (dx, dy): (i64, i64)| {
        copper_pcb::transform::transformed_local_point(pose, Point::new(local.x_nm + dx * half, local.y_nm + dy * half))
    };
    let outward = paired_terminal_outward(board, positions.0, positions.1, component, second_component)?;
    let corners = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
    let mut choices: Vec<((i128, i128, usize, usize), Point, Point)> = Vec::new();
    for (i, da) in corners.iter().enumerate() {
        for (j, db) in corners.iter().enumerate() {
            let (sa, sb) = (site(a.position, *da), site(b.position, *db));
            if sa == sb {
                continue;
            }
            let (vx, vy) = (i128::from(sa.x_nm - sb.x_nm), i128::from(sa.y_nm - sb.y_nm));
            if vx * vx + vy * vy > field_reach(array.pitch_nm) {
                continue;
            }
            let moved = (
                i128::from(sa.x_nm + sb.x_nm - positions.0.x_nm - positions.1.x_nm),
                i128::from(sa.y_nm + sb.y_nm - positions.0.y_nm - positions.1.y_nm),
            );
            let out = moved.0 * i128::from(outward.x_nm) + moved.1 * i128::from(outward.y_nm);
            choices.push(((vx * vx + vy * vy, -out, i, j), sa, sb));
        }
    }
    choices.sort_by_key(|choice| choice.0);
    Ok(choices.into_iter().map(|(_, sa, sb)| (sa, sb)).collect())
}

/// Keepouts that hold the planned per-ball dogbone via sites free for each
/// land of a differential pair whose two lands are balls of one grid, for the
/// bypass and ordinary escape planners (and, with `pads`, for capacitor poses
/// on the other layers). The sites, the layer and the lane of all such pairs
/// are chosen together (`field_plan`). A pair's way out on its inner layer is
/// held too (`pair-field-lane-*`): closed to vias on every layer and to
/// tracks on that one, from the vias to the end of the taper beyond the
/// field. Every id ends in `:` and the pair's first net.
pub(crate) fn pair_field_halos(board: &PhysicalBoard, pads: bool) -> Result<Vec<copper_physical::CopperKeepout>> {
    // A held site keeps the clearance around its via free as well: a track
    // that only passes the via pad closer than that seals the site too.
    let half = crate::escape_plan::through_via_keepout_nm(board, board.rules.minimum_clearance_nm);
    let mut halos = Vec::new();
    for plan in field_plan::field_pair_plans(board)?.iter() {
        if let Some(planned) = &plan.lane {
            for area in planned.areas(plan.sites, planned.reach, false) {
                let (from, to, low, high) = area;
                let lane = &planned.lane;
                let vertices =
                    vec![lane.point(from, low), lane.point(to, low), lane.point(to, high), lane.point(from, high)];
                let others: Vec<CopperLayer> =
                    board.stackup.copper_layers.iter().copied().filter(|layer| *layer != planned.layer).collect();
                for (layers, block_tracks) in [(vec![planned.layer], true), (others, false)] {
                    halos.push(copper_physical::CopperKeepout {
                        id: format!("pair-field-lane-{}:{}", halos.len(), plan.net),
                        layers,
                        vertices: vertices.clone(),
                        block_tracks,
                        block_vias: true,
                        block_pads: false,
                        block_zones: false,
                        block_footprints: false,
                    });
                }
            }
        }
        if let Some(path) = &plan.path {
            let rule = board.net_routing_rules.iter().find(|rule| rule.net == plan.net);
            let width = rule.map_or(board.rules.default_track_width_nm, |rule| width_of(board, rule));
            let reach = width.div_euclid(2) + board.rules.minimum_clearance_nm;
            halos.extend(path_halos(board, path, &plan.net, reach, halos.len()));
        }
        // An octagon around the via's round keep-out: a square's corners
        // reach 41 % further and close the diagonal of a track that the
        // channel plan passes at the exact clearance from the via.
        let cut = (half as f64 * (std::f64::consts::SQRT_2 - 1.0)).ceil() as i64;
        for site in [plan.sites.0, plan.sites.1] {
            let vertices = [
                (-half, -cut),
                (-cut, -half),
                (cut, -half),
                (half, -cut),
                (half, cut),
                (cut, half),
                (-cut, half),
                (-half, cut),
            ]
            .iter()
            .map(|(dx, dy)| Point::new(site.x_nm + dx, site.y_nm + dy))
            .collect::<Vec<Point>>();
            let others: Vec<CopperLayer> =
                board.stackup.copper_layers.iter().copied().filter(|layer| *layer != plan.mounted).collect();
            for (layers, block_pads) in [(vec![plan.mounted], false), (others, pads)] {
                halos.push(copper_physical::CopperKeepout {
                    id: format!("pair-field-halo-{}:{}", halos.len(), plan.net),
                    layers,
                    vertices: vertices.clone(),
                    block_tracks: true,
                    block_vias: true,
                    block_pads,
                    block_zones: false,
                    block_footprints: false,
                });
            }
        }
    }
    Ok(halos)
}

/// The held via sites and lanes of the field pairs that have no copper yet,
/// other than the pair of `net`: while one pair is searched, the planned
/// escapes of the others stay free, so an early pair does not run over the
/// vias or across the ball lines of a later one.
pub(crate) fn pending_pair_holds(
    board: &PhysicalBoard,
    tracks: &[TrackSegment],
    net: &str,
) -> Result<Vec<copper_physical::CopperKeepout>> {
    let routed: IndexSet<&str> = tracks.iter().map(|track| track.net.as_str()).collect();
    Ok(pair_field_halos(board, false)?
        .into_iter()
        .filter(|halo| {
            halo.id
                .strip_prefix("pair-field-")
                .and_then(|rest| rest.split_once(':'))
                .is_some_and(|(_, owner)| owner != net && !routed.contains(owner))
        })
        .collect())
}

/// Per-ball dogbones for a pair whose lands lie inside a ball grid: each
/// member takes a straight stub to a through via at the centre of one of its
/// own neighbouring cells, as a single net's fan-out does, and the pair joins
/// on the other layer. Side-by-side vias at the transition spacing do not fit
/// between the balls of a fine-pitch array, and lands some rings deep have no
/// surface path to a site outside it. Sites that put the two vias nearest
/// each other come first, then those further out from the package centre.
#[allow(clippy::too_many_arguments)]
pub(crate) fn field_dogbone_ports(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    first: &NetRoutingRule,
    second: &NetRoutingRule,
    positions: (Point, Point),
    component: &str,
    second_component: &str,
    surface: CopperLayer,
    planned: Option<(Point, Point)>,
    only_planned: bool,
) -> Result<Vec<Port>> {
    let mut choices = field_site_choices(board, positions, component, second_component, Some(surface))?;
    match planned.filter(|_| only_planned) {
        // A via lattice's sites: these and no other (every other cell is another ball's).
        Some(sites) => choices = if choices.is_empty() { Vec::new() } else { vec![sites] },
        // The jointly planned sites come first.
        None => choices.sort_by_key(|choice| Some(*choice) != planned),
    }
    let outward = paired_terminal_outward(board, positions.0, positions.1, component, second_component)?;
    let width = width_of(board, first);
    let clearance = clearance_of(board, first, second);
    let mut ports = Vec::new();
    for (sa, sb) in choices {
        if ports.len() >= FIELD_COLLARS {
            break;
        }
        let lanes = [
            tracks(&first.net, &[positions.0, sa], width, surface, Some(&index.breakout)),
            tracks(&second.net, &[positions.1, sb], width, surface, Some(&index.breakout)),
        ];
        if !legal(board, index, &lanes[0], &lanes[1], clearance)? {
            continue;
        }
        let center = Point::new((sa.x_nm + sb.x_nm).div_euclid(2), (sa.y_nm + sb.y_nm).div_euclid(2));
        // The collar's heading only orders return-via sites: out of the package.
        let heading = (0..8usize)
            .max_by_key(|h| (HEADS[*h].0 * outward.x_nm + HEADS[*h].1 * outward.y_nm, std::cmp::Reverse(*h)))
            .expect("eight headings");
        let (hx, hy) = HEADS[heading];
        let side = hx * (sa.y_nm - center.y_nm) - hy * (sa.x_nm - center.x_nm);
        let [first_lane, second_lane] = lanes;
        ports.push(Port {
            center,
            heading,
            sign: if side >= 0 { 1 } else { -1 },
            first: first_lane,
            second: second_lane,
            preference: if Some((sa, sb)) == planned { PLANNED_PREFERENCE } else { 9 },
        });
    }
    Ok(ports)
}

/// The lead-out, beyond the outermost ball line, at which the two members of
/// a field pair start to converge, and the coupled tail that ends the port.
const FIELD_LANE_TAIL_NM: i64 = 300_000;

/// One way out of the field for a per-ball dogbone pair: a heading and the
/// two neighbouring ball lines its members follow to `edge`, one pitch beyond
/// the outermost ball line.
#[derive(Clone, Debug)]
pub(crate) struct FieldLane {
    heading: usize,
    order: usize,
    channels: (i64, i64),
    edge: i64,
}

impl FieldLane {
    fn along(&self, p: Point) -> i64 {
        let (dx, dy) = HEADS[self.heading];
        dx * p.x_nm + dy * p.y_nm
    }
    fn across(&self, p: Point) -> i64 {
        let (dx, dy) = HEADS[self.heading];
        -dy * p.x_nm + dx * p.y_nm
    }
    fn point(&self, along: i64, across: i64) -> Point {
        let (dx, dy) = HEADS[self.heading];
        Point::new(dx * along - dy * across, dy * along + dx * across)
    }
}

/// The lanes of two dogbone via `sites` in `component`'s grid, headings out of
/// the package first, with half the grid pitch.
struct FieldLanes {
    lanes: Vec<FieldLane>,
    half: i64,
    off_axes: bool,
    apart: i64,
}

fn field_lanes(board: &PhysicalBoard, sites: (Point, Point), component: &str) -> Result<FieldLanes> {
    let mut field = FieldLanes { lanes: Vec::new(), half: 0, off_axes: false, apart: 0 };
    let array = match crate::package_patterns::ball_grid(board, component) {
        Ok(Some(array)) => array,
        Ok(None) | Err(crate::unified_error::Error::Value(_)) => return Ok(field),
        Err(error) => return copper_pcb::not_implemented(&error.crash_line()),
    };
    let Some(pose) = board.placements.iter().find(|pose| pose.reference == component) else {
        return Ok(field);
    };
    let place = |x: i64, y: i64| copper_pcb::transform::transformed_local_point(pose, Point::new(x, y));
    let (x0, y0) = (array.xs_nm[0], array.ys_nm[0]);
    let (x1, y1) = (array.xs_nm[array.xs_nm.len() - 1], array.ys_nm[array.ys_nm.len() - 1]);
    let corners = [place(x0, y0), place(x1, y0), place(x0, y1), place(x1, y1)];
    // Only a grid whose ball lines run along the board axes has octilinear channels.
    if corners[0].x_nm != corners[2].x_nm && corners[0].y_nm != corners[2].y_nm {
        field.off_axes = true;
        return Ok(field);
    }
    let low = Point::new(
        corners.iter().map(|c| c.x_nm).min().expect("corners"),
        corners.iter().map(|c| c.y_nm).min().expect("corners"),
    );
    let high = Point::new(
        corners.iter().map(|c| c.x_nm).max().expect("corners"),
        corners.iter().map(|c| c.y_nm).max().expect("corners"),
    );
    field.half = array.pitch_nm.div_euclid(2);
    let outward = paired_terminal_outward(board, sites.0, sites.1, component, component)?;
    let mut headings = [0usize, 2, 4, 6];
    headings.sort_by_key(|h| (-(HEADS[*h].0 * outward.x_nm + HEADS[*h].1 * outward.y_nm), *h));
    for (order, &heading) in headings.iter().enumerate() {
        let mut lane = FieldLane { heading, order, channels: (0, 0), edge: 0 };
        lane.edge = lane.along(low).max(lane.along(high)) + array.pitch_nm;
        let (ca0, cb0) = (lane.across(sites.0), lane.across(sites.1));
        for (sa, sb) in [(-1, -1), (-1, 1), (1, -1), (1, 1)] {
            let (ca, cb) = (ca0 + sa * field.half, cb0 + sb * field.half);
            if ((ca - cb).abs() - array.pitch_nm).abs() > 2 * array.tolerance_nm {
                field.apart += 1;
                continue;
            }
            field.lanes.push(FieldLane { heading, order, channels: (ca, cb), edge: lane.edge });
        }
    }
    Ok(field)
}

/// Onward lanes of a per-ball dogbone pair on the other layer. Between the
/// through vias of a populated grid there is room for one track, not for a
/// coupled pair, so each member runs alone along a ball line (the channel
/// between two via rows), the two in neighbouring channels, and they take the
/// pair pitch one pitch beyond the outermost ball line. `sites` are the two
/// vias; headings out of the package come first.
#[allow(clippy::too_many_arguments)]
fn field_lane_ports(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    first: &NetRoutingRule,
    second: &NetRoutingRule,
    sites: (Point, Point),
    component: &str,
    layer: CopperLayer,
    offset: i64,
    planned: Option<&((Point, Point), field_plan::PlannedLane)>,
    trace: &mut TransitionTrace,
) -> Result<Vec<Port>> {
    let field = field_lanes(board, sites, component)?;
    if field.off_axes {
        trace.count("field_lane_grid_not_on_axes", 1);
    }
    if field.apart > 0 {
        trace.count("field_lane_channels_not_neighbours", field.apart);
    }
    let half = field.half;
    let width = width_of(board, first);
    let clearance = clearance_of(board, first, second);
    let mut ports = Vec::new();
    for choice in &field.lanes {
        let (heading_index, order, edge) = (choice.heading, choice.order, choice.edge);
        let (ca, cb) = choice.channels;
        let (along, across) = (|p: Point| choice.along(p), |p: Point| choice.across(p));
        let point = |a: i64, c: i64| choice.point(a, c);
        let sign = if ca > cb { 1 } else { -1 };
        let middle = (ca + cb).div_euclid(2);
        let lane_normal = normal(heading_index, offset);
        let lane = |site: Point, channel: i64, side: i64| -> Option<Vec<Point>> {
            let target = across(shift(point(0, middle), lane_normal, side));
            let turn = (channel - target).abs();
            let start = along(site) + half;
            if start > edge {
                return None;
            }
            Some(vec![
                site,
                point(start, channel),
                point(edge, channel),
                point(edge + turn, target),
                point(edge + half + FIELD_LANE_TAIL_NM, target),
            ])
        };
        let (Some(a), Some(b)) = (lane(sites.0, ca, sign), lane(sites.1, cb, -sign)) else {
            trace.count("field_lane_site_beyond_edge", 1);
            continue;
        };
        let lanes = [
            tracks(&first.net, &a, width, layer, Some(&index.breakout)),
            tracks(&second.net, &b, width, layer, Some(&index.breakout)),
        ];
        if let Some(reason) = crate::pair_search::illegal_reason(board, index, &lanes[0], &lanes[1], clearance)? {
            trace.count(&format!("field_lane_rejected_{reason}"), 1);
            count_blocker(board, index, &lanes, layer, "field_lane_blocked_by", trace);
            continue;
        }
        let [first_lane, second_lane] = lanes;
        ports.push(Port {
            center: point(edge + half + FIELD_LANE_TAIL_NM, middle),
            heading: heading_index,
            sign,
            first: first_lane,
            second: second_lane,
            preference: if planned.is_some_and(|(planned_sites, lane)| {
                *planned_sites == sites
                    && lane.layer == layer
                    && lane.lane.heading == heading_index
                    && lane.lane.channels == (ca, cb)
            }) {
                PLANNED_PREFERENCE
            } else {
                order as i64 - 4
            },
        });
    }
    Ok(ports)
}

/// Count the first blocker of two lanes in the trace, by kind, net, identity,
/// layer and position (0.01 mm), under `prefix`.
fn count_blocker(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    lanes: &[Vec<TrackSegment>; 2],
    layer: CopperLayer,
    prefix: &str,
    trace: &mut TransitionTrace,
) {
    let Some(blocker) = lanes
        .iter()
        .flatten()
        .find_map(|track| index.track_blocker_records(track).ok().and_then(|records| records.into_iter().next()))
    else {
        return;
    };
    let net = blocker.net.as_deref().unwrap_or("no_net");
    let at = blocker.positions_nm.first().copied().unwrap_or_default();
    // A keep-out is named by its id (its identity is a digest of its geometry).
    let keepout = board.copper_keepouts.iter().find(|item| {
        blocker.identity.starts_with("region:")
            && item.vertices.iter().map(|point| (point.x_nm, point.y_nm)).eq(blocker.positions_nm.iter().copied())
    });
    let identity = keepout.map_or(blocker.identity.as_str(), |item| item.id.as_str());
    trace.count(
        &format!(
            "{prefix}_{}_{net}_{}_{}_{}_{}",
            blocker.reason,
            identity,
            layer.value(),
            at.0 / 10_000,
            at.1 / 10_000
        ),
        1,
    );
}

/// The inner port of a planned field path (E15): the two member polylines
/// from the vias `pair` to the coupled tail, if they are the path's vias and
/// its copper is legal on `board`; otherwise `None`, counted in the trace.
#[allow(clippy::too_many_arguments)]
fn planned_path_port(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    first: &NetRoutingRule,
    second: &NetRoutingRule,
    pair: &[Via],
    path: &crate::field_channels::PairPath,
    trace: &mut TransitionTrace,
) -> Result<Option<Port>> {
    if path.first.first() != Some(&pair[0].position) || path.second.first() != Some(&pair[1].position) {
        trace.count("field_path_other_sites", 1);
        return Ok(None);
    }
    let width = width_of(board, first);
    let lanes = [
        tracks(&first.net, &path.first, width, path.layer, Some(&index.breakout)),
        tracks(&second.net, &path.second, width, path.layer, Some(&index.breakout)),
    ];
    let clearance = clearance_of(board, first, second);
    if let Some(reason) = crate::pair_search::illegal_reason(board, index, &lanes[0], &lanes[1], clearance)? {
        trace.count(&format!("field_path_illegal_{reason}"), 1);
        count_blocker(board, index, &lanes, path.layer, "field_path_blocked_by", trace);
        trace.count("field_path_fallback_to_lanes", 1);
        return Ok(None);
    }
    trace.count("field_path_planned", 1);
    let [first_lane, second_lane] = lanes;
    Ok(Some(Port {
        center: path.center,
        heading: path.heading,
        sign: path.sign,
        first: first_lane,
        second: second_lane,
        preference: PLANNED_PREFERENCE,
    }))
}

/// Keep-outs along the members of a planned field path (E15): on its layer
/// closed to tracks and vias, on the others to vias, `reach` beyond each
/// member's centre line. Every id ends in `:` and `net`.
fn path_halos(
    board: &PhysicalBoard,
    path: &crate::field_channels::PairPath,
    net: &str,
    reach: i64,
    first_id: usize,
) -> Vec<copper_physical::CopperKeepout> {
    let mut halos = Vec::new();
    for member in [&path.first, &path.second] {
        for piece in member.windows(2) {
            let (dx, dy) = ((piece[1].x_nm - piece[0].x_nm).signum(), (piece[1].y_nm - piece[0].y_nm).signum());
            let amount =
                if dx != 0 && dy != 0 { (reach as f64 / std::f64::consts::SQRT_2).ceil() as i64 } else { reach };
            let (ex, ey, mx, my) = (dx * amount, dy * amount, -dy * amount, dx * amount);
            let vertices = vec![
                Point::new(piece[0].x_nm - ex + mx, piece[0].y_nm - ey + my),
                Point::new(piece[1].x_nm + ex + mx, piece[1].y_nm + ey + my),
                Point::new(piece[1].x_nm + ex - mx, piece[1].y_nm + ey - my),
                Point::new(piece[0].x_nm - ex - mx, piece[0].y_nm - ey - my),
            ];
            let others: Vec<CopperLayer> =
                board.stackup.copper_layers.iter().copied().filter(|layer| *layer != path.layer).collect();
            for (layers, block_tracks) in [(vec![path.layer], true), (others, false)] {
                halos.push(copper_physical::CopperKeepout {
                    id: format!("pair-field-path-{}:{net}", first_id + halos.len()),
                    layers,
                    vertices: vertices.clone(),
                    block_tracks,
                    block_vias: true,
                    block_pads: false,
                    block_zones: false,
                    block_footprints: false,
                });
            }
        }
    }
    halos
}

/// `_interleave`: stable family diversity inside a finite allowance.
fn interleave<T: Clone>(groups: &[Vec<T>], limit: usize) -> Vec<T> {
    let mut cursors: Vec<(usize, usize)> = (0..groups.len()).map(|g| (g, 0)).collect();
    let mut emitted = Vec::new();
    while !cursors.is_empty() && emitted.len() < limit {
        let mut remaining = Vec::new();
        for (group, position) in cursors {
            let Some(item) = groups[group].get(position) else { continue };
            emitted.push(item.clone());
            if emitted.len() == limit {
                return emitted;
            }
            remaining.push((group, position + 1));
        }
        cursors = remaining;
    }
    emitted
}

#[allow(clippy::too_many_arguments)]
fn port_request<'a>(
    board: &'a PhysicalBoard,
    index: &'a RoutingClearanceIndex<'a>,
    first: &'a NetRoutingRule,
    second: &'a NetRoutingRule,
    positions: (Point, Point),
    component: &'a str,
    second_component: &'a str,
    offset: i64,
    layer: CopperLayer,
    lengths: &'a [i64],
    allow_local_fallback: bool,
) -> PortRequest<'a> {
    PortRequest {
        board,
        index,
        first_name: &first.net,
        second_name: &second.net,
        first: positions.0,
        second: positions.1,
        component,
        second_component,
        width: width_of(board, first),
        offset,
        clearance: clearance_of(board, first, second),
        layer,
        lengths,
        allow_local_fallback,
    }
}

const OUTER_LENGTHS_NM: [i64; 4] = [4_000_000, 4_500_000, 5_000_000, 6_000_000];

/// Python's `sum(hypot(...) for s in segments)` (compensated, as Python 3.12+ sums floats).
fn track_sum(port: &Port) -> f64 {
    copper_physical::pyfloat::sum(
        port.first
            .iter()
            .chain(&port.second)
            .map(|s| hypot((s.end.x_nm - s.start.x_nm) as f64, (s.end.y_nm - s.start.y_nm) as f64)),
    )
}

/// Keep at most 16 transitions per (heading, sign) domain, short and outer interleaved.
fn select_domains(ordered: Vec<Transition>) -> Vec<Transition> {
    let mut domains: IndexMap<(usize, i64), [Vec<usize>; 2]> = IndexMap::new();
    for (position, item) in ordered.iter().enumerate() {
        domains.entry((item.port.heading, item.port.sign)).or_default()[usize::from(item.outer)].push(position);
    }
    let mut selected: IndexSet<usize> = IndexSet::new();
    for families in domains.values() {
        selected.extend(interleave(families, 16));
    }
    ordered.into_iter().enumerate().filter(|(position, _)| selected.contains(position)).map(|(_, item)| item).collect()
}

/// `_transitions`: the exact paired transitions from `surface` to `layer`
/// at one terminal pair.
#[allow(clippy::too_many_arguments)]
pub(crate) fn transitions(
    board: &PhysicalBoard,
    first: &NetRoutingRule,
    second: &NetRoutingRule,
    positions: (Point, Point),
    component: &str,
    second_component: &str,
    surface: CopperLayer,
    layer: CopperLayer,
    include_outer: bool,
    site_rank: Option<SiteRank<'_>>,
    completion: crate::pair_terminals::Completion<'_>,
    trace: &mut TransitionTrace,
    stats: &mut PairSearchStats,
) -> Result<Vec<Transition>> {
    let width = width_of(board, first);
    let gap = first.pair_gap_nm.expect("profiled gap");
    let offset = (width + gap + 1).div_euclid(2);
    let index = RoutingClearanceIndex::new(board)?;
    if surface == layer {
        let mut results = Vec::new();
        for family in 0..(if include_outer { 2 } else { 1 }) {
            let (lengths, local): (&[i64], bool) =
                if family == 1 { (&OUTER_LENGTHS_NM, false) } else { (&PORT_LENGTHS_NM, true) };
            let request = port_request(
                board,
                &index,
                first,
                second,
                positions,
                component,
                second_component,
                offset,
                surface,
                lengths,
                local,
            );
            results.extend(request.ports()?.into_iter().map(|port| Transition {
                port,
                vias: Vec::new(),
                returns: Vec::new(),
                rank: 0,
                outer: family == 1,
            }));
        }
        if let Some(completion) = completion {
            let mut completed = Vec::new();
            for item in results {
                if let Some(port) =
                    crate::pair_terminals::complete_support_port(board, component, item.port, completion)?
                {
                    completed.push(Transition { port, ..item });
                }
            }
            results = completed;
        }
        return Ok(select_domains(results));
    }
    let Some(span) = crate::routing_vias::physical_via_span(board, surface, layer) else { return Ok(Vec::new()) };
    // A pair with a jointly planned lane out of a ball grid leaves by per-ball
    // dogbones on its planned layer only: matched vias off the cell centres and
    // a coupled run through the field take the vias and ball lines of the others.
    let plan = if component == second_component { field_plan::plan_for(board, component, positions)? } else { None };
    let planned_sites = plan.as_ref().map(|(sites, _, _, _)| *sites);
    // A via lattice's sites bind the pair as a planned lane does.
    let lattice_sites = plan.as_ref().is_some_and(|(_, _, fixed, _)| *fixed);
    let planned_path = plan.as_ref().and_then(|(_, _, _, path)| path.clone());
    let planned_lane = plan.and_then(|(sites, lane, _, _)| lane.map(|lane| (sites, lane)));
    if planned_lane.as_ref().is_some_and(|(_, lane)| lane.layer != layer) {
        trace.count("field_plan_other_layer", 1);
        return Ok(Vec::new());
    }
    // So does a planned field path (E15): its layer and no other.
    if planned_path.as_ref().is_some_and(|path| path.layer != layer) {
        trace.count("field_path_other_layer", 1);
        return Ok(Vec::new());
    }
    let wide_offset = (transition_spacing(board, first, second) + 1).div_euclid(2);
    let mut wide = port_request(
        board,
        &index,
        first,
        second,
        positions,
        component,
        second_component,
        wide_offset,
        surface,
        &PORT_LENGTHS_NM,
        true,
    )
    .ports()?;
    let mut results: Vec<Transition> = Vec::new();
    let mut rejections: IndexMap<&str, i64> = IndexMap::new();
    for family in 0..4 {
        if (planned_lane.is_some() || lattice_sites) && family < 3 {
            continue;
        }
        if family == 1 {
            if !results.is_empty() && !include_outer {
                break;
            }
            wide = port_request(
                board,
                &index,
                first,
                second,
                positions,
                component,
                second_component,
                wide_offset,
                surface,
                &OUTER_LENGTHS_NM,
                false,
            )
            .ports()?;
        } else if family == 2 {
            if !results.is_empty() {
                break;
            }
            wide = local_via_ports(
                board,
                first,
                second,
                positions.0,
                positions.1,
                component,
                second_component,
                surface,
                layer,
                trace,
            )?;
        } else if family == 3 {
            if !results.is_empty() {
                break;
            }
            wide = field_dogbone_ports(
                board,
                &index,
                first,
                second,
                positions,
                component,
                second_component,
                surface,
                planned_sites,
                lattice_sites,
            )?;
        }
        trace.count(&format!("{}_surface_collars", ["short", "outer", "local", "field"][family]), wide.len() as i64);
        for collar in &wide {
            *rejections.entry("collars").or_default() += 1;
            let pair = vec![
                via(board, &first.net, collar.first.last().expect("collar copper").end, span.clone()),
                via(board, &second.net, collar.second.last().expect("collar copper").end, span.clone()),
            ];
            let sites: Vec<Point> = pair.iter().map(|v| v.position).collect();
            if !signal_drills_outside_smd(board, &pair)? {
                trace.record("signal_drill_in_smd", &sites, None, &[], &[], None)?;
                *rejections.entry("drill_over_smd").or_default() += 1;
                continue;
            }
            let mut collar_copper = collar.first.clone();
            collar_copper.extend(collar.second.iter().cloned());
            let escaped = with_copper(board, &collar_copper, &[]);
            let mut reserved = RoutingClearanceIndex::new(&escaped)?;
            if !reserve_vias(board, &mut reserved, &pair)? {
                let fresh = RoutingClearanceIndex::new(&escaped)?;
                trace.record("signal_via_clearance", &sites, Some(&fresh), &pair, &[], None)?;
                *rejections.entry("signal_vias_blocked").or_default() += 1;
                continue;
            }
            let mut branches: crate::pair_terminals::SupportBranches = (Vec::new(), Vec::new());
            let mut complete_return = |returns: &[Via]| -> Result<bool> {
                let Some(completion) = completion else { return Ok(true) };
                let mut held = escaped.clone();
                held.vias = board.vias.iter().chain(&pair).chain(returns).cloned().collect();
                let proposed =
                    completion.borrow_mut().complete(component, &held, &collar.first, &collar.second, "transition")?;
                match proposed {
                    None => Ok(false),
                    Some(proposed) => {
                        branches = proposed;
                        Ok(true)
                    }
                }
            };
            let returns = return_via(
                board,
                &reserved,
                collar,
                &pair,
                (first, second),
                surface,
                layer,
                trace,
                completion.is_some().then_some(&mut complete_return as &mut dyn FnMut(&[Via]) -> Result<bool>),
            )?;
            let Some(returns) = returns else {
                trace.record("return_unavailable", &sites, None, &[], &[], None)?;
                *rejections.entry("return_via_blocked").or_default() += 1;
                continue;
            };
            let mut transition_vias = pair.clone();
            transition_vias.extend(returns.iter().cloned());
            // A caller's site rank may drop a transition (`None`) or order it
            // ahead of others; it never admits a site the checks above refused.
            let rank = match site_rank {
                None => 0,
                Some(rank) => match rank(&transition_vias) {
                    Some(rank) => rank,
                    None => {
                        *rejections.entry("site_rank_rejected").or_default() += 1;
                        continue;
                    }
                },
            };
            let mut held = escaped.clone();
            held.tracks.extend(branches.0.iter().cloned());
            held.tracks.extend(branches.1.iter().cloned());
            held.vias = board.vias.iter().cloned().chain(transition_vias.iter().cloned()).collect();
            let held_index = RoutingClearanceIndex::new(&held)?;
            // A planned field path replaces the straight lanes; if it is
            // illegal now, the lanes stand in for it.
            let planned_port = match &planned_path {
                Some(path) if family == 3 => planned_path_port(&held, &held_index, first, second, &pair, path, trace)?,
                _ => None,
            };
            let mut inner_ports = if let Some(port) = planned_port.clone() {
                vec![port]
            } else if family == 3 {
                field_lane_ports(
                    &held,
                    &held_index,
                    first,
                    second,
                    (pair[0].position, pair[1].position),
                    component,
                    layer,
                    offset,
                    planned_lane.as_ref(),
                    trace,
                )?
            } else {
                Vec::new()
            };
            if family == 3 {
                trace.count("field_lane_collars", inner_ports.len() as i64);
            }
            let coupled_ports = if planned_lane.is_some() || planned_port.is_some() {
                Vec::new()
            } else {
                port_request(
                    &held,
                    &held_index,
                    first,
                    second,
                    (pair[0].position, pair[1].position),
                    component,
                    second_component,
                    offset,
                    layer,
                    &PORT_LENGTHS_NM,
                    true,
                )
                .ports()?
            };
            inner_ports.extend(coupled_ports);
            trace.count("middle_layer_collars", inner_ports.len() as i64);
            if inner_ports.is_empty() {
                trace.record("middle_layer_blocked", &sites, None, &[], &[], None)?;
                *rejections.entry("onward_collars_blocked").or_default() += 1;
            }
            for inner in inner_ports {
                let mut first_lane = branches.0.clone();
                first_lane.extend(collar.first.iter().cloned());
                first_lane.extend(inner.first.iter().cloned());
                let mut second_lane = branches.1.clone();
                second_lane.extend(collar.second.iter().cloned());
                second_lane.extend(inner.second.iter().cloned());
                results.push(Transition {
                    port: Port {
                        center: inner.center,
                        heading: inner.heading,
                        sign: inner.sign,
                        first: first_lane,
                        second: second_lane,
                        preference: collar.preference + inner.preference,
                    },
                    vias: pair.clone(),
                    returns: returns.clone(),
                    rank,
                    outer: family != 0,
                });
            }
        }
    }
    if results.is_empty() {
        let mut counts: Vec<(&&str, &i64)> = rejections.iter().collect();
        counts.sort();
        let listed: Vec<String> = counts.iter().map(|(key, count)| format!("{key}={count}")).collect();
        let message =
            format!("{component} {} to {}: no exact transition; {}", surface.value(), layer.value(), listed.join(", "));
        if !stats.terminal_port_rejections.contains(&message) {
            stats.terminal_port_rejections.push(message);
        }
        stats.terminal_port_rejections.truncate(4);
    }
    let mut ordered = results;
    ordered.sort_by(|a, b| {
        let key =
            |t: &Transition| (t.rank, t.port.preference, track_sum(&t.port), t.port.center.x_nm, t.port.center.y_nm);
        key(a).partial_cmp(&key(b)).expect("finite keys")
    });
    Ok(select_domains(ordered))
}

/// `_facing_turns`: how far each collar turns from facing the other.
fn facing_turns(first: &Port, second: &Port) -> usize {
    let turns = |port: &Port, target: &Port| {
        let (dx, dy) = (target.center.x_nm - port.center.x_nm, target.center.y_nm - port.center.y_nm);
        let mut desired = 0usize;
        let mut best = f64::NEG_INFINITY;
        for (h, (hx, hy)) in HEADS.iter().enumerate() {
            let value = (hx * dx + hy * dy) as f64 / hypot(*hx as f64, *hy as f64);
            if value > best {
                best = value;
                desired = h;
            }
        }
        ((port.heading + 8 - desired) % 8).min((desired + 8 - port.heading) % 8)
    };
    turns(first, second) + turns(second, first)
}

/// `_cramped`: facing ports nearer along their headings than a 45-degree
/// side step across them, plus a search step out of one port and into the
/// other, needs; such a pair could only be joined by a loop.
pub(crate) fn cramped(first: &Port, second: &Port, pitch_nm: i64) -> bool {
    if (first.heading + 8 - second.heading) % 8 != 4 {
        return false;
    }
    let (dx, dy) = HEADS[first.heading];
    let (vx, vy) = (second.center.x_nm - first.center.x_nm, second.center.y_nm - first.center.y_nm);
    // Both projections are scaled by the heading's length; so is the margin.
    ((vx * dx + vy * dy) as f64)
        < ((vx * dy - vy * dx).abs() as f64) + 2.0 * pitch_nm as f64 * hypot(dx as f64, dy as f64)
}

/// `_transition_pairs`: compatible transition pairs, family by family, ranked.
fn transition_pairs(
    groups: &[Vec<Transition>],
    departure_rank: &mut dyn FnMut(&Transition) -> Result<i64>,
    pitch_nm: i64,
) -> Result<(usize, Vec<(Transition, Transition)>)> {
    let keys = [(false, false), (true, true), (false, true), (true, false)];
    let mut families: Vec<Vec<(Transition, Transition)>> = vec![Vec::new(); 4];
    for a in &groups[0] {
        for b in &groups[1] {
            if a.port.sign == -b.port.sign {
                let family = keys.iter().position(|key| *key == (a.outer, b.outer)).expect("a family");
                families[family].push((a.clone(), b.clone()));
            }
        }
    }
    let mut ordered = Vec::new();
    for family in families {
        let mut ranked = Vec::new();
        for (a, b) in family {
            let departure = departure_rank(&a)? + departure_rank(&b)?;
            let key = (
                a.rank + b.rank,
                departure,
                facing_turns(&a.port, &b.port) as i64,
                cramped(&a.port, &b.port, pitch_nm),
                a.port.preference + b.port.preference,
                hypot(
                    (a.port.center.x_nm - b.port.center.x_nm) as f64,
                    (a.port.center.y_nm - b.port.center.y_nm) as f64,
                ),
                a.port.center.x_nm,
                a.port.center.y_nm,
                b.port.center.x_nm,
                b.port.center.y_nm,
            );
            ranked.push((key, (a, b)));
        }
        ranked.sort_by(|x, y| x.0.partial_cmp(&y.0).expect("finite keys"));
        ordered.push(ranked.into_iter().map(|(_, pair)| pair).collect::<Vec<_>>());
    }
    let total = ordered.iter().map(Vec::len).sum();
    Ok((total, interleave(&ordered, 128)))
}

/// `paired_via_candidates`: matched terminal transitions and the joint
/// middle-layer search; the owner checks DRC and profiles.
#[allow(clippy::too_many_arguments)]
pub fn paired_via_candidates(
    board: &PhysicalBoard,
    first: &NetRoutingRule,
    second: &NetRoutingRule,
    first_guide: &GlobalNetRoute,
    second_guide: &GlobalNetRoute,
    bounds: SearchBounds,
    restriction: ViaRestriction<'_>,
    stats: &mut PairSearchStats,
    accept: &mut dyn FnMut(PairSearchCandidate, &mut PairSearchStats) -> Result<bool>,
) -> Result<bool> {
    if bounds.maximum_searches.min(bounds.maximum_states).min(bounds.pitch_nm) <= 0 {
        return Err(crate::Error::Value("paired via search bounds must be positive".to_owned()));
    }
    if bounds.maximum_total_states.is_some_and(|total| total <= 0) {
        return Err(crate::Error::Value("paired via aggregate state bound must be positive".to_owned()));
    }
    if bounds.maximum_total_states.is_some_and(|total| stats.expanded_states >= total) {
        return Ok(false);
    }
    let width = width_of(board, first);
    if width_of(board, second) != width
        || first.pair_gap_nm.is_none()
        || second.pair_gap_nm != first.pair_gap_nm
        || first_guide.accesses.len() != 2
        || second_guide.accesses.len() != 2
    {
        return Ok(false);
    }
    let Some(partners) = terminal_partners(first_guide, second_guide) else { return Ok(false) };
    let mut accesses: Vec<_> = first_guide.accesses.iter().collect();
    accesses.sort_by(|a, b| a.pad.component.cmp(&b.pad.component));
    let second_layers = routing_layers(board, &second.net, Some(second));
    let allowed: IndexSet<CopperLayer> = routing_layers(board, &first.net, Some(first))
        .into_iter()
        .filter(|layer| second_layers.contains(layer))
        .collect();
    let mut domains: Vec<IndexSet<CopperLayer>> = Vec::new();
    for access in &accesses {
        let partner = &partners[&format!("pad:{}", access.pad)];
        let theirs = terminal_copper_layers(board, &partner.pad)?;
        domains.push(
            terminal_copper_layers(board, &access.pad)?
                .into_iter()
                .filter(|layer| theirs.contains(layer) && allowed.contains(layer))
                .collect(),
        );
    }
    if domains.iter().any(IndexSet::is_empty) {
        return Ok(false);
    }
    let (ranks, _) = signal_layer_preferences(board);
    let order = &board.stackup.copper_layers;
    let common: Vec<CopperLayer> = allowed.iter().copied().filter(|l| domains.iter().all(|d| d.contains(l))).collect();
    let primary = common.iter().copied().min_by_key(|layer| crate::layer_index(order, *layer));
    let mut targets: Vec<CopperLayer> = allowed
        .iter()
        .copied()
        .filter(|layer| Some(*layer) != primary)
        .filter(|layer| {
            let needed = domains.iter().filter(|domain| !domain.contains(layer)).count() as i64;
            [first, second].iter().all(|rule| rule.max_vias.is_none_or(|limit| limit >= needed))
        })
        .collect();
    targets.sort_by_key(|layer| {
        (
            domains.iter().filter(|domain| !domain.contains(layer)).count(),
            ranks[layer],
            crate::layer_index(order, *layer),
        )
    });
    if let Some(layers) = restriction.layers {
        targets.retain(|layer| layers.contains(layer));
    }
    let clearance = clearance_of(board, first, second);
    let offset = (width + first.pair_gap_nm.expect("gap") + 1).div_euclid(2);
    for layer in targets {
        if remaining_states(stats, bounds.maximum_states, bounds.maximum_total_states) == 0 {
            break;
        }
        let surfaces: Vec<CopperLayer> = domains
            .iter()
            .map(|domain| {
                if domain.contains(&layer) {
                    layer
                } else {
                    *domain.iter().min_by_key(|l| crate::layer_index(order, **l)).expect("a domain")
                }
            })
            .collect();
        let mut traces: Vec<TransitionTrace> = Vec::new();
        let mut groups: Vec<Vec<Transition>> = Vec::new();
        for (access, surface) in accesses.iter().zip(&surfaces) {
            let mut trace = TransitionTrace::default();
            let partner = &partners[&format!("pad:{}", access.pad)];
            groups.push(transitions(
                board,
                first,
                second,
                (access.pad_position, partner.pad_position),
                &access.pad.component,
                &partner.pad.component,
                *surface,
                layer,
                true,
                restriction.site_rank,
                restriction.completion,
                &mut trace,
                stats,
            )?);
            traces.push(trace);
        }
        for (((access, surface), group), trace) in accesses.iter().zip(&surfaces).zip(&groups).zip(&traces) {
            if stats.transition_inventory.len() < 24 {
                stats.transition_inventory.push(PairTransitionInventory {
                    component: access.pad.component.clone(),
                    surface: *surface,
                    middle_layer: layer,
                    pitch_nm: bounds.pitch_nm,
                    transitions: group.len() as i64,
                    direct_contacts: group.iter().filter(|item| item.vias.is_empty()).count() as i64,
                    stage_counts: trace.sorted_counts(),
                    examples: trace.examples.clone(),
                });
            }
        }
        let mut departure_cache: Vec<(Transition, i64)> = Vec::new();
        let mut departure_rank = |item: &Transition| -> Result<i64> {
            if let Some((_, rank)) = departure_cache.iter().find(|(known, _)| {
                known.port == item.port
                    && known.vias == item.vias
                    && known.returns == item.returns
                    && known.outer == item.outer
            }) {
                return Ok(*rank);
            }
            let mut copper = item.port.first.clone();
            copper.extend(item.port.second.iter().cloned());
            let mut extra = item.vias.clone();
            extra.extend(item.returns.iter().cloned());
            let held = with_copper(board, &copper, &extra);
            let index = RoutingClearanceIndex::new(&held)?;
            let rank = i64::from(!can_depart(
                &held,
                &index,
                &first.net,
                &second.net,
                &item.port,
                width,
                offset,
                clearance,
                layer,
                bounds.pitch_nm,
            )?);
            departure_cache.push((item.clone(), rank));
            Ok(rank)
        };
        let (total_pairs, combinations) = transition_pairs(&groups, &mut departure_rank, bounds.pitch_nm)?;
        if total_pairs == 0 {
            let parts: Vec<String> = accesses
                .iter()
                .zip(&surfaces)
                .zip(&groups)
                .map(|((access, surface), group)| {
                    let mut signs: Vec<i64> =
                        group.iter().map(|t| t.port.sign).collect::<IndexSet<i64>>().into_iter().collect();
                    signs.sort_unstable();
                    let orders = if signs.is_empty() {
                        "none".to_owned()
                    } else {
                        signs.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
                    };
                    format!(
                        "{} {} to {}: {} exact transitions, lane orders {orders}",
                        access.pad.component,
                        surface.value(),
                        layer.value(),
                        group.len()
                    )
                })
                .collect();
            let message = parts.join("; ");
            if !stats.terminal_port_rejections.contains(&message) {
                stats.terminal_port_rejections.push(message);
            }
            stats.terminal_port_rejections.truncate(4);
        }
        stats.port_pairs += total_pairs as i64;
        let collar_inventory =
            stats.record_collars("transition", layer, bounds.pitch_nm, groups[0].len(), groups[1].len(), total_pairs);
        let searches_at_entry = stats.searches;
        for (ordinal, (a, b)) in combinations.iter().take(128).enumerate() {
            if stats.searches - searches_at_entry >= bounds.maximum_searches {
                stats.collar_stop(collar_inventory, "search_limit");
                break;
            }
            let budget = remaining_states(stats, bounds.maximum_states, bounds.maximum_total_states);
            if budget == 0 {
                stats.collar_stop(collar_inventory, "aggregate_state_limit");
                break;
            }
            let (start, end) = (&a.port, &b.port);
            let mut first_escapes = start.first.clone();
            first_escapes.extend(end.first.iter().cloned());
            let mut second_escapes = start.second.clone();
            second_escapes.extend(end.second.iter().cloned());
            let plain = RoutingClearanceIndex::new(board)?;
            if !legal(board, &plain, &first_escapes, &second_escapes, clearance)? {
                continue;
            }
            let mut escape_copper = first_escapes.clone();
            escape_copper.extend(second_escapes.iter().cloned());
            let escaped_tracks = with_copper(board, &escape_copper, &[]);
            let mut transition_vias: Vec<Via> = a.vias.iter().chain(&b.vias).cloned().collect();
            transition_vias.extend(a.returns.iter().chain(&b.returns).cloned());
            let mut reserved = RoutingClearanceIndex::new(&escaped_tracks)?;
            if !reserve_vias(board, &mut reserved, &transition_vias)? {
                continue;
            }
            let mut escaped = escaped_tracks.clone();
            escaped.vias = board.vias.iter().cloned().chain(transition_vias.iter().cloned()).collect();
            let escaped_index = RoutingClearanceIndex::new(&escaped)?;
            if !can_depart(
                &escaped,
                &escaped_index,
                &first.net,
                &second.net,
                start,
                width,
                offset,
                clearance,
                layer,
                bounds.pitch_nm,
            )? {
                let (dx, dy) = HEADS[start.heading];
                let ahead =
                    Point::new(start.center.x_nm + dx * bounds.pitch_nm, start.center.y_nm + dy * bounds.pitch_nm);
                let lane_normal = normal(start.heading, offset);
                let mut launch = tracks(
                    &first.net,
                    &[shift(start.center, lane_normal, start.sign), shift(ahead, lane_normal, start.sign)],
                    width,
                    layer,
                    Some(&escaped_index.breakout),
                );
                launch.extend(tracks(
                    &second.net,
                    &[shift(start.center, lane_normal, -start.sign), shift(ahead, lane_normal, -start.sign)],
                    width,
                    layer,
                    Some(&escaped_index.breakout),
                ));
                stats.reject_launch(&escaped_index, &launch)?;
                continue;
            }
            let end_open = can_depart(
                &escaped,
                &escaped_index,
                &first.net,
                &second.net,
                end,
                width,
                offset,
                clearance,
                layer,
                bounds.pitch_nm,
            )?;
            stats.searches += 1;
            let via_pairs: Vec<(Via, Via)> = [&a.vias, &b.vias]
                .iter()
                .filter(|pair| !pair.is_empty())
                .map(|pair| (pair[0].clone(), pair[1].clone()))
                .collect();
            let return_vias: Vec<Via> = a.returns.iter().chain(&b.returns).cloned().collect();
            let mut continuation = Continuation {
                start: start.clone(),
                end: end.clone(),
                layer,
                pitch: bounds.pitch_nm,
                search_index: stats.searches,
                search: Some(SpineSearch::new(
                    &first.net,
                    &second.net,
                    start,
                    end,
                    width,
                    offset,
                    clearance,
                    bounds.pitch_nm,
                )),
                registered: false,
                via_pairs: via_pairs.clone(),
                return_vias: return_vias.clone(),
                active: true,
                resumed: false,
                end_open,
                expanded_states: 0,
                legal_advances: 0,
                minimum_goal_distance_nm: f64::INFINITY,
                goal: crate::pair_search::PairGoalDiagnostics::default(),
                board: escaped,
            };
            let found = continuation.advance(budget, stats)?;
            if bounds.maximum_total_states.is_some() {
                continuation.registered = true;
                stats.continuations.push(continuation);
            }
            let Some(found) = found else { continue };
            stats.candidates += 1;
            let mut first_lane = start.first.clone();
            first_lane.extend(found.first);
            first_lane.extend(end.first.iter().rev().map(|t| TrackSegment {
                net: t.net.clone(),
                start: t.end,
                end: t.start,
                width_nm: t.width_nm,
                layer: t.layer,
            }));
            let mut second_lane = start.second.clone();
            second_lane.extend(found.second);
            second_lane.extend(end.second.iter().rev().map(|t| TrackSegment {
                net: t.net.clone(),
                start: t.end,
                end: t.start,
                width_nm: t.width_nm,
                layer: t.layer,
            }));
            let candidate = PairSearchCandidate {
                first: first_lane,
                second: second_lane,
                expanded_states: found.expanded_states,
                search_index: ordinal as i64 + 1,
                spine: Vec::new(),
                start_port: None,
                end_port: None,
                via_pairs,
                return_vias,
            };
            if accept(candidate, stats)? {
                stats.collar_stop(collar_inventory, "candidate_accepted");
                return Ok(true);
            }
        }
    }
    Ok(false)
}
