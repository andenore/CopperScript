//! Row snapping (placement structure plan, step S1): a bounded,
//! transactional pass that lines up identical neighbours of one placement
//! group into an aligned, equal-pitch row with one orientation.
//!
//! The candidate sets are the row sets of [`crate::structure`] (the same
//! definition the `row_defect_nm` metric and the `fast_score` row term use),
//! minus the members this pass may not move. A set is snapped along its row
//! axis and, if that trial is rejected, along the other axis; a rejected set
//! is left exactly as it was. The exact rule, budget and acceptance are in
//! `docs/placement-internals.md`, "Row snapping".

use indexmap::IndexSet;

use copper_pcb::Result;
use copper_pcb::board::Placement;
use copper_physical::Point;
use copper_units::Decimal;

use crate::escape::EscapeSpacingModel;
use crate::metrics::{coarse_route, fast_score};
use crate::options::PlannerOptions;
use crate::scene::{Poses, Scene, point_bounds, posed, without};
use crate::structure::{ROW_NEIGHBOUR_PITCHES, orientation_key, row_defect_nm, row_sets, row_structure_enabled};

/// At most this many row sets are tried per seed, in board group order.
pub const ROW_SNAP_MAX_SETS: usize = 32;

/// Each set is tried on at most this many axes (its row axis, then the other).
pub const ROW_SNAP_AXES: usize = 2;

/// A row axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

impl Axis {
    fn other(self) -> Axis {
        if self == Axis::X { Axis::Y } else { Axis::X }
    }
}

/// The poses after row snapping and the number of sets snapped.
pub struct RowSnap {
    pub placements: Poses,
    pub snapped_sets: i64,
    /// Snap trials evaluated (at most `ROW_SNAP_MAX_SETS * ROW_SNAP_AXES`).
    pub trials: i64,
}

/// `round(value / step) * step` for `value = numerator / denominator`, halves up.
fn round_to_grid(numerator: i128, denominator: i128, step: i64) -> i64 {
    let step = i128::from(step);
    let rounded = (2 * numerator + denominator * step).div_euclid(2 * denominator * step) * step;
    i64::try_from(rounded).expect("an on-board coordinate")
}

fn ceil_to_grid(value: i64, step: i64) -> i64 {
    (value + step - 1).div_euclid(step) * step
}

fn along(point: Point, axis: Axis) -> i64 {
    if axis == Axis::X { point.x_nm } else { point.y_nm }
}

fn across(point: Point, axis: Axis) -> i64 {
    if axis == Axis::X { point.y_nm } else { point.x_nm }
}

fn point_on(axis: Axis, along: i64, across: i64) -> Point {
    if axis == Axis::X { Point::new(along, across) } else { Point::new(across, along) }
}

/// Components this pass never moves: source- and session-fixed parts (the
/// phase options also lock rigid-cluster members), every rigid-cluster and
/// hard-macro member, and decoupling capacitors, whose pose belongs to the
/// decoupling-access pass that runs next.
fn immovable(scene: &Scene, placements: &Poses, options: &PlannerOptions) -> IndexSet<String> {
    let board = scene.board;
    let mut result: IndexSet<String> =
        scene.fixed_placements(placements, &options.fixed_references).into_keys().collect();
    result.extend(board.rigid_clusters.iter().flat_map(|c| c.members.iter().map(|m| m.reference.clone())));
    for hard in &board.hard_macros {
        if let Some(cluster) = board.rigid_clusters.iter().find(|c| c.name == hard.cluster) {
            result.extend(cluster.members.iter().map(|m| m.reference.clone()));
        }
    }
    result.extend(board.decoupling_links.iter().map(|link| link.capacitor.component.clone()));
    result
}

/// One rotation for the whole set: the first orientation (current majority
/// first, then the remaining allowed orientations, smaller first) that every
/// member allows. A member already at an equivalent rotation keeps its own
/// (0 and 180 degrees for a two-pad footprint). `None` when no orientation
/// is allowed by every member.
fn row_rotations(scene: &Scene, poses: &[&Placement], two_pad: bool) -> Option<Vec<Decimal>> {
    let mut counts: Vec<(Decimal, i64)> = Vec::new();
    for pose in poses {
        let key = orientation_key(&pose.rotation_degrees, two_pad);
        match counts.iter_mut().find(|(rotation, _)| *rotation == key) {
            Some((_, count)) => *count += 1,
            None => counts.push((key, 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut keys: Vec<Decimal> = counts.into_iter().map(|(key, _)| key).collect();
    let mut others: Vec<Decimal> = scene
        .allowed_orientations(&poses[0].reference)
        .iter()
        .map(|rotation| orientation_key(rotation, two_pad))
        .filter(|key| !keys.contains(key))
        .collect();
    others.sort();
    others.dedup();
    keys.extend(others);
    'keys: for key in keys {
        let mut rotations = Vec::with_capacity(poses.len());
        for pose in poses {
            if orientation_key(&pose.rotation_degrees, two_pad) == key {
                rotations.push(pose.rotation_degrees.clone());
                continue;
            }
            let mut allowed: Vec<Decimal> = scene
                .allowed_orientations(&pose.reference)
                .into_iter()
                .filter(|rotation| orientation_key(rotation, two_pad) == key)
                .collect();
            allowed.sort();
            match allowed.into_iter().next() {
                Some(rotation) => rotations.push(rotation),
                None => continue 'keys,
            }
        }
        return Some(rotations);
    }
    None
}

/// The snapped poses of `members` along `axis`, or `None` when the set
/// cannot form a row there (no common rotation, a pitch beyond the row
/// neighbour reach) or is already exactly that row.
fn snapped_row(
    scene: &Scene,
    placements: &Poses,
    members: &[&str],
    axis: Axis,
    options: &PlannerOptions,
) -> Result<Option<Vec<Placement>>> {
    let grid = options.grid_step_nm;
    let current: Vec<&Placement> = members.iter().map(|r| &placements[*r]).collect();
    let two_pad = scene.board.footprints.get(&current[0].footprint).is_some_and(|f| f.pads.len() == 2);
    let Some(rotations) = row_rotations(scene, &current, two_pad) else { return Ok(None) };
    let rotated: Vec<Placement> =
        current.iter().zip(&rotations).map(|(pose, rotation)| posed(pose, pose.position, rotation)).collect();
    // Members keep their order along the axis (group order on a tie).
    let mut order: Vec<usize> = (0..rotated.len()).collect();
    order.sort_by_key(|i| (along(rotated[*i].position, axis), *i));
    let mut crosses: Vec<i64> = rotated.iter().map(|p| across(p.position, axis)).collect();
    crosses.sort();
    let n = crosses.len();
    let median_twice = i128::from(crosses[(n - 1) / 2]) + i128::from(crosses[n / 2]);
    let row = round_to_grid(median_twice, 2, grid);
    let mut pitch = 0;
    for pair in order.windows(2) {
        let (left, right) = (&rotated[pair[0]], &rotated[pair[1]]);
        let (l, r) = (point_bounds(&scene.rotated_courtyard(left)), point_bounds(&scene.rotated_courtyard(right)));
        let (left_max, right_min) = if axis == Axis::X { (l.2, r.0) } else { (l.3, r.1) };
        let gap = scene.courtyard_gap(&left.reference, &right.reference, options.component_clearance_nm)?;
        pitch = pitch.max(left_max - right_min + gap);
    }
    let pitch = ceil_to_grid(pitch, grid);
    let (x0, y0, x1, y1) = point_bounds(&scene.rotated_courtyard(&rotated[0]));
    if pitch > (x1 - x0).max(y1 - y0) * ROW_NEIGHBOUR_PITCHES {
        // The snapped members would no longer be row neighbours.
        return Ok(None);
    }
    // Keep the centroid along the axis: start = mean - (n - 1) * pitch / 2.
    let count = n as i128;
    let sum: i128 = rotated.iter().map(|p| i128::from(along(p.position, axis))).sum();
    let start = round_to_grid(2 * sum - count * (count - 1) * i128::from(pitch), 2 * count, grid);
    let mut result: Vec<Placement> = rotated.clone();
    for (slot, index) in order.iter().enumerate() {
        let position = point_on(axis, start + slot as i64 * pitch, row);
        result[*index] = posed(&rotated[*index], position, &rotated[*index].rotation_degrees);
    }
    if result.iter().zip(&current).all(|(new, old)| new == *old) {
        return Ok(None);
    }
    Ok(Some(result))
}

/// The acceptance rule: the snap removes row defect or unifies a mixed
/// orientation; every moved pose is legal against all others; each
/// `fast_score` entry (constraint penalty, escape deficit, local connection
/// length, and wirelength plus row defect) is no worse; coarse congestion
/// overflow is no worse; and the complete placement is still legal.
fn accepted(
    scene: &Scene,
    placements: &Poses,
    trial: &Poses,
    moved: &[&str],
    options: &PlannerOptions,
    spacing: &EscapeSpacingModel,
) -> Result<bool> {
    let two_pad = scene.board.footprints.get(&placements[moved[0]].footprint).is_some_and(|f| f.pads.len() == 2);
    let first = orientation_key(&placements[moved[0]].rotation_degrees, two_pad);
    let mixed = moved.iter().any(|r| orientation_key(&placements[*r].rotation_degrees, two_pad) != first);
    if !mixed && row_defect_nm(scene, trial) >= row_defect_nm(scene, placements) {
        return Ok(false);
    }
    for reference in moved {
        if !scene.legal(&trial[*reference], &without(trial, reference))? {
            return Ok(false);
        }
    }
    let weight = options.power_domain_weight;
    let old = fast_score(scene, placements, spacing, weight)?;
    let new = fast_score(scene, trial, spacing, weight)?;
    if new.iter().zip(&old).any(|(after, before)| after > before) {
        return Ok(false);
    }
    if coarse_route(scene, trial, options)?.overflow > coarse_route(scene, placements, options)?.overflow {
        return Ok(false);
    }
    scene.checker.placement_solution_is_legal(trial)
}

/// `snap_rows`: snap each candidate row set (at most [`ROW_SNAP_MAX_SETS`],
/// [`ROW_SNAP_AXES`] trials each) where the acceptance rule holds.
pub fn snap_rows(
    scene: &Scene,
    source: &Poses,
    options: &PlannerOptions,
    spacing: &EscapeSpacingModel,
) -> Result<RowSnap> {
    let mut placements = source.clone();
    let (mut snapped_sets, mut trials) = (0, 0);
    if !row_structure_enabled() || scene.row_candidates().is_empty() {
        return Ok(RowSnap { placements, snapped_sets, trials });
    }
    let locked = immovable(scene, &placements, options);
    let mut sets: Vec<(Vec<String>, Axis)> = Vec::new();
    for set in row_sets(scene, &placements) {
        // An aligned set with one orientation is already a row.
        if set.defect_nm == 0 && set.orientation_mix == 0 {
            continue;
        }
        let members: Vec<String> = set.members.iter().filter(|r| !locked.contains(*r)).cloned().collect();
        if members.len() < 2 || sets.iter().any(|(other, _)| *other == members) {
            continue;
        }
        sets.push((members, if set.axis == "x" { Axis::X } else { Axis::Y }));
        if sets.len() == ROW_SNAP_MAX_SETS {
            break;
        }
    }
    if sets.is_empty() {
        return Ok(RowSnap { placements, snapped_sets, trials });
    }
    scene.progress("row_snapping");
    for (members, axis) in &sets {
        let members: Vec<&str> = members.iter().map(String::as_str).collect();
        scene.progress(&format!("row_snap:{}", members[0]));
        for axis in [*axis, axis.other()].into_iter().take(ROW_SNAP_AXES) {
            let Some(poses) = snapped_row(scene, &placements, &members, axis, options)? else { continue };
            trials += 1;
            let mut trial = placements.clone();
            for pose in poses {
                let reference = pose.reference.clone();
                trial[&reference] = pose;
            }
            if accepted(scene, &placements, &trial, &members, options, spacing)? {
                placements = trial;
                snapped_sets += 1;
                break;
            }
        }
    }
    Ok(RowSnap { placements, snapped_sets, trials })
}
