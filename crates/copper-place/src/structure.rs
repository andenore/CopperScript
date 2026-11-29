//! Structure metrics (placement structure plan, step S0): how compactly each
//! placement group sits, which foreign courtyards intrude on it, whether
//! identical neighbours form rows and share a rotation, and how closely
//! repeated module instances match one another.
//!
//! These are measurements, with one exception: the row sets are shared with
//! placement. [`row_defect_nm`] is added to the last term of `fast_score`,
//! and [`row_sets`] are the candidate sets of row snapping (`crate::rows`,
//! plan step S1). Nothing here feeds `quality_vector` or `dominates`. Both
//! uses read [`RowCandidates`], computed once per board, so the metric and
//! placement agree on what a row is. Row sets come from placement groups and
//! from the inferred repeat classes of `crate::repeats` (plan step S1b), which
//! [`RepeatMetrics`] also reports. Areas are exact integer geometry
//! (`signed_area_twice` of the placed courtyards, axis-aligned bounding boxes
//! in nanometres); ratios are parts per million. The exact definitions are in
//! `docs/placement-internals.md`, "Structure metrics".

use std::cell::Cell;

use indexmap::{IndexMap, IndexSet};

use copper_pcb::board::{PhysicalBoard, Placement, PlacementGroup, RelativePlacementRule};
use copper_physical::BoardSide;
use copper_physical::mechanical::signed_area_twice;
use copper_physical::pyfloat::round_int;
use copper_units::Decimal;

use crate::repeats::RepeatStructure;
use crate::scene::{Poses, Scene, point_bounds};

/// Whether the row sets of inferred repeat classes take part in placement
/// (the `fast_score` row term and row snapping) besides being reported.
pub const REPEAT_ROWS_IN_PLACEMENT: bool = true;

/// Two same-footprint members of a group are row neighbours when their
/// origins are within this many pitches on both axes, where the pitch is the
/// larger side of the footprint's courtyard bounding box.
pub const ROW_NEIGHBOUR_PITCHES: i64 = 3;

/// `(min_x, min_y, max_x, max_y)` in nanometres.
pub type Bounds = (i64, i64, i64, i64);

const NM2_PER_UM2: i128 = 1_000_000;
const PPM: i128 = 1_000_000;

/// The structure measurements of one placement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StructureMetrics {
    /// Every group with at least two placed members, in board order.
    pub groups: Vec<GroupStructure>,
    /// Sum of member courtyard areas over sum of group bounding-box areas,
    /// over all measured groups (the fill weighted by bounding-box area).
    pub group_fill_ppm: i64,
    /// Non-member courtyards overlapping a group's bounding box, summed over groups.
    pub group_intrusion_count: i64,
    /// Their overlap with the group bounding boxes, summed over groups.
    pub group_intrusion_area_um2: i64,
    /// Distinct row candidate sets (a set measured in a module and again in
    /// its parent module counts once).
    pub row_set_count: i64,
    /// Sum over distinct row sets of the span across the row axis.
    pub row_defect_nm: i64,
    /// Sum over distinct row sets of members not at the set's most common rotation.
    pub orientation_mix: i64,
    /// Module instances compared against an earlier matching instance.
    pub replica_count: i64,
    /// Sum over compared instances of their RMS deviation from the prototype.
    pub replica_deviation_nm: i64,
    pub replicas: Vec<ReplicaDeviation>,
    /// The inferred repeat structure (plan step S1b) and its row sets.
    pub repeats: RepeatMetrics,
}

/// The inferred repeat classes and channels of the board
/// (`crate::repeats::RepeatStructure`) with the row sets and boxes of this
/// placement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepeatMetrics {
    pub class_count: i64,
    /// Members over all repeat classes.
    pub member_count: i64,
    /// Channels of at least two members.
    pub channel_count: i64,
    /// Sets of at least two replica channels.
    pub replica_set_count: i64,
    /// Distinct row sets of repeat classes; a set with the same members as a
    /// group row set is left out (it is counted under the group).
    pub row_set_count: i64,
    pub row_defect_nm: i64,
    pub orientation_mix: i64,
    pub classes: Vec<RepeatClassRows>,
    pub channels: Vec<ChannelBox>,
    /// Indices into `channels`; the first channel of each set is its prototype.
    pub replica_sets: Vec<Vec<usize>>,
    pub hubs: Vec<String>,
    pub shared_net_count: i64,
    pub rounds: i64,
    /// Channels compared with the first channel of their replica set.
    pub replica_count: i64,
    /// Sum over compared channels of their RMS deviation from that prototype
    /// channel after the best right-angle rigid fit (slot by slot).
    pub replica_deviation_nm: i64,
    /// Per compared channel, in replica-set order.
    pub replicas: Vec<ChannelDeviation>,
    /// What channel replication (plan step S6) did in this candidate's seed;
    /// filled in by the planner, empty when nothing qualified.
    pub replication: crate::replication::ReplicationReport,
}

/// One channel compared with the first channel of its replica set.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelDeviation {
    pub replica_set: usize,
    /// First member of the channel and of the prototype channel.
    pub channel: String,
    pub prototype: String,
    pub rotation_degrees: i64,
    pub deviation_nm: i64,
}

/// One repeat class and its row sets in this placement.
#[derive(Clone, Debug, PartialEq)]
pub struct RepeatClassRows {
    pub footprint: String,
    pub value: String,
    pub members: Vec<String>,
    pub rows: Vec<RepeatRow>,
}

/// A row set of a repeat class with the box of its members' courtyards.
#[derive(Clone, Debug, PartialEq)]
pub struct RepeatRow {
    pub set: RowSet,
    pub bounds_nm: Bounds,
}

/// A channel with the box of its placed members' courtyards.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelBox {
    /// Slot order: class, then reference.
    pub members: Vec<String>,
    pub classes: Vec<usize>,
    pub replica_set: Option<usize>,
    pub bounds_nm: Option<Bounds>,
}

/// One group's outline, fill, intruders and row sets.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupStructure {
    pub name: String,
    pub source: String,
    /// Placed members.
    pub member_count: i64,
    /// The bounding box of every placed member courtyard, both sides together.
    pub bounds_nm: Bounds,
    pub member_area_um2: i64,
    pub bounds_area_um2: i64,
    pub fill_ppm: i64,
    pub intruders: Vec<Intruder>,
    pub intrusion_area_um2: i64,
    pub rows: Vec<RowSet>,
}

/// A non-member courtyard whose bounding box overlaps the group's bounding box
/// on the same board side.
#[derive(Clone, Debug, PartialEq)]
pub struct Intruder {
    pub reference: String,
    pub side: BoardSide,
    pub bounds_nm: Bounds,
    pub overlap_area_um2: i64,
}

/// Same-footprint, same-side neighbours of one group.
#[derive(Clone, Debug, PartialEq)]
pub struct RowSet {
    pub footprint: String,
    pub side: BoardSide,
    pub members: Vec<String>,
    /// `"x"` when the set spreads at least as far along x as along y.
    pub axis: &'static str,
    pub defect_nm: i64,
    /// The most common rotation (reduced modulo 180 for two-pad footprints).
    pub rotation_degrees: Decimal,
    pub orientation_mix: i64,
}

/// One module instance compared with the first instance of the same shape.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplicaDeviation {
    pub group: String,
    pub prototype: String,
    pub member_count: i64,
    /// The rotation (0, 90, 180 or 270) of the best fit onto the prototype.
    pub rotation_degrees: i64,
    pub deviation_nm: i64,
}

fn union(bounds: Option<Bounds>, other: Bounds) -> Bounds {
    match bounds {
        None => other,
        Some(b) => (b.0.min(other.0), b.1.min(other.1), b.2.max(other.2), b.3.max(other.3)),
    }
}

fn area(bounds: Bounds) -> i128 {
    i128::from(bounds.2 - bounds.0) * i128::from(bounds.3 - bounds.1)
}

/// The positive-area intersection of two boxes.
fn overlap(a: Bounds, b: Bounds) -> Option<Bounds> {
    let result = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3));
    (result.0 < result.2 && result.1 < result.3).then_some(result)
}

fn um2(area_nm2: i128) -> i64 {
    i64::try_from(area_nm2.div_euclid(NM2_PER_UM2)).unwrap_or(i64::MAX)
}

fn ppm(numerator: i128, denominator: i128) -> i64 {
    if denominator <= 0 { 0 } else { i64::try_from(numerator * PPM / denominator).unwrap_or(i64::MAX) }
}

/// References that are targets of a pin-relative rule: a relative rule whose
/// every target names a pad (decoupling bound to a pin). Their position is
/// owned by that rule, so they form no rows.
pub fn pin_relative_references(rules: &[RelativePlacementRule]) -> IndexSet<String> {
    rules
        .iter()
        .filter(|rule| !rule.targets.is_empty() && rule.targets.iter().all(|t| t.pad.is_some()))
        .flat_map(|rule| rule.targets.iter().map(|t| t.reference.clone()))
        .collect()
}

thread_local! {
    static ROW_STRUCTURE: Cell<bool> = const { Cell::new(true) };
}

/// Whether row structure takes part in placement decisions: the `fast_score`
/// row term and row snapping. Always true outside [`without_row_structure`].
pub fn row_structure_enabled() -> bool {
    ROW_STRUCTURE.with(Cell::get)
}

/// Run `f` on this thread with the `fast_score` row term at zero and row
/// snapping off, which is the planner as it was before plan step S1: the
/// test hook, and what [`PlacementAblation::rows`](crate::options::PlacementAblation)
/// sets. The structure metrics are unaffected.
#[doc(hidden)]
pub fn without_row_structure<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ROW_STRUCTURE.with(|enabled| enabled.set(self.0));
        }
    }
    let _restore = Restore(ROW_STRUCTURE.with(|enabled| enabled.replace(false)));
    f()
}

/// The members of each placement group that can form a row set: members that
/// are not targets of a pin-relative rule and share their footprint with at
/// least one other such member, in group order, bucketed by footprint; and the
/// same for each inferred repeat class (one footprint per class), in
/// reference order. Computed once per board (`Scene::row_candidates`); the row
/// sets of a placement are then found among these members only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowCandidates {
    /// One entry per `board.placement_groups` entry; empty when the group has none.
    groups: Vec<Vec<RowBucket>>,
    /// `(class index, bucket)` for each repeat class with two candidates.
    repeats: Vec<(usize, RowBucket)>,
    /// No bucket takes part in placement.
    empty: bool,
    /// Some reference is a candidate of more than one bucket that takes part
    /// in placement (nested modules, a group member in a repeat class), so
    /// the same set can be found twice.
    shared: bool,
    /// 0, 90, 180 and 270 degrees.
    right_angles: Vec<Decimal>,
}

/// One footprint's candidates in one group.
#[derive(Clone, Debug, PartialEq)]
struct RowBucket {
    footprint: String,
    /// `(index in the group's candidate order, reference)`, in group order.
    members: Vec<(usize, String)>,
    /// The neighbour reach at a rotation that is a multiple of 90 degrees.
    right_angle_reach: i64,
}

fn row_bucket(board: &PhysicalBoard, footprint: &str, members: Vec<(usize, String)>) -> RowBucket {
    let shape = &board.footprints[footprint];
    let (x0, y0, x1, y1) = if shape.courtyard.is_empty() {
        let (w, h) = ((shape.body_size.width_nm + 1).div_euclid(2), (shape.body_size.height_nm + 1).div_euclid(2));
        (-w, -h, w, h)
    } else {
        point_bounds(&shape.courtyard)
    };
    RowBucket {
        footprint: footprint.to_owned(),
        members,
        right_angle_reach: (x1 - x0).max(y1 - y0) * ROW_NEIGHBOUR_PITCHES,
    }
}

impl RowCandidates {
    pub fn new(board: &PhysicalBoard, repeats: &RepeatStructure) -> Self {
        let excluded = pin_relative_references(&board.relative_rules);
        let footprints: IndexMap<&str, &str> =
            board.placements.iter().map(|p| (p.reference.as_str(), p.footprint.as_str())).collect();
        let mut groups = Vec::new();
        for group in &board.placement_groups {
            let mut buckets: IndexMap<&str, Vec<&str>> = IndexMap::new();
            for reference in group.references.iter().filter(|r| !excluded.contains(*r)) {
                if let Some(footprint) = footprints.get(reference.as_str()) {
                    buckets.entry(footprint).or_default().push(reference);
                }
            }
            buckets.retain(|_, members| members.len() >= 2);
            let order: Vec<&str> = group
                .references
                .iter()
                .map(String::as_str)
                .filter(|r| buckets.values().any(|members| members.contains(r)))
                .collect();
            let rows = buckets
                .into_iter()
                .map(|(footprint, members)| {
                    let members = members
                        .into_iter()
                        .map(|r| (order.iter().position(|o| *o == r).expect("candidate"), r.to_owned()))
                        .collect();
                    row_bucket(board, footprint, members)
                })
                .collect();
            groups.push(rows);
        }
        // Repeat classes: one footprint each, members in reference order.
        // Decoupling-link capacitors are left out as well: identical
        // decouplers of different pins share a class by role, but each one's
        // pose belongs to its own pin (the decoupling-access pass), not to a
        // row.
        let decouplers: IndexSet<&str> =
            board.decoupling_links.iter().map(|link| link.capacitor.component.as_str()).collect();
        let mut repeat_buckets = Vec::new();
        for (class, members) in repeats.classes.iter().enumerate() {
            if !board.footprints.contains_key(&members.footprint) {
                continue;
            }
            let candidates: Vec<(usize, String)> = members
                .members
                .iter()
                .filter(|r| !excluded.contains(*r) && !decouplers.contains(r.as_str()))
                .filter(|r| footprints.get(r.as_str()) == Some(&members.footprint.as_str()))
                .enumerate()
                .map(|(index, r)| (index, r.clone()))
                .collect();
            if candidates.len() >= 2 {
                repeat_buckets.push((class, row_bucket(board, &members.footprint, candidates)));
            }
        }
        let placed_repeats: &[(usize, RowBucket)] = if REPEAT_ROWS_IN_PLACEMENT { &repeat_buckets } else { &[] };
        let empty = groups.iter().all(Vec::is_empty) && placed_repeats.is_empty();
        let mut seen: IndexSet<&str> = IndexSet::new();
        let shared = !groups
            .iter()
            .flatten()
            .chain(placed_repeats.iter().map(|(_, bucket)| bucket))
            .flat_map(|bucket| bucket.members.iter())
            .all(|(_, r)| seen.insert(r.as_str()));
        let right_angles = [0, 90, 180, 270].iter().map(|angle| Decimal::from_i64(*angle)).collect();
        RowCandidates { groups, repeats: repeat_buckets, empty, shared, right_angles }
    }

    /// No group and, when repeat rows take part in placement, no repeat class
    /// has two members that could form a row: the `fast_score` row term is
    /// zero and row snapping has nothing to do.
    pub fn is_empty(&self) -> bool {
        self.empty
    }

    fn group(&self, index: usize) -> &[RowBucket] {
        self.groups.get(index).map_or(&[], Vec::as_slice)
    }
}

/// A rotation reduced to `[0, 360)`, or to `[0, 180)` for a two-pad footprint.
///
/// Two-pad parts at 0 and 180 degrees count as the same orientation. The
/// physical board carries no polarity data yet, so a polarized two-pad part
/// (a diode, a tantalum capacitor) is treated as unpolarized here.
pub(crate) fn orientation_key(rotation: &Decimal, two_pad: bool) -> Decimal {
    let modulus = Decimal::from_i64(if two_pad { 180 } else { 360 });
    let mut value = rotation.rem(&modulus).unwrap_or_else(|_| rotation.clone());
    if value.is_negative() {
        value = value.add(&modulus).unwrap_or(value);
    }
    value.normalize().unwrap_or(value)
}

/// `structure_metrics`: the S0 measurements of `placements`.
pub fn structure_metrics(scene: &Scene, placements: &Poses) -> StructureMetrics {
    let mut seen_rows: IndexSet<Vec<String>> = IndexSet::new();
    let mut result = if scene.board.placement_groups.is_empty() {
        StructureMetrics::default()
    } else {
        group_structure(scene, placements, &mut seen_rows)
    };
    result.repeats = repeat_metrics(scene, placements, &seen_rows);
    result
}

/// The group part of [`structure_metrics`]; `seen_rows` receives the sorted
/// members of every group row set.
fn group_structure(scene: &Scene, placements: &Poses, seen_rows: &mut IndexSet<Vec<String>>) -> StructureMetrics {
    let board = scene.board;
    let mut boxes: IndexMap<&str, Bounds> = IndexMap::new();
    let mut areas_twice: IndexMap<&str, i128> = IndexMap::new();
    for (reference, pose) in placements {
        boxes.insert(reference.as_str(), point_bounds(&scene.polygon(pose)));
        areas_twice.insert(reference.as_str(), signed_area_twice(&scene.rotated_courtyard(pose)).abs());
    }
    let mut result = StructureMetrics::default();
    let (mut member_total, mut bounds_total) = (0i128, 0i128);
    for (index, group) in board.placement_groups.iter().enumerate() {
        let members: Vec<&str> =
            group.references.iter().map(String::as_str).filter(|r| placements.contains_key(*r)).collect();
        if members.len() < 2 {
            continue;
        }
        let bounds = members.iter().fold(None, |b, r| Some(union(b, boxes[r]))).expect("members");
        let member_twice: i128 = members.iter().map(|r| areas_twice[r]).sum();
        let bounds_area = area(bounds);
        member_total += member_twice;
        bounds_total += 2 * bounds_area;
        let (intruders, intrusion_area) = intruders(group, &members, placements, &boxes);
        let rows = group_row_sets(scene, index, placements);
        for row in &rows {
            let mut key = row.members.clone();
            key.sort();
            if seen_rows.insert(key) {
                result.row_set_count += 1;
                result.row_defect_nm += row.defect_nm;
                result.orientation_mix += row.orientation_mix;
            }
        }
        result.group_intrusion_count += intruders.len() as i64;
        result.group_intrusion_area_um2 += um2(intrusion_area);
        result.groups.push(GroupStructure {
            name: group.name.clone(),
            source: group.source.clone(),
            member_count: members.len() as i64,
            bounds_nm: bounds,
            member_area_um2: um2(member_twice.div_euclid(2)),
            bounds_area_um2: um2(bounds_area),
            fill_ppm: ppm(member_twice, 2 * bounds_area),
            intruders,
            intrusion_area_um2: um2(intrusion_area),
            rows,
        });
    }
    result.group_fill_ppm = ppm(member_total, bounds_total);
    result.replicas = replica_deviations(board.placement_groups.as_slice(), placements);
    result.replica_count = result.replicas.len() as i64;
    result.replica_deviation_nm = result.replicas.iter().map(|r| r.deviation_nm).sum();
    result
}

/// The courtyard box of the placed `members`, or `None` when none is placed.
fn placed_bounds<'r>(
    scene: &Scene,
    placements: &Poses,
    members: impl IntoIterator<Item = &'r String>,
) -> Option<Bounds> {
    members
        .into_iter()
        .filter_map(|r| placements.get(r))
        .fold(None, |b, pose| Some(union(b, point_bounds(&scene.polygon(pose)))))
}

/// The repeat part of [`structure_metrics`]: the board's repeat classes and
/// channels, their row sets (leaving out sets already in `group_rows`) and boxes.
fn repeat_metrics(scene: &Scene, placements: &Poses, group_rows: &IndexSet<Vec<String>>) -> RepeatMetrics {
    let repeats = scene.repeats();
    if repeats.is_empty() {
        return RepeatMetrics::default();
    }
    let mut classes: Vec<RepeatClassRows> = repeats
        .classes
        .iter()
        .map(|c| RepeatClassRows {
            footprint: c.footprint.clone(),
            value: c.value.clone(),
            members: c.members.clone(),
            rows: Vec::new(),
        })
        .collect();
    let mut result = RepeatMetrics::default();
    let mut seen: IndexSet<Vec<String>> = group_rows.clone();
    for (class, row) in repeat_row_sets(scene, placements) {
        let mut key = row.members.clone();
        key.sort();
        if !seen.insert(key) {
            continue;
        }
        result.row_set_count += 1;
        result.row_defect_nm += row.defect_nm;
        result.orientation_mix += row.orientation_mix;
        let bounds = placed_bounds(scene, placements, &row.members).expect("placed row");
        classes[class].rows.push(RepeatRow { set: row, bounds_nm: bounds });
    }
    result.class_count = classes.len() as i64;
    result.member_count = repeats.member_count() as i64;
    result.classes = classes;
    result.channels = repeats
        .channels
        .iter()
        .map(|c| ChannelBox {
            members: c.members.clone(),
            classes: c.classes.clone(),
            replica_set: c.replica_set,
            bounds_nm: placed_bounds(scene, placements, &c.members),
        })
        .collect();
    result.channel_count = result.channels.len() as i64;
    result.replica_sets = repeats.replica_sets.clone();
    result.replica_set_count = result.replica_sets.len() as i64;
    for (set, list) in repeats.replica_sets.iter().enumerate() {
        let prototype = &repeats.channels[list[0]].members;
        if !prototype.iter().all(|m| placements.contains_key(m)) {
            continue;
        }
        for channel in &list[1..] {
            let members = &repeats.channels[*channel].members;
            if !members.iter().all(|m| placements.contains_key(m)) {
                continue;
            }
            let pairs: Vec<_> =
                members.iter().zip(prototype).map(|(m, p)| (placements[m].position, placements[p].position)).collect();
            let (rotation, deviation) = best_rigid_fit(&pairs);
            result.replicas.push(ChannelDeviation {
                replica_set: set,
                channel: members[0].clone(),
                prototype: prototype[0].clone(),
                rotation_degrees: rotation,
                deviation_nm: deviation,
            });
        }
    }
    result.replica_count = result.replicas.len() as i64;
    result.replica_deviation_nm = result.replicas.iter().map(|r| r.deviation_nm).sum();
    result.hubs = repeats.hubs.clone();
    result.shared_net_count = repeats.shared_net_count as i64;
    result.rounds = repeats.rounds as i64;
    result
}

/// Per side, the non-members whose courtyard box overlaps the box of the
/// group's members on that side; sorted by reference.
fn intruders(
    group: &PlacementGroup,
    members: &[&str],
    placements: &Poses,
    boxes: &IndexMap<&str, Bounds>,
) -> (Vec<Intruder>, i128) {
    let mut found: Vec<Intruder> = Vec::new();
    let mut total = 0i128;
    for side in [BoardSide::Front, BoardSide::Back] {
        let Some(side_bounds) = members
            .iter()
            .filter(|r| placements[**r].side == side)
            .fold(None, |b: Option<Bounds>, r| Some(union(b, boxes[r])))
        else {
            continue;
        };
        for (reference, pose) in placements {
            if pose.side != side || group.references.iter().any(|m| m == reference) {
                continue;
            }
            let own = boxes[reference.as_str()];
            if let Some(shared) = overlap(side_bounds, own) {
                let shared = area(shared);
                total += shared;
                found.push(Intruder {
                    reference: reference.clone(),
                    side,
                    bounds_nm: own,
                    overlap_area_um2: um2(shared),
                });
            }
        }
    }
    found.sort_by(|a, b| a.reference.cmp(&b.reference));
    (found, total)
}

/// Visit each row set among a group's candidates: placed same-footprint,
/// same-side members linked by [`ROW_NEIGHBOUR_PITCHES`] (pitch: the larger
/// side of the first member's rotated courtyard box), as connected sets of at
/// least two, members in group order. `visit` also receives the sort key that
/// restores the metric's order: the group-order index of the first member of
/// the set's footprint and side, then of the set's first member.
fn for_each_row_set<'p>(
    scene: &Scene,
    candidates: &RowCandidates,
    buckets: &'p [RowBucket],
    placements: &'p Poses,
    mut visit: impl FnMut(&'p str, BoardSide, Vec<&'p str>, (usize, usize)),
) {
    for bucket in buckets {
        let placed: Vec<(usize, &str, &Placement)> = bucket
            .members
            .iter()
            .filter_map(|(index, r)| placements.get(r).map(|pose| (*index, r.as_str(), pose)))
            .collect();
        for side in [BoardSide::Front, BoardSide::Back] {
            let members: Vec<&(usize, &str, &Placement)> = placed.iter().filter(|m| m.2.side == side).collect();
            if members.len() < 2 {
                continue;
            }
            let first = members[0].2;
            let reach = if candidates.right_angles.contains(&first.rotation_degrees) {
                bucket.right_angle_reach
            } else {
                let (x0, y0, x1, y1) = point_bounds(&scene.rotated_courtyard(first));
                (x1 - x0).max(y1 - y0) * ROW_NEIGHBOUR_PITCHES
            };
            let positions: Vec<copper_physical::Point> = members.iter().map(|m| m.2.position).collect();
            let near = |a: usize, b: usize| {
                let (p, q) = (positions[a], positions[b]);
                (p.x_nm - q.x_nm).abs() <= reach && (p.y_nm - q.y_nm).abs() <= reach
            };
            let mut assigned = vec![false; members.len()];
            for start in 0..members.len() {
                if assigned[start] {
                    continue;
                }
                assigned[start] = true;
                let mut set = vec![start];
                let mut cursor = 0;
                while cursor < set.len() {
                    let current = set[cursor];
                    for (other, taken) in assigned.iter_mut().enumerate() {
                        if !*taken && near(current, other) {
                            *taken = true;
                            set.push(other);
                        }
                    }
                    cursor += 1;
                }
                if set.len() < 2 {
                    continue;
                }
                set.sort();
                let key = (members[0].0, members[set[0]].0);
                visit(&bucket.footprint, side, set.iter().map(|i| members[*i].1).collect(), key);
            }
        }
    }
}

/// The row axis (`"x"` when the origins spread at least as far along x as
/// along y) and the defect, the origin spread across that axis.
fn axis_and_defect(placements: &Poses, members: &[&str]) -> (&'static str, i64) {
    let bounds = members.iter().fold((i64::MAX, i64::MAX, i64::MIN, i64::MIN), |b, r| {
        let p = placements[*r].position;
        (b.0.min(p.x_nm), b.1.min(p.y_nm), b.2.max(p.x_nm), b.3.max(p.y_nm))
    });
    let (spread_x, spread_y) = (bounds.2 - bounds.0, bounds.3 - bounds.1);
    if spread_x >= spread_y { ("x", spread_y) } else { ("y", spread_x) }
}

fn row_set(scene: &Scene, footprint: &str, side: BoardSide, members: Vec<&str>, placements: &Poses) -> RowSet {
    let (axis, defect) = axis_and_defect(placements, &members);
    let two_pad = scene.board.footprints.get(footprint).is_some_and(|f| f.pads.len() == 2);
    let mut counts: Vec<(Decimal, i64)> = Vec::new();
    for reference in &members {
        let key = orientation_key(&placements[*reference].rotation_degrees, two_pad);
        match counts.iter_mut().find(|(rotation, _)| *rotation == key) {
            Some((_, count)) => *count += 1,
            None => counts.push((key, 1)),
        }
    }
    let (rotation, most) = counts
        .into_iter()
        .reduce(|best, item| if item.1 > best.1 || (item.1 == best.1 && item.0 < best.0) { item } else { best })
        .expect("set");
    RowSet {
        footprint: footprint.to_owned(),
        side,
        orientation_mix: members.len() as i64 - most,
        members: members.into_iter().map(str::to_owned).collect(),
        axis,
        defect_nm: defect,
        rotation_degrees: rotation,
    }
}

/// The row sets of one group, given its [`RowCandidates`] entry, in group
/// order of their footprint-and-side bucket, then of their first member.
fn group_row_sets(scene: &Scene, group: usize, placements: &Poses) -> Vec<RowSet> {
    let candidates = scene.row_candidates();
    let mut rows = Vec::new();
    for_each_row_set(scene, candidates, candidates.group(group), placements, |footprint, side, members, key| {
        rows.push((key, row_set(scene, footprint, side, members, placements)));
    });
    rows.sort_by_key(|(key, _)| *key);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// The row sets of every repeat class with its class index, in class order,
/// then in the order of their first member (members are in reference order).
/// Not de-duplicated against group row sets.
fn repeat_row_sets(scene: &Scene, placements: &Poses) -> Vec<(usize, RowSet)> {
    let candidates = scene.row_candidates();
    let mut result = Vec::new();
    for (class, bucket) in &candidates.repeats {
        let mut rows = Vec::new();
        let buckets = std::slice::from_ref(bucket);
        for_each_row_set(scene, candidates, buckets, placements, |footprint, side, members, key| {
            rows.push((key, row_set(scene, footprint, side, members, placements)));
        });
        rows.sort_by_key(|(key, _)| *key);
        result.extend(rows.into_iter().map(|(_, row)| (*class, row)));
    }
    result
}

/// Every distinct row set that takes part in placement, in board group order,
/// then (with [`REPEAT_ROWS_IN_PLACEMENT`]) in repeat class order: a set found
/// in a module and again, with the same members, in its parent module or in a
/// repeat class is listed once.
pub fn row_sets(scene: &Scene, placements: &Poses) -> Vec<RowSet> {
    let candidates = scene.row_candidates();
    let mut seen: IndexSet<Vec<String>> = IndexSet::new();
    let mut result = Vec::new();
    if candidates.is_empty() {
        return result;
    }
    let mut rows: Vec<RowSet> =
        (0..scene.board.placement_groups.len()).flat_map(|index| group_row_sets(scene, index, placements)).collect();
    if REPEAT_ROWS_IN_PLACEMENT {
        rows.extend(repeat_row_sets(scene, placements).into_iter().map(|(_, row)| row));
    }
    for row in rows {
        let mut key = row.members.clone();
        key.sort();
        if seen.insert(key) {
            result.push(row);
        }
    }
    result
}

/// The summed defect of the distinct row sets (`row_defect_nm` of
/// [`StructureMetrics`]): the `fast_score` row term. Zero, after a cached
/// emptiness check, on a board with no row candidates, and zero inside
/// [`without_row_structure`].
pub fn row_defect_nm<'s>(scene: &'s Scene, placements: &'s Poses) -> i64 {
    if !row_structure_enabled() {
        return 0;
    }
    let candidates = scene.row_candidates();
    if candidates.is_empty() {
        return 0;
    }
    let mut seen: Vec<Vec<&'s str>> = Vec::new();
    let mut total = 0;
    let mut visit = |set: Vec<&'s str>| {
        if candidates.shared {
            let mut key = set.clone();
            key.sort_unstable();
            if seen.contains(&key) {
                return;
            }
            seen.push(key);
        }
        total += axis_and_defect(placements, &set).1;
    };
    for index in 0..scene.board.placement_groups.len() {
        for_each_row_set(scene, candidates, candidates.group(index), placements, |_, _, set, _| visit(set));
    }
    if REPEAT_ROWS_IN_PLACEMENT {
        for (_, bucket) in &candidates.repeats {
            let buckets = std::slice::from_ref(bucket);
            for_each_row_set(scene, candidates, buckets, placements, |_, _, set, _| visit(set));
        }
    }
    total
}

/// Module instances of the same shape and how far each lies from the first.
///
/// The physical board names hierarchy groups `module:<instance path>` and
/// does not carry the module type, so instances are matched by shape: two
/// hierarchy groups are instances of the same module when their members,
/// with the instance path removed (`a/R1` and `b/R1` both become `R1`), are
/// the same set and each pair has the same footprint. A group with an
/// unplaced member is not compared. The first matching group in board order
/// is the prototype of the others.
fn replica_deviations(groups: &[PlacementGroup], placements: &Poses) -> Vec<ReplicaDeviation> {
    type Shape = Vec<(String, String)>;
    let mut classes: IndexMap<Shape, Vec<(&PlacementGroup, IndexMap<String, &str>)>> = IndexMap::new();
    for group in groups.iter().filter(|g| g.source == "hierarchy") {
        let Some(path) = group.name.strip_prefix("module:") else { continue };
        let prefix = format!("{path}/");
        let mut suffixes: IndexMap<String, &str> = IndexMap::new();
        let mut complete = group.references.len() >= 2;
        for reference in &group.references {
            match (reference.strip_prefix(&prefix), placements.get(reference)) {
                (Some(suffix), Some(_)) => {
                    suffixes.insert(suffix.to_owned(), reference.as_str());
                }
                _ => complete = false,
            }
        }
        if !complete {
            continue;
        }
        let mut shape: Shape =
            suffixes.iter().map(|(suffix, r)| (suffix.clone(), placements[*r].footprint.clone())).collect();
        shape.sort();
        classes.entry(shape).or_default().push((group, suffixes));
    }
    let mut result = Vec::new();
    for instances in classes.values().filter(|instances| instances.len() >= 2) {
        let (prototype, reference_members) = &instances[0];
        for (group, members) in &instances[1..] {
            let pairs: Vec<_> = members
                .iter()
                .map(|(suffix, r)| (placements[*r].position, placements[reference_members[suffix]].position))
                .collect();
            let (rotation, deviation) = best_rigid_fit(&pairs);
            result.push(ReplicaDeviation {
                group: group.name.clone(),
                prototype: prototype.name.clone(),
                member_count: pairs.len() as i64,
                rotation_degrees: rotation,
                deviation_nm: deviation,
            });
        }
    }
    result
}

/// The rotation (multiple of 90 degrees) and translation carrying the first
/// point of each pair onto the second with the least squared error, and that
/// error as an RMS distance. Exact in integers: for `n` pairs, with `S` the
/// sum of rotated instance points and `Q` the sum of prototype points, the
/// residual of pair `i` scaled by `n` is `n (R p_i - q_i) - (S - Q)`.
fn best_rigid_fit(pairs: &[(copper_physical::Point, copper_physical::Point)]) -> (i64, i64) {
    let n = pairs.len() as i128;
    let rotate = |x: i128, y: i128, quarter: i64| match quarter {
        0 => (x, y),
        1 => (-y, x),
        2 => (-x, -y),
        _ => (y, -x),
    };
    let mut best: Option<(i128, i64)> = None;
    for quarter in 0..4 {
        let rotated: Vec<(i128, i128)> =
            pairs.iter().map(|(p, _)| rotate(i128::from(p.x_nm), i128::from(p.y_nm), quarter)).collect();
        let sx: i128 =
            rotated.iter().map(|p| p.0).sum::<i128>() - pairs.iter().map(|(_, q)| i128::from(q.x_nm)).sum::<i128>();
        let sy: i128 =
            rotated.iter().map(|p| p.1).sum::<i128>() - pairs.iter().map(|(_, q)| i128::from(q.y_nm)).sum::<i128>();
        let error: i128 = rotated
            .iter()
            .zip(pairs)
            .map(|(p, (_, q))| {
                let dx = n * (p.0 - i128::from(q.x_nm)) - sx;
                let dy = n * (p.1 - i128::from(q.y_nm)) - sy;
                dx * dx + dy * dy
            })
            .sum();
        if best.is_none_or(|(e, _)| error < e) {
            best = Some((error, quarter));
        }
    }
    let (error, quarter) = best.expect("four rotations");
    let rms = if n == 0 { 0 } else { round_int((error as f64 / (n * n * n) as f64).sqrt()) };
    (quarter * 90, rms)
}
