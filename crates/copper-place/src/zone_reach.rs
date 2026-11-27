//! Plane-net terminal access: the regional copper zones a pad must reach.
//!
//! A pad on a net with a declared copper zone is connected by that zone's
//! fill only where the zone is. A board-wide plane reaches every pad, but a
//! regional pour (a bank rail, a split supply) reaches only the pads inside
//! its outline; a pad outside it needs a feeder track to the pour, and a
//! two-pad part bridging two pours (a bank fuse between its supply and its
//! bank) belongs on their common boundary. The planner otherwise sees plane
//! nets only as quartered spans, so it has no reason to put such a part there.
//!
//! [`ZoneTargets`] lists, per net whose every declared zone is regional, the
//! zone areas, and per component its pads on those nets. The reach of a pad
//! is its distance to the nearest of its net's areas (zero inside); the board
//! reach is the sum over placed pads. It joins `planning_wirelength`, the
//! analytical seed (a pull toward the nearest area), the satellite anchors
//! and the refinement candidates (see [placement internals]).
//!
//! A net with one board-wide zone (outline area at least four fifths of the
//! board's, holes allowed) and hard-macro-local zones are left out, so a
//! board whose zones are all planes plans exactly as before.

use std::cell::RefCell;

use indexmap::IndexMap;

use copper_pcb::board::{PhysicalBoard, Placement};
use copper_physical::Point;
use copper_physical::geometry::point_in_polygon;
use copper_physical::mechanical::signed_area_twice;
use copper_physical::pyfloat::round_int;

use crate::scene::{Poses, Scene};

/// One regional zone outline with its holes.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneArea {
    pub outer: Vec<Point>,
    pub holes: Vec<Vec<Point>>,
}

impl ZoneArea {
    fn contains(&self, point: Point) -> bool {
        point_in_polygon(point, &self.outer) && !self.holes.iter().any(|hole| point_in_polygon(point, hole))
    }

    /// The nearest point of the area's boundary that bounds `point` (the
    /// outer ring, or the hole containing it) and its distance; `None` inside.
    fn nearest(&self, point: Point) -> Option<(f64, Point)> {
        if self.contains(point) {
            return None;
        }
        let ring = self.holes.iter().find(|hole| point_in_polygon(point, hole)).unwrap_or(&self.outer);
        ring_nearest(ring, point)
    }

    /// Bounds `(min_x, min_y, max_x, max_y)` of the outer ring.
    pub fn bounds(&self) -> (i64, i64, i64, i64) {
        crate::scene::point_bounds(&self.outer)
    }
}

fn ring_nearest(ring: &[Point], point: Point) -> Option<(f64, Point)> {
    let (px, py) = (point.x_nm as f64, point.y_nm as f64);
    let mut best: Option<(f64, Point)> = None;
    for (index, start) in ring.iter().enumerate() {
        let end = ring[(index + 1) % ring.len()];
        let (ax, ay, bx, by) = (start.x_nm as f64, start.y_nm as f64, end.x_nm as f64, end.y_nm as f64);
        let (dx, dy) = (bx - ax, by - ay);
        let length = dx * dx + dy * dy;
        let t = if length == 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0) };
        let (x, y) = (ax + t * dx, ay + t * dy);
        let distance = ((px - x) * (px - x) + (py - y) * (py - y)).sqrt();
        if best.as_ref().is_none_or(|(d, _)| distance < *d) {
            best = Some((distance, Point::new(round_int(x), round_int(y))));
        }
    }
    best
}

/// The regional zones of a board and the pads that must reach them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ZoneTargets {
    /// Per qualifying net name, its regional zone areas.
    pub nets: IndexMap<String, Vec<ZoneArea>>,
    /// Per component, `(pad, net)` of each pad on a qualifying net.
    pub pads: IndexMap<String, Vec<(String, String)>>,
    /// The last pose and reach measured per component (`fast_score` asks
    /// for every component on every call, and most have not moved).
    cache: RefCell<IndexMap<String, (Placement, i64)>>,
}

impl ZoneTargets {
    pub fn new(board: &PhysicalBoard) -> Self {
        let local: Vec<&str> = board.hard_macros.iter().flat_map(|m| m.zones.iter().map(|z| z.id.as_str())).collect();
        let board_area = signed_area_twice(&board.outline.vertices).abs();
        let mut nets: IndexMap<String, Option<Vec<ZoneArea>>> = IndexMap::new();
        for zone in board.zones.iter().filter(|z| !local.contains(&z.id.as_str()) && z.outer.len() >= 3) {
            let entry = nets.entry(zone.net.clone()).or_insert_with(|| Some(Vec::new()));
            let wide = board_area > 0 && 5 * signed_area_twice(&zone.outer).abs() >= 4 * board_area;
            match entry {
                Some(areas) if !wide => {
                    areas.push(ZoneArea { outer: zone.outer.clone(), holes: zone.holes.clone() });
                }
                _ => *entry = None,
            }
        }
        let nets: IndexMap<String, Vec<ZoneArea>> =
            nets.into_iter().filter_map(|(net, areas)| areas.filter(|a| !a.is_empty()).map(|a| (net, a))).collect();
        let mut pads: IndexMap<String, Vec<(String, String)>> = IndexMap::new();
        for net in board.nets.iter().filter(|n| nets.contains_key(&n.name)) {
            for pad in &net.pads {
                pads.entry(pad.component.clone()).or_default().push((pad.pad.clone(), net.name.clone()));
            }
        }
        ZoneTargets { nets, pads, cache: RefCell::new(IndexMap::new()) }
    }

    pub fn is_empty(&self) -> bool {
        self.pads.is_empty()
    }

    /// The distance from `point` to the nearest area of `net`, and that area's
    /// nearest boundary point; `None` when the point is inside one.
    pub fn nearest(&self, net: &str, point: Point) -> Option<(f64, Point)> {
        let mut best: Option<(f64, Point)> = None;
        for area in &self.nets[net] {
            let found = area.nearest(point)?;
            if best.as_ref().is_none_or(|(d, _)| found.0 < *d) {
                best = Some(found);
            }
        }
        best
    }

    /// Whether `point` lies in one of `net`'s areas.
    pub fn reaches(&self, net: &str, point: Point) -> bool {
        self.nets[net].iter().any(|area| area.contains(point))
    }
}

/// The reach, in nanometres, of one placed component's pads.
pub fn component_reach(scene: &Scene, pose: &Placement) -> copper_pcb::Result<i64> {
    let targets = scene.zone_targets();
    let Some(pads) = targets.pads.get(&pose.reference) else { return Ok(0) };
    if let Some((cached, reach)) = targets.cache.borrow().get(&pose.reference)
        && cached == pose
    {
        return Ok(*reach);
    }
    let mut total = 0;
    for (pad, net) in pads {
        let point = scene.pad_position(pose, pad)?;
        if let Some((distance, _)) = targets.nearest(net, point) {
            total += round_int(distance);
        }
    }
    targets.cache.borrow_mut().insert(pose.reference.clone(), (pose.clone(), total));
    Ok(total)
}

/// `zone_reach_nm`: the summed distance of every placed pad from its net's
/// regional zones; zero on a board without regional zones.
pub fn zone_reach_nm(scene: &Scene, placements: &Poses) -> copper_pcb::Result<i64> {
    let targets = scene.zone_targets();
    if targets.is_empty() {
        return Ok(0);
    }
    let mut total = 0;
    for reference in targets.pads.keys() {
        if let Some(pose) = placements.get(reference) {
            total += component_reach(scene, pose)?;
        }
    }
    Ok(total)
}

/// Origins at which every regional pad of `pose`'s component (at its
/// rotation) lies in one of its net's areas, on the `grid`, nearest `pose`
/// first, at most `limit`. Empty when the component has no regional pad.
pub fn reaching_origins(scene: &Scene, pose: &Placement, grid: i64, limit: usize) -> copper_pcb::Result<Vec<Point>> {
    let targets = scene.zone_targets();
    let Some(pads) = targets.pads.get(&pose.reference) else { return Ok(Vec::new()) };
    let grid = grid.max(1);
    let mut offsets: Vec<(Point, &str)> = Vec::new();
    for (pad, net) in pads {
        let at = scene.pad_position(pose, pad)?;
        offsets.push((Point::new(at.x_nm - pose.position.x_nm, at.y_nm - pose.position.y_nm), net.as_str()));
    }
    let (first, net) = offsets[0];
    let mut origins: Vec<(i64, Point)> = Vec::new();
    for area in &targets.nets[net] {
        let (min_x, min_y, max_x, max_y) = area.bounds();
        let (min_x, max_x) = (min_x - first.x_nm, max_x - first.x_nm);
        let (min_y, max_y) = (min_y - first.y_nm, max_y - first.y_nm);
        let mut y = min_y.div_euclid(grid) * grid;
        while y <= max_y {
            let mut x = min_x.div_euclid(grid) * grid;
            while x <= max_x {
                let ok = offsets
                    .iter()
                    .all(|(offset, net)| targets.reaches(net, Point::new(x + offset.x_nm, y + offset.y_nm)));
                if ok {
                    let distance = (x - pose.position.x_nm).abs() + (y - pose.position.y_nm).abs();
                    origins.push((distance, Point::new(x, y)));
                }
                x += grid;
            }
            y += grid;
        }
    }
    origins.sort_by_key(|(distance, point)| (*distance, point.y_nm, point.x_nm));
    origins.dedup_by_key(|(_, point)| *point);
    Ok(origins.into_iter().take(limit).map(|(_, point)| point).collect())
}
