//! Placement legality as physical DRC checks it (`pcbir.placement`
//! `placement_solution_is_legal` and `placement_rejection_reasons`, with
//! `placement_holes`, `mechanical_assembly` and the reserved corridors).
//!
//! These are the planner's hard predicates at its default options. The
//! planner itself (seeding, legalization, refinement) is not here.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use indexmap::{IndexMap, IndexSet};

use copper_lang::mechanical::assembly::body_outline;
use copper_pcb::board::*;
use copper_pcb::hard_macros::{cluster_placement_matches, copper_meets_regions, resolved_macro_geometry, via_span};
use copper_pcb::keepouts::{placement_map, resolved_cluster_keepouts};
use copper_pcb::pad_via_arrays::{array_sites, array_via, net_by_pad, owner_net, via_in_pad_array_vias};
use copper_pcb::transform::{placed_pad_shape, transform_local, transformed_local_point};
use copper_pcb::{Error, Result};
use copper_physical::footprint::PadKind;
use copper_physical::geometry::{
    RoundedConvexShape, polygon_triangles, ring_edges, segments_intersect, shapes_clear, shapes_touch_or_overlap,
};
use copper_physical::mechanical::{hole_shape, shape_in_outline, slot_shape, validated_ring};
use copper_physical::pyfloat::{big_ratio_to_f64, hypot, round_int};
use copper_physical::{BoardSide, CopperKeepout, CopperLayer, PlacementKeepout, Point};
use copper_units::Decimal;

use crate::{drill_shape, shape};

/// `PlacementPlannerOptions().edge_clearance_nm`.
pub const EDGE_CLEARANCE_NM: i64 = 2_000_000;
/// `PlacementPlannerOptions().component_clearance_nm`.
pub const COMPONENT_CLEARANCE_NM: i64 = DEFAULT_ADDITIONAL_COURTYARD_GAP_NM;
/// `tan(pi/8)`: a regular octagon with this half-side per unit inradius circumscribes the disc.
const OCTAGON_HALF_SIDE: f64 = 0.41421356237309515;

type Poses = IndexMap<String, Placement>;

fn rules(board: &PhysicalBoard) -> IndexMap<&str, &ComponentPlacementRule> {
    board.placement_rules.iter().map(|r| (r.reference.as_str(), r)).collect()
}

fn side_layer(side: BoardSide) -> CopperLayer {
    if side == BoardSide::Front { CopperLayer::Front } else { CopperLayer::Back }
}

/// `_allowed_orientations`.
pub fn allowed_orientations(board: &PhysicalBoard, reference: &str) -> Vec<Decimal> {
    match rules(board).get(reference) {
        Some(rule) => match &rule.fixed_rotation_degrees {
            Some(rotation) => vec![rotation.clone()],
            None => rule.allowed_orientations.clone(),
        },
        None => [0, 90, 180, 270].iter().map(|v| Decimal::from_i64(*v)).collect(),
    }
}

/// `component_height`: the declared height, else the footprint's.
pub fn component_height(board: &PhysicalBoard, pose: &Placement) -> Option<i64> {
    board
        .component_heights
        .iter()
        .find(|h| h.reference == pose.reference)
        .map(|h| h.height_nm)
        .or(board.footprints[&pose.footprint].height_nm)
}

/// `_placement_polygon`: the placed courtyard, or the conservative body rectangle.
pub fn placement_polygon(board: &PhysicalBoard, placement: &Placement) -> Vec<Point> {
    let footprint = &board.footprints[&placement.footprint];
    let courtyard = if footprint.courtyard.is_empty() {
        let (w, h) =
            ((footprint.body_size.width_nm + 1).div_euclid(2), (footprint.body_size.height_nm + 1).div_euclid(2));
        vec![Point::new(-w, -h), Point::new(w, -h), Point::new(w, h), Point::new(-w, h)]
    } else {
        footprint.courtyard.clone()
    };
    courtyard
        .iter()
        .map(|p| {
            let local = transform_local(*p, &placement.rotation_degrees, placement.side);
            Point::new(local.x_nm + placement.position.x_nm, local.y_nm + placement.position.y_nm)
        })
        .collect()
}

fn point_bounds(points: &[Point]) -> (i64, i64, i64, i64) {
    (
        points.iter().map(|p| p.x_nm).min().expect("points"),
        points.iter().map(|p| p.y_nm).min().expect("points"),
        points.iter().map(|p| p.x_nm).max().expect("points"),
        points.iter().map(|p| p.y_nm).max().expect("points"),
    )
}

/// Python's `int / int`: the correctly rounded float quotient.
fn true_divide(numerator: i128, denominator: i128) -> f64 {
    big_ratio_to_f64(&numerator.into(), &denominator.into())
}

/// `placement._point_segment_distance`: the float distance.
pub fn float_point_segment_distance(point: Point, start: Point, end: Point) -> f64 {
    let (dx, dy) = (i128::from(end.x_nm - start.x_nm), i128::from(end.y_nm - start.y_nm));
    let (px, py) = (point.x_nm as f64, point.y_nm as f64);
    if dx == 0 && dy == 0 {
        return hypot(px - start.x_nm as f64, py - start.y_nm as f64);
    }
    let dot = i128::from(point.x_nm - start.x_nm) * dx + i128::from(point.y_nm - start.y_nm) * dy;
    let fraction = true_divide(dot, dx * dx + dy * dy).clamp(0.0, 1.0);
    hypot(px - (start.x_nm as f64 + fraction * dx as f64), py - (start.y_nm as f64 + fraction * dy as f64))
}

/// `placement._point_in_polygon`: float crossing test, boundary inclusive.
pub fn float_point_in_polygon(point: Point, polygon: &[Point]) -> bool {
    let mut inside = false;
    for (start, end) in ring_edges(polygon) {
        if float_point_segment_distance(point, start, end) == 0.0 {
            return true;
        }
        if (start.y_nm > point.y_nm) != (end.y_nm > point.y_nm) {
            let quotient = true_divide(
                i128::from(end.x_nm - start.x_nm) * i128::from(point.y_nm - start.y_nm),
                i128::from(end.y_nm - start.y_nm),
            );
            let crossing = quotient + start.x_nm as f64;
            if (point.x_nm as f64) < crossing {
                inside = !inside;
            }
        }
    }
    inside
}

fn polygons_intersect(first: &[Point], second: &[Point]) -> bool {
    let (a_edges, b_edges) = (ring_edges(first), ring_edges(second));
    if a_edges.iter().any(|&(a, b)| b_edges.iter().any(|&(c, d)| segments_intersect(a, b, c, d))) {
        return true;
    }
    float_point_in_polygon(first[0], second) || float_point_in_polygon(second[0], first)
}

fn is_axis_rectangle(polygon: &[Point]) -> bool {
    if polygon.len() != 4 {
        return false;
    }
    let (left, top, right, bottom) = point_bounds(polygon);
    let corners: IndexSet<Point> =
        [Point::new(left, top), Point::new(right, top), Point::new(right, bottom), Point::new(left, bottom)]
            .into_iter()
            .collect();
    let set: IndexSet<Point> = polygon.iter().copied().collect();
    set.len() == corners.len() && set.iter().all(|p| corners.contains(p))
}

/// `_polygons_too_close`: boundary-protecting proximity of two polygons.
pub fn polygons_too_close(first: &[Point], second: &[Point], clearance: i64) -> bool {
    let (a, b) = (point_bounds(first), point_bounds(second));
    if a.2 + clearance <= b.0 || b.2 + clearance <= a.0 || a.3 + clearance <= b.1 || b.3 + clearance <= a.1 {
        return false;
    }
    if is_axis_rectangle(first) && is_axis_rectangle(second) {
        let dx = i128::from((a.0 - b.2).max(b.0 - a.2).max(0));
        let dy = i128::from((a.1 - b.3).max(b.1 - a.3).max(0));
        let c = i128::from(clearance);
        return (dx == 0 && dy == 0) || dx * dx + dy * dy < c * c;
    }
    if polygons_intersect(first, second) {
        return true;
    }
    if clearance <= 0 {
        return false;
    }
    let minimum = [(first, second), (second, first)]
        .iter()
        .flat_map(|(polygon, other)| {
            polygon.iter().flat_map(move |p| {
                ring_edges(other).into_iter().map(move |(s, e)| float_point_segment_distance(*p, s, e))
            })
        })
        .fold(f64::INFINITY, f64::min);
    minimum < clearance as f64
}

fn courtyard_triangles(polygon: &[Point]) -> std::result::Result<Vec<[Point; 3]>, String> {
    polygon_triangles(&validated_ring(polygon.to_vec())?)
}

/// `_polygon_interiors_overlap`: positive-area overlap; boundary-only contact is legal.
fn polygon_interiors_overlap(first: &[Point], second: &[Point]) -> bool {
    let (Ok(left), Ok(right)) = (courtyard_triangles(first), courtyard_triangles(second)) else { return true };
    let degenerate = |t: &[Point; 3]| {
        let (a, b, c) = (t[0], t[1], t[2]);
        i128::from(b.x_nm - a.x_nm) * i128::from(c.y_nm - a.y_nm)
            == i128::from(b.y_nm - a.y_nm) * i128::from(c.x_nm - a.x_nm)
    };
    if left.iter().chain(right.iter()).any(degenerate) {
        return true;
    }
    for l in &left {
        for r in &right {
            let separated = [l, r].iter().any(|polygon| {
                ring_edges(&polygon[..]).iter().any(|(a, b)| {
                    let (nx, ny) = (i128::from(b.y_nm - a.y_nm), i128::from(a.x_nm - b.x_nm));
                    let project = |t: &[Point; 3]| {
                        let values = t.iter().map(|p| i128::from(p.x_nm) * nx + i128::from(p.y_nm) * ny);
                        (values.clone().min().expect("triangle"), values.max().expect("triangle"))
                    };
                    let ((lmin, lmax), (rmin, rmax)) = (project(l), project(r));
                    lmax <= rmin || rmax <= lmin
                })
            });
            if !separated {
                return true;
            }
        }
    }
    false
}

/// `_courtyards_too_close`: extra courtyard gaps use interior-only overlap at zero.
pub fn courtyards_too_close(first: &[Point], second: &[Point], clearance: i64) -> bool {
    if clearance != 0 {
        return polygons_too_close(first, second, clearance);
    }
    let (a, b) = (point_bounds(first), point_bounds(second));
    if a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1 {
        return false;
    }
    polygon_interiors_overlap(first, second)
}

/// `_polygon_inside`: vertices and edge midpoints inside, with clearance.
pub fn polygon_inside(inner: &[Point], outer: &[Point], clearance: i64) -> bool {
    let mut samples = inner.to_vec();
    samples.extend(
        ring_edges(inner)
            .into_iter()
            .map(|(s, e)| Point::new((s.x_nm + e.x_nm).div_euclid(2), (s.y_nm + e.y_nm).div_euclid(2))),
    );
    if !samples.iter().all(|p| float_point_in_polygon(*p, outer)) {
        return false;
    }
    if clearance != 0 {
        let edges = ring_edges(outer);
        return inner.iter().all(|p| {
            edges.iter().map(|(s, e)| float_point_segment_distance(*p, *s, *e)).fold(f64::INFINITY, f64::min)
                >= clearance as f64
        });
    }
    true
}

/// `shape_in_board`: inside the outline and clear of mechanical holes and slots.
pub fn shape_in_board(board: &PhysicalBoard, shape: &RoundedConvexShape, edge: i64, hole: i64) -> Result<bool> {
    Ok(shape_in_outline(shape, &board.outline, edge)?
        && board.mechanical_holes.iter().all(|h| shapes_clear(shape, &hole_shape(h), hole.max(1)))
        && board.mechanical_slots.iter().all(|s| shapes_clear(shape, &slot_shape(s), hole.max(1))))
}

/// `point_in_material`: a point lies in board material (outline, cutouts, holes and slots).
pub fn point_in_material(board: &PhysicalBoard, point: Point) -> Result<bool> {
    let outline = &board.outline;
    if outline.circular_boundary.is_none()
        && outline.boundary_path.is_none()
        && outline.cutouts.is_empty()
        && board.mechanical_holes.is_empty()
        && board.mechanical_slots.is_empty()
    {
        return Ok(copper_physical::geometry::point_in_polygon(point, &outline.vertices));
    }
    shape_in_board(board, &copper_physical::RoundedConvexShape::new(vec![point], 0)?, 0, 0)
}

/// `body_in_material`: board material containment, with an audited body overhang.
pub fn body_in_material(
    board: &PhysicalBoard,
    pose: &Placement,
    body: &RoundedConvexShape,
    clearance: i64,
) -> Result<bool> {
    let Some(policy) = board.body_overhangs.iter().find(|a| a.reference == pose.reference) else {
        return shape_in_board(board, body, clearance, 0);
    };
    let permitted = body_outline(&board.outline, &board.boundary_edges, policy)?;
    if !shape_in_outline(body, &permitted, 0)? {
        return Ok(false);
    }
    let edge = board.boundary_edges.iter().find(|e| e.id == policy.edge).expect("policy edge");
    let length = (edge.end.x_nm - edge.start.x_nm).abs() + (edge.end.y_nm - edge.start.y_nm).abs();
    let (ux, uy) =
        ((edge.end.x_nm - edge.start.x_nm).div_euclid(length), (edge.end.y_nm - edge.start.y_nm).div_euclid(length));
    let a = Point::new(edge.start.x_nm + ux * policy.start_nm, edge.start.y_nm + uy * policy.start_nm);
    let b = Point::new(edge.start.x_nm + ux * policy.end_nm, edge.start.y_nm + uy * policy.end_nm);
    let mut unaffected: Vec<(Point, Point)> = ring_edges(&board.outline.vertices)
        .into_iter()
        .filter(|(s, e)| {
            let pair: IndexSet<Point> = [*s, *e].into_iter().collect();
            let edge_pair: IndexSet<Point> = [edge.start, edge.end].into_iter().collect();
            pair != edge_pair
        })
        .collect();
    if a != edge.start {
        unaffected.push((edge.start, a));
    }
    if b != edge.end {
        unaffected.push((b, edge.end));
    }
    for (s, e) in unaffected {
        if !shapes_clear(body, &shape(vec![s, e], 0)?, clearance) {
            return Ok(false);
        }
    }
    for cutout in &board.outline.cutouts {
        if !shapes_clear(body, &shape(cutout.vertices.clone(), 0)?, clearance.max(1)) {
            return Ok(false);
        }
    }
    Ok(board.mechanical_holes.iter().all(|h| shapes_clear(body, &hole_shape(h), 1))
        && board.mechanical_slots.iter().all(|s| shapes_clear(body, &slot_shape(s), 1)))
}

/// `assembly_pose_legal`: overhang lands, enclosure heights and assembly access.
pub fn assembly_pose_legal(board: &PhysicalBoard, pose: &Placement, polygon: &[Point], placed: &Poses) -> Result<bool> {
    let footprint = &board.footprints[&pose.footprint];
    if board.body_overhangs.iter().any(|a| a.reference == pose.reference) {
        for pad in footprint.pads.iter().filter(|p| p.kind != PadKind::Aperture) {
            let land = placed_pad_shape(transformed_local_point(pose, pad.position), pad, pose);
            if !shape_in_board(board, &land, board.rules.minimum_clearance_nm, 0)? {
                return Ok(false);
            }
        }
    }
    let height = component_height(board, pose);
    for enclosure in &board.assembly_envelopes {
        if enclosure.side == pose.side
            && polygons_too_close(polygon, &enclosure.outline.vertices, 0)
            && height.is_none_or(|h| h > enclosure.maximum_height_nm)
        {
            return Ok(false);
        }
    }
    if board.assembly_access.is_empty() {
        return Ok(true);
    }
    let mut poses = placed.clone();
    poses.insert(pose.reference.clone(), pose.clone());
    for region in &board.assembly_access {
        let Some(owner) = poses.get(&region.reference) else { continue };
        let side = if region.side == "component" {
            owner.side
        } else if owner.side == BoardSide::Front {
            BoardSide::Back
        } else {
            BoardSide::Front
        };
        let reserved = shape(region.outline.vertices.iter().map(|p| transformed_local_point(owner, *p)).collect(), 0)?;
        for other in poses.values() {
            if other.reference != owner.reference
                && other.side == side
                && !shapes_clear(&reserved, &shape(placement_polygon(board, other), 0)?, 1)
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// `component_pair_courtyard_gap_nm`: the hard extra courtyard gap of two components.
pub fn component_pair_courtyard_gap_nm(board: &PhysicalBoard, first: &str, second: &str, fallback: i64) -> Result<i64> {
    let known =
        board.placements.iter().any(|p| p.reference == first) && board.placements.iter().any(|p| p.reference == second);
    if first == second || !known {
        return Err(Error::Value("courtyard gap requires two distinct physical components".to_owned()));
    }
    let explicit = |reference: &str| {
        board
            .placement_rules
            .iter()
            .rev()
            .find(|r| r.reference == reference)
            .and_then(|r| r.additional_courtyard_gap_nm)
    };
    let mut internal: Option<i64> = None;
    for cluster in &board.rigid_clusters {
        let Some(value) = cluster.internal_clearance_nm else { continue };
        let members: Vec<&str> = cluster.members.iter().map(|m| m.reference.as_str()).collect();
        if members.contains(&first) && members.contains(&second) {
            internal = Some(internal.unwrap_or(0).max(value));
        }
    }
    let (a, b) = (explicit(first), explicit(second));
    if let Some(gap) = internal {
        return Ok(gap.max(a.unwrap_or(0)).max(b.unwrap_or(0)));
    }
    Ok(a.unwrap_or(fallback).max(b.unwrap_or(fallback)))
}

/// `ReservedCorridor`: a placement keepout derived from a differential pair.
#[derive(Clone, Debug)]
pub struct ReservedCorridor {
    pub nets: (String, String),
    pub keepout: PlacementKeepout,
    pub terminal_references: Vec<String>,
    pub margin_nm: i64,
    /// Placed courtyards of the terminal components, for the other-side rule in [`ReservedCorridor::blocks`].
    pub terminal_bodies: Vec<Vec<Point>>,
    /// A terminal land is enclosed by other lands of its footprint on every
    /// side (an inner land of an array package), so the pair leaves it by via.
    pub leaves_by_via: bool,
}

impl ReservedCorridor {
    /// Whether the corridor excludes this placed body.
    ///
    /// On the terminals' side the whole corridor is closed. A pair that starts
    /// on an enclosed land (`leaves_by_via`) runs on other layers, and a part on
    /// the other side reaches the board through vias that cross those layers,
    /// so that pair's corridor is closed to the other side as well, except
    /// where the part lies wholly under a terminal component: there its vias
    /// sit in that package's own land field, which the escape plan accounts for.
    pub fn blocks(&self, board: &PhysicalBoard, candidate: &Placement, polygon: &[Point]) -> bool {
        if keepout_blocks(board, &self.keepout, candidate, polygon) {
            return true;
        }
        if !self.leaves_by_via || self.keepout.side.is_none_or(|side| side == candidate.side) {
            return false;
        }
        if let Some(maximum) = self.keepout.maximum_component_height_nm
            && component_height(board, candidate).is_some_and(|h| h <= maximum)
        {
            return false;
        }
        polygons_too_close(polygon, &self.keepout.outline.vertices, 0)
            && !self.terminal_bodies.iter().any(|body| polygon.iter().all(|point| point_in_polygon(*point, body)))
    }
}

/// Even-odd test; a point on the boundary counts as inside.
fn point_in_polygon(point: Point, polygon: &[Point]) -> bool {
    let (px, py) = (i128::from(point.x_nm), i128::from(point.y_nm));
    let mut inside = false;
    for (index, a) in polygon.iter().enumerate() {
        let b = polygon[(index + 1) % polygon.len()];
        let (ax, ay, bx, by) = (i128::from(a.x_nm), i128::from(a.y_nm), i128::from(b.x_nm), i128::from(b.y_nm));
        let cross = (bx - ax) * (py - ay) - (by - ay) * (px - ax);
        if cross == 0 && px >= ax.min(bx) && px <= ax.max(bx) && py >= ay.min(by) && py <= ay.max(by) {
            return true;
        }
        if (ay > py) != (by > py) {
            // The edge crosses the horizontal through the point; is the crossing to the right?
            let right = if by > ay { cross > 0 } else { cross < 0 };
            if right {
                inside = !inside;
            }
        }
    }
    inside
}

fn convex_hull(points: &[(i64, i64)]) -> Vec<Point> {
    let mut ordered: Vec<(i64, i64)> = points.to_vec();
    ordered.sort_unstable();
    ordered.dedup();
    let cross = |o: (i64, i64), a: (i64, i64), b: (i64, i64)| {
        i128::from(a.0 - o.0) * i128::from(b.1 - o.1) - i128::from(a.1 - o.1) * i128::from(b.0 - o.0)
    };
    let mut lower: Vec<(i64, i64)> = Vec::new();
    for &point in &ordered {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], point) <= 0 {
            lower.pop();
        }
        lower.push(point);
    }
    let mut upper: Vec<(i64, i64)> = Vec::new();
    for &point in ordered.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], point) <= 0 {
            upper.pop();
        }
        upper.push(point);
    }
    lower.pop();
    upper.pop();
    lower.into_iter().chain(upper).map(|(x, y)| Point::new(x, y)).collect()
}

/// `_derive_corridor`: one pair's corridor, or the reason it cannot be derived.
fn derive_corridor(board: &PhysicalBoard, members: &[String]) -> Result<std::result::Result<ReservedCorridor, String>> {
    if members.len() != 2 {
        return Ok(Err("reserve_corridor requires a differential partner".to_owned()));
    }
    let nets: IndexMap<&str, &PhysicalNet> = board.nets.iter().map(|n| (n.name.as_str(), n)).collect();
    for net in members {
        let Some(physical) = nets.get(net.as_str()) else {
            return Ok(Err(format!("pair net {net} has no physical pads")));
        };
        if physical.pads.len() < 2 {
            return Ok(Err(format!("pair net {net} has fewer than two terminal lands")));
        }
    }
    let mut pads: Vec<&PadReference> = members.iter().flat_map(|n| nets[n.as_str()].pads.iter()).collect();
    pads.sort();
    pads.dedup();
    let mut references: Vec<String> = pads.iter().map(|p| p.component.clone()).collect();
    references.sort();
    references.dedup();
    let source = placement_map(board);
    let unplaced: Vec<&str> = references.iter().filter(|r| !source.contains_key(*r)).map(String::as_str).collect();
    if !unplaced.is_empty() {
        return Ok(Err(format!("terminal component(s) {} are not placed", unplaced.join(", "))));
    }
    let placement_rules = rules(board);
    let movable: Vec<&str> = references
        .iter()
        .filter(|r| {
            placement_rules
                .get(r.as_str())
                .is_none_or(|rule| rule.fixed_position.is_none() || rule.fixed_rotation_degrees.is_none())
        })
        .map(String::as_str)
        .collect();
    if !movable.is_empty() {
        return Ok(Err(format!(
            "terminal component(s) {} are not fixed; reserve_corridor needs fixed_placement with position and rotation on every terminal component",
            movable.join(", ")
        )));
    }
    let poses: IndexMap<&str, Placement> = references
        .iter()
        .map(|r| {
            let rule = placement_rules[r.as_str()];
            let base = &source[r];
            (
                r.as_str(),
                Placement {
                    position: rule.fixed_position.expect("fixed"),
                    rotation_degrees: rule.fixed_rotation_degrees.clone().expect("fixed"),
                    side: rule.side.unwrap_or(base.side),
                    ..base.clone()
                },
            )
        })
        .collect();
    let routing: IndexMap<&str, &NetRoutingRule> =
        board.net_routing_rules.iter().map(|r| (r.net.as_str(), r)).collect();
    let pair_rules: Vec<&NetRoutingRule> = members.iter().filter_map(|n| routing.get(n.as_str()).copied()).collect();
    let width = pair_rules
        .iter()
        .filter_map(|r| r.width_nm.filter(|w| *w != 0))
        .max()
        .unwrap_or(board.rules.default_track_width_nm);
    let gap = pair_rules
        .iter()
        .filter_map(|r| r.pair_gap_nm.filter(|g| *g != 0))
        .max()
        .unwrap_or(board.rules.minimum_clearance_nm);
    let clearance = pair_rules
        .iter()
        .filter_map(|r| r.clearance_nm.filter(|c| *c != 0))
        .fold(board.rules.minimum_clearance_nm, i64::max);
    let margin = width + gap + clearance;
    let mut points = Vec::new();
    let mut leaves_by_via = false;
    for pad in &pads {
        let pose = &poses[pad.component.as_str()];
        let footprint_lands = &board.footprints[&pose.footprint].pads;
        let lands: Vec<_> = footprint_lands.iter().filter(|p| p.number == pad.pad).collect();
        if lands.is_empty() {
            return Ok(Err(format!("terminal pad {}.{} is not in its footprint", pad.component, pad.pad)));
        }
        let centres = || footprint_lands.iter().filter(|p| p.kind != PadKind::Aperture).map(|p| p.position);
        for land in lands {
            let (x, y) = (land.position.x_nm, land.position.y_nm);
            leaves_by_via |= centres().any(|c| c.x_nm < x)
                && centres().any(|c| c.x_nm > x)
                && centres().any(|c| c.y_nm < y)
                && centres().any(|c| c.y_nm > y);
            let copper = placed_pad_shape(transformed_local_point(pose, land.position), land, pose);
            let radius = copper.radius_nm + margin;
            let half = (radius as f64 * OCTAGON_HALF_SIDE).ceil() as i64;
            for spine in &copper.spine {
                for (dx, dy) in [
                    (radius, half),
                    (half, radius),
                    (-half, radius),
                    (-radius, half),
                    (-radius, -half),
                    (-half, -radius),
                    (half, -radius),
                    (radius, -half),
                ] {
                    points.push((spine.x_nm + dx, spine.y_nm + dy));
                }
            }
        }
    }
    let sides: IndexSet<BoardSide> = poses.values().map(|p| p.side).collect();
    let name = format!("reserved-corridor:{}/{}", members[0], members[1]);
    let outline = copper_physical::BoardOutline::polygon(convex_hull(&points))?;
    let side = if sides.len() == 1 { sides.first().copied() } else { None };
    Ok(Ok(ReservedCorridor {
        nets: (members[0].clone(), members[1].clone()),
        keepout: PlacementKeepout::new(&name, outline, side, None)?,
        leaves_by_via,
        terminal_bodies: poses.values().map(|pose| placement_polygon(board, pose)).collect(),
        terminal_references: references,
        margin_nm: margin,
    }))
}

/// `reserved_corridors().corridors`: corridors of `reserve_corridor` pairs that can be derived.
pub fn reserved_corridors(board: &PhysicalBoard) -> Result<Vec<ReservedCorridor>> {
    Ok(corridor_reservation(board)?.0)
}

/// `reserved_corridors()`: the derived corridors, and each skipped pair with its reason.
#[allow(clippy::type_complexity)]
pub fn corridor_reservation(board: &PhysicalBoard) -> Result<(Vec<ReservedCorridor>, Vec<(Vec<String>, String)>)> {
    let mut pairs: Vec<Vec<String>> = Vec::new();
    for rule in board.net_routing_rules.iter().filter(|r| r.reserve_corridor) {
        let mut pair = match &rule.differential_partner {
            None => vec![rule.net.clone()],
            Some(partner) => vec![rule.net.clone(), partner.clone()],
        };
        pair.sort();
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    pairs.sort();
    let (mut result, mut skipped) = (Vec::new(), Vec::new());
    for members in pairs {
        match derive_corridor(board, &members)? {
            Ok(corridor) => result.push(corridor),
            Err(reason) => skipped.push((members, reason)),
        }
    }
    Ok((result, skipped))
}

/// `automatic_pair_corridors`: corridors of every fixed differential pair without `reserve_corridor`.
pub fn automatic_pair_corridors(board: &PhysicalBoard) -> Result<Vec<ReservedCorridor>> {
    let reserved: IndexSet<&str> =
        board.net_routing_rules.iter().filter(|r| r.reserve_corridor).map(|r| r.net.as_str()).collect();
    let mut pairs: Vec<Vec<String>> = Vec::new();
    for rule in &board.net_routing_rules {
        let Some(partner) = rule.differential_partner.as_ref().filter(|p| !p.is_empty()) else { continue };
        if reserved.contains(rule.net.as_str()) || reserved.contains(partner.as_str()) {
            continue;
        }
        let mut pair = vec![rule.net.clone(), partner.clone()];
        pair.sort();
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    pairs.sort();
    let mut result = Vec::new();
    for members in pairs {
        if let Ok(corridor) = derive_corridor(board, &members)? {
            result.push(corridor);
        }
    }
    Ok(result)
}

/// `_keepout_blocks`: a placement keepout excludes this placed body.
pub fn keepout_blocks(
    board: &PhysicalBoard,
    keepout: &PlacementKeepout,
    candidate: &Placement,
    polygon: &[Point],
) -> bool {
    if keepout.side.is_some_and(|side| side != candidate.side) {
        return false;
    }
    if let Some(maximum) = keepout.maximum_component_height_nm
        && component_height(board, candidate).is_some_and(|h| h <= maximum)
    {
        return false;
    }
    polygons_too_close(polygon, &keepout.outline.vertices, 0)
}

/// The non-aperture lands of a pose: `(pad, placed copper)`.
fn land_shapes<'a>(
    board: &'a PhysicalBoard,
    pose: &Placement,
) -> Vec<(&'a copper_physical::footprint::FootprintPad, RoundedConvexShape)> {
    board.footprints[&pose.footprint]
        .pads
        .iter()
        .filter(|p| p.kind != PadKind::Aperture)
        .map(|p| (p, placed_pad_shape(transformed_local_point(pose, p.position), p, pose)))
        .collect()
}

/// `_lands_meet_keepout`: pad-only isolation areas.
pub fn lands_meet_keepout(board: &PhysicalBoard, pose: &Placement, keepout: &CopperKeepout) -> Result<bool> {
    let region = shape(keepout.vertices.clone(), 0)?;
    for (pad, copper) in land_shapes(board, pose) {
        if pad.kind == PadKind::NonPlatedThroughHole {
            continue;
        }
        let touches_layer = if pad.kind == PadKind::Smd {
            keepout.layers.contains(&pad.land_layer(pose.side))
        } else {
            board.stackup.copper_layers.iter().any(|l| keepout.layers.contains(l))
        };
        if touches_layer && shapes_touch_or_overlap(&region, &copper) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `_lands_meet_macro_copper`: a non-member's lands violate a hard macro's
/// copper: foreign-net copper within the clearance, or an ordinary via of
/// the land's own net touching it (physical DRC's `DRC-VIA-PAD-OVERLAP`).
pub fn lands_meet_macro_copper(
    board: &PhysicalBoard,
    pose: &Placement,
    tracks: &[TrackSegment],
    vias: &[Via],
) -> Result<bool> {
    lands_meet_listed_copper(board, pose, tracks, vias, true)
}

/// `lands_meet_macro_copper`, with same-net via contact checked or not.
/// Required via arrays check it themselves (`lands_touch_required_array`),
/// exempting their owner land.
fn lands_meet_listed_copper(
    board: &PhysicalBoard,
    pose: &Placement,
    tracks: &[TrackSegment],
    vias: &[Via],
    same_net_contact: bool,
) -> Result<bool> {
    if tracks.is_empty() && vias.is_empty() {
        return Ok(false);
    }
    let routing: IndexMap<&str, &NetRoutingRule> =
        board.net_routing_rules.iter().map(|r| (r.net.as_str(), r)).collect();
    let owners: IndexMap<&PadReference, &str> =
        board.nets.iter().flat_map(|n| n.pads.iter().map(move |p| (p, n.name.as_str()))).collect();
    let required = |first: Option<&str>, second: &str| {
        [first, Some(second)]
            .into_iter()
            .flatten()
            .filter_map(|net| routing.get(net).map(|r| r.clearance_nm.unwrap_or(0)))
            .fold(board.rules.minimum_clearance_nm, i64::max)
    };
    lands_meet_copper(board, pose, tracks, vias, required, |pad| owners.get(pad).copied(), same_net_contact)
}

/// `lands_meet_macro_copper` against a placed macro with the cache's maps.
/// When the lands' bounds stay farther than the largest required clearance
/// from all of the macro's copper, every pair passes its own bounds test in
/// `shapes_clear`, so the verdict is `false` without visiting the pairs.
fn lands_meet_placed_macro(
    board: &PhysicalBoard,
    cache: &MacroCache,
    pose: &Placement,
    placed: &PlacedMacro,
) -> Result<bool> {
    let Some(copper) = placed.copper_bounds else { return Ok(false) };
    let lands = land_shapes(board, pose);
    if let Some(first) = lands.first() {
        let mut reach = first.1.bounds;
        for (_, land) in &lands[1..] {
            reach.min_x = reach.min_x.min(land.bounds.min_x);
            reach.min_y = reach.min_y.min(land.bounds.min_y);
            reach.max_x = reach.max_x.max(land.bounds.max_x);
            reach.max_y = reach.max_y.max(land.bounds.max_y);
        }
        if !reach.intersects_expanded(copper, cache.largest_clearance(board)) {
            return Ok(false);
        }
    }
    let clearances = cache.clearances(board);
    let required = |first: Option<&str>, second: &str| {
        [first, Some(second)]
            .into_iter()
            .flatten()
            .filter_map(|net| clearances.get(net).copied())
            .fold(board.rules.minimum_clearance_nm, i64::max)
    };
    let owners = cache.owners(board);
    let net_of = |pad: &PadReference| owners.get(pad).map(String::as_str);
    lands_meet_copper(board, pose, &placed.geometry.tracks, &placed.geometry.vias, required, net_of, true)
}

/// `lands_meet_macro_copper` with the clearance a pair of nets requires and
/// each pad's net given.
fn lands_meet_copper<'n>(
    board: &PhysicalBoard,
    pose: &Placement,
    tracks: &[TrackSegment],
    vias: &[Via],
    required: impl Fn(Option<&str>, &str) -> i64,
    net_of: impl Fn(&PadReference) -> Option<&'n str>,
    same_net_contact: bool,
) -> Result<bool> {
    if tracks.is_empty() && vias.is_empty() {
        return Ok(false);
    }
    let stack = &board.stackup.copper_layers;
    for (pad, land) in land_shapes(board, pose) {
        let net = net_of(&PadReference::new(&pose.reference, &pad.number));
        let layers: Vec<CopperLayer> =
            if pad.kind == PadKind::Smd { vec![pad.land_layer(pose.side)] } else { stack.clone() };
        for track in tracks {
            if layers.contains(&track.layer)
                && Some(track.net.as_str()) != net
                && !shapes_clear(
                    &land,
                    &shape(vec![track.start, track.end], track.width_nm / 2)?,
                    required(net, &track.net),
                )
            {
                return Ok(true);
            }
        }
        for via in vias {
            let span = via_span(board, via)?;
            if !layers.iter().any(|l| span.contains(l)) {
                continue;
            }
            if Some(via.net.as_str()) == net {
                // Same net: no clearance, but physical DRC rejects an ordinary
                // via that touches the land (`DRC-VIA-PAD-OVERLAP`: via-in-pad
                // needs explicit qualification), so placement does too.
                if same_net_contact
                    && via.finish != "filled-capped"
                    && !shapes_clear(&land, &shape(vec![via.position], via.size_nm / 2)?, 1)
                {
                    return Ok(true);
                }
                continue;
            }
            if !shapes_clear(&land, &shape(vec![via.position], via.size_nm / 2)?, required(net, &via.net))
                || !shapes_clear(
                    &land,
                    &shape(vec![via.position], via.drill_nm / 2)?,
                    board.rules.minimum_hole_clearance_nm,
                )
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A footprint's placed drills, copper lands and their envelope (`placement_holes._transformed_geometry`).
struct FootprintGeometry {
    holes: Vec<(RoundedConvexShape, PadKind)>,
    copper: Vec<RoundedConvexShape>,
    /// Pad number, the one layer of a surface land (`None`: every layer) and the copper.
    lands: Vec<(String, Option<CopperLayer>, RoundedConvexShape)>,
    /// The surface lands on the side opposite the part.
    opposite: Vec<(RoundedConvexShape, PadKind)>,
    envelope: copper_physical::Bounds,
}

fn footprint_geometry(board: &PhysicalBoard, pose: &Placement) -> Result<FootprintGeometry> {
    let footprint = &board.footprints[&pose.footprint];
    let (mut holes, mut copper, mut lands, mut opposite) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for pad in &footprint.pads {
        let center = transformed_local_point(pose, pad.position);
        if matches!(pad.kind, PadKind::ThroughHole | PadKind::NonPlatedThroughHole) {
            holes.push((drill_shape(center, pad, pose), pad.kind));
        }
        if !matches!(pad.kind, PadKind::NonPlatedThroughHole | PadKind::Aperture) {
            let land = placed_pad_shape(center, pad, pose);
            copper.push(land.clone());
            if pad.opposite_side {
                opposite.push((land.clone(), pad.kind));
            }
            let layer = (pad.kind == PadKind::Smd).then(|| pad.land_layer(pose.side));
            lands.push((pad.number.clone(), layer, land));
        }
    }
    let mut boxes: Vec<copper_physical::Bounds> = copper.iter().map(|s| s.bounds).collect();
    boxes.extend(holes.iter().map(|(s, _)| s.bounds));
    boxes.push(shape(placement_polygon(board, pose), 0)?.bounds);
    let envelope = copper_physical::Bounds {
        min_x: boxes.iter().map(|b| b.min_x).min().expect("boxes"),
        min_y: boxes.iter().map(|b| b.min_y).min().expect("boxes"),
        max_x: boxes.iter().map(|b| b.max_x).max().expect("boxes"),
        max_y: boxes.iter().map(|b| b.max_y).max().expect("boxes"),
    };
    Ok(FootprintGeometry { holes, copper, lands, opposite, envelope })
}

/// Whether a part has holes or lands on the side opposite its body.
fn reaches_other_side(board: &PhysicalBoard, pose: &Placement) -> bool {
    board.footprints[&pose.footprint]
        .pads
        .iter()
        .any(|p| p.opposite_side || matches!(p.kind, PadKind::ThroughHole | PadKind::NonPlatedThroughHole))
}

fn drills_clear_courtyard(
    holes: &[(RoundedConvexShape, PadKind)],
    board: &PhysicalBoard,
    pose: &Placement,
) -> Result<bool> {
    let Ok(triangles) = courtyard_triangles(&placement_polygon(board, pose)) else { return Ok(false) };
    for triangle in triangles {
        let piece = shape(triangle.to_vec(), 0)?;
        if holes.iter().any(|(hole, _)| !shapes_clear(hole, &piece, 1)) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `_array_owners`: components owning a required via-in-pad array.
fn array_owners(board: &PhysicalBoard) -> IndexSet<&str> {
    board.via_in_pad_rules.iter().filter(|r| r.rows.is_some()).map(|r| r.pad.component.as_str()).collect()
}

/// One remembered value per component, valid only while its pose is unchanged.
type PoseMemo<T> = RefCell<IndexMap<String, (Placement, Rc<T>)>>;

/// An owner's required arrays per owner pad, in declaration order.
type ArrayCopper = Vec<(PadReference, Vec<Via>)>;

fn memoized<T>(memo: &PoseMemo<T>, pose: &Placement, compute: impl FnOnce() -> Result<T>) -> Result<Rc<T>> {
    if let Some((held, value)) = memo.borrow().get(&pose.reference)
        && held == pose
    {
        return Ok(value.clone());
    }
    let value = Rc::new(compute()?);
    memo.borrow_mut().insert(pose.reference.clone(), (pose.clone(), value.clone()));
    Ok(value)
}

/// A hard macro's copper at one anchor pose, with the bounds of all of it.
struct PlacedMacro {
    geometry: copper_pcb::hard_macros::MacroGeometry,
    /// The union of the track and via shapes' bounds (vias at the larger of
    /// copper and drill); `None` without tracks or vias.
    copper_bounds: Option<copper_physical::Bounds>,
    /// Whether every track and via clears the board's mechanical holes and
    /// slots by the hole clearance.
    clears_board_holes: bool,
    /// The union of the protected regions' bounds; `None` without regions.
    region_bounds: Option<copper_physical::Bounds>,
}

/// Whether two optional boxes overlap (touching counts).
fn boxes_meet(a: Option<copper_physical::Bounds>, b: Option<copper_physical::Bounds>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.min_x <= b.max_x && b.min_x <= a.max_x && a.min_y <= b.max_y && b.min_y <= a.max_y,
        _ => false,
    }
}

/// What a [`Checker`]'s hard-macro checks reuse between checks: board-derived
/// maps, and each macro's copper at the anchor pose last asked about. Every
/// entry is a function of the board (a macro's copper of its anchor's pose),
/// so reusing it changes no verdict; it only avoids rebuilding the same data
/// for every macro of every check. It owns its data so the checker keeps its
/// lifetime variance.
#[derive(Default)]
struct MacroCache {
    /// Each net's routing clearance, the last rule of a net winning.
    clearances: OnceCell<IndexMap<String, i64>>,
    /// Each pad's net, the last net of a pad winning.
    owners: OnceCell<IndexMap<PadReference, String>>,
    largest: OnceCell<i64>,
    /// Per hard macro: its cluster's index and member references.
    members: OnceCell<Vec<(usize, IndexSet<String>)>>,
    macros: RefCell<IndexMap<usize, (Placement, Rc<PlacedMacro>)>>,
}

impl MacroCache {
    fn clearances(&self, board: &PhysicalBoard) -> &IndexMap<String, i64> {
        self.clearances.get_or_init(|| {
            board.net_routing_rules.iter().map(|r| (r.net.clone(), r.clearance_nm.unwrap_or(0))).collect()
        })
    }

    fn owners(&self, board: &PhysicalBoard) -> &IndexMap<PadReference, String> {
        self.owners.get_or_init(|| {
            board.nets.iter().flat_map(|n| n.pads.iter().map(|p| (p.clone(), n.name.clone()))).collect()
        })
    }

    /// The largest clearance between a land and macro copper: the board
    /// minimum, every net's routing clearance and the hole clearance.
    fn largest_clearance(&self, board: &PhysicalBoard) -> i64 {
        *self.largest.get_or_init(|| {
            self.clearances(board)
                .values()
                .copied()
                .fold(board.rules.minimum_clearance_nm, i64::max)
                .max(board.rules.minimum_hole_clearance_nm)
                // A same-net via may not touch a land (1 nm, `lands_meet_copper`).
                .max(1)
        })
    }

    /// Each hard macro's cluster index and member set, in `board.hard_macros` order.
    fn members(&self, board: &PhysicalBoard) -> &[(usize, IndexSet<String>)] {
        self.members.get_or_init(|| {
            board
                .hard_macros
                .iter()
                .map(|hard| {
                    let index =
                        board.rigid_clusters.iter().position(|c| c.name == hard.cluster).expect("macro cluster");
                    (index, board.rigid_clusters[index].members.iter().map(|m| m.reference.clone()).collect())
                })
                .collect()
        })
    }

    /// `resolved_macro_geometry` of hard macro `index` with its anchor at `anchor`.
    fn placed_macro(&self, board: &PhysicalBoard, index: usize, anchor: &Placement) -> Result<Rc<PlacedMacro>> {
        if let Some((held, value)) = self.macros.borrow().get(&index)
            && held == anchor
        {
            return Ok(value.clone());
        }
        let hard = &board.hard_macros[index];
        let key = board.rigid_clusters[self.members(board)[index].0].anchor_reference.clone();
        let poses: Poses = [(key, anchor.clone())].into_iter().collect();
        let geometry = resolved_macro_geometry(board, hard, &poses)?;
        let mut boxes: Vec<copper_physical::Bounds> = Vec::new();
        for track in &geometry.tracks {
            boxes.push(shape(vec![track.start, track.end], track.width_nm / 2)?.bounds);
        }
        for via in &geometry.vias {
            boxes.push(shape(vec![via.position], via.size_nm.max(via.drill_nm) / 2)?.bounds);
        }
        let copper_bounds = (!boxes.is_empty()).then(|| copper_physical::Bounds {
            min_x: boxes.iter().map(|b| b.min_x).min().expect("boxes"),
            min_y: boxes.iter().map(|b| b.min_y).min().expect("boxes"),
            max_x: boxes.iter().map(|b| b.max_x).max().expect("boxes"),
            max_y: boxes.iter().map(|b| b.max_y).max().expect("boxes"),
        });
        // Copper to mechanical holes and slots, as physical DRC checks them
        // (`DRC-HOLE-CLEARANCE`; a via's copper clearing the hole also clears
        // its drill, `DRC-DRILL-SPACING`).
        let clearance = board.rules.minimum_hole_clearance_nm;
        let holes: Vec<RoundedConvexShape> = board
            .mechanical_holes
            .iter()
            .map(hole_shape)
            .chain(board.mechanical_slots.iter().map(slot_shape))
            .collect();
        let mut clears_board_holes = true;
        'holes: for hole in &holes {
            for track in &geometry.tracks {
                if !shapes_clear(&shape(vec![track.start, track.end], track.width_nm / 2)?, hole, clearance) {
                    clears_board_holes = false;
                    break 'holes;
                }
            }
            for via in &geometry.vias {
                if !shapes_clear(&shape(vec![via.position], via.size_nm.max(via.drill_nm) / 2)?, hole, clearance) {
                    clears_board_holes = false;
                    break 'holes;
                }
            }
        }
        let points: Vec<Point> = geometry.regions.iter().flat_map(|r| r.vertices.iter().copied()).collect();
        let region_bounds = (!points.is_empty()).then(|| copper_physical::Bounds {
            min_x: points.iter().map(|p| p.x_nm).min().expect("points"),
            min_y: points.iter().map(|p| p.y_nm).min().expect("points"),
            max_x: points.iter().map(|p| p.x_nm).max().expect("points"),
            max_y: points.iter().map(|p| p.y_nm).max().expect("points"),
        });
        let value = Rc::new(PlacedMacro { geometry, copper_bounds, clears_board_holes, region_bounds });
        self.macros.borrow_mut().insert(index, (anchor.clone(), value.clone()));
        Ok(value)
    }
}

/// Board-derived maps and per-pose geometry for the hole and via-array checks.
/// Every entry is a pure function of the board and one pose, so reusing it across
/// checks changes no verdict; it only avoids rebuilding the same data per pair.
struct PoseCache<'a> {
    board: &'a PhysicalBoard,
    owners: OnceCell<IndexSet<&'a str>>,
    nets: OnceCell<IndexMap<&'a PadReference, &'a str>>,
    assigned: OnceCell<IndexMap<&'a PadReference, &'a str>>,
    geometry: PoseMemo<FootprintGeometry>,
    vias: PoseMemo<Vec<Via>>,
    arrays: PoseMemo<ArrayCopper>,
}

impl<'a> PoseCache<'a> {
    fn new(board: &'a PhysicalBoard) -> Self {
        PoseCache {
            board,
            owners: OnceCell::new(),
            nets: OnceCell::new(),
            assigned: OnceCell::new(),
            geometry: RefCell::default(),
            vias: RefCell::default(),
            arrays: RefCell::default(),
        }
    }

    fn owners(&self) -> &IndexSet<&'a str> {
        self.owners.get_or_init(|| array_owners(self.board))
    }

    fn nets(&self) -> &IndexMap<&'a PadReference, &'a str> {
        self.nets.get_or_init(|| net_by_pad(self.board))
    }

    /// The pad-to-net map `footprint_holes_clear` compares nets with.
    fn assigned(&self) -> &IndexMap<&'a PadReference, &'a str> {
        self.assigned.get_or_init(|| {
            self.board.nets.iter().flat_map(|n| n.pads.iter().map(move |p| (p, n.name.as_str()))).collect()
        })
    }

    fn geometry(&self, pose: &Placement) -> Result<Rc<FootprintGeometry>> {
        memoized(&self.geometry, pose, || footprint_geometry(self.board, pose))
    }

    /// `_array_vias`: an owner's required arrays at an accepted pose.
    fn array_vias(&self, pose: &Placement) -> Result<Rc<Vec<Via>>> {
        memoized(&self.vias, pose, || {
            if !self.owners().contains(pose.reference.as_str()) {
                return Ok(Vec::new());
            }
            let poses: Poses = [(pose.reference.clone(), pose.clone())].into_iter().collect();
            via_in_pad_array_vias(self.board, Some(&poses))
        })
    }

    /// `_required_array_copper`: an owner's arrays at a pose, per owner pad, in declaration order.
    fn required_array_copper(&self, pose: &Placement) -> Result<Rc<ArrayCopper>> {
        memoized(&self.arrays, pose, || {
            let board = self.board;
            let nets = self.nets();
            let mut arrays = Vec::new();
            for rule in board.via_in_pad_rules.iter().filter(|r| r.rows.is_some() && r.pad.component == pose.reference)
            {
                let net = owner_net(nets, rule)?;
                let vias =
                    array_sites(board, rule, Some(pose))?.into_iter().map(|(_, _, site)| array_via(board, net, site));
                arrays.push((rule.pad.clone(), vias.collect()));
            }
            Ok(arrays)
        })
    }
}

/// `_array_peer_clear`: an owner's array annuli and drills against one peer's
/// lands, holes and own arrays.
fn array_peer_clear(cache: &PoseCache<'_>, vias: &[Via], peer: &Placement) -> Result<bool> {
    if vias.is_empty() {
        return Ok(true);
    }
    let board = cache.board;
    let geometry = cache.geometry(peer)?;
    let footprint = &board.footprints[&peer.footprint];
    let nets = cache.nets();
    let mut clearances: IndexMap<&str, i64> = IndexMap::new();
    for rule in &board.net_routing_rules {
        clearances.insert(rule.net.as_str(), rule.clearance_nm.unwrap_or(0));
    }
    let clearance_of = |net: Option<&str>| net.and_then(|net| clearances.get(net).copied()).unwrap_or(0);
    let minimum = board.rules.minimum_clearance_nm;
    let hole = board.rules.minimum_hole_clearance_nm;
    let peer_vias = cache.array_vias(peer)?;
    for via in vias {
        let annulus = shape(vec![via.position], via.size_nm / 2)?;
        let drill = shape(vec![via.position], via.drill_nm / 2)?;
        for (number, _, copper) in &geometry.lands {
            // Array materialization forbids contact with every foreign land,
            // including same-net lands, independently of the drilled clearance.
            if !shapes_clear(&annulus, copper, 1) {
                return Ok(false);
            }
            let net = nets.get(&PadReference::new(&peer.reference, number)).copied();
            if net != Some(via.net.as_str()) {
                let gap = minimum
                    .max(footprint.clearance_nm.unwrap_or(0))
                    .max(clearance_of(net))
                    .max(clearance_of(Some(&via.net)));
                if !shapes_clear(&annulus, copper, gap) || !shapes_clear(&drill, copper, gap.max(hole)) {
                    return Ok(false);
                }
            }
        }
        if geometry.holes.iter().any(|(item, _)| !shapes_clear(&drill, item, hole)) {
            return Ok(false);
        }
        for other in peer_vias.iter() {
            let other_drill = shape(vec![other.position], other.drill_nm / 2)?;
            if !shapes_clear(&drill, &other_drill, hole) {
                return Ok(false);
            }
            if other.net != via.net {
                let other_copper = shape(vec![other.position], other.size_nm / 2)?;
                let gap = minimum.max(clearance_of(Some(&other.net))).max(clearance_of(Some(&via.net)));
                if !shapes_clear(&annulus, &other_copper, gap)
                    || !shapes_clear(&drill, &other_copper, gap.max(hole))
                    || !shapes_clear(&annulus, &other_drill, gap.max(hole))
                {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// `_required_arrays_clear`: held owners' arrays against the candidate, and
/// a candidate owner's arrays against every held peer.
fn required_arrays_clear(cache: &PoseCache<'_>, candidate: &Placement, held: &Poses) -> Result<bool> {
    let owners = cache.owners();
    if owners.is_empty() {
        return Ok(true);
    }
    if owners.contains(candidate.reference.as_str()) {
        let vias = cache.array_vias(candidate)?;
        for (reference, other) in held {
            if *reference != candidate.reference && !array_peer_clear(cache, &vias, other)? {
                return Ok(false);
            }
        }
    }
    for (reference, pose) in held {
        if owners.contains(reference.as_str())
            && *reference != candidate.reference
            && !array_peer_clear(cache, &cache.array_vias(pose)?, candidate)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `_lands_touch_required_array`: the full array annulus cannot overlap even a same-net foreign land.
fn lands_touch_required_array(
    board: &PhysicalBoard,
    pose: &Placement,
    owner_pad: &PadReference,
    vias: &[Via],
) -> Result<bool> {
    for (pad, land) in land_shapes(board, pose) {
        if PadReference::new(&pose.reference, &pad.number) == *owner_pad {
            continue;
        }
        for via in vias {
            if !shapes_clear(&land, &shape(vec![via.position], via.size_nm / 2)?, 1) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `_required_array_lands_clear`: reserve declared through-array copper on both sides before routing.
fn required_array_lands_clear(cache: &PoseCache<'_>, candidate: &Placement, placed: &Poses) -> Result<bool> {
    let board = cache.board;
    let owners = cache.owners();
    if owners.is_empty() {
        return Ok(true);
    }
    for reference in owners {
        // The poses are `placed` with the candidate's entry set to the candidate.
        let owner = if *reference == candidate.reference {
            candidate
        } else {
            match placed.get(*reference) {
                Some(owner) => owner,
                None => continue,
            }
        };
        // Moving an owner must recheck every held neighbor; moving a neighbor
        // only needs its own lands checked against each held owner's array.
        let obstacles: Vec<&Placement> = if *reference == candidate.reference {
            placed
                .iter()
                .filter(|(key, _)| **key != candidate.reference)
                .map(|(_, pose)| pose)
                .chain(std::iter::once(candidate))
                .collect()
        } else {
            vec![candidate]
        };
        for (owner_pad, vias) in cache.required_array_copper(owner)?.iter() {
            for obstacle in &obstacles {
                if lands_touch_required_array(board, obstacle, owner_pad, vias)?
                    || lands_meet_listed_copper(board, obstacle, &[], vias, false)?
                {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// `footprint_holes_clear`: candidate and accepted peers, symmetrically on both faces.
pub fn footprint_holes_clear(board: &PhysicalBoard, candidate: &Placement, held: &Poses) -> Result<bool> {
    footprint_holes_clear_in(&PoseCache::new(board), candidate, held)
}

fn footprint_holes_clear_in(cache: &PoseCache<'_>, candidate: &Placement, held: &Poses) -> Result<bool> {
    let board = cache.board;
    if held.iter().any(|(reference, pose)| *reference != pose.reference) {
        return Ok(false);
    }
    if !required_arrays_clear(cache, candidate, held)? {
        return Ok(false);
    }
    let clearance = board.rules.minimum_hole_clearance_nm;
    let candidate_has_holes = reaches_other_side(board, candidate);
    let mut candidate_geometry = None;
    if candidate_has_holes {
        let geometry = cache.geometry(candidate)?;
        let own = board
            .component_hole_clearances
            .iter()
            .find(|r| r.reference == candidate.reference)
            .map_or(clearance, |r| r.clearance_nm);
        if geometry
            .holes
            .iter()
            .filter(|(_, kind)| *kind == PadKind::NonPlatedThroughHole)
            .any(|(hole, _)| geometry.copper.iter().any(|pad| !shapes_clear(hole, pad, own)))
        {
            return Ok(false);
        }
        candidate_geometry = Some(geometry);
    }
    for (reference, other) in held {
        if *reference == candidate.reference {
            continue;
        }
        if !candidate_has_holes && !reaches_other_side(board, other) {
            continue;
        }
        if candidate_geometry.is_none() {
            candidate_geometry = Some(cache.geometry(candidate)?);
        }
        let assigned = cache.assigned();
        let geometry = candidate_geometry.as_ref().expect("candidate geometry");
        let other_geometry = cache.geometry(other)?;
        let reach = clearance.max(board.rules.minimum_clearance_nm).max(1);
        if !geometry.envelope.intersects_expanded(other_geometry.envelope, reach) {
            continue;
        }
        if candidate.side != other.side {
            // A part on the other side leaves the opposite lands free: they are soldered too.
            if !drills_clear_courtyard(&geometry.opposite, board, other)?
                || !drills_clear_courtyard(&other_geometry.opposite, board, candidate)?
            {
                return Ok(false);
            }
            for (a_number, a_layer, a_shape) in &geometry.lands {
                for (b_number, b_layer, b_shape) in &other_geometry.lands {
                    if a_layer.is_some() && b_layer.is_some() && a_layer != b_layer {
                        continue;
                    }
                    let a_net = assigned.get(&PadReference::new(&candidate.reference, a_number));
                    let b_net = assigned.get(&PadReference::new(&other.reference, b_number));
                    if a_net.is_some() && a_net == b_net {
                        continue;
                    }
                    if !shapes_clear(a_shape, b_shape, board.rules.minimum_clearance_nm) {
                        return Ok(false);
                    }
                }
            }
        }
        if !geometry.holes.is_empty()
            && (!drills_clear_courtyard(&geometry.holes, board, other)?
                || geometry
                    .holes
                    .iter()
                    .any(|(hole, _)| other_geometry.copper.iter().any(|pad| !shapes_clear(hole, pad, clearance))))
        {
            return Ok(false);
        }
        if !other_geometry.holes.is_empty()
            && (!drills_clear_courtyard(&other_geometry.holes, board, candidate)?
                || other_geometry
                    .holes
                    .iter()
                    .any(|(hole, _)| geometry.copper.iter().any(|pad| !shapes_clear(hole, pad, clearance))))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The `PlacementPlannerOptions` fields the hard predicates read.
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    pub edge_clearance_nm: i64,
    pub component_clearance_nm: i64,
    pub auto_pair_corridors: bool,
    /// Session locks: these poses must not change.
    pub fixed_references: IndexSet<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            edge_clearance_nm: EDGE_CLEARANCE_NM,
            component_clearance_nm: COMPONENT_CLEARANCE_NM,
            auto_pair_corridors: true,
            fixed_references: IndexSet::new(),
        }
    }
}

/// The hard placement predicates for one board and policy, with the
/// board-derived inputs (rules, gap policy, derived corridors) computed once.
pub struct Checker<'a> {
    pub board: &'a PhysicalBoard,
    pub policy: Policy,
    rules: IndexMap<&'a str, &'a ComponentPlacementRule>,
    known: IndexSet<&'a str>,
    explicit_gaps: IndexMap<&'a str, Option<i64>>,
    internal_gaps: IndexMap<(&'a str, &'a str), i64>,
    corridors: std::cell::OnceCell<Result<Vec<ReservedCorridor>>>,
    automatic: std::cell::OnceCell<Result<Vec<ReservedCorridor>>>,
    /// Hard-macro data shared by every check of this checker.
    macros: MacroCache,
}

impl<'a> Checker<'a> {
    pub fn new(board: &'a PhysicalBoard, policy: Policy) -> Self {
        let mut internal_gaps: IndexMap<(&str, &str), i64> = IndexMap::new();
        for cluster in &board.rigid_clusters {
            let Some(value) = cluster.internal_clearance_nm else { continue };
            for (index, first) in cluster.members.iter().enumerate() {
                for second in &cluster.members[index + 1..] {
                    let pair = ordered_pair(&first.reference, &second.reference);
                    let entry = internal_gaps.entry(pair).or_insert(0);
                    *entry = (*entry).max(value);
                }
            }
        }
        Checker {
            board,
            policy,
            rules: rules(board),
            known: board.placements.iter().map(|p| p.reference.as_str()).collect(),
            explicit_gaps: board
                .placement_rules
                .iter()
                .map(|r| (r.reference.as_str(), r.additional_courtyard_gap_nm))
                .collect(),
            internal_gaps,
            corridors: std::cell::OnceCell::new(),
            automatic: std::cell::OnceCell::new(),
            macros: MacroCache::default(),
        }
    }

    /// The placement rule of a component.
    pub fn rule(&self, reference: &str) -> Option<&'a ComponentPlacementRule> {
        self.rules.get(reference).copied()
    }

    /// `reserved_corridors(board).corridors`, derived once.
    pub fn reserved_corridors(&self) -> Result<&[ReservedCorridor]> {
        match self.corridors.get_or_init(|| reserved_corridors(self.board)) {
            Ok(corridors) => Ok(corridors),
            Err(error) => Err(error.clone()),
        }
    }

    /// `automatic_pair_corridors(board)`, derived once.
    pub fn automatic_pair_corridors(&self) -> Result<&[ReservedCorridor]> {
        match self.automatic.get_or_init(|| automatic_pair_corridors(self.board)) {
            Ok(corridors) => Ok(corridors),
            Err(error) => Err(error.clone()),
        }
    }

    /// `component_pair_courtyard_gap_nm` with an explicit fallback.
    pub fn courtyard_gap(&self, first: &str, second: &str, fallback: i64) -> Result<i64> {
        if first == second || !self.known.contains(first) || !self.known.contains(second) {
            return Err(Error::Value("courtyard gap requires two distinct physical components".to_owned()));
        }
        let (a, b) =
            (self.explicit_gaps.get(first).copied().flatten(), self.explicit_gaps.get(second).copied().flatten());
        if let Some(gap) = self.internal_gaps.get(&ordered_pair(first, second)) {
            return Ok((*gap).max(a.unwrap_or(0)).max(b.unwrap_or(0)));
        }
        Ok(a.unwrap_or(fallback).max(b.unwrap_or(fallback)))
    }

    /// `_legal`: one candidate pose against the accepted placements.
    pub fn legal(
        &self,
        candidate: &Placement,
        placed: &Poses,
        cluster_keepouts: Option<&[CopperKeepout]>,
    ) -> Result<bool> {
        self.legal_with(candidate, placed, cluster_keepouts, true, &PoseCache::new(self.board))
    }

    /// `legal` for a candidate already known to pass `legal(candidate, {}, None)`.
    /// The checks that read only the candidate (orientation, side, board material,
    /// screw heads, region, keepouts, corridors, board copper keepouts) cannot fail
    /// again, so this evaluates only what `placed` can change. The verdict equals
    /// `legal(candidate, placed, cluster_keepouts)`.
    fn legal_against(
        &self,
        candidate: &Placement,
        placed: &Poses,
        cluster_keepouts: Option<&[CopperKeepout]>,
        cache: &PoseCache<'_>,
    ) -> Result<bool> {
        self.legal_with(candidate, placed, cluster_keepouts, false, cache)
    }

    fn legal_with(
        &self,
        candidate: &Placement,
        placed: &Poses,
        cluster_keepouts: Option<&[CopperKeepout]>,
        candidate_checks: bool,
        cache: &PoseCache<'_>,
    ) -> Result<bool> {
        let board = self.board;
        let rule = self.rule(&candidate.reference);
        if candidate_checks {
            let allowed = match rule {
                Some(rule) => match &rule.fixed_rotation_degrees {
                    Some(rotation) => *rotation == candidate.rotation_degrees,
                    None => rule.allowed_orientations.contains(&candidate.rotation_degrees),
                },
                None => [0, 90, 180, 270].iter().any(|v| Decimal::from_i64(*v) == candidate.rotation_degrees),
            };
            if !allowed {
                return Ok(false);
            }
            if rule.and_then(|r| r.side).is_some_and(|side| side != candidate.side) {
                return Ok(false);
            }
        }
        let polygon = placement_polygon(board, candidate);
        // Reject local courtyard collisions before expensive board/cutout checks.
        for other in placed.values().filter(|o| o.side == candidate.side) {
            let gap = self.courtyard_gap(&candidate.reference, &other.reference, self.policy.component_clearance_nm)?;
            if courtyards_too_close(&polygon, &placement_polygon(board, other), gap) {
                return Ok(false);
            }
        }
        if !footprint_holes_clear_in(cache, candidate, placed)? {
            return Ok(false);
        }
        if !required_array_lands_clear(cache, candidate, placed)? {
            return Ok(false);
        }
        if candidate_checks {
            let edge = rule.and_then(|r| r.edge_clearance_nm).unwrap_or(self.policy.edge_clearance_nm);
            let outline = &board.outline;
            let inside = if !board.body_overhangs.is_empty() {
                body_in_material(board, candidate, &shape(polygon.clone(), 0)?, edge)?
            } else if outline.circular_boundary.is_some()
                || outline.boundary_path.is_some()
                || !outline.cutouts.is_empty()
                || !board.mechanical_holes.is_empty()
                || !board.mechanical_slots.is_empty()
            {
                shape_in_board(board, &shape(polygon.clone(), 0)?, edge, 0)?
            } else {
                polygon_inside(&polygon, &outline.vertices, edge)
            };
            if !inside {
                return Ok(false);
            }
        }
        if (!board.body_overhangs.is_empty()
            || !board.assembly_envelopes.is_empty()
            || !board.assembly_access.is_empty())
            && !assembly_pose_legal(board, candidate, &polygon, placed)?
        {
            return Ok(false);
        }
        for hole in board.mechanical_holes.iter().filter(|h| candidate_checks && h.head_clearance_radius_nm != 0) {
            if !shapes_clear(
                &shape(polygon.clone(), 0)?,
                &shape(vec![hole.position], hole.head_clearance_radius_nm)?,
                1,
            ) {
                return Ok(false);
            }
        }
        if let Some(name) = rule.and_then(|r| r.region.as_ref()).filter(|_| candidate_checks) {
            let region = board.regions.iter().find(|r| r.name == *name).expect("validated region");
            if region.side.is_some_and(|side| side != candidate.side) {
                return Ok(false);
            }
            if !polygon_inside(&polygon, &region.outline.vertices, 0) {
                return Ok(false);
            }
        }
        if !board.hard_macros.is_empty() {
            for (index, (cluster, members)) in self.macros.members(board).iter().enumerate() {
                let cluster = &board.rigid_clusters[*cluster];
                // The macro's frame is its anchor's pose: the candidate's when
                // it is the anchor, else the held one.
                let anchor = if candidate.reference == cluster.anchor_reference {
                    candidate
                } else {
                    match placed.get(&cluster.anchor_reference) {
                        Some(anchor) => anchor,
                        None => continue,
                    }
                };
                let outsiders: Vec<&Placement> = if members.contains(candidate.reference.as_str()) {
                    placed.iter().filter(|(r, _)| !members.contains(r.as_str())).map(|(_, p)| p).collect()
                } else {
                    vec![candidate]
                };
                let placed_macro = self.macros.placed_macro(board, index, anchor)?;
                // A macro's own copper moves with its anchor: it must clear the
                // board's mechanical holes and slots wherever the anchor goes.
                if candidate.reference == cluster.anchor_reference {
                    if !placed_macro.clears_board_holes {
                        return Ok(false);
                    }
                    // Nor may it meet another placed macro's reservations, or
                    // that macro's copper its own, as hard-macro acceptance
                    // checks them.
                    for (other, (other_cluster, _)) in self.macros.members(board).iter().enumerate() {
                        let other_anchor = &board.rigid_clusters[*other_cluster].anchor_reference;
                        if other == index || *other_anchor == candidate.reference {
                            continue;
                        }
                        let Some(other_pose) = placed.get(other_anchor) else { continue };
                        let other_macro = self.macros.placed_macro(board, other, other_pose)?;
                        let (own, theirs) = (&placed_macro.geometry, &other_macro.geometry);
                        // Disjoint boxes cannot meet; the exact check decides the rest.
                        if (boxes_meet(placed_macro.copper_bounds, other_macro.region_bounds)
                            && copper_meets_regions(board, &own.tracks, &own.vias, &theirs.regions)?.is_some())
                            || (boxes_meet(other_macro.copper_bounds, placed_macro.region_bounds)
                                && copper_meets_regions(board, &theirs.tracks, &theirs.vias, &own.regions)?.is_some())
                        {
                            return Ok(false);
                        }
                    }
                }
                let geometry = &placed_macro.geometry;
                for region in &geometry.regions {
                    for outsider in &outsiders {
                        if region.layers.contains(&side_layer(outsider.side))
                            && polygons_too_close(&placement_polygon(board, outsider), &region.vertices, 0)
                        {
                            return Ok(false);
                        }
                    }
                }
                for outsider in &outsiders {
                    if lands_meet_placed_macro(board, &self.macros, outsider, &placed_macro)? {
                        return Ok(false);
                    }
                }
            }
        }
        if candidate_checks {
            for keepout in &board.keepouts {
                if keepout_blocks(board, keepout, candidate, &polygon) {
                    return Ok(false);
                }
            }
            // An authored fixed pose on the other side is the author's call.
            let movable = rule.is_none_or(|r| r.fixed_position.is_none());
            for corridor in self.reserved_corridors()? {
                if corridor.terminal_references.contains(&candidate.reference) {
                    continue;
                }
                let blocked = if movable {
                    corridor.blocks(board, candidate, &polygon)
                } else {
                    keepout_blocks(board, &corridor.keepout, candidate, &polygon)
                };
                if blocked {
                    return Ok(false);
                }
            }
            if self.policy.auto_pair_corridors && movable {
                // Movable parts only: an authored fixed pose is the author's call.
                for corridor in self.automatic_pair_corridors()? {
                    if !corridor.terminal_references.contains(&candidate.reference)
                        && corridor.blocks(board, candidate, &polygon)
                    {
                        return Ok(false);
                    }
                }
            }
        }
        let resolved;
        let cluster_keepouts = match cluster_keepouts {
            Some(keepouts) => keepouts,
            None if board.rigid_clusters.is_empty() => &[],
            None => {
                // The anchors' poses: `placed` with the candidate's entry set to the candidate.
                resolved = copper_pcb::keepouts::resolved_cluster_keepouts_by(board, |reference| {
                    if reference == candidate.reference { Some(candidate) } else { placed.get(reference) }
                });
                &resolved[..]
            }
        };
        let candidate_layer = side_layer(candidate.side);
        let board_keepouts: &[CopperKeepout] = if candidate_checks { &board.copper_keepouts } else { &[] };
        for keepout in board_keepouts.iter().chain(cluster_keepouts.iter()) {
            if keepout.block_footprints
                && keepout.layers.contains(&candidate_layer)
                && polygons_too_close(&polygon, &keepout.vertices, 0)
            {
                return Ok(false);
            }
            if keepout.block_pads && lands_meet_keepout(board, candidate, keepout)? {
                return Ok(false);
            }
        }
        let footprint = &board.footprints[&candidate.footprint];
        for other in placed.values().filter(|o| o.side == candidate.side) {
            let other_footprint = &board.footprints[&other.footprint];
            if other_footprint.keepouts.is_empty() && footprint.keepouts.is_empty() {
                continue;
            }
            let other_polygon = placement_polygon(board, other);
            for local in other_footprint.keepouts.iter().filter(|k| k.block_footprints) {
                let area: Vec<Point> = local.vertices.iter().map(|p| transformed_local_point(other, *p)).collect();
                if polygons_too_close(&polygon, &area, 0) {
                    return Ok(false);
                }
            }
            for local in footprint.keepouts.iter().filter(|k| k.block_footprints) {
                let area: Vec<Point> = local.vertices.iter().map(|p| transformed_local_point(candidate, *p)).collect();
                if polygons_too_close(&other_polygon, &area, 0) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// `placement_solution_is_hard_legal`.
    pub fn placement_solution_is_hard_legal(&self, placements: &Poses) -> Result<bool> {
        let board = self.board;
        let original = placement_map(board);
        if placements.len() != original.len() || !placements.keys().all(|k| original.contains_key(k)) {
            return Ok(false);
        }
        if placements
            .iter()
            .any(|(reference, item)| item.reference != *reference || item.footprint != original[reference].footprint)
        {
            return Ok(false);
        }
        if !cluster_placement_matches(board, placements)? {
            return Ok(false);
        }
        if self.policy.fixed_references.iter().any(|r| placements.get(r) != original.get(r)) {
            return Ok(false);
        }
        for rule in &board.placement_rules {
            let pose = &placements[&rule.reference];
            if rule.fixed_position.is_some_and(|p| p != pose.position) {
                return Ok(false);
            }
            if rule.fixed_rotation_degrees.as_ref().is_some_and(|r| *r != pose.rotation_degrees) {
                return Ok(false);
            }
        }
        let keepouts = resolved_cluster_keepouts(board, placements);
        let mut accepted: Poses = IndexMap::new();
        let mut references: Vec<&String> = placements.keys().collect();
        references.sort();
        for reference in references {
            let candidate = &placements[reference];
            if !self.legal(candidate, &accepted, Some(&keepouts))? {
                return Ok(false);
            }
            accepted.insert(reference.clone(), candidate.clone());
        }
        Ok(true)
    }

    /// `placement_solution_is_legal`: hard rules plus every relative rule.
    pub fn placement_solution_is_legal(&self, placements: &Poses) -> Result<bool> {
        Ok(self.placement_solution_is_hard_legal(placements)? && relative_penalty(self.board, placements)? == 0)
    }
}

fn ordered_pair<'b>(first: &'b str, second: &'b str) -> (&'b str, &'b str) {
    if first <= second { (first, second) } else { (second, first) }
}

/// `_legal` at the planner's default options.
pub fn legal(
    candidate: &Placement,
    placed: &Poses,
    board: &PhysicalBoard,
    cluster_keepouts: Option<&[CopperKeepout]>,
) -> Result<bool> {
    Checker::new(board, Policy::default()).legal(candidate, placed, cluster_keepouts)
}

pub fn target_point(board: &PhysicalBoard, placements: &Poses, target: &PlacementTarget) -> Result<Option<Point>> {
    let Some(placement) = placements.get(&target.reference) else { return Ok(None) };
    let Some(pad) = &target.pad else { return Ok(Some(placement.position)) };
    let Some(land) = board.footprints[&placement.footprint].pads.iter().find(|p| p.number == *pad) else {
        return Err(Error::Value(format!(
            "component {} has no pad {}",
            copper_json::python_str_repr(&placement.reference),
            copper_json::python_str_repr(pad)
        )));
    };
    Ok(Some(transformed_local_point(placement, land.position)))
}

pub fn rounded_distance(a: Point, b: Point) -> i64 {
    round_int(hypot((a.x_nm - b.x_nm) as f64, (a.y_nm - b.y_nm) as f64))
}

fn rule_points(board: &PhysicalBoard, placements: &Poses, rule: &RelativePlacementRule) -> Result<Option<Vec<Point>>> {
    let mut points = Vec::new();
    for target in &rule.targets {
        match target_point(board, placements, target)? {
            Some(point) => points.push(point),
            None => return Ok(None),
        }
    }
    Ok(Some(points))
}

/// `_relative_penalty`: the weighted excess of every relative rule.
pub fn relative_penalty(board: &PhysicalBoard, placements: &Poses) -> Result<i64> {
    let mut total = 0;
    for rule in &board.relative_rules {
        let Some(points) = rule_points(board, placements, rule)? else { continue };
        match rule.kind {
            RelativePlacementKind::MaxDistance | RelativePlacementKind::MinDistance => {
                let limit = rule.distance_nm.unwrap_or(0);
                for pair in points.windows(2) {
                    let distance = rounded_distance(pair[0], pair[1]);
                    let excess = if rule.kind == RelativePlacementKind::MaxDistance {
                        distance - limit
                    } else {
                        limit - distance
                    };
                    total += excess.max(0) * rule.weight;
                }
            }
            RelativePlacementKind::Align => {
                let values: Vec<i64> =
                    points.iter().map(|p| if rule.axis == Some(AlignmentAxis::X) { p.x_nm } else { p.y_nm }).collect();
                let span = values.iter().max().expect("targets") - values.iter().min().expect("targets");
                total += (span - rule.tolerance_nm).max(0) * rule.weight;
            }
        }
    }
    Ok(total)
}

pub fn mm_text(value_nm: i64) -> String {
    let millimetres = Decimal::from_i64(value_nm).div(&Decimal::from_i64(1_000_000)).expect("finite length");
    copper_units::Quantity::of(copper_units::Dimension::Length, &millimetres, "mm").expect("a length in mm").to_string()
}

/// One `relative_placement_violations` record.
#[derive(Clone, Debug, PartialEq)]
pub struct RelativeViolation {
    pub rule_index: usize,
    pub kind: RelativePlacementKind,
    pub targets: Vec<PlacementTarget>,
    pub references: Vec<String>,
    /// Distance rules: the pair index, actual distance and limit.
    pub pair_index: Option<usize>,
    /// The actual distance, or the actual span of an alignment.
    pub actual_nm: i64,
    /// The distance limit, or the alignment tolerance.
    pub limit_nm: i64,
    pub axis: Option<AlignmentAxis>,
    pub excess_nm: i64,
    pub message: String,
}

/// `relative_placement_violations`: every violated relative rule, in rule order.
pub fn relative_placement_violations(board: &PhysicalBoard, placements: &Poses) -> Result<Vec<RelativeViolation>> {
    let mut violations = Vec::new();
    for (rule_index, rule) in board.relative_rules.iter().enumerate() {
        let Some(points) = rule_points(board, placements, rule)? else { continue };
        match rule.kind {
            RelativePlacementKind::MaxDistance | RelativePlacementKind::MinDistance => {
                let limit = rule.distance_nm.unwrap_or(0);
                for (index, pair) in points.windows(2).enumerate() {
                    let actual = rounded_distance(pair[0], pair[1]);
                    let maximum = rule.kind == RelativePlacementKind::MaxDistance;
                    let amount = if maximum { actual - limit } else { limit - actual }.max(0);
                    if amount == 0 {
                        continue;
                    }
                    let (left, right) = (&rule.targets[index], &rule.targets[index + 1]);
                    violations.push(RelativeViolation {
                        rule_index,
                        kind: rule.kind,
                        targets: rule.targets.clone(),
                        references: vec![left.reference.clone(), right.reference.clone()],
                        pair_index: Some(index),
                        actual_nm: actual,
                        limit_nm: limit,
                        axis: None,
                        excess_nm: amount,
                        message: format!(
                            "{} to {}: {} distance {}, actual {}",
                            left.reference,
                            right.reference,
                            if maximum { "maximum" } else { "minimum" },
                            mm_text(limit),
                            mm_text(actual)
                        ),
                    });
                }
            }
            RelativePlacementKind::Align => {
                let values: Vec<i64> =
                    points.iter().map(|p| if rule.axis == Some(AlignmentAxis::X) { p.x_nm } else { p.y_nm }).collect();
                let actual = values.iter().max().expect("targets") - values.iter().min().expect("targets");
                let amount = (actual - rule.tolerance_nm).max(0);
                if amount != 0 {
                    let references: Vec<String> = rule.targets.iter().map(|t| t.reference.clone()).collect();
                    let message = format!(
                        "{}: {} alignment tolerance {}, actual span {}",
                        references.join(", "),
                        rule.axis.map_or("axis", AlignmentAxis::value),
                        mm_text(rule.tolerance_nm),
                        mm_text(actual)
                    );
                    violations.push(RelativeViolation {
                        rule_index,
                        kind: rule.kind,
                        targets: rule.targets.clone(),
                        references,
                        pair_index: None,
                        actual_nm: actual,
                        limit_nm: rule.tolerance_nm,
                        axis: rule.axis,
                        excess_nm: amount,
                        message,
                    });
                }
            }
        }
    }
    Ok(violations)
}

/// The `message` of each `relative_placement_violations` record.
pub fn relative_violation_messages(board: &PhysicalBoard, placements: &Poses) -> Result<Vec<String>> {
    Ok(relative_placement_violations(board, placements)?.into_iter().map(|v| v.message).collect())
}

/// `placement_solution_is_hard_legal` at the default options.
pub fn placement_solution_is_hard_legal(board: &PhysicalBoard, placements: &Poses) -> Result<bool> {
    Checker::new(board, Policy::default()).placement_solution_is_hard_legal(placements)
}

/// `placement_solution_is_legal`: hard rules plus every relative rule.
pub fn placement_solution_is_legal(board: &PhysicalBoard, placements: &Poses) -> Result<bool> {
    Checker::new(board, Policy::default()).placement_solution_is_legal(placements)
}

/// `placement_rejection_reasons`: why a pose is rejected, by the planner's own predicates.
pub fn placement_rejection_reasons(board: &PhysicalBoard, placements: &Poses) -> Result<Vec<String>> {
    rejection_reasons(board, placements, None, None)
}

/// The pair verdicts of earlier `placement_rejection_reasons_with` calls on
/// layouts of one board: whether two parts, each at a given pose, pass the
/// drill and the courtyard checks against each other. A verdict depends on the
/// two poses and on nothing else that changes between layouts, so a layout
/// that moves one part re-checks only the pairs that part is in.
///
/// A memo belongs to one board apart from its poses: `clear` it when the
/// footprints, rules, nets or macros change. A rigid unit's private copper
/// follows its anchor, so every verdict is dropped when a member of a rigid
/// unit has moved since the last call.
#[derive(Default)]
pub struct ReasonMemo {
    pairs: std::collections::BTreeMap<String, std::collections::BTreeMap<String, PairVerdict>>,
    /// Whether a part may stand at a pose with nothing else placed. That
    /// reads the pose and the reserved corridors, which follow their
    /// terminals: the verdicts are dropped when `corridors` changes.
    alone: std::collections::BTreeMap<String, (Placement, bool)>,
    corridors: String,
    /// The poses of the rigid units' members at the last call.
    rigid: Vec<Placement>,
}

struct PairVerdict {
    first: Placement,
    second: Placement,
    holes_clear: Option<bool>,
    courtyards_clear: Option<bool>,
}

impl ReasonMemo {
    pub fn clear(&mut self) {
        self.pairs.clear();
        self.alone.clear();
        self.corridors.clear();
        self.rigid.clear();
    }

    /// The verdict slot of (`first`, `second`) at these poses, emptied when either pose changed.
    fn slot(&mut self, first: &Placement, second: &Placement) -> &mut PairVerdict {
        let slot =
            self.pairs.entry(first.reference.clone()).or_default().entry(second.reference.clone()).or_insert_with(
                || PairVerdict {
                    first: first.clone(),
                    second: second.clone(),
                    holes_clear: None,
                    courtyards_clear: None,
                },
            );
        if slot.first != *first || slot.second != *second {
            *slot =
                PairVerdict { first: first.clone(), second: second.clone(), holes_clear: None, courtyards_clear: None };
        }
        slot
    }
}

/// `placement_rejection_reasons`, keeping pair verdicts in `memo` between
/// calls on layouts of the same board. The reasons are the same.
pub fn placement_rejection_reasons_with(
    board: &PhysicalBoard,
    placements: &Poses,
    memo: &mut ReasonMemo,
) -> Result<Vec<String>> {
    rejection_reasons(board, placements, None, Some(memo))
}

/// The rejection reasons that involve only the parts in `only`: each part's
/// own pose, the pairs among them and the relative rules that name no other
/// part. Empty when those parts are legal among themselves, whatever the
/// other parts do. An editor uses it for the source-fixed parts, whose poses
/// are design intent, while unlocked parts are seeds the placer may move.
pub fn rejection_reasons_among(
    board: &PhysicalBoard,
    placements: &Poses,
    only: &std::collections::BTreeSet<String>,
) -> Result<Vec<String>> {
    rejection_reasons(board, placements, Some(only), None)
}

fn rejection_reasons(
    board: &PhysicalBoard,
    placements: &Poses,
    only: Option<&std::collections::BTreeSet<String>>,
    memo: Option<&mut ReasonMemo>,
) -> Result<Vec<String>> {
    // Without a memo every pair is computed: the same code path, with nothing to find.
    let mut scratch = ReasonMemo::default();
    let memo = memo.unwrap_or(&mut scratch);
    let rigid: std::collections::BTreeSet<&str> =
        board.rigid_clusters.iter().flat_map(|c| c.members.iter().map(|m| m.reference.as_str())).collect();
    // One checker and pose cache for every pair below: rules, gaps, derived corridors
    // and each component's hole and via-array geometry are computed once.
    let checker = Checker::new(board, Policy::default());
    let cache = PoseCache::new(board);
    if checker.placement_solution_is_legal(placements)? {
        return Ok(Vec::new());
    }
    let original = placement_map(board);
    if placements.len() != original.len() || !placements.keys().all(|k| original.contains_key(k)) {
        return Ok(vec!["component inventory differs from physical source".to_owned()]);
    }
    let mut errors: Vec<String> = copper_pcb::hard_macros::cluster_edge_opening_rejections(board, placements)?;
    let corridors = format!("{:?}{:?}", checker.reserved_corridors()?, checker.automatic_pair_corridors()?);
    if memo.corridors != corridors {
        memo.alone.clear();
        memo.corridors = corridors;
    }
    let mut rigid_poses: Vec<Placement> =
        placements.values().filter(|pose| rigid.contains(pose.reference.as_str())).cloned().collect();
    rigid_poses.sort_by(|a, b| a.reference.cmp(&b.reference));
    if memo.rigid != rigid_poses {
        memo.pairs.clear();
        memo.alone.clear();
        memo.rigid = rigid_poses;
    }
    let mut sorted: Vec<(&String, &Placement)> =
        placements.iter().filter(|(reference, _)| only.is_none_or(|only| only.contains(*reference))).collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let all_rules = rules(board);
    let empty: Poses = IndexMap::new();
    for (reference, pose) in &sorted {
        if !footprint_holes_clear_in(&cache, pose, &empty)? {
            errors.push(format!("{reference}: own non-plated drill violates pad clearance"));
        }
        for (other_reference, other) in &sorted {
            if other_reference >= reference {
                continue;
            }
            let known = memo.slot(pose, other).holes_clear;
            let clear = match known {
                Some(clear) => clear,
                None => {
                    let single: Poses = [((*other_reference).clone(), (*other).clone())].into_iter().collect();
                    let clear = footprint_holes_clear_in(&cache, pose, &single)?;
                    memo.slot(pose, other).holes_clear = Some(clear);
                    clear
                }
            };
            if !clear {
                errors.push(format!(
                    "{reference} / {other_reference}: footprint drill or required via array violates courtyard/copper clearance"
                ));
            }
        }
        let rule = all_rules.get(reference.as_str()).copied();
        if let Some(rule) = rule {
            if rule.fixed_position.is_some_and(|p| p != pose.position) {
                errors.push(format!("{reference}: source constraint fixes its position"));
            }
            if rule.fixed_rotation_degrees.as_ref().is_some_and(|r| *r != pose.rotation_degrees) {
                errors.push(format!("{reference}: source constraint fixes its rotation"));
            }
            if let Some(side) = rule.side
                && pose.side != side
            {
                errors.push(format!("{reference}: source constraint fixes side {}", side.value()));
            }
        }
        if !allowed_orientations(board, reference).contains(&pose.rotation_degrees) {
            errors.push(format!("{reference}: rotation {} is not allowed", pose.rotation_degrees.to_sci_string()));
        }
        let polygon = placement_polygon(board, pose);
        let body = shape(polygon.clone(), 0)?;
        let clearance = rule.and_then(|r| r.edge_clearance_nm).unwrap_or(EDGE_CLEARANCE_NM);
        if !body_in_material(board, pose, &body, clearance)? {
            errors.push(format!("{reference}: courtyard violates board material/cutout clearance ({clearance} nm)"));
        }
        for hole in &board.mechanical_holes {
            if !shapes_clear(&body, &hole_shape(hole), 1) {
                errors.push(format!("{reference}: courtyard intersects hole {}", hole.id));
            }
            if hole.head_clearance_radius_nm != 0
                && !shapes_clear(&body, &shape(vec![hole.position], hole.head_clearance_radius_nm)?, 1)
            {
                errors.push(format!("{reference}: courtyard intersects screw-head clearance {}", hole.id));
            }
        }
        // `assembly_pose_legal` reads the other poses only for tool-access regions.
        let others: Poses = if board.assembly_access.is_empty() {
            IndexMap::new()
        } else {
            placements
                .iter()
                .filter(|(k, _)| *k != *reference && only.is_none_or(|only| only.contains(*k)))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        if !assembly_pose_legal(board, pose, &polygon, &others)? {
            let height = component_height(board, pose);
            let limits: Vec<String> = board
                .assembly_envelopes
                .iter()
                .filter(|e| {
                    e.side == pose.side
                        && polygons_too_close(&polygon, &e.outline.vertices, 0)
                        && height.is_none_or(|h| h > e.maximum_height_nm)
                })
                .map(|e| format!("{} ≤ {} nm", e.id, e.maximum_height_nm))
                .collect();
            if limits.is_empty() {
                errors.push(format!(
                    "{reference}: assembly-access or original-board pad clearance conflict (body overhang never waives copper)"
                ));
            } else {
                let height = height.map_or_else(|| "unknown".to_owned(), |h| format!("{h} nm"));
                errors.push(format!("{reference}: component height {height} violates enclosure {}", limits.join(", ")));
            }
        }
        let known = memo.alone.get(reference.as_str()).filter(|(at, _)| at == *pose).map(|(_, legal)| *legal);
        let legal_alone = match known {
            Some(legal) => legal,
            None => {
                let legal = checker.legal_with(pose, &empty, None, true, &cache)?;
                memo.alone.insert((*reference).clone(), ((*pose).clone(), legal));
                legal
            }
        };
        if !legal_alone {
            let prefix = format!("{reference}:");
            if !errors.iter().any(|e| e.starts_with(&prefix)) {
                let mut names: Vec<String> = board
                    .keepouts
                    .iter()
                    .filter(|k| {
                        k.side.is_none_or(|side| side == pose.side)
                            && polygons_too_close(&polygon, &k.outline.vertices, 0)
                    })
                    .map(|k| k.name.clone())
                    .collect();
                for corridor in checker.reserved_corridors()? {
                    if !corridor.terminal_references.contains(reference)
                        && keepout_blocks(board, &corridor.keepout, pose, &polygon)
                    {
                        names.push(corridor.keepout.name.clone());
                    }
                }
                if let Some(region) = rule.and_then(|r| r.region.as_ref()) {
                    names.push(region.clone());
                }
                names.extend(
                    board
                        .copper_keepouts
                        .iter()
                        .filter(|k| k.block_footprints && polygons_too_close(&polygon, &k.vertices, 0))
                        .map(|k| k.id.clone()),
                );
                let names = if names.is_empty() { "macro boundary".to_owned() } else { names.join(", ") };
                errors.push(format!("{reference}: pose violates region/keepout {names}"));
            }
        } else {
            for (other_reference, other) in &sorted {
                if other_reference >= reference || other.side != pose.side {
                    continue;
                }
                let known = memo.slot(pose, other).courtyards_clear;
                let clear = match known {
                    Some(clear) => clear,
                    None => {
                        let single: Poses = [((*other_reference).clone(), (*other).clone())].into_iter().collect();
                        // This branch runs only after `legal(pose, {}, None)` passed.
                        let clear = checker.legal_against(pose, &single, None, &cache)?;
                        memo.slot(pose, other).courtyards_clear = Some(clear);
                        clear
                    }
                };
                if !clear {
                    errors.push(format!(
                        "{reference} / {other_reference}: courtyard or footprint keepout clearance conflict"
                    ));
                }
            }
        }
    }
    if !cluster_placement_matches(board, placements)? {
        errors.push("rigid cluster/hard-macro member poses must move together".to_owned());
    }
    if let Some(only) = only {
        errors.extend(
            relative_placement_violations(board, placements)?
                .into_iter()
                .filter(|violation| violation.references.iter().all(|reference| only.contains(reference)))
                .map(|violation| violation.message),
        );
    } else if relative_penalty(board, placements)? != 0 {
        let named = relative_violation_messages(board, placements)?;
        if named.is_empty() {
            errors.push("relative placement constraint (alignment/distance) is not satisfied".to_owned());
        } else {
            errors.extend(named);
        }
    }
    let mut unique: Vec<String> = Vec::new();
    for error in errors {
        if !unique.contains(&error) {
            unique.push(error);
        }
    }
    if unique.is_empty() && only.is_none() {
        unique.push("pose violates a represented physical constraint".to_owned());
    }
    Ok(unique)
}

#[cfg(test)]
#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod test_boards;

#[cfg(test)]
mod macro_cache_tests {
    use super::test_boards::*;
    use super::*;
    use copper_physical::CopperLayer::{Back, Front};
    use copper_physical::footprint::footprint_geometry_digest;

    /// A one-pad anchor `A` carrying a macro with a track and a via, and a
    /// two-pad part `C` to move around it.
    fn fixture() -> PhysicalBoard {
        let fp = one_pad();
        let cap = footprint("cap", vec![pad("1", -0.6, 0.0, 0.5, 0.5), pad("2", 0.6, 0.0, 0.5, 0.5)], 1.8, 1.0);
        let mut board = board(
            "macro-cache",
            40.0,
            30.0,
            vec![fp.clone(), cap.clone()],
            vec![placement("A", &fp.name, 10.0, 10.0), placement("C", &cap.name, 30.0, 20.0)],
            vec![net("A_NET", &[("A", "1")]), net("C_NET", &[("C", "1")]), net("GND", &[("C", "2")])],
        );
        let mut wide = rule("A_NET");
        wide.clearance_nm = Some(mm(0.4));
        board.net_routing_rules.push(wide);
        board.rigid_clusters.push(RigidPlacementCluster {
            name: "A".to_owned(),
            anchor_reference: "A".to_owned(),
            anchor_pad: None,
            members: vec![
                RigidPlacementMember::new(
                    "A",
                    &fp.name,
                    &footprint_geometry_digest(&fp),
                    pt(0.0, 0.0),
                    &Decimal::from_i64(0),
                )
                .unwrap(),
            ],
            source: "macro cache regression".to_owned(),
            allowed_rotations: vec![Decimal::from_i64(0)],
            keepouts: Vec::new(),
            internal_clearance_nm: None,
            edge_openings: Vec::new(),
        });
        board.hard_macros.push(PhysicalHardMacro {
            cluster: "A".to_owned(),
            asset_sha256: "a".repeat(64),
            tracks: vec![track("A_NET", (0.0, 0.0), (6.0, 0.0), 0.3, Front)],
            vias: vec![via("A_NET", (6.0, 0.0), 0.6, 0.3, Front, Back)],
            ports: Vec::new(),
            protected_regions: Vec::new(),
            required_layers: vec![Front],
            pad_bindings: vec![(PadReference::new("A", "1"), "A_NET".to_owned())],
            isolated_pads: Vec::new(),
            zones: Vec::new(),
            plane_returns: Vec::new(),
            polygons: Vec::new(),
            width_contracts: Vec::new(),
        });
        board
    }

    /// A memo kept over a walk of the part and of the macro anchor gives the
    /// reasons a fresh computation gives for every layout.
    #[test]
    fn remembered_pair_verdicts_give_the_same_reasons() {
        let mut board = fixture();
        let mut memo = ReasonMemo::default();
        let (mut illegal, mut lines) = (0, 0);
        for step in 0..240 {
            // The part sweeps across the anchor's macro; every 17th step the anchor moves instead.
            let (index, dx, dy) =
                if step % 17 == 16 { (0, 0.5, 0.25) } else { (1, -0.5, if step % 5 == 0 { -0.25 } else { 0.0 }) };
            board.placements[index].position.x_nm += mm(dx);
            board.placements[index].position.y_nm += mm(dy);
            if step % 40 == 39 {
                board.placements[1].position = board.placements[0].position;
            }
            let poses = placement_map(&board);
            let fresh = placement_rejection_reasons(&board, &poses).unwrap();
            let kept = placement_rejection_reasons_with(&board, &poses, &mut memo).unwrap();
            assert_eq!(kept, fresh, "step {step}");
            illegal += usize::from(!fresh.is_empty());
            lines += fresh.len();
        }
        assert!(illegal > 0 && illegal < 240, "the walk has legal and rejected layouts: {illegal} rejected");
        assert!(lines >= illegal);
    }

    #[test]
    fn placed_macro_check_matches_the_pairwise_check() {
        let board = fixture();
        let cache = MacroCache::default();
        let anchor = board.placements[0].clone();
        let mut touching = 0;
        for angle in [0, 90] {
            for dy in -12..=12 {
                for dx in -16..=40 {
                    let mut pose = rotated("C", "cap", 10.0 + dx as f64 * 0.25, 10.0 + dy as f64 * 0.25, angle);
                    pose.side = BoardSide::Front;
                    let placed = cache.placed_macro(&board, 0, &anchor).unwrap();
                    let fast = lands_meet_placed_macro(&board, &cache, &pose, &placed).unwrap();
                    let slow =
                        lands_meet_macro_copper(&board, &pose, &placed.geometry.tracks, &placed.geometry.vias).unwrap();
                    assert_eq!(fast, slow, "{pose:?}");
                    touching += usize::from(slow);
                }
            }
        }
        assert!(touching > 0 && touching < 2 * 25 * 57, "the sweep crosses the macro copper's boundary");
    }

    /// A land of the macro via's own net needs no clearance from it, but an
    /// ordinary via touching it is via-in-pad, which physical DRC rejects
    /// (`DRC-VIA-PAD-OVERLAP`); a filled-and-capped via is qualified for it.
    #[test]
    fn a_same_net_land_may_not_touch_an_ordinary_macro_via() {
        let mut board = fixture();
        // C.1 joins the macro's net; its centre is 0.6 mm from C's origin.
        board.nets[0].pads.push(PadReference::new("C", "1"));
        board.nets[1].pads.clear();
        let cache = MacroCache::default();
        let anchor = board.placements[0].clone();
        let placed = cache.placed_macro(&board, 0, &anchor).unwrap();
        let land_on = |x: f64, board: &PhysicalBoard| {
            let pose = rotated("C", "cap", x + 0.6, 10.0, 0);
            let slow = lands_meet_macro_copper(board, &pose, &[], &placed.geometry.vias).unwrap();
            let fast = lands_meet_placed_macro(board, &MacroCache::default(), &pose, &placed).unwrap();
            assert_eq!(slow, fast, "x {x}");
            slow
        };
        // The via (0.6 mm) at x = 16 mm; the 0.5 mm land on it, touching
        // it, and 0.1 mm clear of it.
        assert!(land_on(16.0, &board));
        assert!(land_on(16.0 + 0.55 - 0.001, &board));
        assert!(!land_on(16.0 + 0.55 + 0.1, &board));
        // Same pose, foreign net: the clearance decides as before.
        let mut foreign = fixture();
        foreign.net_routing_rules.clear();
        assert!(land_on(16.0, &foreign));
        // Filled and capped: qualified via-in-pad.
        let mut capped = board.clone();
        capped.hard_macros[0].vias[0].finish = "filled-capped".to_owned();
        let placed_capped = MacroCache::default().placed_macro(&capped, 0, &anchor).unwrap();
        let pose = rotated("C", "cap", 16.6, 10.0, 0);
        assert!(!lands_meet_macro_copper(&capped, &pose, &[], &placed_capped.geometry.vias).unwrap());
    }

    /// A hard macro's own copper moves with its anchor and must clear the
    /// board's mechanical holes and slots by the hole clearance, as physical
    /// DRC checks it (`DRC-HOLE-CLEARANCE`, `DRC-DRILL-SPACING`).
    #[test]
    fn a_macro_anchor_may_not_put_its_copper_on_a_mechanical_hole() {
        let mut board = fixture();
        // A 2 mm hole at (16, 20) mm; the macro via sits 6 mm east of the anchor.
        board.mechanical_holes.push(copper_physical::MechanicalHole::new("H", pt(16.0, 20.0), mm(2.0), 0).unwrap());
        let checker = Checker::new(&board, Policy::default());
        let held = Poses::new();
        let legal = |x: f64, y: f64| checker.legal(&placement("A", "test/one-pad", x, y), &held, None).unwrap();
        assert!(legal(10.0, 10.0));
        // The via on the hole, the track through it, and the via just inside
        // the hole clearance (1 mm hole radius + 0.3 mm via radius).
        assert!(!legal(10.0, 20.0));
        assert!(!legal(13.0, 20.0));
        let clearance = board.rules.minimum_hole_clearance_nm as f64 / 1e6;
        assert!(!legal(10.0, 20.0 - 1.3 - clearance + 0.05));
        assert!(legal(10.0, 20.0 - 1.3 - clearance - 0.05));
        // A slot counts the same.
        let mut slotted = fixture();
        slotted
            .mechanical_slots
            .push(copper_physical::MechanicalSlot::new("S", pt(14.0, 20.0), pt(18.0, 20.0), mm(1.0)).unwrap());
        let checker = Checker::new(&slotted, Policy::default());
        assert!(checker.legal(&placement("A", "test/one-pad", 10.0, 10.0), &held, None).unwrap());
        assert!(!checker.legal(&placement("A", "test/one-pad", 10.0, 20.0), &held, None).unwrap());
    }

    /// Two hard macros: neither's copper may enter the other's protected
    /// region, as hard-macro acceptance requires ("hard-macro copper
    /// intrudes into another macro reservation").
    #[test]
    fn a_macro_anchor_may_not_put_its_copper_in_another_macros_reservation() {
        let mut board = fixture();
        let fp = one_pad();
        board.placements.push(placement("B", &fp.name, 20.0, 20.0));
        board.nets.push(net("B_NET", &[("B", "1")]));
        let mut cluster = board.rigid_clusters[0].clone();
        cluster.name = "B".to_owned();
        cluster.anchor_reference = "B".to_owned();
        cluster.members[0].reference = "B".to_owned();
        board.rigid_clusters.push(cluster);
        // B reserves 2 x 4 mm on the front, 2 to 4 mm east of its anchor.
        let mut hard = board.hard_macros[0].clone();
        hard.cluster = "B".to_owned();
        hard.tracks.clear();
        hard.vias.clear();
        hard.protected_regions = vec![copper_keepout("B-private", &[Front], rect(2.0, -2.0, 4.0, 2.0))];
        hard.pad_bindings = vec![(PadReference::new("B", "1"), "B_NET".to_owned())];
        board.hard_macros.push(hard);
        let checker = Checker::new(&board, Policy::default());
        let b: Poses = [("B".to_owned(), placement("B", "test/one-pad", 20.0, 20.0))].into_iter().collect();
        let legal = |x: f64, y: f64| checker.legal(&placement("A", "test/one-pad", x, y), &b, None).unwrap();
        // A's front track runs 6 mm east of A; at y = 20 mm from x = 17 mm it
        // crosses B's region (x 22 to 24, y 18 to 22 mm); 1 mm below it, clear.
        assert!(legal(10.0, 10.0));
        assert!(!legal(17.0, 20.0));
        assert!(legal(17.0, 23.0));
        // The other way round: B's region moved onto A's held track (y = 10
        // mm, x 10 to 16 mm), B's own pad clear of it.
        let a: Poses = [("A".to_owned(), placement("A", "test/one-pad", 10.0, 10.0))].into_iter().collect();
        assert!(!checker.legal(&placement("B", "test/one-pad", 11.0, 11.8), &a, None).unwrap());
        assert!(checker.legal(&placement("B", "test/one-pad", 11.0, 14.5), &a, None).unwrap());
    }

    #[test]
    fn a_reused_checker_gives_the_verdicts_of_fresh_ones() {
        let board = fixture();
        let reused = Checker::new(&board, Policy::default());
        let anchors = [placement("A", "test/one-pad", 10.0, 10.0), placement("A", "test/one-pad", 20.0, 12.0)];
        for anchor in &anchors {
            let held: Poses = [("A".to_owned(), anchor.clone())].into_iter().collect();
            for dx in -8..=32 {
                let pose = placement("C", "cap", 10.0 + dx as f64 * 0.5, 10.5);
                let fresh = Checker::new(&board, Policy::default()).legal(&pose, &held, None).unwrap();
                assert_eq!(reused.legal(&pose, &held, None).unwrap(), fresh, "{pose:?} with {anchor:?}");
            }
        }
    }
}
