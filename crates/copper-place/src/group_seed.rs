//! Seed centres of placement groups (placement structure plan S3, seed part).
//!
//! `initial_seed` lays each group's movable members out in a spiral around
//! one centre. Without this module every centre sits on a square spiral, one
//! group step apart, around the centre of the outline's bounding box: groups
//! of a hundred parts start overlapping each other, and on a concave outline
//! the bounding-box centre need not be on the board at all, so legalization
//! fills whatever board area is nearest to that point with interleaved
//! groups. Here a group that has anchors gets its centre from them instead:
//!
//! 1. Anchors: the positions of the group's fixed members, the centre of the
//!    named region of each region-bound member, and the pads of fixed
//!    non-members on the members' ordinary nets (the nets satellite seeding
//!    uses). The centre is their mean.
//! 2. Size: a disc of the members' courtyard area at [`SEED_FILL_PPM`] fill.
//! 3. Separation: overlapping discs push each other apart, each group by a
//!    share of the overlap proportional to its own movable area (a large
//!    group, whose anchor mean averages many far-apart anchors, gives way to
//!    a small one, whose anchors are local), each is pulled back towards its
//!    anchor mean, and each centre is kept on the board at a point whose
//!    distance from the outline is at least its radius where the board
//!    allows it, for a fixed number of rounds.
//!
//! A group without anchors keeps the spiral centre, so a board whose groups
//! have no anchors seeds exactly as before.

use indexmap::{IndexMap, IndexSet};

use copper_pcb::Result;
use copper_pcb::board::PlacementGroup;
use copper_physical::Point;
use copper_physical::geometry::point_in_polygon;
use copper_physical::mechanical::signed_area_twice;
use copper_physical::pyfloat::round_int;

use crate::scene::{Poses, Scene, point_bounds};

/// The fill of a group's seed disc: its members' courtyard area over the
/// disc's area, in parts per million.
pub const SEED_FILL_PPM: i64 = 500_000;

/// Separation rounds.
const SEPARATION_ROUNDS: usize = 64;

/// Per round, the fraction of the way back to the anchor mean.
const ANCHOR_PULL: f64 = 0.05;

/// Spacing of the board sample on which centres are kept, in nanometres.
const BOARD_SAMPLE_NM: i64 = 1_000_000;

/// Per millimetre a centre lacks of its radius to the outline, the extra
/// distance from the wanted point it is worth.
const EDGE_WEIGHT: f64 = 2.0;

/// Inside points of the board on a square lattice with their distance from
/// the outline and cutouts, in millimetres.
struct BoardSample<'b> {
    outline: &'b copper_physical::BoardOutline,
    edges: Vec<((f64, f64), (f64, f64))>,
    points: Vec<(f64, f64, f64)>,
}

impl<'b> BoardSample<'b> {
    fn new(scene: &Scene<'b>) -> Self {
        let outline = &scene.board.outline;
        let (min_x, min_y, max_x, max_y) = point_bounds(&outline.vertices);
        let mut rings: Vec<&[Point]> = vec![outline.vertices.as_slice()];
        rings.extend(outline.cutouts.iter().map(|c| c.vertices.as_slice()));
        let edges: Vec<((f64, f64), (f64, f64))> = rings
            .iter()
            .flat_map(|ring| {
                (0..ring.len()).map(move |i| {
                    let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                    ((mm(a.x_nm), mm(a.y_nm)), (mm(b.x_nm), mm(b.y_nm)))
                })
            })
            .collect();
        let mut points = Vec::new();
        let first = |value: i64| value.div_euclid(BOARD_SAMPLE_NM) * BOARD_SAMPLE_NM + BOARD_SAMPLE_NM / 2;
        let mut y = first(min_y);
        while y < max_y {
            let mut x = first(min_x);
            while x < max_x {
                let point = Point::new(x, y);
                if on_board(outline, point) {
                    let (px, py) = (mm(x), mm(y));
                    points.push((px, py, edge_distance(&edges, (px, py))));
                }
                x += BOARD_SAMPLE_NM;
            }
            y += BOARD_SAMPLE_NM;
        }
        BoardSample { outline, edges, points }
    }

    /// The sample point nearest `wanted` that keeps a disc of `radius` on
    /// the board, trading distance for missing edge distance; `wanted` when
    /// the board has no sample point.
    fn keep(&self, wanted: (f64, f64), radius: f64) -> (f64, f64) {
        let at = Point::new(round_int(wanted.0 * 1_000_000.0), round_int(wanted.1 * 1_000_000.0));
        if on_board(self.outline, at) && edge_distance(&self.edges, wanted) >= radius {
            return wanted;
        }
        let mut best: Option<(f64, (f64, f64))> = None;
        for &(x, y, edge) in &self.points {
            let (dx, dy) = (x - wanted.0, y - wanted.1);
            let lack = if edge < radius { radius - edge } else { 0.0 };
            let cost = (dx * dx + dy * dy).sqrt() + EDGE_WEIGHT * lack;
            if best.is_none_or(|(value, _)| cost < value) {
                best = Some((cost, (x, y)));
            }
        }
        best.map_or(wanted, |(_, point)| point)
    }
}

fn on_board(outline: &copper_physical::BoardOutline, point: Point) -> bool {
    point_in_polygon(point, &outline.vertices)
        && !outline.cutouts.iter().any(|c| c.vertices.len() >= 3 && point_in_polygon(point, &c.vertices))
}

fn edge_distance(edges: &[((f64, f64), (f64, f64))], point: (f64, f64)) -> f64 {
    edges
        .iter()
        .map(|(a, b)| segment_distance(point, *a, *b))
        .fold(f64::INFINITY, |best, d| if d < best { d } else { best })
}

fn mm(value: i64) -> f64 {
    value as f64 / 1_000_000.0
}

fn segment_distance(point: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 { 0.0 } else { ((point.0 - a.0) * dx + (point.1 - a.1) * dy) / length };
    let t = t.clamp(0.0, 1.0);
    let (x, y) = (a.0 + t * dx - point.0, a.1 + t * dy - point.1);
    (x * x + y * y).sqrt()
}

/// One group's seed facts.
struct Disc {
    anchor: (f64, f64),
    radius: f64,
    /// Courtyard area of the movable members (mm2); zero keeps it in place.
    movable_area: f64,
}

/// The seed centre of each of `groups` (the groups that own members in
/// `primary`), or `None` for a group without anchors.
pub fn group_centres(
    scene: &Scene,
    groups: &[&PlacementGroup],
    primary: &IndexMap<&str, &PlacementGroup>,
    fixed: &Poses,
    source: &Poses,
) -> Result<Vec<Option<Point>>> {
    let board = scene.board;
    let mut excluded: IndexSet<&str> = scene.plane_nets.iter().map(String::as_str).collect();
    excluded.extend(board.power_domains.iter().map(|d| d.net.as_str()));
    excluded.extend(board.decoupling_links.iter().map(|l| l.return_net.as_str()));
    let mut nets_of: IndexMap<&str, Vec<usize>> = IndexMap::new();
    for (index, net) in board.nets.iter().enumerate() {
        if excluded.contains(net.name.as_str()) || net.pads.len() > 12 {
            continue;
        }
        for pad in &net.pads {
            nets_of.entry(pad.component.as_str()).or_default().push(index);
        }
    }
    let mut discs: Vec<Option<Disc>> = Vec::with_capacity(groups.len());
    for group in groups {
        let members: Vec<&str> = group
            .references
            .iter()
            .map(String::as_str)
            .filter(|r| source.contains_key(*r) && primary.get(r).is_some_and(|g| g.name == group.name))
            .collect();
        let member_set: IndexSet<&str> = members.iter().copied().collect();
        let mut anchors: Vec<Point> = Vec::new();
        let mut seen: IndexSet<(usize, usize)> = IndexSet::new();
        let (mut area, mut movable_area) = (0.0, 0.0);
        for reference in &members {
            let pose = fixed.get(*reference).unwrap_or(&source[*reference]);
            let courtyard = signed_area_twice(&scene.rotated_courtyard(pose)).abs() as f64 / 2e12;
            area += courtyard;
            if let Some(pose) = fixed.get(*reference) {
                anchors.push(pose.position);
            } else {
                movable_area += courtyard;
                if let Some(name) = scene.rule(reference).and_then(|r| r.region.as_ref()) {
                    let region = board.regions.iter().find(|r| r.name == *name).expect("validated region");
                    let (x0, y0, x1, y1) = point_bounds(&region.outline.vertices);
                    anchors.push(Point::new((x0 + x1).div_euclid(2), (y0 + y1).div_euclid(2)));
                }
            }
            for &net in nets_of.get(reference).map(Vec::as_slice).unwrap_or(&[]) {
                for (index, pad) in board.nets[net].pads.iter().enumerate() {
                    if member_set.contains(pad.component.as_str()) || !seen.insert((net, index)) {
                        continue;
                    }
                    if let Some(other) = fixed.get(&pad.component) {
                        anchors.push(scene.pad_position(other, &pad.pad)?);
                    }
                }
            }
        }
        if anchors.is_empty() {
            discs.push(None);
            continue;
        }
        let count = anchors.len() as f64;
        let anchor = (
            anchors.iter().map(|p| mm(p.x_nm)).sum::<f64>() / count,
            anchors.iter().map(|p| mm(p.y_nm)).sum::<f64>() / count,
        );
        let radius = (area * 1e6 / (std::f64::consts::PI * SEED_FILL_PPM as f64)).sqrt();
        discs.push(Some(Disc { anchor, radius, movable_area }));
    }
    if discs.iter().all(Option::is_none) {
        return Ok(vec![None; groups.len()]);
    }
    let sample = BoardSample::new(scene);
    let mut centres: Vec<(f64, f64)> =
        discs.iter().map(|d| d.as_ref().map_or((0.0, 0.0), |d| sample.keep(d.anchor, d.radius))).collect();
    let active: Vec<usize> = (0..discs.len()).filter(|i| discs[*i].is_some()).collect();
    for _ in 0..SEPARATION_ROUNDS {
        let mut push: Vec<(f64, f64)> = vec![(0.0, 0.0); discs.len()];
        for (position, &a) in active.iter().enumerate() {
            for &b in &active[position + 1..] {
                let (da, db) = (discs[a].as_ref().expect("active"), discs[b].as_ref().expect("active"));
                let total = da.movable_area + db.movable_area;
                if total <= 0.0 {
                    continue;
                }
                let (mut dx, mut dy) = (centres[b].0 - centres[a].0, centres[b].1 - centres[a].1);
                let mut distance = (dx * dx + dy * dy).sqrt();
                if distance < 1e-9 {
                    // Coincident centres separate along a fixed direction.
                    (dx, dy, distance) = (1.0, 0.0, 1.0);
                }
                let overlap = da.radius + db.radius - distance;
                if overlap <= 0.0 {
                    continue;
                }
                let (ux, uy) = (dx / distance, dy / distance);
                // Each group moves by the share of its own movable area: the
                // larger group gives way (see the module documentation).
                let (share_a, share_b) = (da.movable_area / total, db.movable_area / total);
                push[a].0 -= ux * overlap * share_a / 2.0;
                push[a].1 -= uy * overlap * share_a / 2.0;
                push[b].0 += ux * overlap * share_b / 2.0;
                push[b].1 += uy * overlap * share_b / 2.0;
            }
        }
        for &index in &active {
            let disc = discs[index].as_ref().expect("active");
            if disc.movable_area <= 0.0 {
                continue;
            }
            let mut x = centres[index].0 + push[index].0;
            let mut y = centres[index].1 + push[index].1;
            x += (disc.anchor.0 - x) * ANCHOR_PULL;
            y += (disc.anchor.1 - y) * ANCHOR_PULL;
            centres[index] = sample.keep((x, y), disc.radius);
        }
    }
    Ok(discs
        .iter()
        .zip(&centres)
        .map(|(disc, centre)| {
            disc.as_ref().map(|_| Point::new(round_int(centre.0 * 1_000_000.0), round_int(centre.1 * 1_000_000.0)))
        })
        .collect())
}
