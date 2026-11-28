//! Deterministic seeds and the bounded analytical pass (`_initial_seed`,
//! `_satellite_anchors`, `_spiral_offset`, `_seed_transform`,
//! `_analytical_place`, `_project_coordinate`, `_choose_orientations`).
//!
//! The analytical pass uses floats exactly as the Python code does: the same
//! operations, in the same accumulation order.

use indexmap::{IndexMap, IndexSet};

use copper_pcb::Result;
use copper_pcb::board::PlacementGroup;
use copper_physical::Point;
use copper_physical::pyfloat::{round_int, sum};

use crate::density::{Coordinates, Spreader};
use crate::escape::EscapeSpacingModel;
use crate::metrics::fast_score;
use crate::options::PlannerOptions;
use crate::power::power_domain_gradient;
use crate::scene::{Poses, Scene, moved, point_bounds};

/// Python's `max(a, b)` for floats: `a` unless `b` is larger.
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's `min(a, b)` for floats: `a` unless `b` is smaller.
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Python's `int / int`: the correctly rounded quotient.
pub fn true_div(numerator: i128, denominator: i128) -> f64 {
    const EXACT: i128 = 1 << 53;
    if numerator.abs() < EXACT && denominator.abs() < EXACT {
        numerator as f64 / denominator as f64
    } else {
        copper_physical::pyfloat::big_ratio_to_f64(&numerator.into(), &denominator.into())
    }
}

/// `_spiral_offset`: square-spiral lattice offsets around the origin.
pub fn spiral_offset(index: i64) -> (i64, i64) {
    if index == 0 {
        return (0, 0);
    }
    let mut layer = 1;
    while (2 * layer + 1) * (2 * layer + 1) <= index {
        layer += 1;
    }
    let side = 2 * layer;
    let offset = index - (2 * layer - 1) * (2 * layer - 1);
    let (segment, position) = (offset.div_euclid(side), offset.rem_euclid(side));
    match segment {
        0 => (layer, -layer + position),
        1 => (layer - position, layer),
        2 => (-layer, layer - position),
        _ => (-layer + position, -layer),
    }
}

fn seed_transform(point: Point, bounds: (i64, i64, i64, i64), seed: i64, index: i64) -> Point {
    let (min_x, min_y, max_x, max_y) = bounds;
    let point = match seed.rem_euclid(4) {
        1 => Point::new(max_x - (point.x_nm - min_x), point.y_nm),
        2 => Point::new(point.x_nm, max_y - (point.y_nm - min_y)),
        3 => Point::new(
            min_x
                + (i128::from(point.y_nm - min_y) * i128::from(max_x - min_x))
                    .div_euclid(i128::from(1.max(max_y - min_y))) as i64,
            min_y
                + (i128::from(point.x_nm - min_x) * i128::from(max_y - min_y))
                    .div_euclid(i128::from(1.max(max_x - min_x))) as i64,
        ),
        _ => point,
    };
    let jitter = ((index * 17 + seed * 31).rem_euclid(5) - 2) * 500_000;
    Point::new(point.x_nm + jitter, point.y_nm - jitter)
}

/// `_satellite_anchors`: seed ungrouped movable parts at the mean of their connected pads.
fn satellite_anchors(scene: &Scene, fixed: &Poses, movable: &[String]) -> Result<IndexMap<String, Point>> {
    let board = scene.board;
    let mut excluded: IndexSet<&str> = scene.plane_nets.iter().map(String::as_str).collect();
    excluded.extend(board.power_domains.iter().map(|d| d.net.as_str()));
    excluded.extend(board.decoupling_links.iter().map(|l| l.return_net.as_str()));
    let movable: Vec<&String> = movable.iter().filter(|r| !fixed.contains_key(*r)).collect();
    let mut located: IndexMap<String, Point> = fixed.iter().map(|(r, p)| (r.clone(), p.position)).collect();
    let mut nets_of: IndexMap<&str, Vec<&copper_pcb::board::PhysicalNet>> = IndexMap::new();
    for net in &board.nets {
        if excluded.contains(net.name.as_str()) || net.pads.len() > 12 {
            continue;
        }
        for pad in &net.pads {
            nets_of.entry(pad.component.as_str()).or_default().push(net);
        }
    }
    let mut anchors: IndexMap<String, Point> = IndexMap::new();
    for _ in 0..2 {
        for reference in &movable {
            let mut points: Vec<Point> = Vec::new();
            for net in nets_of.get(reference.as_str()).map(Vec::as_slice).unwrap_or(&[]) {
                for pad in &net.pads {
                    if pad.component == **reference || !located.contains_key(&pad.component) {
                        continue;
                    }
                    if let Some(pose) = fixed.get(&pad.component) {
                        points.push(scene.pad_position(pose, &pad.pad)?);
                    } else {
                        points.push(located[&pad.component]);
                    }
                }
            }
            if points.is_empty()
                && let Some(point) = zone_anchor(scene, reference)
            {
                points.push(point);
            }
            if !points.is_empty() {
                let count = points.len() as i128;
                let x: i128 = points.iter().map(|p| i128::from(p.x_nm)).sum();
                let y: i128 = points.iter().map(|p| i128::from(p.y_nm)).sum();
                anchors.insert(
                    (*reference).clone(),
                    Point::new(round_int(true_div(x, count)), round_int(true_div(y, count))),
                );
            }
        }
        for (reference, point) in &anchors {
            located.insert(reference.clone(), *point);
        }
    }
    Ok(anchors)
}

/// A seed point for a part whose only nets are regional plane nets (a fuse
/// between a supply pour and a bank pour): alternating projections onto its
/// pads' zones, from the mean of those zones' bounding-box centres, so the
/// point converges onto their common boundary when they touch. Pad offsets
/// are ignored (the rotation is not chosen yet). `None` without regional pads.
fn zone_anchor(scene: &Scene, reference: &str) -> Option<Point> {
    let targets = scene.zone_targets();
    let pads = targets.pads.get(reference)?;
    let mut nets: Vec<&str> = pads.iter().map(|(_, net)| net.as_str()).collect();
    nets.dedup();
    let centres: Vec<(f64, f64)> = nets
        .iter()
        .flat_map(|net| targets.nets[*net].iter())
        .map(|area| {
            let (x0, y0, x1, y1) = area.bounds();
            ((x0 as f64 + x1 as f64) / 2.0, (y0 as f64 + y1 as f64) / 2.0)
        })
        .collect();
    let count = centres.len() as f64;
    let mut point = (sum(centres.iter().map(|c| c.0)) / count, sum(centres.iter().map(|c| c.1)) / count);
    for _ in 0..ZONE_ANCHOR_ROUNDS {
        let at = Point::new(round_int(point.0), round_int(point.1));
        let steps: Vec<(f64, f64)> = nets
            .iter()
            .map(|net| match targets.nearest(net, at) {
                Some((_, nearest)) => (nearest.x_nm as f64 - point.0, nearest.y_nm as f64 - point.1),
                None => (0.0, 0.0),
            })
            .collect();
        let steps_count = steps.len() as f64;
        point.0 += sum(steps.iter().map(|s| s.0)) / steps_count;
        point.1 += sum(steps.iter().map(|s| s.1)) / steps_count;
    }
    Some(Point::new(round_int(point.0), round_int(point.1)))
}

/// Alternating-projection rounds of [`zone_anchor`].
const ZONE_ANCHOR_ROUNDS: usize = 16;

/// `_initial_seed`: fixed poses, group spirals, satellite anchors and transformed prototype positions.
pub fn initial_seed(scene: &Scene, source: &Poses, options: &PlannerOptions, seed: i64) -> Result<Poses> {
    let board = scene.board;
    let bounds = point_bounds(&board.outline.vertices);
    let fixed = scene.fixed_placements(source, &options.fixed_references);
    let mut result = fixed.clone();
    let mut sorted_groups: Vec<&PlacementGroup> = board.placement_groups.iter().collect();
    sorted_groups.sort_by(|a, b| (-a.priority, &a.name).cmp(&(-b.priority, &b.name)));
    let mut primary: IndexMap<&str, &PlacementGroup> = IndexMap::new();
    for group in &sorted_groups {
        for reference in &group.references {
            primary.entry(reference.as_str()).or_insert(group);
        }
    }
    let mut by_name: IndexMap<&str, &PlacementGroup> = IndexMap::new();
    for group in primary.values() {
        by_name.insert(group.name.as_str(), group);
    }
    let mut groups: Vec<&PlacementGroup> = by_name.into_values().collect();
    groups.sort_by(|a, b| (-a.priority, &a.name).cmp(&(-b.priority, &b.name)));
    let center = ((bounds.0 + bounds.2).div_euclid(2), (bounds.1 + bounds.3).div_euclid(2));
    let group_step = (options.congestion_bin_nm * 2).max(10_000_000);
    // Groups with anchors start at their anchors, kept on the board and
    // apart from each other; the rest on the spiral around the outline's
    // bounding-box centre (`group_seed`).
    let anchored = crate::group_seed::group_centres(scene, &groups, &primary, &fixed, source)?;
    let mut centers: IndexMap<&str, Point> = IndexMap::new();
    for (index, group) in groups.iter().enumerate() {
        let point = anchored[index].unwrap_or_else(|| {
            let (dx, dy) = spiral_offset(index as i64 + seed);
            Point::new(center.0 + dx * group_step, center.1 + dy * group_step)
        });
        centers.insert(group.name.as_str(), point);
    }
    let mut movable: Vec<String> = source.keys().filter(|r| !fixed.contains_key(*r)).cloned().collect();
    movable.sort_by(|a, b| {
        let key = |r: &String| {
            (-primary.get(r.as_str()).map_or(0, |g| g.priority), -scene.footprint_area(&source[r]), r.clone())
        };
        key(a).cmp(&key(b))
    });
    let anchors = if options.satellite_seeding { satellite_anchors(scene, &fixed, &movable)? } else { IndexMap::new() };
    let mut members_seen: IndexMap<&str, i64> = IndexMap::new();
    for (index, reference) in movable.iter().enumerate() {
        let original = &source[reference];
        let point = match primary.get(reference.as_str()) {
            Some(group) => {
                let member = members_seen.get(group.name.as_str()).copied().unwrap_or(0);
                members_seen.insert(group.name.as_str(), member + 1);
                let (dx, dy) = spiral_offset(member + seed);
                let target = centers[group.name.as_str()];
                Point::new(target.x_nm + dx * options.grid_step_nm * 2, target.y_nm + dy * options.grid_step_nm * 2)
            }
            None => match anchors.get(reference) {
                Some(anchor) => {
                    let (dx, dy) = spiral_offset(index as i64 + seed);
                    Point::new(anchor.x_nm + dx * options.grid_step_nm, anchor.y_nm + dy * options.grid_step_nm)
                }
                None => seed_transform(original.position, bounds, seed, index as i64),
            },
        };
        let orientations = scene.allowed_orientations(reference);
        let rotation = &orientations[(seed as usize + index) % orientations.len()];
        let mut pose = moved(original, point);
        pose.rotation_degrees = rotation.clone();
        result.insert(reference.clone(), pose);
    }
    Ok(result)
}

/// `_smooth_span_gradient`: the log-sum-exp span gradient.
fn smooth_span_gradient(values: &[f64], gamma: f64) -> Vec<f64> {
    let maximum = values.iter().copied().reduce(py_max).expect("values");
    let minimum = values.iter().copied().reduce(py_min).expect("values");
    let positive: Vec<f64> = values.iter().map(|v| ((v - maximum) / gamma).exp()).collect();
    let negative: Vec<f64> = values.iter().map(|v| ((minimum - v) / gamma).exp()).collect();
    let (sum_positive, sum_negative) = (sum(positive.iter().copied()), sum(negative.iter().copied()));
    positive.iter().zip(&negative).map(|(p, n)| p / sum_positive - n / sum_negative).collect()
}

/// `_project_coordinate`: clamp a footprint origin to its signed courtyard domain.
fn project_coordinate(
    scene: &Scene,
    pose: &copper_pcb::board::Placement,
    coordinate: &mut [f64; 2],
    options: &PlannerOptions,
) {
    let mm = |value: i64| value as f64 / 1_000_000.0;
    let (min_x, min_y, max_x, max_y) = scene.anchor_bounds(pose, options.edge_clearance_nm);
    coordinate[0] = py_min(mm(max_x), py_max(mm(min_x), coordinate[0]));
    coordinate[1] = py_min(mm(max_y), py_max(mm(min_y), coordinate[1]));
}

/// The largest factor by which a net over its length budget outweighs an
/// ordinary net in the analytical pass.
const BUDGET_PULL_LIMIT: f64 = 4.0;

/// Density rounds of the analytical pass, momentum steps per round, and the
/// spring stiffness to the spread targets in the last round (per millimetre
/// of distance, in the units of the wirelength gradient; round `k` of `n`
/// uses `k / n` of it).
const SPREAD_ROUNDS: usize = 10;
const SPREAD_ITERATIONS: usize = 5;
const SPREAD_STIFFNESS: f64 = 4.0;

/// `_analytical_place`: momentum descent on wirelength, overlap, domain, escape and group forces.
pub fn analytical_place(
    scene: &Scene,
    source: &Poses,
    options: &PlannerOptions,
    spacing: &EscapeSpacingModel,
) -> Result<Poses> {
    if source.is_empty() || options.analytical_iterations == 0 {
        return Ok(source.clone());
    }
    let board = scene.board;
    let fixed: IndexSet<String> = scene.fixed_placements(source, &options.fixed_references).into_keys().collect();
    let mut coordinates: IndexMap<String, [f64; 2]> = source
        .iter()
        .map(|(r, p)| (r.clone(), [p.position.x_nm as f64 / 1_000_000.0, p.position.y_nm as f64 / 1_000_000.0]))
        .collect();
    let mut velocity: IndexMap<String, [f64; 2]> = source.keys().map(|r| (r.clone(), [0.0, 0.0])).collect();
    let gamma = py_max(1.0, options.congestion_bin_nm as f64 / 1_000_000.0);
    let mut references: Vec<&String> = source.keys().collect();
    references.sort();
    let extents: IndexMap<&str, (f64, f64)> =
        references.iter().map(|r| (r.as_str(), scene.half_extents_mm(&source[*r]))).collect();
    let mut gaps: IndexMap<(usize, usize), f64> = IndexMap::new();
    for (index, left) in references.iter().enumerate() {
        for (offset, right) in references[index + 1..].iter().enumerate() {
            if source[*left].side == source[*right].side {
                let gap = scene.courtyard_gap(left, right, options.component_clearance_nm)?;
                gaps.insert((index, index + 1 + offset), gap as f64 / 1_000_000.0);
            }
        }
    }
    let zone_targets = scene.zone_targets();
    let widths = scene.net_widths();
    let budgets: IndexMap<usize, f64> = scene
        .length_budgets()
        .nets
        .iter()
        .map(|(net, maximum)| (*net, crate::length_budget::planning_budget(*maximum) as f64 / 1_000_000.0))
        .collect();
    let mut offsets: IndexMap<(String, String), (f64, f64)> = IndexMap::new();
    for net in &board.nets {
        for pad in net.pads.iter().filter(|p| source.contains_key(&p.component)) {
            let offset = scene.pad_offset_mm(&source[&pad.component], &pad.pad);
            offsets.insert((pad.component.clone(), pad.pad.clone()), offset);
        }
    }
    // One momentum step; `anchor` adds springs of the given stiffness to
    // spread targets (the density rounds below).
    let iterate = |coordinates: &mut Coordinates,
                   velocity: &mut Coordinates,
                   anchor: Option<(&Coordinates, f64)>|
     -> Result<()> {
        let mut gradient: IndexMap<String, [f64; 2]> = source.keys().map(|r| (r.clone(), [0.0, 0.0])).collect();
        for (net_index, net) in board.nets.iter().enumerate() {
            let pads: Vec<&copper_pcb::board::PadReference> =
                net.pads.iter().filter(|p| source.contains_key(&p.component)).collect();
            if pads.len() < 2 {
                continue;
            }
            let mut xs = Vec::with_capacity(pads.len());
            let mut ys = Vec::with_capacity(pads.len());
            for pad in &pads {
                let offset = offsets[&(pad.component.clone(), pad.pad.clone())];
                let coordinate = coordinates[&pad.component];
                xs.push(coordinate[0] + offset.0);
                ys.push(coordinate[1] + offset.1);
            }
            let (gx, gy) = (smooth_span_gradient(&xs, gamma), smooth_span_gradient(&ys, gamma));
            // A net declared wider than the default track pulls by its width
            // factor (`net_width`); plane nets by a quarter.
            let mut weight = if scene.plane_nets.contains(&net.name) { 0.25 } else { widths.factor(net_index) };
            // A net over its routed-length budget pulls harder, in proportion
            // to its half-perimeter over the budget (at most four times).
            if let Some(maximum) = budgets.get(&net_index) {
                let span = (xs.iter().copied().reduce(py_max).expect("pads")
                    - xs.iter().copied().reduce(py_min).expect("pads"))
                    + (ys.iter().copied().reduce(py_max).expect("pads")
                        - ys.iter().copied().reduce(py_min).expect("pads"));
                weight *= py_min(BUDGET_PULL_LIMIT, py_max(1.0, span / maximum));
            }
            for ((pad, dx), dy) in pads.iter().zip(&gx).zip(&gy) {
                let entry = &mut gradient[&pad.component];
                entry[0] += dx * weight;
                entry[1] += dy * weight;
            }
        }
        // Plane-net terminal access: a pad outside its net's regional zones is
        // pulled toward the nearest zone boundary like a two-pin connection.
        for (reference, pads) in &zone_targets.pads {
            let Some(coordinate) = coordinates.get(reference).copied() else { continue };
            for (pad, net) in pads {
                let offset = offsets[&(reference.clone(), pad.clone())];
                let (x, y) = (coordinate[0] + offset.0, coordinate[1] + offset.1);
                let point = Point::new(round_int(x * 1_000_000.0), round_int(y * 1_000_000.0));
                let Some((_, target)) = zone_targets.nearest(net, point) else { continue };
                let (tx, ty) = (target.x_nm as f64 / 1_000_000.0, target.y_nm as f64 / 1_000_000.0);
                let (gx, gy) = (smooth_span_gradient(&[x, tx], gamma), smooth_span_gradient(&[y, ty], gamma));
                let entry = &mut gradient[reference];
                entry[0] += gx[0];
                entry[1] += gy[0];
            }
        }
        for (index, left) in references.iter().enumerate() {
            let (left_width, left_height) = extents[left.as_str()];
            for (offset, right) in references[index + 1..].iter().enumerate() {
                let Some(clearance) = gaps.get(&(index, index + 1 + offset)).copied() else { continue };
                let (right_width, right_height) = extents[right.as_str()];
                let dx = coordinates[*left][0] - coordinates[*right][0];
                let dy = coordinates[*left][1] - coordinates[*right][1];
                let overlap_x = left_width + right_width + clearance - dx.abs();
                let overlap_y = left_height + right_height + clearance - dy.abs();
                if overlap_x <= 0.0 || overlap_y <= 0.0 {
                    continue;
                }
                if overlap_x < overlap_y {
                    let force = py_min(4.0, overlap_x) * if dx >= 0.0 { 1.0 } else { -1.0 };
                    gradient[*left][0] -= force;
                    gradient[*right][0] += force;
                } else {
                    let force = py_min(4.0, overlap_y) * if dy >= 0.0 { 1.0 } else { -1.0 };
                    gradient[*left][1] -= force;
                    gradient[*right][1] += force;
                }
            }
        }
        let current: Poses = coordinates
            .iter()
            .map(|(r, xy)| {
                let point = Point::new(round_int(xy[0] * 1_000_000.0), round_int(xy[1] * 1_000_000.0));
                (r.clone(), moved(&source[r], point))
            })
            .collect();
        for (reference, force) in power_domain_gradient(scene, &current, options.power_domain_weight)? {
            gradient[&reference][0] += force[0];
            gradient[&reference][1] += force[1];
        }
        for channel in spacing.channels(&current, false) {
            let axis = if channel.axis == "x" { 0 } else { 1 };
            let delta = coordinates[&channel.left][axis] - coordinates[&channel.right][axis];
            let force = py_min(4.0, channel.deficit_nm() as f64 / 1_000_000.0) * if delta >= 0.0 { 1.0 } else { -1.0 };
            gradient[&channel.left][axis] -= force;
            gradient[&channel.right][axis] += force;
        }
        for group in &board.placement_groups {
            let members: Vec<&String> = group.references.iter().filter(|r| coordinates.contains_key(*r)).collect();
            if members.len() < 2 {
                continue;
            }
            let count = members.len() as f64;
            let center_x = sum(members.iter().map(|m| coordinates[*m][0])) / count;
            let center_y = sum(members.iter().map(|m| coordinates[*m][1])) / count;
            let strength = py_min(0.25, 0.01 + true_div(i128::from(group.priority.max(0)), 4000));
            for reference in &members {
                let coordinate = coordinates[*reference];
                let entry = &mut gradient[*reference];
                entry[0] += (coordinate[0] - center_x) * strength;
                entry[1] += (coordinate[1] - center_y) * strength;
            }
        }
        if let Some((targets, stiffness)) = anchor {
            for reference in &references {
                let (at, to) = (coordinates[*reference], targets[*reference]);
                let entry = &mut gradient[*reference];
                entry[0] += (at[0] - to[0]) * stiffness;
                entry[1] += (at[1] - to[1]) * stiffness;
            }
        }
        for reference in &references {
            if fixed.contains(*reference) {
                continue;
            }
            let push = gradient[*reference];
            let speed = &mut velocity[*reference];
            speed[0] = options.analytical_momentum * speed[0] - options.analytical_step_mm * push[0];
            speed[1] = options.analytical_momentum * speed[1] - options.analytical_step_mm * push[1];
            let step = *speed;
            let coordinate = &mut coordinates[*reference];
            coordinate[0] += step[0];
            coordinate[1] += step[1];
            let mut value = *coordinate;
            project_coordinate(scene, &source[*reference], &mut value, options);
            coordinates[*reference] = value;
        }
        Ok(())
    };
    for _ in 0..options.analytical_iterations {
        iterate(&mut coordinates, &mut velocity, None)?;
    }
    // Density: where the parts ask for more than the target utilisation of
    // the free area, descend again with springs to look-ahead spread
    // positions, stiffer each round, and keep the strength's share of the
    // displacement (`density`).
    let spreading = if crate::density::density_spreading_enabled() {
        let spreader = Spreader::new(scene, source, &fixed, &coordinates, options);
        match spreader.strength_ppm(&coordinates) {
            (strength, Some(crowding)) if strength > 0 => Some((spreader, strength, crowding)),
            _ => None,
        }
    } else {
        None
    };
    if let Some((spreader, strength, crowding)) = spreading {
        scene.progress(&format!("density_spread:{crowding}:{strength}"));
        // The pass's own result; the spreading's displacement from it is
        // scaled by the strength at the end.
        let unspread = coordinates.clone();
        for round in 0..SPREAD_ROUNDS {
            let targets = spreader.targets(&coordinates);
            let stiffness = SPREAD_STIFFNESS * (round + 1) as f64 / SPREAD_ROUNDS as f64;
            // Each round starts at rest, so momentum does not carry parts
            // past their targets into the next round's look-ahead.
            for speed in velocity.values_mut() {
                *speed = [0.0, 0.0];
            }
            for _ in 0..SPREAD_ITERATIONS {
                iterate(&mut coordinates, &mut velocity, Some((&targets, stiffness)))?;
            }
        }
        // The last look-ahead from where the springs left the parts: the
        // descent has ordered them, the look-ahead meets the utilisation.
        let targets = spreader.targets(&coordinates);
        for reference in &references {
            if fixed.contains(*reference) {
                continue;
            }
            // A part on nets declared wider than the default track moves by
            // the strength over its mean width factor (`net_width`): the
            // look-ahead and the pass's position weighted one to the factor
            // less one, so the series parts of a wide path stay between its
            // ends. A part with ordinary connections only has factor one.
            let factor = widths.part_factor(reference);
            let share = strength as f64 / 1_000_000.0 / factor;
            let mut value = targets[*reference];
            project_coordinate(scene, &source[*reference], &mut value, options);
            if strength < 1_000_000 || factor > 1.0 {
                // Part of the way from where the pass left the part: the
                // displacement shrinks with the need, to none at strength 0.
                let at = unspread[*reference];
                value = [at[0] + share * (value[0] - at[0]), at[1] + share * (value[1] - at[1])];
                project_coordinate(scene, &source[*reference], &mut value, options);
            }
            coordinates[*reference] = value;
        }
    }
    let result: Poses = source
        .iter()
        .map(|(r, pose)| {
            let xy = coordinates[r];
            (r.clone(), moved(pose, Point::new(round_int(xy[0] * 1_000_000.0), round_int(xy[1] * 1_000_000.0))))
        })
        .collect();
    choose_orientations(scene, &result, &fixed, spacing, options.power_domain_weight)
}

/// `_choose_orientations`: per component, the allowed angle with the best fast score.
pub fn choose_orientations(
    scene: &Scene,
    placements: &Poses,
    fixed: &IndexSet<String>,
    spacing: &EscapeSpacingModel,
    weight: f64,
) -> Result<Poses> {
    let mut result = placements.clone();
    let mut references: Vec<String> = result.keys().cloned().collect();
    references.sort();
    for reference in references {
        if fixed.contains(&reference) {
            continue;
        }
        let current = result[&reference].clone();
        let mut best = current.clone();
        let mut best_cost = fast_score(scene, &result, spacing, weight)?;
        for orientation in scene.allowed_orientations(&reference) {
            let mut candidate = current.clone();
            candidate.rotation_degrees = orientation.clone();
            result[&reference] = candidate.clone();
            let cost = fast_score(scene, &result, spacing, weight)?;
            if (cost, decimal_int(&orientation)) < (best_cost, decimal_int(&best.rotation_degrees)) {
                best = candidate;
                best_cost = cost;
            }
        }
        result[&reference] = best;
    }
    Ok(result)
}

/// Python's `int(Decimal)`: truncation toward zero.
pub fn decimal_int(value: &copper_units::Decimal) -> i64 {
    value.to_i64().expect("an angle")
}
