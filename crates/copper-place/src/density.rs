//! Placement density: the free area of the board per bin, each part's area
//! demand (courtyard and routing allowance), and the look-ahead spreading
//! the analytical pass anchors to when a board is crowded.
//!
//! The analytical pass pulls connected parts together and repels only
//! overlapping courtyards, so it leaves every module in a pile; legalization
//! then packs the pile at courtyard density and spreads only its overflow,
//! locally. On a board with many small, pin-dense parts and few signal
//! layers that packing is too dense to route, while free area elsewhere
//! stays empty. Here, after the pass:
//!
//! 1. Free area: on a grid of congestion bins, the outline less cutouts, the
//!    edge clearance, mechanical holes, fixed parts' courtyards and keepouts.
//!    A keepout with a height limit counts with the share of the movable
//!    courtyard area whose known height fits under it.
//! 2. Demand: each part's courtyard, plus per connected signal pad a lane of
//!    its net's routing lane (one track pitch for an ordinary net, the
//!    declared width plus clearance for a wider one, [`crate::net_width`])
//!    by [`PIN_LANE_MM`] per two signal layers, plus per
//!    plane-net pad a via pitch squared. Capacity is the free area times
//!    [`TARGET_UTILISATION_PPM`], less the demand of parts that do not move
//!    (fixed parts' routing allowance, region-bound parts).
//! 3. Strength: the courtyards alone are spread to [`PACKING_UTILISATION_PPM`]
//!    of the free area, an estimate of how legalization would pack them; the
//!    routing demand over capacity there, on blocks of [`CROWDING_BLOCK`]
//!    bins, is the crowding. The share of the spreading displacement a seed
//!    gets ([`spread_strength_ppm`]) ramps with the board's inflation
//!    (routing demand over courtyard area) from [`INFLATION_START_PPM`] to
//!    [`INFLATION_FULL_PPM`] and with the crowding from 0 to
//!    [`CROWDING_FULL_PPM`]; a seed at strength 0 is left exactly as the pass
//!    leaves it.
//! 4. Look-ahead (SimPL's look-ahead legalization, Kim, Lee and Markov,
//!    2012, with capacities from the free area): every bin whose demand
//!    exceeds its capacity starts a window; windows that touch merge and
//!    each grows a bin per side until its capacity holds the demand of the
//!    parts whose centres it contains. Each window is cut in half by
//!    recursive bisection and its parts divided in proportion to the halves'
//!    capacity, in their order along the cut. Parts are ordered by their
//!    groups' centroids first (largest group first), then by their own
//!    centre, and a window holding more than one top-level group is cut
//!    across the axis that separates the groups best, so a module moves or
//!    stretches into free area as a whole instead of being split or
//!    interleaved with its neighbour. A lone part already in its final
//!    window stays; the others take evenly spaced points of their window.
//!
//! The analytical pass then descends again in rounds with springs to the
//! look-ahead of the round's start, stiffer each round, so wirelength orders
//! the parts and density decides where they go, and ends at the look-ahead
//! of where the springs left them.

use indexmap::{IndexMap, IndexSet};

use copper_physical::geometry::point_in_polygon;
use copper_physical::mechanical::signed_area_twice;
use copper_physical::{BoardSide, Point};

use crate::options::PlannerOptions;
use crate::scene::{Poses, Scene, point_bounds};

/// The share of each bin's free area that placed parts may ask for, in parts
/// per million.
pub const TARGET_UTILISATION_PPM: i64 = 700_000;

/// Free-area samples per bin side.
const SAMPLES_PER_BIN: usize = 10;

/// Length of routing lane each connected signal pad asks for beyond its
/// part's courtyard, in millimetres (one track pitch wide).
const PIN_LANE_MM: f64 = 6.0;

/// The share of each bin's free area legalization fills with courtyards when
/// it packs parts without spreading, in parts per million.
pub const PACKING_UTILISATION_PPM: i64 = 500_000;

/// Routing demand over capacity, at the packing that legalization would
/// reach, from which a seed is spread with its full displacement (parts per
/// million of the demand); below it the displacement shrinks in proportion,
/// to none without overflow.
pub const CROWDING_FULL_PPM: i64 = 100_000;

/// The routing demand of the movable parts over their courtyard area, in
/// parts per million, up to which a board is never spread:
/// [`TARGET_UTILISATION_PPM`] over [`PACKING_UTILISATION_PPM`]. Courtyards
/// packed as legalization packs them then ask, on average, for no more
/// routing room than the target utilisation leaves.
pub const INFLATION_START_PPM: i64 = TARGET_UTILISATION_PPM * 1_000_000 / PACKING_UTILISATION_PPM;

/// The inflation from which a board is spread with its full displacement;
/// between [`INFLATION_START_PPM`] and it the displacement grows linearly.
pub const INFLATION_FULL_PPM: i64 = 1_500_000;

/// Side of the square blocks of bins the crowding is measured on.
const CROWDING_BLOCK: usize = 2;

thread_local! {
    static SPREADING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Test hook, not a user option: run `f` on this thread with density
/// spreading off, which is the analytical pass as it was before it.
#[doc(hidden)]
pub fn without_density_spreading<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            SPREADING.with(|enabled| enabled.set(self.0));
        }
    }
    let _restore = Restore(SPREADING.with(|enabled| enabled.replace(false)));
    f()
}

/// Whether density spreading is on for this thread ([`without_density_spreading`]).
pub fn density_spreading_enabled() -> bool {
    SPREADING.with(std::cell::Cell::get)
}

/// The share of the spreading displacement (ppm) for a board's inflation
/// and a seed's crowding ([`Spreader::strength_ppm`]): the inflation ramp
/// from [`INFLATION_START_PPM`] to [`INFLATION_FULL_PPM`] times the crowding
/// ramp from 0 to [`CROWDING_FULL_PPM`]. Continuous in both, 0 without
/// crowding or at an inflation up to the start.
pub fn spread_strength_ppm(inflation_ppm: i64, crowding_ppm: i64) -> i64 {
    let inflation = ramp_ppm(inflation_ppm - INFLATION_START_PPM, INFLATION_FULL_PPM - INFLATION_START_PPM);
    let crowding = ramp_ppm(crowding_ppm, CROWDING_FULL_PPM);
    (inflation as i128 * crowding as i128 / 1_000_000) as i64
}

/// `value` over `full`, clamped to 0 ..= 1, in parts per million.
fn ramp_ppm(value: i64, full: i64) -> i64 {
    if value <= 0 {
        0
    } else if value >= full {
        1_000_000
    } else {
        (value as i128 * 1_000_000 / full as i128) as i64
    }
}

fn mm(value: i64) -> f64 {
    value as f64 / 1_000_000.0
}

fn side_index(side: BoardSide) -> usize {
    if side == BoardSide::Front { 0 } else { 1 }
}

/// A rectangle of bins, inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Window {
    fn overlaps(&self, other: &Window) -> bool {
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }

    fn union(&self, other: &Window) -> Window {
        Window {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn contains(&self, (x, y): (usize, usize)) -> bool {
        self.x0 <= x && x <= self.x1 && self.y0 <= y && y <= self.y1
    }
}

/// The bin grid over the outline's bounding box with each bin's free area per side.
pub struct DensityGrid {
    origin: (f64, f64),
    bin: f64,
    columns: usize,
    rows: usize,
    /// Free area (mm2) per side (front, back), row-major.
    free: [Vec<f64>; 2],
}

impl DensityGrid {
    /// The free area of the board for parts: on the outline and off its
    /// cutouts, at least the edge clearance from the outline, outside the
    /// courtyards of `fixed` parts on that side, outside mechanical holes
    /// and their head clearance, and outside keepouts on that side. A
    /// keepout with a height limit counts with the share of the movable
    /// courtyard area on that side whose known height fits under it.
    pub fn new(scene: &Scene, fixed: &Poses, movable: &[&String], poses: &Poses, options: &PlannerOptions) -> Self {
        let board = scene.board;
        let (min_x, min_y, max_x, max_y) = point_bounds(&board.outline.vertices);
        let bin = mm(options.congestion_bin_nm);
        let origin = (mm(min_x), mm(min_y));
        let columns = 1usize.max(((mm(max_x) - origin.0) / bin).ceil() as usize);
        let rows = 1usize.max(((mm(max_y) - origin.1) / bin).ceil() as usize);
        let mut rings: Vec<&[Point]> = vec![board.outline.vertices.as_slice()];
        rings.extend(board.outline.cutouts.iter().map(|c| c.vertices.as_slice()));
        let edges: Vec<((f64, f64), (f64, f64))> = rings
            .iter()
            .flat_map(|ring| {
                (0..ring.len()).map(move |i| {
                    let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                    ((mm(a.x_nm), mm(a.y_nm)), (mm(b.x_nm), mm(b.y_nm)))
                })
            })
            .collect();
        let edge_clearance = mm(options.edge_clearance_nm);
        // Height shares of the height-limited keepouts, per side.
        let mut area_by_side = [0.0f64; 2];
        let mut heights: Vec<(usize, Option<i64>, f64)> = Vec::new();
        for reference in movable {
            let pose = &poses[*reference];
            let area = signed_area_twice(&scene.rotated_courtyard(pose)).unsigned_abs() as f64 / 2e12;
            let side = side_index(pose.side);
            area_by_side[side] += area;
            heights.push((side, copper_drc::legality::component_height(board, pose), area));
        }
        let keepouts: Vec<(Option<usize>, &[Point], (i64, i64, i64, i64), [f64; 2])> = board
            .keepouts
            .iter()
            .filter(|k| k.outline.vertices.len() >= 3)
            .map(|keepout| {
                let shares = match keepout.maximum_component_height_nm {
                    None => [0.0, 0.0],
                    Some(limit) => {
                        let mut fitting = [0.0f64; 2];
                        for (side, height, area) in &heights {
                            if height.is_some_and(|h| h <= limit) {
                                fitting[*side] += area;
                            }
                        }
                        [0, 1].map(|s| if area_by_side[s] > 0.0 { fitting[s] / area_by_side[s] } else { 0.0 })
                    }
                };
                (
                    keepout.side.map(side_index),
                    keepout.outline.vertices.as_slice(),
                    point_bounds(&keepout.outline.vertices),
                    shares,
                )
            })
            .collect();
        let courtyards: Vec<(usize, Vec<Point>, (i64, i64, i64, i64))> = fixed
            .values()
            .map(|pose| {
                let polygon = scene.polygon(pose);
                let bounds = point_bounds(&polygon);
                (side_index(pose.side), polygon, bounds)
            })
            .filter(|(_, polygon, _)| polygon.len() >= 3)
            .collect();
        let holes: Vec<(f64, f64, f64)> = board
            .mechanical_holes
            .iter()
            .map(|h| {
                let radius = mm(h.diameter_nm) / 2.0;
                (mm(h.position.x_nm), mm(h.position.y_nm), radius.max(mm(h.head_clearance_radius_nm)))
            })
            .collect();
        let step = bin / SAMPLES_PER_BIN as f64;
        let weight = step * step;
        let mut free = [vec![0.0; columns * rows], vec![0.0; columns * rows]];
        for row in 0..rows {
            for column in 0..columns {
                for sy in 0..SAMPLES_PER_BIN {
                    for sx in 0..SAMPLES_PER_BIN {
                        let x = origin.0 + column as f64 * bin + (sx as f64 + 0.5) * step;
                        let y = origin.1 + row as f64 * bin + (sy as f64 + 0.5) * step;
                        let point = Point::new((x * 1e6).round() as i64, (y * 1e6).round() as i64);
                        if !point_in_polygon(point, &board.outline.vertices)
                            || board
                                .outline
                                .cutouts
                                .iter()
                                .any(|c| c.vertices.len() >= 3 && point_in_polygon(point, &c.vertices))
                        {
                            continue;
                        }
                        if edges.iter().any(|(a, b)| segment_distance((x, y), *a, *b) < edge_clearance) {
                            continue;
                        }
                        if holes.iter().any(|(hx, hy, r)| (x - hx) * (x - hx) + (y - hy) * (y - hy) < r * r) {
                            continue;
                        }
                        for side in 0..2 {
                            let mut share = 1.0f64;
                            for (keepout_side, polygon, bounds, shares) in &keepouts {
                                if keepout_side.is_some_and(|s| s != side) || !inside_bounds(point, *bounds) {
                                    continue;
                                }
                                if point_in_polygon(point, polygon) && shares[side] < share {
                                    share = shares[side];
                                }
                            }
                            if share <= 0.0 {
                                continue;
                            }
                            if courtyards.iter().any(|(s, polygon, bounds)| {
                                *s == side && inside_bounds(point, *bounds) && point_in_polygon(point, polygon)
                            }) {
                                continue;
                            }
                            free[side][row * columns + column] += weight * share;
                        }
                    }
                }
            }
        }
        DensityGrid { origin, bin, columns, rows, free }
    }

    /// The free area on `side` (mm2).
    pub fn free_area(&self, side: BoardSide) -> f64 {
        self.free[side_index(side)].iter().sum()
    }

    fn bin_of(&self, (x, y): (f64, f64)) -> (usize, usize) {
        let column = ((x - self.origin.0) / self.bin).floor();
        let row = ((y - self.origin.1) / self.bin).floor();
        ((column.max(0.0) as usize).min(self.columns - 1), (row.max(0.0) as usize).min(self.rows - 1))
    }

    /// Add `area` spread uniformly over the rectangle `centre +- half` to `grid`.
    fn rasterize(&self, grid: &mut [f64], centre: (f64, f64), half: (f64, f64), area: f64) {
        let (x0, y0) = (centre.0 - half.0, centre.1 - half.1);
        let (x1, y1) = (centre.0 + half.0, centre.1 + half.1);
        let rect_area = (x1 - x0) * (y1 - y0);
        if rect_area <= 0.0 {
            let (column, row) = self.bin_of(centre);
            grid[row * self.columns + column] += area;
            return;
        }
        let (c0, r0) = self.bin_of((x0, y0));
        let (c1, r1) = self.bin_of((x1, y1));
        let mut placed = 0.0;
        for row in r0..=r1 {
            let (by0, by1) = (self.origin.1 + row as f64 * self.bin, self.origin.1 + (row + 1) as f64 * self.bin);
            let dy = y1.min(by1) - y0.max(by0);
            if dy <= 0.0 {
                continue;
            }
            for column in c0..=c1 {
                let (bx0, bx1) =
                    (self.origin.0 + column as f64 * self.bin, self.origin.0 + (column + 1) as f64 * self.bin);
                let dx = x1.min(bx1) - x0.max(bx0);
                if dx <= 0.0 {
                    continue;
                }
                let share = area * dx * dy / rect_area;
                grid[row * self.columns + column] += share;
                placed += share;
            }
        }
        // The part of the rectangle off the grid lands in its nearest bins.
        if placed < area {
            let (column, row) = self.bin_of(centre);
            grid[row * self.columns + column] += area - placed;
        }
    }

    fn centre(&self, column: usize, row: usize) -> (f64, f64) {
        (self.origin.0 + (column as f64 + 0.5) * self.bin, self.origin.1 + (row as f64 + 0.5) * self.bin)
    }
}

fn inside_bounds(point: Point, (x0, y0, x1, y1): (i64, i64, i64, i64)) -> bool {
    x0 <= point.x_nm && point.x_nm <= x1 && y0 <= point.y_nm && point.y_nm <= y1
}

fn segment_distance(point: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 { 0.0 } else { ((point.0 - a.0) * dx + (point.1 - a.1) * dy) / length };
    let t = t.clamp(0.0, 1.0);
    let (x, y) = (a.0 + t * dx - point.0, a.1 + t * dy - point.1);
    (x * x + y * y).sqrt()
}

/// One part's area demand (mm2) and the rectangle it is spread over.
#[derive(Clone, Copy, Debug)]
struct Demand {
    area: f64,
    /// Offset of the rectangle's centre from the part origin (mm).
    offset: (f64, f64),
    half: (f64, f64),
}

/// The area a part asks for: its courtyard, plus for each connected signal
/// pad a routing lane [`PIN_LANE_MM`] long per two signal layers and as wide
/// as its net's lane (one track pitch for an ordinary net, the declared width
/// plus clearance for a wider one), and for each plane-net pad one via pitch
/// squared. Spread over the courtyard's bounding box, widened evenly.
fn part_demand(
    scene: &Scene,
    pose: &copper_pcb::board::Placement,
    pins: &IndexMap<&str, (usize, usize, i64)>,
    layers: f64,
) -> Demand {
    let rules = &scene.board.rules;
    let courtyard = scene.rotated_courtyard(pose);
    let courtyard_area = signed_area_twice(&courtyard).unsigned_abs() as f64 / 2e12;
    let (x0, y0, x1, y1) = point_bounds(&courtyard);
    let (x0, y0, x1, y1) = (mm(x0), mm(y0), mm(x1), mm(y1));
    let pitch = mm(rules.default_track_width_nm + rules.minimum_clearance_nm);
    let via_pitch = mm(rules.default_via_size_nm + rules.minimum_clearance_nm);
    let (signal, plane, extra) = pins.get(pose.reference.as_str()).copied().unwrap_or((0, 0, 0));
    // The summed lane width of the signal pads; `+ 0.0` leaves an ordinary
    // part's product exactly as it was.
    let lanes = signal as f64 * pitch + mm(extra);
    let area = courtyard_area + lanes * PIN_LANE_MM * 2.0 / layers + plane as f64 * via_pitch * via_pitch;
    let (w, h) = ((x1 - x0).max(1e-3), (y1 - y0).max(1e-3));
    let scale = (area / (w * h)).max(1.0).sqrt();
    Demand { area, offset: ((x0 + x1) / 2.0, (y0 + y1) / 2.0), half: (w * scale / 2.0, h * scale / 2.0) }
}

/// The mean number of copper layers the board's signal nets may route on
/// (dedicated planes and per-net layer limits excluded).
pub fn signal_layers(board: &copper_pcb::board::PhysicalBoard) -> f64 {
    let planes = copper_pcb::zones::distribution_zone_nets(board);
    let rules: IndexMap<&str, &copper_pcb::board::NetRoutingRule> =
        board.net_routing_rules.iter().map(|r| (r.net.as_str(), r)).collect();
    let (mut total, mut count) = (0usize, 0usize);
    for net in board.nets.iter().filter(|n| n.pads.len() >= 2 && !planes.contains(&n.name)) {
        total += copper_pcb::zones::routing_layers(board, &net.name, rules.get(net.name.as_str()).copied()).len();
        count += 1;
    }
    if count == 0 { board.stackup.copper_layers.len().max(1) as f64 } else { (total as f64 / count as f64).max(1.0) }
}

/// Per component: connected signal pads, plane-net pads, and the lane width
/// its signal pads' nets are declared with beyond the default pitch, summed
/// (nm; [`crate::net_width`]).
fn pin_counts<'b>(scene: &Scene<'b>) -> IndexMap<&'b str, (usize, usize, i64)> {
    let widths = scene.net_widths();
    let mut counts: IndexMap<&str, (usize, usize, i64)> = IndexMap::new();
    for (index, net) in scene.board.nets.iter().enumerate() {
        let plane = scene.plane_nets.contains(&net.name);
        if !plane && net.pads.len() < 2 {
            continue;
        }
        let extra = widths.lanes_nm[index] - widths.default_lane_nm;
        for pad in &net.pads {
            let entry = counts.entry(pad.component.as_str()).or_insert((0, 0, 0));
            if plane {
                entry.1 += 1;
            } else {
                entry.0 += 1;
                entry.2 += extra;
            }
        }
    }
    counts
}

/// Lexicographic order of two sort keys.
fn compare_keys(a: &[f64], b: &[f64]) -> std::cmp::Ordering {
    for (x, y) in a.iter().zip(b) {
        let order = x.total_cmp(y);
        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// One way of counting demand against capacity: each movable part's demand
/// and each bin's capacity left for them, per side.
struct Model {
    demand: Vec<Demand>,
    capacity: [Vec<f64>; 2],
}

/// The board's density model for the analytical pass's coordinates: the
/// routing model ([`part_demand`] at [`TARGET_UTILISATION_PPM`]) that spreads,
/// and the packing model (courtyards at [`PACKING_UTILISATION_PPM`]) that
/// predicts how legalization would pack the parts without spreading.
pub struct Spreader {
    grid: DensityGrid,
    /// Movable parts: reference and side index.
    parts: Vec<(String, usize)>,
    /// Per movable part, the placement groups it belongs to, largest first;
    /// per group, its movable parts.
    memberships: Vec<Vec<usize>>,
    groups: Vec<Vec<usize>>,
    routing: Model,
    packing: Model,
    /// Routing demand over courtyard area of the movable parts (ppm).
    inflation_ppm: i64,
}

/// Coordinates in millimetres by reference, as the analytical pass keeps them.
pub type Coordinates = IndexMap<String, [f64; 2]>;

impl Spreader {
    /// The density model of `source`'s board. Fixed parts take their
    /// courtyards off the free area and their routing allowance off the
    /// capacity; region-bound parts are not spread and their demand takes
    /// capacity where `coordinates` put them.
    pub fn new(
        scene: &Scene,
        source: &Poses,
        fixed: &IndexSet<String>,
        coordinates: &Coordinates,
        options: &PlannerOptions,
    ) -> Self {
        let pins = pin_counts(scene);
        let layers = signal_layers(scene.board);
        let mut references: Vec<&String> = source.keys().collect();
        references.sort();
        let regional = |reference: &str| scene.rule(reference).is_some_and(|rule| rule.region.is_some());
        let parts: Vec<(String, usize)> = references
            .iter()
            .filter(|r| !fixed.contains(**r) && !regional(r))
            .map(|r| ((*r).clone(), side_index(source[*r].side)))
            .collect();
        let movable: Vec<&String> = parts.iter().map(|(r, _)| r).collect();
        let fixed_poses: Poses =
            references.iter().filter(|r| fixed.contains(**r)).map(|r| ((*r).clone(), source[*r].clone())).collect();
        let grid = DensityGrid::new(scene, &fixed_poses, &movable, source, options);
        let courtyard_area = |reference: &str| {
            signed_area_twice(&scene.rotated_courtyard(&source[reference])).unsigned_abs() as f64 / 2e12
        };
        let routing_demand = |reference: &str| part_demand(scene, &source[reference], &pins, layers);
        let packing_demand = |reference: &str| {
            let demand = routing_demand(reference);
            let area = courtyard_area(reference);
            let scale = (area / demand.area).max(0.0).sqrt();
            Demand { area, offset: demand.offset, half: (demand.half.0 * scale, demand.half.1 * scale) }
        };
        let model = |demand_of: &dyn Fn(&str) -> Demand, utilisation_ppm: i64, held_area: &dyn Fn(&str) -> f64| {
            let utilisation = utilisation_ppm as f64 / 1e6;
            let mut held = [vec![0.0; grid.free[0].len()], vec![0.0; grid.free[0].len()]];
            for reference in references.iter().filter(|r| fixed.contains(**r) || regional(r)) {
                let area = held_area(reference);
                if area <= 0.0 {
                    continue;
                }
                let demand = demand_of(reference);
                let at = coordinates[*reference];
                let centre = (at[0] + demand.offset.0, at[1] + demand.offset.1);
                grid.rasterize(&mut held[side_index(source[*reference].side)], centre, demand.half, area);
            }
            let capacity = [0, 1].map(|side| {
                grid.free[side]
                    .iter()
                    .zip(&held[side])
                    .map(|(free, held)| (free * utilisation - held).max(0.0))
                    .collect()
            });
            Model { demand: parts.iter().map(|(r, _)| demand_of(r)).collect(), capacity }
        };
        // A fixed part's courtyard is already off the free area.
        let routing = model(&routing_demand, TARGET_UTILISATION_PPM, &|reference| {
            let area = routing_demand(reference).area;
            if fixed.contains(reference) { area - courtyard_area(reference) } else { area }
        });
        let packing = model(&packing_demand, PACKING_UTILISATION_PPM, &|reference| {
            if fixed.contains(reference) { 0.0 } else { courtyard_area(reference) }
        });
        let index: IndexMap<&str, usize> = parts.iter().enumerate().map(|(i, (r, _))| (r.as_str(), i)).collect();
        let mut groups: Vec<Vec<usize>> = scene
            .board
            .placement_groups
            .iter()
            .map(|g| g.references.iter().filter_map(|r| index.get(r.as_str()).copied()).collect::<Vec<usize>>())
            .filter(|members| members.len() >= 2)
            .collect();
        groups.sort_by_key(|members| std::cmp::Reverse(members.len()));
        let mut memberships: Vec<Vec<usize>> = vec![Vec::new(); parts.len()];
        for (group, members) in groups.iter().enumerate() {
            for member in members {
                memberships[*member].push(group);
            }
        }
        let routing_total: f64 = routing.demand.iter().map(|d| d.area).sum();
        let courtyard_total: f64 = packing.demand.iter().map(|d| d.area).sum();
        let inflation_ppm =
            if courtyard_total > 0.0 { (routing_total / courtyard_total * 1e6).round() as i64 } else { 0 };
        Spreader { grid, parts, memberships, groups, routing, packing, inflation_ppm }
    }

    /// Movable demand per side and bin at `coordinates`.
    fn demand_grid(&self, model: &Model, coordinates: &Coordinates) -> [Vec<f64>; 2] {
        let mut grid = [vec![0.0; model.capacity[0].len()], vec![0.0; model.capacity[0].len()]];
        for ((reference, side), demand) in self.parts.iter().zip(&model.demand) {
            let at = coordinates[reference];
            let centre = (at[0] + demand.offset.0, at[1] + demand.offset.1);
            self.grid.rasterize(&mut grid[*side], centre, demand.half, demand.area);
        }
        grid
    }

    /// Routing demand over capacity, summed over blocks of `block` x `block`
    /// bins, in parts per million of the movable routing demand.
    fn overflow_ppm(&self, coordinates: &Coordinates, block: usize) -> i64 {
        let demand = self.demand_grid(&self.routing, coordinates);
        let total: f64 = self.routing.demand.iter().map(|d| d.area).sum();
        if total <= 0.0 {
            return 0;
        }
        let (columns, rows) = (self.grid.columns, self.grid.rows);
        let mut overflow = 0.0;
        for (demand, capacity) in demand.iter().zip(&self.routing.capacity) {
            for by in (0..rows).step_by(block) {
                for bx in (0..columns).step_by(block) {
                    let (mut d, mut c) = (0.0, 0.0);
                    for row in by..(by + block).min(rows) {
                        for column in bx..(bx + block).min(columns) {
                            d += demand[row * columns + column];
                            c += capacity[row * columns + column];
                        }
                    }
                    if d > c {
                        overflow += d - c;
                    }
                }
            }
        }
        (overflow / total * 1e6).round() as i64
    }

    /// How crowded the board would be for routing if legalization packed the
    /// parts from `coordinates` as it does without spreading: the courtyards
    /// are spread to [`PACKING_UTILISATION_PPM`] of the free area, and the
    /// routing demand over capacity is measured there on blocks of
    /// [`CROWDING_BLOCK`] bins (parts per million of the routing demand).
    pub fn crowding_ppm(&self, coordinates: &Coordinates) -> i64 {
        let packed = self.look_ahead(&self.packing, coordinates);
        self.overflow_ppm(&packed, CROWDING_BLOCK)
    }

    /// The movable parts' routing demand over their courtyard area (ppm).
    pub fn inflation_ppm(&self) -> i64 {
        self.inflation_ppm
    }

    /// The share of the spreading displacement this seed gets, in parts per
    /// million, and its crowding: the product of two ramps, each 0 at its
    /// start and 1 from its full value on. The inflation ramp runs from
    /// [`INFLATION_START_PPM`] to [`INFLATION_FULL_PPM`] and depends only on
    /// the board; the crowding ramp ([`Self::crowding_ppm`]) runs from 0 to
    /// [`CROWDING_FULL_PPM`]. The crowding is only measured when the
    /// inflation ramp is above 0 (`None` otherwise).
    pub fn strength_ppm(&self, coordinates: &Coordinates) -> (i64, Option<i64>) {
        let inflation = ramp_ppm(self.inflation_ppm - INFLATION_START_PPM, INFLATION_FULL_PPM - INFLATION_START_PPM);
        if inflation == 0 {
            return (0, None);
        }
        let crowding = self.crowding_ppm(coordinates);
        (spread_strength_ppm(self.inflation_ppm, crowding), Some(crowding))
    }

    /// Spread targets of the routing model.
    pub fn targets(&self, coordinates: &Coordinates) -> Coordinates {
        self.look_ahead(&self.routing, coordinates)
    }

    /// Look-ahead positions: every movable part in an overflow window moved
    /// to its bisection position; the others keep their coordinates.
    fn look_ahead(&self, model: &Model, coordinates: &Coordinates) -> Coordinates {
        let mut result = coordinates.clone();
        let demand = self.demand_grid(model, coordinates);
        let centres: Vec<(f64, f64)> = self
            .parts
            .iter()
            .zip(&model.demand)
            .map(|((reference, _), d)| {
                let at = coordinates[reference];
                (at[0] + d.offset.0, at[1] + d.offset.1)
            })
            .collect();
        let keys = self.order_keys(&centres);
        for (side, side_demand) in demand.iter().enumerate() {
            let indexes: Vec<usize> = (0..self.parts.len()).filter(|i| self.parts[*i].1 == side).collect();
            if indexes.is_empty() {
                continue;
            }
            for window in self.windows(model, side, side_demand, &indexes, &centres) {
                let inside: Vec<usize> =
                    indexes.iter().copied().filter(|i| window.contains(self.grid.bin_of(centres[*i]))).collect();
                let mut moved: Vec<(usize, (f64, f64))> = Vec::new();
                self.bisect(model, side, window, inside, &centres, &keys, &mut moved);
                for (index, target) in moved {
                    let entry = &mut result[&self.parts[index].0];
                    entry[0] += target.0 - centres[index].0;
                    entry[1] += target.1 - centres[index].1;
                }
            }
        }
        result
    }

    /// Sort keys of the parts along x and y: the centroid of each of the
    /// part's groups, largest group first, then the part's own centre. Parts
    /// sorted by them keep each group together, so a cut divides at most the
    /// groups it passes through and the others move or stretch whole.
    fn order_keys(&self, centres: &[(f64, f64)]) -> [Vec<Vec<f64>>; 2] {
        let centroids: Vec<(f64, f64)> = self
            .groups
            .iter()
            .map(|members| {
                let count = members.len() as f64;
                (
                    members.iter().map(|m| centres[*m].0).sum::<f64>() / count,
                    members.iter().map(|m| centres[*m].1).sum::<f64>() / count,
                )
            })
            .collect();
        [0, 1].map(|axis| {
            (0..self.parts.len())
                .map(|part| {
                    let pick = |point: (f64, f64)| if axis == 0 { point.0 } else { point.1 };
                    let mut key: Vec<f64> = self.memberships[part].iter().map(|g| pick(centroids[*g])).collect();
                    key.push(pick(centres[part]));
                    key
                })
                .collect()
        })
    }

    /// When `objects` belong to more than one top-level group (a part
    /// without a group is its own), the axis along which the groups are
    /// most distinct: the larger share of the demand-weighted variance of
    /// the centres that lies between the groups' means. Cutting across it
    /// keeps the groups on their own sides. `Some(true)` is x.
    fn separating_axis(&self, model: &Model, objects: &[usize], centres: &[(f64, f64)]) -> Option<bool> {
        let top = |part: usize| self.memberships[part].first().map_or(usize::MAX - part, |g| *g);
        let mut groups: IndexMap<usize, (f64, f64, f64)> = IndexMap::new();
        let (mut sum, mut mean) = (0.0, (0.0, 0.0));
        for part in objects {
            let (w, c) = (model.demand[*part].area.max(1e-9), centres[*part]);
            let entry = groups.entry(top(*part)).or_insert((0.0, 0.0, 0.0));
            *entry = (entry.0 + w, entry.1 + w * c.0, entry.2 + w * c.1);
            sum += w;
            mean = (mean.0 + w * c.0, mean.1 + w * c.1);
        }
        if groups.len() < 2 {
            return None;
        }
        let mean = (mean.0 / sum, mean.1 / sum);
        let (mut total, mut between) = ((0.0, 0.0), (0.0, 0.0));
        for part in objects {
            let (w, c) = (model.demand[*part].area.max(1e-9), centres[*part]);
            total = (total.0 + w * (c.0 - mean.0).powi(2), total.1 + w * (c.1 - mean.1).powi(2));
        }
        for (w, x, y) in groups.values() {
            let (gx, gy) = (x / w, y / w);
            between = (between.0 + w * (gx - mean.0).powi(2), between.1 + w * (gy - mean.1).powi(2));
        }
        let share = |b: f64, t: f64| if t > 0.0 { b / t } else { 0.0 };
        Some(share(between.0, total.0) >= share(between.1, total.1))
    }

    fn window_capacity(&self, model: &Model, side: usize, window: &Window) -> f64 {
        let mut total = 0.0;
        for row in window.y0..=window.y1 {
            for column in window.x0..=window.x1 {
                total += model.capacity[side][row * self.grid.columns + column];
            }
        }
        total
    }

    /// Overflow windows: the bins whose demand exceeds their capacity,
    /// merged when they touch, each grown by a bin per side until its
    /// capacity holds the demand of the parts whose centres it contains.
    fn windows(
        &self,
        model: &Model,
        side: usize,
        demand: &[f64],
        indexes: &[usize],
        centres: &[(f64, f64)],
    ) -> Vec<Window> {
        let columns = self.grid.columns;
        let mut windows: Vec<Window> = Vec::new();
        for row in 0..self.grid.rows {
            for column in 0..columns {
                let cell = row * columns + column;
                if demand[cell] > model.capacity[side][cell] + 1e-9 {
                    windows.push(Window { x0: column, y0: row, x1: column, y1: row });
                }
            }
        }
        let full = Window { x0: 0, y0: 0, x1: columns - 1, y1: self.grid.rows - 1 };
        let window_demand = |window: &Window| -> f64 {
            indexes
                .iter()
                .filter(|i| window.contains(self.grid.bin_of(centres[**i])))
                .map(|i| model.demand[*i].area)
                .sum()
        };
        loop {
            let mut merged = true;
            while merged {
                merged = false;
                'outer: for a in 0..windows.len() {
                    for b in a + 1..windows.len() {
                        let reach = Window {
                            x0: windows[a].x0.saturating_sub(1),
                            y0: windows[a].y0.saturating_sub(1),
                            x1: windows[a].x1 + 1,
                            y1: windows[a].y1 + 1,
                        };
                        if reach.overlaps(&windows[b]) {
                            windows[a] = windows[a].union(&windows[b]);
                            windows.remove(b);
                            merged = true;
                            break 'outer;
                        }
                    }
                }
            }
            let mut grew = false;
            for window in &mut windows {
                if *window == full || window_demand(window) <= self.window_capacity(model, side, window) {
                    continue;
                }
                *window = Window {
                    x0: window.x0.saturating_sub(1),
                    y0: window.y0.saturating_sub(1),
                    x1: (window.x1 + 1).min(full.x1),
                    y1: (window.y1 + 1).min(full.y1),
                };
                grew = true;
            }
            if !grew {
                return windows;
            }
        }
    }

    /// Recursive capacity bisection of `objects` over `window`.
    #[allow(clippy::too_many_arguments)]
    fn bisect(
        &self,
        model: &Model,
        side: usize,
        window: Window,
        mut objects: Vec<usize>,
        centres: &[(f64, f64)],
        keys: &[Vec<Vec<f64>>; 2],
        out: &mut Vec<(usize, (f64, f64))>,
    ) {
        if objects.is_empty() {
            return;
        }
        let (width, height) = (window.x1 - window.x0 + 1, window.y1 - window.y0 + 1);
        if (width == 1 && height == 1) || objects.len() == 1 {
            self.place_leaf(model, side, window, &objects, centres, keys, out);
            return;
        }
        let vertical = match self.separating_axis(model, &objects, centres) {
            Some(vertical) if (vertical && width > 1) || (!vertical && height > 1) => vertical,
            _ => width >= height,
        };
        let (first, second) = if vertical {
            let cut = window.x0 + width / 2;
            (Window { x1: cut - 1, ..window }, Window { x0: cut, ..window })
        } else {
            let cut = window.y0 + height / 2;
            (Window { y1: cut - 1, ..window }, Window { y0: cut, ..window })
        };
        let (c1, c2) = (self.window_capacity(model, side, &first), self.window_capacity(model, side, &second));
        if c1 + c2 <= 0.0 {
            self.place_leaf(model, side, window, &objects, centres, keys, out);
            return;
        }
        let along = &keys[if vertical { 0 } else { 1 }];
        objects.sort_by(|a, b| compare_keys(&along[*a], &along[*b]).then(a.cmp(b)));
        let total: f64 = objects.iter().map(|i| model.demand[*i].area).sum();
        let wanted = total * c1 / (c1 + c2);
        // The split whose first part's demand is nearest the first half's share.
        let (mut split, mut running, mut best) = (0, 0.0, wanted);
        for (position, index) in objects.iter().enumerate() {
            running += model.demand[*index].area;
            let error = (running - wanted).abs();
            if error < best {
                best = error;
                split = position + 1;
            }
        }
        let rest = objects.split_off(split);
        self.bisect(model, side, first, objects, centres, keys, out);
        self.bisect(model, side, second, rest, centres, keys, out);
    }

    /// Final positions in a window. A lone part whose centre is in a bin of
    /// the window with capacity stays. Otherwise the parts, in their order
    /// along the window, take evenly spaced points of a square lattice over
    /// the window's bins with capacity.
    #[allow(clippy::too_many_arguments)]
    fn place_leaf(
        &self,
        model: &Model,
        side: usize,
        window: Window,
        objects: &[usize],
        centres: &[(f64, f64)],
        keys: &[Vec<Vec<f64>>; 2],
        out: &mut Vec<(usize, (f64, f64))>,
    ) {
        let columns = self.grid.columns;
        if let [index] = objects {
            let (column, row) = self.grid.bin_of(centres[*index]);
            if window.contains((column, row)) && model.capacity[side][row * columns + column] > 0.0 {
                out.push((*index, centres[*index]));
                return;
            }
        }
        let count = objects.len();
        let per_side = (count as f64).sqrt().ceil() as usize;
        let step = self.grid.bin / per_side as f64;
        let mut points: Vec<(f64, f64)> = Vec::new();
        for row in window.y0..=window.y1 {
            for column in window.x0..=window.x1 {
                if model.capacity[side][row * columns + column] <= 0.0 {
                    continue;
                }
                let x0 = self.grid.origin.0 + column as f64 * self.grid.bin;
                let y0 = self.grid.origin.1 + row as f64 * self.grid.bin;
                for j in 0..per_side {
                    for i in 0..per_side {
                        points.push((x0 + (i as f64 + 0.5) * step, y0 + (j as f64 + 0.5) * step));
                    }
                }
            }
        }
        if points.is_empty() {
            let (x0, y0) = self.grid.centre(window.x0, window.y0);
            let (x1, y1) = self.grid.centre(window.x1, window.y1);
            points.push(((x0 + x1) / 2.0, (y0 + y1) / 2.0));
        }
        let mut order: Vec<usize> = objects.to_vec();
        order.sort_by(|a, b| {
            compare_keys(&keys[1][*a], &keys[1][*b]).then(compare_keys(&keys[0][*a], &keys[0][*b])).then(a.cmp(b))
        });
        for (position, index) in order.into_iter().enumerate() {
            out.push((index, points[position * points.len() / count]));
        }
    }
}
