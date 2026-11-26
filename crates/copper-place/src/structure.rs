//! Structure metrics (placement structure plan, step S0): how compactly each
//! placement group sits, which foreign courtyards intrude on it, whether
//! identical neighbours form rows and share a rotation, and how closely
//! repeated module instances match one another.
//!
//! These are measurements only. Nothing here feeds `quality_vector`,
//! `fast_score`, `dominates` or any placement decision; the planner's output
//! is the same with or without them. Areas are exact integer geometry
//! (`signed_area_twice` of the placed courtyards, axis-aligned bounding boxes
//! in nanometres); ratios are parts per million. The exact definitions are in
//! `docs/placement-internals.md`, "Structure metrics".

use indexmap::{IndexMap, IndexSet};

use copper_pcb::board::{PlacementGroup, RelativePlacementRule};
use copper_physical::BoardSide;
use copper_physical::mechanical::signed_area_twice;
use copper_physical::pyfloat::round_int;
use copper_units::Decimal;

use crate::scene::{Poses, Scene, point_bounds};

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

/// A rotation reduced to `[0, 360)`, or to `[0, 180)` for a two-pad footprint.
///
/// Two-pad parts at 0 and 180 degrees count as the same orientation. The
/// physical board carries no polarity data yet, so a polarized two-pad part
/// (a diode, a tantalum capacitor) is treated as unpolarized here.
fn orientation_key(rotation: &Decimal, two_pad: bool) -> Decimal {
    let modulus = Decimal::from_i64(if two_pad { 180 } else { 360 });
    let mut value = rotation.rem(&modulus).unwrap_or_else(|_| rotation.clone());
    if value.is_negative() {
        value = value.add(&modulus).unwrap_or(value);
    }
    value.normalize().unwrap_or(value)
}

/// `structure_metrics`: the S0 measurements of `placements`.
pub fn structure_metrics(scene: &Scene, placements: &Poses) -> StructureMetrics {
    let board = scene.board;
    if board.placement_groups.is_empty() {
        return StructureMetrics::default();
    }
    let mut boxes: IndexMap<&str, Bounds> = IndexMap::new();
    let mut areas_twice: IndexMap<&str, i128> = IndexMap::new();
    for (reference, pose) in placements {
        boxes.insert(reference.as_str(), point_bounds(&scene.polygon(pose)));
        areas_twice.insert(reference.as_str(), signed_area_twice(&scene.rotated_courtyard(pose)).abs());
    }
    let excluded = pin_relative_references(&board.relative_rules);
    let mut result = StructureMetrics::default();
    let (mut member_total, mut bounds_total) = (0i128, 0i128);
    let mut seen_rows: IndexSet<Vec<String>> = IndexSet::new();
    for group in &board.placement_groups {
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
        let rows = row_sets(scene, &members, placements, &excluded);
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

/// Same-footprint, same-side members linked by [`ROW_NEIGHBOUR_PITCHES`],
/// as connected sets of at least two, in group member order.
fn row_sets(scene: &Scene, members: &[&str], placements: &Poses, excluded: &IndexSet<String>) -> Vec<RowSet> {
    let mut buckets: IndexMap<(&str, BoardSide), Vec<&str>> = IndexMap::new();
    for reference in members.iter().filter(|r| !excluded.contains(**r)) {
        let pose = &placements[*reference];
        buckets.entry((pose.footprint.as_str(), pose.side)).or_default().push(reference);
    }
    let mut rows = Vec::new();
    for ((footprint, side), references) in buckets {
        if references.len() < 2 {
            continue;
        }
        let (x0, y0, x1, y1) = point_bounds(&scene.rotated_courtyard(&placements[references[0]]));
        let reach = (x1 - x0).max(y1 - y0) * ROW_NEIGHBOUR_PITCHES;
        let position = |index: usize| placements[references[index]].position;
        let near = |a: usize, b: usize| {
            let (p, q) = (position(a), position(b));
            (p.x_nm - q.x_nm).abs() <= reach && (p.y_nm - q.y_nm).abs() <= reach
        };
        let mut assigned = vec![false; references.len()];
        for start in 0..references.len() {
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
            let xs: Vec<i64> = set.iter().map(|i| position(*i).x_nm).collect();
            let ys: Vec<i64> = set.iter().map(|i| position(*i).y_nm).collect();
            let spread = |values: &[i64]| values.iter().max().expect("set") - values.iter().min().expect("set");
            let (spread_x, spread_y) = (spread(&xs), spread(&ys));
            let (axis, defect) = if spread_x >= spread_y { ("x", spread_y) } else { ("y", spread_x) };
            let two_pad = scene.board.footprints.get(footprint).is_some_and(|f| f.pads.len() == 2);
            let mut counts: Vec<(Decimal, i64)> = Vec::new();
            for index in &set {
                let key = orientation_key(&placements[references[*index]].rotation_degrees, two_pad);
                match counts.iter_mut().find(|(rotation, _)| *rotation == key) {
                    Some((_, count)) => *count += 1,
                    None => counts.push((key, 1)),
                }
            }
            let (rotation, most) = counts
                .into_iter()
                .reduce(|best, item| if item.1 > best.1 || (item.1 == best.1 && item.0 < best.0) { item } else { best })
                .expect("set");
            rows.push(RowSet {
                footprint: footprint.to_owned(),
                side,
                members: set.iter().map(|i| references[*i].to_owned()).collect(),
                axis,
                defect_nm: defect,
                rotation_degrees: rotation,
                orientation_mix: set.len() as i64 - most,
            });
        }
    }
    rows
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
