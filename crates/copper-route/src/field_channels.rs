//! Field channel assignment (escape plan E14e and E15).
//!
//! Once the via lattice has fixed every ball's via site, each signal ball
//! that leaves on an inner layer needs a way from its via to the edge of the
//! ball field on that layer. On an inner layer nothing stands at a ball
//! position; the vias stand on the cell centres between the balls. So each
//! layer of a field is a graph: a node at every ball position, an edge
//! between two orthogonally neighbouring ball positions that crosses the gap
//! between two cell centres, and a boundary gap beyond every outermost ball
//! position (the sinks). A gap carries the width the E13 arithmetic leaves
//! between the keep-outs of the vias standing on its two cell centres on that
//! layer; an empty cell centre gives its room back up to half a spacing. A
//! unit consumes its width plus the spacing.
//!
//! Units are the lattice's pair sites (one unit of two members) and its
//! sited single-ended signal balls; supply balls go to a plane and are left
//! out. A net uses one layer. Pairs come first, outermost first: per pair, a
//! two-unit min-cost flow per layer and pair of neighbouring boundary gaps
//! (vertex-disjoint member paths), or one coupled path where the pair's
//! necked copper fits the gaps, ranked by the side facing the pair's far end,
//! then layer order, then length, bends and the members' length difference.
//! Every pair path is built as copper and checked exactly; a path that fails
//! is not used. The single balls then share what the pairs left in one
//! min-cost flow over all layers, followed by a bounded repair that moves a
//! pair to another of its choices when that gives more single balls a path.
//!
//! All copper runs through the ball positions, so a ball position or gap a
//! pair's path takes is closed to every other unit. Single balls share gaps
//! and positions up to their room. They are interchangeable for an escape
//! (any one may take any free way out), so two single-ball paths that meet
//! inside a position can exchange their tails without changing any gap's
//! load; their reported paths are one decomposition of the flow.
//!
//! The plan is diagnostics plus the pair router's planned paths: no copper of
//! single balls is emitted and nothing is reserved for them.
//!
//! Two ball grids that face each other plan a pair between them jointly
//! (E16). The package planned second takes the first's exit as its target:
//! the same layer, the same position along the boundary the two share, and
//! the same order as the other pairs it shares the layer and side with. The
//! package planned first aims at the pair's balls at the other end, weakly,
//! and at a pair that stays on the surface there strongly (such a pair has
//! no unit in that package's plan, but its place along the boundary is a
//! fact both plans read). A pair takes a choice out of order only when it
//! has none in order, and a package keeps its joint plan only when every
//! unit that has a path in the plan it makes on its own still has one. Pairs
//! that still cross, turn away or have no path are tried on their other layers.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use indexmap::{IndexMap, IndexSet};

use copper_json::Value;
use copper_pcb::board::{NetRoutingRule, PadReference, PhysicalBoard, Placement, TrackSegment, Via};
use copper_pcb::transform::transformed_local_point;
use copper_physical::{CopperLayer, Point};

use crate::Result;
use crate::escape_plan::{MinCostFlow, channel_rules, pair_copper};
use crate::package_patterns::{BallGrid, ball_grid};
use crate::pair_search::{HEADS, illegal_reason, tracks};
use crate::routing_clearance::RoutingClearanceIndex;
use crate::via_lattice::{LatticeResult, PackageLattice};

/// Cost of one gap crossed.
const STEP: i64 = 4;
/// Cost of the diagonal from a via to its first ball position.
const START: i64 = 2;
/// Cost of a change of direction.
const BEND: i64 = 1;
/// Pair choices kept per pair: tried by the exact check in cost order, and
/// the alternatives of the repair.
const PAIR_CHOICES: usize = 4;
/// Two-unit flows evaluated per pair.
const PAIR_FLOWS: usize = 64;
/// Flows without two disjoint paths after which a layer's side is given up
/// (the members' separate distances bound each pair of exits, so infeasible
/// exits of a cheap side would otherwise spend the whole budget).
const SIDE_FAILURES: usize = 3;
/// Pair moves the pair repair tries per package.
const PAIR_REPAIRS: usize = 32;
/// Two-unit flows per layer and side when checking that a pair still has a way out.
const ESCAPE_FLOWS: usize = 2;
/// Single-ball flows the pair repair runs per package.
const REPAIR_FLOWS: usize = 8;
/// Full channels listed per layer for a unit without a path.
const LISTED: usize = 8;
const UNBOUNDED: i64 = 1 << 40;
/// The coupled tail beyond the field, as the pair router's straight lanes use.
const TAIL_NM: i64 = 300_000;
/// Cost per pitch between a pair's exit and its target along the shared
/// boundary, when the target is the other end's planned exit or a pair that
/// stays on the surface there: more than the two members' steps to get there
/// inside the field, so the pair bends in the field rather than between the
/// packages.
const ALIGNED: i64 = 3 * STEP;
/// The same when the target is only where the pair's balls lie at the other
/// end: less than one member's step, so it orders choices of equal length.
const TOWARDS: i64 = STEP - 1;
/// Plans of a package with one more pair released from its target, before
/// the joint plan is refused.
const JOINT_RETRIES: usize = 4;
/// Plans tried with pairs moved to another of their layers, to take faults
/// between two facing packages out of the joint plan.
const LAYER_TRIALS: usize = 1536;
/// How much worse than the best plan (`Faults::score`) one may be that is searched on from: two crossings.
const UPHILL: usize = 4;
/// How many trials are planned side by side.
const TRIALS_AT_ONCE: usize = 6;
/// How many pitches longer than the shortest way a planned path is before it counts as a detour.
const DETOUR_PITCHES: i64 = 4;

/// A pair's planned escape on its inner layer (E15): the two member
/// polylines from their vias, in the order of the pair's nets, to the point
/// beyond the field where they run coupled, `center` with the heading of the
/// coupled tail (`HEADS`) and the first member's side of it (`sign`, as the
/// pair router's ports).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PairPath {
    pub layer: CopperLayer,
    pub first: Vec<Point>,
    pub second: Vec<Point>,
    pub center: Point,
    pub heading: usize,
    pub sign: i64,
    /// The members run coupled through one channel (necked) rather than one per channel.
    pub coupled: bool,
}

impl PairPath {
    /// The same path with its members exchanged.
    pub(crate) fn swapped(&self) -> PairPath {
        PairPath { first: self.second.clone(), second: self.first.clone(), sign: -self.sign, ..self.clone() }
    }

    fn report(&self) -> Value {
        object(vec![
            ("layer", Value::from(self.layer.value())),
            ("coupled", Value::from(self.coupled)),
            ("first", polyline(&self.first)),
            ("second", polyline(&self.second)),
            ("center_nm", point(self.center)),
            ("heading", Value::from(self.heading as i64)),
            ("sign", Value::from(self.sign)),
        ])
    }
}

/// A gap on the boundary of the region a unit without a path can reach: full
/// (its tracks taken by the units in `held_by`) or closed (`closed` says why).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullChannel {
    pub layer: CopperLayer,
    /// The gap's midpoint.
    pub at: Point,
    /// Tracks of the unit's width the gap carries when nothing uses it.
    pub tracks: i64,
    pub held_by: Vec<String>,
    pub closed: Option<String>,
}

impl FullChannel {
    fn report(&self) -> Value {
        object(vec![
            ("layer", Value::from(self.layer.value())),
            ("at_nm", point(self.at)),
            ("tracks", Value::from(self.tracks)),
            ("held_by", Value::Array(self.held_by.iter().map(|pad| Value::from(pad.as_str())).collect())),
            ("closed", self.closed.as_deref().map_or(Value::Null, Value::from)),
        ])
    }

    /// `In1.Cu (12.300, 4.500) by U.B2` or `... closed: vias U.B2, U.C3`.
    pub fn text(&self) -> String {
        let at = format!("{} ({:.3}, {:.3})", self.layer.value(), self.at.x_nm as f64 / 1e6, self.at.y_nm as f64 / 1e6);
        match &self.closed {
            Some(why) => format!("{at} closed: {why}"),
            None => format!("{at} held by {}", self.held_by.join(", ")),
        }
    }
}

/// What a pair's exit at one of two facing ball grids was planned from (E16).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JointExit {
    /// The component at the pair's other end.
    pub with: String,
    /// `planned exit` (the other end was planned first), `surface pair` (it
    /// stays on the surface there) or `balls` (it is planned later).
    pub basis: &'static str,
    /// The target's place along the shared boundary: the board coordinate
    /// across the exit heading (y for a side facing +x or -x).
    pub target_nm: i64,
    /// The exit's distance from the target along the boundary; None when the
    /// pair has no path or leaves by another side.
    pub offset_nm: Option<i64>,
    /// Whether the exit lies on the same side of every other pair on its
    /// layer and side as its target does of theirs.
    pub in_order: Option<bool>,
}

impl JointExit {
    fn report(&self) -> Value {
        object(vec![
            ("with", Value::from(self.with.as_str())),
            ("basis", Value::from(self.basis)),
            ("target_nm", Value::from(self.target_nm)),
            ("offset_nm", self.offset_nm.map_or(Value::Null, Value::from)),
            ("in_order", self.in_order.map_or(Value::Null, Value::from)),
        ])
    }
}

/// A pair that leaves a ball grid on the surface (the lattice's surface
/// policy): it has no via site and no unit, but the plan of its other end
/// reads where it lies along the boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfacePair {
    pub pads: Vec<PadReference>,
    pub nets: Vec<String>,
    /// The board side facing the pair's far end.
    pub facing: Option<&'static str>,
    /// The middle of the pair's two balls.
    pub at: Point,
}

impl SurfacePair {
    fn report(&self) -> Value {
        object(vec![
            ("pads", Value::Array(self.pads.iter().map(|pad| Value::from(pad_name(pad))).collect())),
            ("nets", Value::Array(self.nets.iter().map(|net| Value::from(net.as_str())).collect())),
            ("facing", self.facing.map_or(Value::Null, Value::from)),
            ("at_nm", point(self.at)),
        ])
    }
}

/// One unit of a field: a single ball or a pair, with its path or why it has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelUnit {
    pub pads: Vec<PadReference>,
    pub nets: Vec<String>,
    pub ring: i64,
    pub layer: Option<CopperLayer>,
    /// The board side of the exit: `-x`, `+x`, `-y` or `+y`.
    pub side: Option<&'static str>,
    /// The side facing the far end of the unit's nets.
    pub facing: Option<&'static str>,
    /// Single ball: its path from the via to the exit point.
    pub path: Vec<Point>,
    /// Pair: its planned path.
    pub pair: Option<PairPath>,
    /// Pair whose other end was planned first: whether this end's lane
    /// order is the one that end's order needs (E16).
    pub lane_order_agrees: Option<bool>,
    /// Pair between two ball grids that face each other: what its exit here
    /// was planned from and how it came out (E16).
    pub joint: Option<JointExit>,
    pub reason: Option<String>,
    pub full: Vec<FullChannel>,
    /// The gaps the unit's path crosses: layer, midpoint and tracks (a
    /// coupled pair puts two through one gap).
    pub channels: Vec<(CopperLayer, Point, i64)>,
}

impl ChannelUnit {
    pub fn is_pair(&self) -> bool {
        self.pads.len() == 2
    }

    pub fn has_path(&self) -> bool {
        self.reason.is_none() && self.layer.is_some()
    }

    /// `REF.PAD` of each ball, joined by `/`.
    pub fn name(&self) -> String {
        self.pads.iter().map(pad_name).collect::<Vec<_>>().join("/")
    }

    fn report(&self) -> Value {
        let mut fields = vec![
            ("pads", Value::Array(self.pads.iter().map(|pad| Value::from(pad_name(pad))).collect())),
            ("nets", Value::Array(self.nets.iter().map(|net| Value::from(net.as_str())).collect())),
            ("kind", Value::from(if self.is_pair() { "pair" } else { "single" })),
            ("ring", Value::from(self.ring)),
            ("layer", self.layer.map_or(Value::Null, |layer| Value::from(layer.value()))),
            ("side", self.side.map_or(Value::Null, Value::from)),
            ("facing", self.facing.map_or(Value::Null, Value::from)),
            ("reason", self.reason.as_deref().map_or(Value::Null, Value::from)),
        ];
        if !self.path.is_empty() {
            fields.push(("path", polyline(&self.path)));
        }
        if let Some(pair) = &self.pair {
            fields.push(("pair_path", pair.report()));
        }
        if let Some(agrees) = self.lane_order_agrees {
            fields.push(("lane_order_agrees", Value::from(agrees)));
        }
        if let Some(joint) = &self.joint {
            fields.push(("joint", joint.report()));
        }
        if !self.full.is_empty() {
            fields.push(("full_channels", Value::Array(self.full.iter().map(FullChannel::report).collect())));
        }
        object(fields)
    }
}

/// The use of one layer of a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerUse {
    pub layer: CopperLayer,
    /// Units with a path on the layer (a pair counts once).
    pub units: usize,
    pub pairs: usize,
    /// Per board side: tracks leaving the field there, and the tracks its
    /// boundary gaps carry when nothing uses them.
    pub exits: Vec<(&'static str, i64, i64)>,
}

impl LayerUse {
    fn report(&self) -> Value {
        object(vec![
            ("layer", Value::from(self.layer.value())),
            ("units", Value::from(self.units as i64)),
            ("pairs", Value::from(self.pairs as i64)),
            (
                "exits",
                Value::Array(
                    self.exits
                        .iter()
                        .map(|(side, used, available)| {
                            object(vec![
                                ("side", Value::from(*side)),
                                ("used", Value::from(*used)),
                                ("available", Value::from(*available)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

/// The channel assignment of one ball grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageChannels {
    pub component: String,
    pub pitch_nm: i64,
    /// Why the package was not planned (no units counts as planned).
    pub skipped: Option<String>,
    pub layers: Vec<LayerUse>,
    pub units: Vec<ChannelUnit>,
    /// Pairs the repair moved to another of their choices.
    pub repairs: usize,
    /// Pairs that stay on the surface, in the order they lie along each side.
    pub surface_pairs: Vec<SurfacePair>,
    /// Pairs planned without their target (E16): with it they had no path,
    /// or the plan dropped a path the package has on its own.
    pub joint_released: Vec<String>,
    /// Why the plan made with the other ends' exits was not kept (E16): a
    /// unit that has a path in the package's own plan lost it.
    pub joint_refused: Option<String>,
}

impl PackageChannels {
    pub fn with_path(&self) -> usize {
        self.units.iter().filter(|unit| unit.has_path()).count()
    }

    pub fn pairs(&self) -> usize {
        self.units.iter().filter(|unit| unit.is_pair()).count()
    }

    pub fn pairs_with_path(&self) -> usize {
        self.units.iter().filter(|unit| unit.is_pair() && unit.has_path()).count()
    }

    /// Pairs planned from their other end (E16).
    pub fn joint_pairs(&self) -> usize {
        self.units.iter().filter(|unit| unit.joint.is_some()).count()
    }

    /// The units here that have a path in `own` and none here.
    pub(crate) fn dropped_from(&self, own: &PackageChannels) -> Vec<&ChannelUnit> {
        let had = |unit: &ChannelUnit| own.units.iter().any(|other| other.pads == unit.pads && other.has_path());
        self.units.iter().filter(|unit| !unit.has_path() && had(unit)).collect()
    }

    fn report(&self) -> Value {
        let without: Vec<Value> = self.units.iter().filter(|unit| !unit.has_path()).map(ChannelUnit::report).collect();
        let with: Vec<Value> = self.units.iter().filter(|unit| unit.has_path()).map(ChannelUnit::report).collect();
        object(vec![
            ("component", Value::from(self.component.as_str())),
            ("pitch_nm", Value::from(self.pitch_nm)),
            ("skipped", self.skipped.as_deref().map_or(Value::Null, Value::from)),
            ("units", Value::from(self.units.len() as i64)),
            ("with_path", Value::from(self.with_path() as i64)),
            ("pairs", Value::from(self.pairs() as i64)),
            ("pairs_with_path", Value::from(self.pairs_with_path() as i64)),
            (
                "coupled_pairs",
                Value::from(
                    self.units.iter().filter(|unit| unit.pair.as_ref().is_some_and(|pair| pair.coupled)).count() as i64,
                ),
            ),
            ("repairs", Value::from(self.repairs as i64)),
            (
                "joint",
                object(vec![
                    ("pairs", Value::from(self.joint_pairs() as i64)),
                    (
                        "in_order",
                        Value::from(
                            self.units
                                .iter()
                                .filter(|unit| unit.joint.as_ref().is_some_and(|joint| joint.in_order == Some(true)))
                                .count() as i64,
                        ),
                    ),
                    (
                        "released",
                        Value::Array(self.joint_released.iter().map(|name| Value::from(name.as_str())).collect()),
                    ),
                    ("refused", self.joint_refused.as_deref().map_or(Value::Null, Value::from)),
                ]),
            ),
            ("surface_pairs", Value::Array(self.surface_pairs.iter().map(SurfacePair::report).collect())),
            ("layers", Value::Array(self.layers.iter().map(LayerUse::report).collect())),
            ("without_path", Value::Array(without)),
            ("paths", Value::Array(with)),
            ("single_ball_copper", Value::from("not_emitted")),
        ])
    }
}

/// The channel assignment of every ball grid a via lattice planned.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelPlan {
    pub packages: Vec<PackageChannels>,
}

impl ChannelPlan {
    pub fn report(&self) -> Value {
        object(vec![("packages", Value::Array(self.packages.iter().map(PackageChannels::report).collect()))])
    }

    /// Every planned pair path: the pair's two balls, first net first, and its path.
    pub(crate) fn pair_paths(&self) -> impl Iterator<Item = (&PadReference, &PadReference, &PairPath)> {
        self.packages.iter().flat_map(|package| &package.units).filter_map(|unit| {
            unit.pair.as_ref().filter(|_| unit.has_path()).map(|path| (&unit.pads[0], &unit.pads[1], path))
        })
    }
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

fn point(at: Point) -> Value {
    Value::Array(vec![Value::from(at.x_nm), Value::from(at.y_nm)])
}

fn polyline(points: &[Point]) -> Value {
    Value::Array(points.iter().map(|at| point(*at)).collect())
}

fn pad_name(pad: &PadReference) -> String {
    format!("{}.{}", pad.component, pad.pad)
}

// --------------------------------------------------------------------------- field

/// A gap between two cell centres: `H(a, j)` between the ball positions
/// `(a, j)` and `(a + 1, j)`, `V(i, b)` between `(i, b)` and `(i, b + 1)`.
/// An index of -1 or the last one lies on the field boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Gap {
    H(i64, i64),
    V(i64, i64),
}

/// Positions around a ball position, in order around it: the four sides
/// (W, N, E, S of the footprint frame at 0, 2, 4, 6) and the four cell
/// centres at its corners (NW 1, NE 3, SE 5, SW 7).
type Position = u8;

const W: Position = 0;
const N: Position = 2;
const E: Position = 4;
const S: Position = 6;

/// A ball grid's geometry in its footprint frame, placed on the board.
struct Field<'a> {
    pose: &'a Placement,
    nx: i64,
    ny: i64,
    pitch: i64,
    half: i64,
    x0: i64,
    y0: i64,
    tolerance: i64,
    origin: Point,
    ax: Point,
    ay: Point,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Cell((i64, i64)),
    Tile((i64, i64)),
}

impl<'a> Field<'a> {
    fn new(pose: &'a Placement, grid: &BallGrid) -> Self {
        let (x0, y0, pitch) = (grid.xs_nm[0], grid.ys_nm[0], grid.pitch_nm);
        let at = |x: i64, y: i64| transformed_local_point(pose, Point::new(x, y));
        let origin = at(x0, y0);
        let ax = at(x0 + pitch, y0);
        let ay = at(x0, y0 + pitch);
        Field {
            pose,
            nx: grid.xs_nm.len() as i64,
            ny: grid.ys_nm.len() as i64,
            pitch,
            half: pitch.div_euclid(2),
            x0,
            y0,
            tolerance: grid.tolerance_nm,
            origin,
            ax: Point::new(ax.x_nm - origin.x_nm, ax.y_nm - origin.y_nm),
            ay: Point::new(ay.x_nm - origin.x_nm, ay.y_nm - origin.y_nm),
        }
    }

    /// Whether the ball lines run along the board axes (octilinear channels).
    fn on_axes(&self) -> bool {
        let axis = |v: Point| (v.x_nm == 0) != (v.y_nm == 0) && v.x_nm.abs().max(v.y_nm.abs()) == self.pitch;
        axis(self.ax) && axis(self.ay)
    }

    fn at(&self, x: i64, y: i64) -> Point {
        transformed_local_point(self.pose, Point::new(x, y))
    }

    fn node(&self, (i, j): (i64, i64)) -> Point {
        self.at(self.x0 + i * self.pitch, self.y0 + j * self.pitch)
    }

    fn centre(&self) -> Point {
        let a = self.node((0, 0));
        let b = self.node((self.nx - 1, self.ny - 1));
        Point::new((a.x_nm + b.x_nm).div_euclid(2), (a.y_nm + b.y_nm).div_euclid(2))
    }

    /// The cell centre or ball position `at` stands on, within the field and
    /// one cell around it.
    fn locate(&self, at: Point) -> Option<Spot> {
        let (dx, dy) = ((at.x_nm - self.origin.x_nm) as f64, (at.y_nm - self.origin.y_nm) as f64);
        let square = (self.pitch as f64) * (self.pitch as f64);
        let u = (dx * self.ax.x_nm as f64 + dy * self.ax.y_nm as f64) / square;
        let v = (dx * self.ay.x_nm as f64 + dy * self.ay.y_nm as f64) / square;
        let slack = (self.tolerance as f64 + 1.0) / self.pitch as f64;
        let (cx, cy) = ((u - 0.5).round(), (v - 0.5).round());
        if (u - 0.5 - cx).abs() <= slack && (v - 0.5 - cy).abs() <= slack {
            let cell = (cx as i64, cy as i64);
            return self.cell_index(cell).map(|_| Spot::Cell(cell));
        }
        let tile = (u.round() as i64, v.round() as i64);
        (u > -0.5 && v > -0.5 && u < self.nx as f64 - 0.5 && v < self.ny as f64 - 0.5).then_some(Spot::Tile(tile))
    }

    fn tiles(&self) -> usize {
        (self.nx * self.ny) as usize
    }

    fn tile_index(&self, (i, j): (i64, i64)) -> Option<usize> {
        ((0..self.nx).contains(&i) && (0..self.ny).contains(&j)).then(|| (i * self.ny + j) as usize)
    }

    fn tile_of(&self, index: usize) -> (i64, i64) {
        (index as i64 / self.ny, index as i64 % self.ny)
    }

    fn cell_index(&self, (cx, cy): (i64, i64)) -> Option<usize> {
        ((-1..self.nx).contains(&cx) && (-1..self.ny).contains(&cy))
            .then(|| ((cx + 1) * (self.ny + 1) + cy + 1) as usize)
    }

    fn cells(&self) -> usize {
        ((self.nx + 1) * (self.ny + 1)) as usize
    }

    fn gaps(&self) -> usize {
        ((self.nx + 1) * self.ny + self.nx * (self.ny + 1)) as usize
    }

    fn gap_index(&self, gap: Gap) -> usize {
        match gap {
            Gap::H(a, j) => ((a + 1) * self.ny + j) as usize,
            Gap::V(i, b) => ((self.nx + 1) * self.ny + i * (self.ny + 1) + b + 1) as usize,
        }
    }

    fn gap_of(&self, index: usize) -> Gap {
        let index = index as i64;
        let horizontal = (self.nx + 1) * self.ny;
        if index < horizontal {
            Gap::H(index / self.ny - 1, index % self.ny)
        } else {
            let rest = index - horizontal;
            Gap::V(rest / (self.ny + 1), rest % (self.ny + 1) - 1)
        }
    }

    /// The two cell centres a gap lies between.
    fn gap_cells(&self, gap: Gap) -> [(i64, i64); 2] {
        match gap {
            Gap::H(a, j) => [(a, j - 1), (a, j)],
            Gap::V(i, b) => [(i - 1, b), (i, b)],
        }
    }

    /// The ball positions on either side of a gap with the side they meet it
    /// on; one is missing on the boundary.
    fn gap_tiles(&self, gap: Gap) -> [Option<((i64, i64), Position)>; 2] {
        let inside = |tile: (i64, i64), side: Position| self.tile_index(tile).map(|_| (tile, side));
        match gap {
            Gap::H(a, j) => [inside((a, j), E), inside((a + 1, j), W)],
            Gap::V(i, b) => [inside((i, b), S), inside((i, b + 1), N)],
        }
    }

    /// The gap a ball position meets on `side`.
    fn side_gap(&self, (i, j): (i64, i64), side: Position) -> Gap {
        match side {
            W => Gap::H(i - 1, j),
            E => Gap::H(i, j),
            N => Gap::V(i, j - 1),
            _ => Gap::V(i, j),
        }
    }

    /// A boundary gap's side (0 W, 1 N, 2 E, 3 S of the footprint frame) and
    /// its place along that side.
    fn boundary(&self, gap: Gap) -> Option<(usize, i64)> {
        match gap {
            Gap::H(-1, j) => Some((0, j)),
            Gap::H(a, j) if a == self.nx - 1 => Some((2, j)),
            Gap::V(i, -1) => Some((1, i)),
            Gap::V(i, b) if b == self.ny - 1 => Some((3, i)),
            _ => None,
        }
    }

    fn boundary_gap(&self, side: usize, k: i64) -> Gap {
        match side {
            0 => Gap::H(-1, k),
            1 => Gap::V(k, -1),
            2 => Gap::H(self.nx - 1, k),
            _ => Gap::V(k, self.ny - 1),
        }
    }

    fn side_len(&self, side: usize) -> i64 {
        if side.is_multiple_of(2) { self.ny } else { self.nx }
    }

    fn gap_point(&self, gap: Gap) -> Point {
        match gap {
            Gap::H(a, j) => self.at(self.x0 + a * self.pitch + self.half, self.y0 + j * self.pitch),
            Gap::V(i, b) => self.at(self.x0 + i * self.pitch, self.y0 + b * self.pitch + self.half),
        }
    }

    /// The point one pitch beyond the outermost ball line a boundary gap leads to.
    fn exit_point(&self, gap: Gap) -> Point {
        match gap {
            Gap::H(-1, j) => self.node((-1, j)),
            Gap::H(_, j) => self.node((self.nx, j)),
            Gap::V(i, -1) => self.node((i, -1)),
            Gap::V(i, _) => self.node((i, self.ny)),
        }
    }

    /// The two ends of the straight piece through a gap along its ball line.
    fn gap_probe(&self, gap: Gap) -> (Point, Point) {
        let [a, b] = self.gap_tiles(gap);
        match (a, b) {
            (Some((a, _)), Some((b, _))) => (self.node(a), self.node(b)),
            (Some((a, _)), None) | (None, Some((a, _))) => (self.node(a), self.exit_point(gap)),
            (None, None) => unreachable!("a gap touches the field"),
        }
    }

    /// The board heading (`HEADS`) out of the field on `side`.
    fn side_heading(&self, side: usize) -> usize {
        let v = match side {
            0 => Point::new(-self.ax.x_nm, -self.ax.y_nm),
            1 => Point::new(-self.ay.x_nm, -self.ay.y_nm),
            2 => self.ax,
            _ => self.ay,
        };
        HEADS.iter().position(|head| *head == (v.x_nm.signum(), v.y_nm.signum())).expect("an axis heading")
    }

    fn side_name(&self, side: usize) -> &'static str {
        match self.side_heading(side) {
            0 => "+x",
            2 => "+y",
            4 => "-x",
            _ => "-y",
        }
    }

    /// The position of cell `cell` around ball position `tile`, if it is a corner of it.
    fn corner(&self, (i, j): (i64, i64), (cx, cy): (i64, i64)) -> Option<Position> {
        match (cx - (i - 1), cy - (j - 1)) {
            (0, 0) => Some(1),
            (1, 0) => Some(3),
            (1, 1) => Some(5),
            (0, 1) => Some(7),
            _ => None,
        }
    }

    /// The ball positions around a cell centre (it is a corner of each).
    fn tiles_around(&self, (cx, cy): (i64, i64)) -> Vec<(i64, i64)> {
        [(cx, cy), (cx + 1, cy), (cx, cy + 1), (cx + 1, cy + 1)]
            .into_iter()
            .filter(|tile| self.tile_index(*tile).is_some())
            .collect()
    }
}

/// The step between two neighbouring ball positions: the gap, the side it
/// leaves the first by and the side it enters the second by.
fn step(field: &Field<'_>, from: (i64, i64), to: (i64, i64)) -> (Gap, Position, Position) {
    match (to.0 - from.0, to.1 - from.1) {
        (1, 0) => (field.side_gap(from, E), E, W),
        (-1, 0) => (field.side_gap(from, W), W, E),
        (0, 1) => (field.side_gap(from, S), S, N),
        _ => (field.side_gap(from, N), N, S),
    }
}

// --------------------------------------------------------------------------- units

/// A unit of the assignment: one ball, or the two balls of a pair (first net first).
struct Unit {
    pads: Vec<PadReference>,
    nets: Vec<String>,
    vias: Vec<Via>,
    cells: Vec<(i64, i64)>,
    ring: i64,
    /// Channel width (breakout width where declared) per member.
    widths: Vec<i64>,
    /// The layers the unit may use, in cost order (the first costs least).
    layers: Vec<CopperLayer>,
    /// Rank of each footprint side by how directly it faces the far end (0 best).
    side_rank: [i64; 4],
    facing: Option<usize>,
    pair: Option<PairRules>,
    /// The lane order (`PairPath::sign`) the pair's other end needs here,
    /// when that end was planned first: the opposite of its own, because
    /// the pair router joins two ports only when their orders are opposite.
    wanted_sign: Option<i64>,
    /// Where the pair should leave, from its other end at a facing ball grid (E16).
    target: Option<Target>,
    /// Why the unit cannot be planned at all.
    unplannable: Option<String>,
}

/// A pair's target exit: a footprint side and the place along it (across
/// the side's heading), with what it was read from.
#[derive(Clone, Debug)]
struct Target {
    side: usize,
    across: i64,
    with: String,
    basis: &'static str,
}

/// One end of a pair at a ball grid, as the other end's plan reads it: the
/// middle of its two balls (of its exit, once planned) and the heading out
/// of the package there (the side facing the pair's far end until planned).
#[derive(Clone, Debug)]
struct PairEnd {
    component: String,
    at: Point,
    heading: Option<usize>,
    basis: &'static str,
}

/// A pair's planned exit at the end planned first, by the pair's first net.
#[derive(Clone, Debug)]
struct FarExit {
    component: String,
    layer: CopperLayer,
    sign: i64,
    at: Point,
    heading: usize,
}

#[derive(Clone, Copy)]
struct PairRules {
    /// Track width the pair router uses (the first net's), and the pair gap.
    width: i64,
    gap: i64,
    clearance: i64,
    /// Necked copper of the coupled pair and its centre spacing.
    coupled_copper: i64,
    coupled_pitch: i64,
}

fn rule_width(board: &PhysicalBoard, rule: Option<&NetRoutingRule>) -> i64 {
    rule.and_then(|rule| rule.width_nm).filter(|width| *width != 0).unwrap_or(board.rules.default_track_width_nm)
}

/// The layers a via spans.
fn spans(board: &PhysicalBoard, via: &Via, layer: CopperLayer) -> bool {
    let position = |layer: CopperLayer| board.stackup.copper_layers.iter().position(|item| *item == layer);
    match (position(via.from_layer), position(via.to_layer), position(layer)) {
        (Some(a), Some(b), Some(at)) => (a.min(b)..=a.max(b)).contains(&at),
        _ => false,
    }
}

fn mounted(pose: &Placement) -> CopperLayer {
    if pose.side == copper_physical::BoardSide::Front { CopperLayer::Front } else { CopperLayer::Back }
}

/// A pad's land on the board.
fn land_point(board: &PhysicalBoard, pad: &PadReference) -> Option<Point> {
    let pose = board.placements.iter().find(|item| item.reference == pad.component)?;
    let land = board.footprints.get(&pose.footprint)?.pads.iter().find(|land| land.number == pad.pad)?;
    Some(transformed_local_point(pose, land.position))
}

/// Rank of each footprint side of `component` by how directly it faces the
/// far ends of `nets` (0 best), and the best side: the far end is the
/// centroid of the nets' pads on other components.
fn far_sides(board: &PhysicalBoard, field: &Field<'_>, component: &str, nets: &[String]) -> ([i64; 4], Option<usize>) {
    let centre = field.centre();
    let mut points = Vec::new();
    for net in board.nets.iter().filter(|net| nets.contains(&net.name)) {
        points
            .extend(net.pads.iter().filter(|pad| pad.component != component).filter_map(|pad| land_point(board, pad)));
    }
    if points.is_empty() {
        return ([0; 4], None);
    }
    let count = points.len() as i128;
    let (sx, sy) = points.iter().fold((0i128, 0i128), |(x, y), p| (x + i128::from(p.x_nm), y + i128::from(p.y_nm)));
    let (dx, dy) = (sx / count - i128::from(centre.x_nm), sy / count - i128::from(centre.y_nm));
    let dots: Vec<i128> = (0..4)
        .map(|side| {
            let (hx, hy) = HEADS[field.side_heading(side)];
            i128::from(hx) * dx + i128::from(hy) * dy
        })
        .collect();
    let mut ranks = [0i64; 4];
    for side in 0..4 {
        ranks[side] = dots.iter().filter(|other| **other > dots[side]).count() as i64;
    }
    let best = (0..4).find(|side| ranks[*side] == 0);
    (ranks, best)
}

#[allow(clippy::too_many_arguments)]
fn units(
    board: &PhysicalBoard,
    lattice: &LatticeResult,
    package: &PackageLattice,
    field: &Field<'_>,
    pose: &Placement,
    supplies: &IndexSet<String>,
) -> Vec<Unit> {
    let rules: IndexMap<&str, &NetRoutingRule> =
        board.net_routing_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let ring = |pad: &PadReference| package.coverage.iter().find(|ball| ball.pad == *pad).map_or(0, |ball| ball.ring);
    let side = mounted(pose);
    let layers_of = |net: &str, via: &Via| -> Vec<CopperLayer> {
        copper_pcb::zones::routing_layers(board, net, rules.get(net).copied())
            .into_iter()
            .filter(|layer| *layer != side && spans(board, via, *layer))
            .collect()
    };
    let far = |nets: &[String]| far_sides(board, field, &package.component, nets);
    let cell_of = |via: &Via| match field.locate(via.position) {
        Some(Spot::Cell(cell)) => Ok(cell),
        _ => Err("via not on a cell centre of the grid".to_owned()),
    };
    let mut result = Vec::new();
    // Pairs, first net first.
    let mut sites: Vec<&crate::via_lattice::PairSite> = package.pair_sites.iter().collect();
    let mut seen: IndexSet<PadReference> = IndexSet::new();
    sites.sort_by(|a, b| a.net.cmp(&b.net).then_with(|| a.pad.cmp(&b.pad)));
    for site in &sites {
        if seen.contains(&site.pad) {
            continue;
        }
        let Some(partner) = sites.iter().find(|other| other.pad == site.partner && other.partner == site.pad) else {
            continue;
        };
        seen.insert(site.pad.clone());
        seen.insert(partner.pad.clone());
        let members = [*site, *partner];
        let nets: Vec<String> = members.iter().map(|member| member.net.clone()).collect();
        let first_layers = layers_of(&site.net, &site.via);
        let second_layers = layers_of(&partner.net, &partner.via);
        let layers: Vec<CopperLayer> = first_layers.into_iter().filter(|layer| second_layers.contains(layer)).collect();
        let (first_rule, second_rule) =
            (rules.get(site.net.as_str()).copied(), rules.get(partner.net.as_str()).copied());
        let clearance = board
            .rules
            .minimum_clearance_nm
            .max(first_rule.and_then(|rule| rule.clearance_nm).unwrap_or(0))
            .max(second_rule.and_then(|rule| rule.clearance_nm).unwrap_or(0));
        let width = rule_width(board, first_rule);
        let (coupled_copper, coupled_pitch) = match first_rule {
            Some(rule) => {
                let (copper, _) = pair_copper(board, rule);
                let (track, _) = channel_rules(board, &rule.net, Some(rule));
                (copper, copper - track)
            }
            None => (2 * width + clearance, width + clearance),
        };
        let (ranks, facing) = far(&nets);
        let cells: Vec<std::result::Result<(i64, i64), String>> = members.iter().map(|m| cell_of(&m.via)).collect();
        let unplannable = cells.iter().find_map(|cell| cell.clone().err());
        result.push(Unit {
            pads: members.iter().map(|member| member.pad.clone()).collect(),
            nets,
            vias: members.iter().map(|member| member.via.clone()).collect(),
            cells: cells.into_iter().map(|cell| cell.unwrap_or((0, 0))).collect(),
            ring: ring(&site.pad).min(ring(&partner.pad)),
            widths: members
                .iter()
                .map(|member| channel_rules(board, &member.net, rules.get(member.net.as_str()).copied()).0)
                .collect(),
            layers,
            side_rank: ranks,
            facing,
            pair: Some(PairRules {
                width,
                gap: first_rule.and_then(|rule| rule.pair_gap_nm).unwrap_or(clearance),
                clearance,
                coupled_copper,
                coupled_pitch,
            }),
            wanted_sign: None,
            target: None,
            unplannable,
        });
    }
    for site in &package.sites {
        if supplies.contains(&site.net) {
            continue;
        }
        let Some(via) = lattice.vias.get(site.via_occurrence) else { continue };
        let nets = vec![site.net.clone()];
        let (ranks, facing) = far(&nets);
        let cell = cell_of(via);
        result.push(Unit {
            pads: vec![site.pad.clone()],
            vias: vec![via.clone()],
            cells: vec![cell.clone().unwrap_or((0, 0))],
            ring: ring(&site.pad),
            widths: vec![channel_rules(board, &site.net, rules.get(site.net.as_str()).copied()).0],
            layers: layers_of(&site.net, via),
            side_rank: ranks,
            facing,
            pair: None,
            wanted_sign: None,
            target: None,
            unplannable: cell.err(),
            nets,
        });
    }
    result
}

// --------------------------------------------------------------------------- layers

/// One layer of a field: what stands on its cell centres, the room of its
/// gaps and ball positions, and what the pairs planned so far hold.
#[derive(Clone)]
struct Layer {
    layer: CopperLayer,
    /// Keep-out radius per cell centre (0: no via there).
    keep: Vec<i64>,
    owner: Vec<String>,
    /// A ball position closed by an obstacle (a via off the cell centres).
    tile_closed: Vec<Option<String>>,
    /// Free width plus one spacing, per gap; 0 when closed.
    room: Vec<i64>,
    /// The same for copper centred on the ball line: the pitch less twice
    /// the larger of the two keep-outs, plus one spacing.
    centred: Vec<i64>,
    closed: Vec<Option<String>>,
    /// The smaller diagonal room of each ball position.
    tile_room: Vec<i64>,
    /// The pair holding each gap.
    held: Vec<Option<usize>>,
    /// The pair whose path passes each ball position, and the tracks it puts there.
    taken: Vec<Option<(usize, i64)>>,
}

/// How the graph of a layer is built: for a pair member, a coupled pair or single balls.
#[derive(Clone, Copy)]
enum Mode {
    Member { unit: i64 },
    Coupled { member: i64, pair: i64 },
    Single { unit: i64 },
}

#[allow(clippy::too_many_arguments)]
fn build_layer(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    field: &Field<'_>,
    layer: CopperLayer,
    spacing: i64,
    probe_width: i64,
    owners: &IndexMap<Point, String>,
) -> Result<Layer> {
    let mut state = Layer {
        layer,
        keep: vec![0; field.cells()],
        owner: vec![String::new(); field.cells()],
        tile_closed: vec![None; field.tiles()],
        room: vec![0; field.gaps()],
        centred: vec![0; field.gaps()],
        closed: vec![None; field.gaps()],
        tile_room: vec![0; field.tiles()],
        held: vec![None; field.gaps()],
        taken: vec![None; field.tiles()],
    };
    for via in board.vias.iter().filter(|via| spans(board, via, layer)) {
        let name = owners.get(&via.position).cloned().unwrap_or_else(|| format!("via {}", via.net));
        match field.locate(via.position) {
            Some(Spot::Cell(cell)) => {
                let slot = field.cell_index(cell).expect("a located cell");
                let keep = ((via.size_nm + 1).div_euclid(2) + spacing)
                    .max((via.drill_nm + 1).div_euclid(2) + board.rules.minimum_hole_clearance_nm);
                if keep > state.keep[slot] {
                    state.keep[slot] = keep;
                    state.owner[slot] = name;
                }
            }
            Some(Spot::Tile(tile)) => {
                if let Some(slot) = field.tile_index(tile) {
                    state.tile_closed[slot] = Some(name);
                }
            }
            None => {}
        }
    }
    let keep = |cell: (i64, i64)| field.cell_index(cell).map_or(0, |slot| state.keep[slot]);
    let reach = |cell: (i64, i64)| match keep(cell) {
        0 => spacing.div_euclid(2),
        radius => radius,
    };
    for slot in 0..field.gaps() {
        let gap = field.gap_of(slot);
        let [a, b] = field.gap_cells(gap);
        let free = field.pitch - reach(a) - reach(b);
        if free < probe_width {
            let names: Vec<String> = [a, b]
                .iter()
                .filter_map(|cell| field.cell_index(*cell))
                .filter(|slot| state.keep[*slot] != 0)
                .map(|slot| state.owner[slot].clone())
                .collect();
            state.closed[slot] = Some(format!("no room between {}", names.join(" and ")));
            continue;
        }
        let (start, end) = field.gap_probe(gap);
        if !index.can_track("", start, end, probe_width, layer)? {
            let probe = TrackSegment { net: String::new(), start, end, width_nm: probe_width, layer };
            let blocker = index.track_blocker_records(&probe)?.into_iter().next().map_or_else(
                || "board edge or keep-out".to_owned(),
                |record| format!("{} {}", record.reason, record.identity),
            );
            state.closed[slot] = Some(blocker);
            continue;
        }
        state.room[slot] = free + spacing;
        state.centred[slot] = (field.pitch - 2 * reach(a).max(reach(b)) + spacing).max(0);
    }
    let diagonal = ((field.pitch as f64) * std::f64::consts::SQRT_2).floor() as i64;
    for slot in 0..field.tiles() {
        let (i, j) = field.tile_of(slot);
        let rooms = [((i - 1, j - 1), (i, j)), ((i, j - 1), (i - 1, j))].map(|(a, b)| diagonal - reach(a) - reach(b));
        state.tile_room[slot] =
            if state.tile_closed[slot].is_some() { 0 } else { rooms[0].min(rooms[1]).max(0) + spacing };
    }
    Ok(state)
}

impl Layer {
    /// Tracks of a unit `unit` wide a gap carries for the mode.
    fn gap_capacity(&self, slot: usize, mode: Mode) -> i64 {
        if self.held[slot].is_some() {
            return 0;
        }
        // Pair copper runs centred on the ball line; single balls may share a gap side by side.
        match mode {
            Mode::Member { unit } => i64::from(self.centred[slot] >= unit),
            Mode::Coupled { pair, .. } => i64::from(self.centred[slot] >= pair),
            Mode::Single { unit } => self.room[slot] / unit.max(1),
        }
    }

    /// Units a ball position takes for the mode. One a pair passes is
    /// closed to every other unit: all copper runs through the ball
    /// positions, so two paths there would touch.
    fn tile_capacity(&self, slot: usize, mode: Mode) -> i64 {
        if self.taken[slot].is_some() {
            return 0;
        }
        match mode {
            Mode::Member { unit } => (self.tile_room[slot] / unit.max(1)).clamp(0, 1),
            Mode::Coupled { member, .. } => i64::from(self.tile_room[slot] / member.max(1) >= 2),
            Mode::Single { unit } => self.tile_room[slot] / unit.max(1),
        }
    }
}

// --------------------------------------------------------------------------- graph

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Plain,
    Hub(usize, (i64, i64)),
    Gap(usize, Gap),
    Via(usize, usize),
}

/// A flow network with node kinds, so a unit path can be read back as ball positions.
#[derive(Default)]
struct Graph {
    kinds: Vec<Kind>,
    edges: Vec<(usize, usize, i64, i64)>,
}

/// Where one layer's nodes are: per ball position its in and out node, per
/// gap its in and out node.
struct Wiring {
    hubs: Vec<Option<(usize, usize)>>,
    gaps: Vec<Option<(usize, usize)>>,
}

impl Graph {
    fn node(&mut self, kind: Kind) -> usize {
        self.kinds.push(kind);
        self.kinds.len() - 1
    }

    fn edge(&mut self, from: usize, to: usize, capacity: i64, cost: i64) {
        if capacity > 0 {
            self.edges.push((from, to, capacity, cost));
        }
    }

    /// The nodes and edges of layer `state` (number `slot`) for `mode`.
    fn wire(&mut self, field: &Field<'_>, slot: usize, state: &Layer, mode: Mode) -> Wiring {
        let mut hubs = vec![None; field.tiles()];
        for (tile, entry) in hubs.iter_mut().enumerate() {
            let capacity = state.tile_capacity(tile, mode);
            if capacity > 0 {
                let at = field.tile_of(tile);
                let (hub_in, hub_out) = (self.node(Kind::Hub(slot, at)), self.node(Kind::Hub(slot, at)));
                self.edge(hub_in, hub_out, capacity, 0);
                *entry = Some((hub_in, hub_out));
            }
        }
        let mut gaps = vec![None; field.gaps()];
        for (number, entry) in gaps.iter_mut().enumerate() {
            let capacity = state.gap_capacity(number, mode);
            if capacity == 0 {
                continue;
            }
            let gap = field.gap_of(number);
            let (gap_in, gap_out) = (self.node(Kind::Gap(slot, gap)), self.node(Kind::Gap(slot, gap)));
            self.edge(gap_in, gap_out, capacity, STEP);
            for (tile, _) in field.gap_tiles(gap).into_iter().flatten() {
                if let Some((hub_in, hub_out)) = hubs[field.tile_index(tile).expect("a tile of the field")] {
                    self.edge(hub_out, gap_in, UNBOUNDED, 0);
                    self.edge(gap_out, hub_in, UNBOUNDED, 0);
                }
            }
            *entry = Some((gap_in, gap_out));
        }
        Wiring { hubs, gaps }
    }

    fn adjacency(&self) -> Vec<Vec<usize>> {
        let mut adjacency = vec![Vec::new(); self.kinds.len()];
        for (number, edge) in self.edges.iter().enumerate() {
            adjacency[edge.0].push(number);
        }
        adjacency
    }

    /// Shortest distances from `from` over edges with capacity, and each
    /// node's last edge.
    fn distances(&self, adjacency: &[Vec<usize>], from: usize) -> (Vec<i64>, Vec<usize>) {
        let mut distance = vec![UNBOUNDED; self.kinds.len()];
        let mut last = vec![usize::MAX; self.kinds.len()];
        distance[from] = 0;
        let mut heap = BinaryHeap::from([Reverse((0i64, from))]);
        while let Some(Reverse((cost, node))) = heap.pop() {
            if cost > distance[node] {
                continue;
            }
            for &edge in &adjacency[node] {
                let (_, end, _, weight) = self.edges[edge];
                if cost + weight < distance[end] {
                    distance[end] = cost + weight;
                    last[end] = edge;
                    heap.push(Reverse((cost + weight, end)));
                }
            }
        }
        (distance, last)
    }

    /// The node path to `to` from the tree of `distances`.
    fn trace(&self, last: &[usize], to: usize) -> Vec<usize> {
        let mut nodes = vec![to];
        let mut at = to;
        while last[at] != usize::MAX {
            at = self.edges[last[at]].0;
            nodes.push(at);
        }
        nodes.reverse();
        nodes
    }

    /// Min-cost max-flow with `extra` edges added; the unit paths as node lists.
    fn flow(&self, extra: &[(usize, usize, i64, i64)], source: usize, sink: usize) -> Vec<Vec<usize>> {
        let mut flow = MinCostFlow::new(self.kinds.len());
        let all: Vec<(usize, usize, i64, i64)> = self.edges.iter().chain(extra).copied().collect();
        let handles: Vec<usize> = all.iter().map(|&(a, b, capacity, cost)| flow.add(a, b, capacity, cost)).collect();
        flow.run(source, sink);
        let mut remaining: Vec<i64> =
            all.iter().zip(&handles).map(|(edge, handle)| flow.edge_flow(edge.0, *handle)).collect();
        let mut out = vec![Vec::new(); self.kinds.len()];
        for (number, edge) in all.iter().enumerate() {
            out[edge.0].push(number);
        }
        let mut paths = Vec::new();
        loop {
            let mut nodes = vec![source];
            let mut at = source;
            while at != sink {
                let Some(&edge) = out[at].iter().find(|edge| remaining[**edge] > 0) else { break };
                remaining[edge] -= 1;
                at = all[edge].1;
                nodes.push(at);
                if nodes.len() > 4 * self.kinds.len() {
                    break;
                }
            }
            if at != sink {
                break;
            }
            paths.push(nodes);
        }
        paths
    }
}

/// A unit's way on one layer: the ball positions it passes and the boundary gap it leaves by.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Route {
    tiles: Vec<(i64, i64)>,
    exit: Gap,
}

/// The layer slot and route of a node path, if it is one.
fn read_route(graph: &Graph, nodes: &[usize]) -> Option<(usize, Route)> {
    let mut tiles: Vec<(i64, i64)> = Vec::new();
    let (mut slot, mut exit) = (None, None);
    for node in nodes {
        match graph.kinds[*node] {
            Kind::Hub(layer, tile) => {
                slot = Some(layer);
                if tiles.last() != Some(&tile) {
                    tiles.push(tile);
                }
            }
            Kind::Gap(_, gap) => exit = Some(gap),
            _ => {}
        }
    }
    let (slot, exit) = (slot?, exit?);
    (!tiles.is_empty()).then_some((slot, Route { tiles, exit }))
}

impl Route {
    /// Gaps crossed, the exit included.
    fn gaps(&self, field: &Field<'_>) -> Vec<Gap> {
        let mut gaps: Vec<Gap> = self.tiles.windows(2).map(|pair| step(field, pair[0], pair[1]).0).collect();
        gaps.push(self.exit);
        gaps
    }

    /// Changes of direction, the exit included.
    fn bends(&self, field: &Field<'_>) -> i64 {
        let mut directions: Vec<(i64, i64)> =
            self.tiles.windows(2).map(|pair| (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1)).collect();
        let (side, _) = field.boundary(self.exit).expect("a boundary exit");
        directions.push([(-1, 0), (0, -1), (1, 0), (0, 1)][side]);
        directions.windows(2).filter(|pair| pair[0] != pair[1]).count() as i64
    }
}

// --------------------------------------------------------------------------- geometry

fn direction(a: Point, b: Point) -> (i64, i64) {
    ((b.x_nm - a.x_nm).signum(), (b.y_nm - a.y_nm).signum())
}

/// `points` without repeats and without interior points of a straight run.
fn simplified(points: &[Point]) -> Vec<Point> {
    let mut result: Vec<Point> = Vec::new();
    for at in points {
        if result.last() == Some(at) {
            continue;
        }
        if result.len() >= 2 {
            let (a, b) = (result[result.len() - 2], result[result.len() - 1]);
            if direction(a, b) == direction(b, *at) {
                result.pop();
            }
        }
        result.push(*at);
    }
    result
}

/// Every right-angle corner between two axis-parallel pieces cut by a
/// 45-degree piece `amount` from the corner (at most half of either piece).
fn chamfered(points: &[Point], amount: i64) -> Vec<Point> {
    if amount <= 0 || points.len() < 3 {
        return points.to_vec();
    }
    let length = |a: Point, b: Point| (b.x_nm - a.x_nm).abs().max((b.y_nm - a.y_nm).abs());
    let axis = |d: (i64, i64)| (d.0 == 0) != (d.1 == 0);
    let mut result = vec![points[0]];
    for k in 1..points.len() - 1 {
        let (u, v, w) = (points[k - 1], points[k], points[k + 1]);
        let (din, dout) = (direction(u, v), direction(v, w));
        if axis(din) && axis(dout) && din.0 * dout.0 + din.1 * dout.1 == 0 {
            let cut = amount.min(length(u, v) / 2).min(length(v, w) / 2);
            if cut > 0 {
                result.push(Point::new(v.x_nm - din.0 * cut, v.y_nm - din.1 * cut));
                result.push(Point::new(v.x_nm + dout.0 * cut, v.y_nm + dout.1 * cut));
                continue;
            }
        }
        result.push(v);
    }
    result.push(points[points.len() - 1]);
    result
}

/// Coordinates along and across an axis heading of `HEADS`.
#[derive(Clone, Copy)]
struct Frame(usize);

impl Frame {
    fn along(self, p: Point) -> i64 {
        let (dx, dy) = HEADS[self.0];
        dx * p.x_nm + dy * p.y_nm
    }
    fn across(self, p: Point) -> i64 {
        let (dx, dy) = HEADS[self.0];
        -dy * p.x_nm + dx * p.y_nm
    }
    fn point(self, along: i64, across: i64) -> Point {
        let (dx, dy) = HEADS[self.0];
        Point::new(dx * along - dy * across, dy * along + dx * across)
    }
}

/// The two members' polylines, the coupled tail's start and the first member's side.
type PairLines = (Vec<Point>, Vec<Point>, Point, i64);

/// Beyond the field the members turn at 45 degrees onto the pair pitch and
/// run coupled for a short tail, as the pair router's straight lanes do.
fn with_tails(
    field: &Field<'_>,
    heading: usize,
    rules: PairRules,
    first: Vec<Point>,
    second: Vec<Point>,
) -> Option<PairLines> {
    let frame = Frame(heading);
    let (a, b) = (*first.last()?, *second.last()?);
    let edge = frame.along(a);
    if frame.along(b) != edge {
        return None;
    }
    let (ca, cb) = (frame.across(a), frame.across(b));
    let middle = (ca + cb).div_euclid(2);
    let sign = if ca > cb { 1 } else { -1 };
    let offset = (rules.width + rules.gap + 1).div_euclid(2);
    let tail = |mut points: Vec<Point>, channel: i64, target: i64| {
        points.push(frame.point(edge + (channel - target).abs(), target));
        points.push(frame.point(edge + field.half + TAIL_NM, target));
        simplified(&points)
    };
    Some((
        tail(first, ca, middle + sign * offset),
        tail(second, cb, middle - sign * offset),
        frame.point(edge + field.half + TAIL_NM, middle),
        sign,
    ))
}

/// A member's way: its via, the ball positions, the exit point.
fn member_points(field: &Field<'_>, via: Point, route: &Route) -> Vec<Point> {
    let mut points = vec![via];
    points.extend(route.tiles.iter().map(|tile| field.node(*tile)));
    points.push(field.exit_point(route.exit));
    simplified(&points)
}

/// The coupled members along a centre route: each from its via by one
/// octilinear corner onto its side of the centre line, `offset` off it.
fn coupled_points(field: &Field<'_>, vias: [Point; 2], route: &Route, offset: i64) -> Option<[Vec<Point>; 2]> {
    let mut centre: Vec<Point> = route.tiles.iter().map(|tile| field.node(*tile)).collect();
    centre.push(field.exit_point(route.exit));
    let centre = simplified(&centre);
    if centre.len() < 2 {
        return None;
    }
    let normal = |a: Point, b: Point| {
        let (dx, dy) = direction(a, b);
        (-dy, dx)
    };
    let first = normal(centre[0], centre[1]);
    let sides: Vec<i64> = vias
        .iter()
        .map(|via| (first.0 * (via.x_nm - centre[0].x_nm) + first.1 * (via.y_nm - centre[0].y_nm)).signum())
        .collect();
    if sides[0] == 0 || sides[0] != -sides[1] {
        return None;
    }
    let mut members = [Vec::new(), Vec::new()];
    for (member, side) in sides.iter().enumerate() {
        let mut lane = Vec::new();
        for k in 0..centre.len() {
            let mut shift = (0, 0);
            if k > 0 {
                let n = normal(centre[k - 1], centre[k]);
                shift = (shift.0 + n.0, shift.1 + n.1);
            }
            if k + 1 < centre.len() {
                let n = normal(centre[k], centre[k + 1]);
                if k == 0 || shift != n {
                    shift = (shift.0 + n.0, shift.1 + n.1);
                }
            }
            // A straight vertex was counted once; a corner takes both normals.
            lane.push(Point::new(centre[k].x_nm + side * offset * shift.0, centre[k].y_nm + side * offset * shift.1));
        }
        let lead = crate::pair_search::paths(vias[member], lane[0]).into_iter().next()?;
        let mut points = lead;
        points.extend(lane.into_iter().skip(1));
        members[member] = simplified(&points);
    }
    Some(members)
}

/// The first blocker of `pieces` in the index, for a reason text.
fn blocker_of<'t>(
    index: &RoutingClearanceIndex<'_>,
    pieces: impl IntoIterator<Item = &'t TrackSegment>,
) -> Result<String> {
    for piece in pieces {
        if let Some(record) = index.track_blocker_records(piece)?.into_iter().next() {
            let net = record.net.map_or_else(String::new, |net| format!(" ({net})"));
            return Ok(format!(" by {} {}{net}", record.reason, record.identity));
        }
    }
    Ok(String::new())
}

// --------------------------------------------------------------------------- the package

/// Costs that order choices: the facing side before layer order before length.
#[derive(Clone, Copy)]
struct Weights {
    side: i64,
    layer: i64,
}

/// One way out for a pair: its layer, and per member a route (split) or one centre route (coupled).
#[derive(Clone, Debug)]
struct Choice {
    cost: i64,
    slot: usize,
    coupled: bool,
    routes: Vec<Route>,
}

/// What the plan gave a unit.
#[derive(Clone, Default)]
struct Outcome {
    slot: Option<usize>,
    routes: Vec<Route>,
    path: Vec<Point>,
    pair: Option<PairPath>,
    copper: Vec<TrackSegment>,
    reason: Option<String>,
    full: Vec<FullChannel>,
}

struct Planner<'p, 'b> {
    board: &'b PhysicalBoard,
    index: &'p mut RoutingClearanceIndex<'b>,
    field: Field<'b>,
    units: Vec<Unit>,
    layers: Vec<Layer>,
    slots: IndexMap<CopperLayer, usize>,
    spacing: i64,
    weights: Weights,
    chamfer: i64,
    outcomes: Vec<Outcome>,
    /// Pairs that had no path with their target and were planned without it.
    released: Vec<usize>,
}

impl Planner<'_, '_> {
    fn member_unit(&self, unit: usize) -> i64 {
        self.units[unit].widths.iter().copied().max().unwrap_or(0) + self.spacing
    }

    /// The single-ball unit width on a layer: the widest single that may use it.
    fn single_unit(&self, slot: usize) -> i64 {
        let layer = self.layers[slot].layer;
        self.units
            .iter()
            .filter(|unit| unit.pair.is_none() && unit.layers.contains(&layer))
            .flat_map(|unit| unit.widths.iter().copied())
            .max()
            .or_else(|| self.units.iter().flat_map(|unit| unit.widths.iter().copied()).min())
            .unwrap_or(self.board.rules.default_track_width_nm)
            + self.spacing
    }

    /// Edges from a member's via node into the ball positions around its cell.
    #[allow(clippy::too_many_arguments)]
    fn start_edges(
        &self,
        graph: &mut Graph,
        wiring: &Wiring,
        slot: usize,
        unit: usize,
        member: usize,
        node: usize,
        width: i64,
    ) -> Result<()> {
        let (cell, via) = (self.units[unit].cells[member], &self.units[unit].vias[member]);
        let layer = self.layers[slot].layer;
        for tile in self.field.tiles_around(cell) {
            let number = self.field.tile_index(tile).expect("a tile of the field");
            let Some((hub_in, _)) = wiring.hubs[number] else { continue };
            if self.index.can_track(
                &self.units[unit].nets[member],
                via.position,
                self.field.node(tile),
                width,
                layer,
            )? {
                graph.edge(node, hub_in, 1, START);
            }
        }
        Ok(())
    }

    fn side_cost(&self, unit: usize, exit: Gap) -> i64 {
        let (side, _) = self.field.boundary(exit).expect("a boundary exit");
        self.units[unit].side_rank[side] * self.weights.side
    }

    /// Cost of leaving by `side` at `across` (along the side) for a pair
    /// with a target there (E16).
    fn position_cost(&self, unit: usize, side: usize, across: i64) -> i64 {
        match &self.units[unit].target {
            Some(target) if target.side == side => {
                let weight = if target.basis == "balls" { TOWARDS } else { ALIGNED };
                weight * (across - target.across).abs() / self.field.pitch
            }
            _ => 0,
        }
    }

    /// The side a choice leaves by and its place along it: the middle of its
    /// exits across the side's heading.
    fn choice_exit(&self, choice: &Choice) -> (usize, i64) {
        let (side, _) = self.field.boundary(choice.routes[0].exit).expect("a boundary exit");
        let frame = Frame(self.field.side_heading(side));
        let places: Vec<i64> =
            choice.routes.iter().map(|route| frame.across(self.field.gap_point(route.exit))).collect();
        (side, places.iter().sum::<i64>().div_euclid(places.len() as i64))
    }

    /// Whether an exit of `unit` on layer `slot` by `side` at `across` keeps
    /// the order of the targets (E16): it lies on the same side of every
    /// planned pair on that layer and side as its target does of theirs. An
    /// exit by another side than the target's is not in order.
    fn in_order(&self, unit: usize, slot: usize, side: usize, across: i64) -> bool {
        let Some(target) = self.units[unit].target.as_ref().filter(|target| target.side == side) else {
            return false;
        };
        (0..self.units.len()).filter(|other| *other != unit).all(|other| {
            let outcome = &self.outcomes[other];
            let Some(theirs) = self.units[other].target.as_ref().filter(|theirs| theirs.side == side) else {
                return true;
            };
            if outcome.slot != Some(slot) || outcome.pair.is_none() || theirs.with != target.with {
                return true;
            }
            let Some(route) = outcome.routes.first() else { return true };
            if self.field.boundary(route.exit).map(|(side, _)| side) != Some(side) {
                return true;
            }
            let choice = Choice { cost: 0, slot, coupled: false, routes: outcome.routes.clone() };
            let wanted = (target.across - theirs.across).signum();
            wanted == 0 || (across - self.choice_exit(&choice).1).signum() == wanted
        })
    }

    fn choice_in_order(&self, unit: usize, choice: &Choice) -> bool {
        let (side, across) = self.choice_exit(choice);
        self.in_order(unit, choice.slot, side, across)
    }

    /// The pair's choices, cheapest first: at most `PAIR_CHOICES` split and
    /// as many coupled ones.
    fn pair_choices(&self, unit: usize) -> Result<Vec<Choice>> {
        let rules = self.units[unit].pair.expect("a pair");
        let member = self.member_unit(unit);
        let mut choices: Vec<Choice> = Vec::new();
        let mut coupled: Vec<Choice> = Vec::new();
        // Split: per layer the graph, the members' via nodes and their distances.
        struct Split {
            graph: Graph,
            source: usize,
            sink: usize,
            vias: [usize; 2],
            wiring: Wiring,
            slot: usize,
            level: i64,
        }
        let mut splits: Vec<Split> = Vec::new();
        let mut options: Vec<(i64, usize, Gap, Gap, usize)> = Vec::new();
        for (level, layer) in self.units[unit].layers.iter().enumerate() {
            let slot = self.slots[layer];
            let state = &self.layers[slot];
            let mut graph = Graph::default();
            let (source, sink) = (graph.node(Kind::Plain), graph.node(Kind::Plain));
            let wiring = graph.wire(&self.field, slot, state, Mode::Member { unit: member });
            let vias = [graph.node(Kind::Via(unit, 0)), graph.node(Kind::Via(unit, 1))];
            for (number, node) in vias.iter().enumerate() {
                self.start_edges(&mut graph, &wiring, slot, unit, number, *node, self.units[unit].widths[number])?;
            }
            let adjacency = graph.adjacency();
            let distance = [graph.distances(&adjacency, vias[0]).0, graph.distances(&adjacency, vias[1]).0];
            let base = level as i64 * self.weights.layer;
            for side in 0..4 {
                for k in 0..self.field.side_len(side) - 1 {
                    let (one, two) = (self.field.boundary_gap(side, k), self.field.boundary_gap(side, k + 1));
                    let (Some((_, a)), Some((_, b))) =
                        (wiring.gaps[self.field.gap_index(one)], wiring.gaps[self.field.gap_index(two)])
                    else {
                        continue;
                    };
                    let both = (distance[0][a] + distance[1][b]).min(distance[0][b] + distance[1][a]);
                    if both < UNBOUNDED {
                        let frame = Frame(self.field.side_heading(side));
                        let across = (frame.across(self.field.gap_point(one))
                            + frame.across(self.field.gap_point(two)))
                        .div_euclid(2);
                        let place = self.position_cost(unit, side, across);
                        options.push((self.side_cost(unit, one) + base + place + both, splits.len(), one, two, side));
                    }
                }
            }
            // Coupled through one channel, where the necked pair fits.
            let pair_room = rules.coupled_copper + self.spacing;
            if (0..self.field.gaps()).any(|gap| state.gap_capacity(gap, Mode::Coupled { member, pair: pair_room }) > 0)
            {
                coupled.extend(self.coupled_choices(unit, slot, level as i64, member, pair_room)?);
            }
            splits.push(Split { graph, source, sink, vias, wiring, slot, level: level as i64 });
        }
        options.sort_by_key(|option| (option.0, option.1));
        let mut failures: IndexMap<(usize, usize), usize> = IndexMap::new();
        let mut flows = 0;
        // With the other end planned, the search goes on past the cheapest
        // choices until it has some of the lane order that end needs (E16):
        // those usually leave by a side the pair's two vias are in line with.
        let wanted = self.units[unit].wanted_sign;
        let mut agreeing: Vec<Choice> = Vec::new();
        // With a target, it also goes on until it has some that keep the
        // order of the targets; past the cheapest it tries only those exits.
        let targeted = self.units[unit].target.is_some();
        let mut ordered: Vec<Choice> = Vec::new();
        let flow_limit = if wanted.is_some() || targeted { 4 * PAIR_FLOWS } else { PAIR_FLOWS };
        for (bound, split, one, two, side) in options {
            if flows >= flow_limit {
                break;
            }
            if failures.get(&(split, side)).is_some_and(|count| *count >= SIDE_FAILURES) {
                continue;
            }
            let entry = &splits[split];
            let frame = Frame(self.field.side_heading(side));
            let across =
                (frame.across(self.field.gap_point(one)) + frame.across(self.field.gap_point(two))).div_euclid(2);
            let in_order = targeted && self.in_order(unit, entry.slot, side, across);
            let full = choices.len() >= PAIR_CHOICES && bound >= choices[PAIR_CHOICES - 1].cost;
            let more_agreeing = wanted.is_some() && agreeing.len() < PAIR_CHOICES;
            let more_ordered = targeted && ordered.len() < PAIR_CHOICES;
            if full && !more_agreeing && !more_ordered {
                break;
            }
            if full && !more_agreeing && !in_order {
                continue;
            }
            flows += 1;
            let out = |gap: Gap| entry.wiring.gaps[self.field.gap_index(gap)].expect("a wired exit").1;
            let extra = [
                (entry.source, entry.vias[0], 1, 0),
                (entry.source, entry.vias[1], 1, 0),
                (out(one), entry.sink, 1, 0),
                (out(two), entry.sink, 1, 0),
            ];
            let paths = entry.graph.flow(&extra, entry.source, entry.sink);
            if paths.len() != 2 {
                *failures.entry((split, side)).or_default() += 1;
                continue;
            }
            let mut routes: Vec<Option<Route>> = vec![None, None];
            for nodes in &paths {
                let member = usize::from(nodes.get(1) == Some(&entry.vias[1]));
                routes[member] = read_route(&entry.graph, nodes).map(|(_, route)| route);
            }
            let [Some(first), Some(second)] = [routes[0].take(), routes[1].take()] else { continue };
            let (a, b) = (first.gaps(&self.field).len() as i64, second.gaps(&self.field).len() as i64);
            let cost = self.side_cost(unit, one)
                + entry.level * self.weights.layer
                + self.position_cost(unit, side, across)
                + 2 * START
                + STEP * (a + b)
                + BEND * (first.bends(&self.field) + second.bends(&self.field))
                + STEP * (a - b).abs();
            // The first member's side of the pair where it leaves, as `with_tails` has it.
            let place = |route: &Route| frame.across(self.field.gap_point(route.exit));
            let sign = if place(&first) > place(&second) { 1 } else { -1 };
            let choice = Choice { cost, slot: entry.slot, coupled: false, routes: vec![first, second] };
            if wanted == Some(sign) && agreeing.len() < PAIR_CHOICES {
                agreeing.push(choice.clone());
            }
            if in_order && ordered.len() < PAIR_CHOICES {
                ordered.push(choice.clone());
            }
            if !full {
                choices.push(choice);
                choices.sort_by_key(|choice| choice.cost);
                choices.truncate(PAIR_CHOICES);
            }
        }
        for choice in agreeing.into_iter().chain(ordered) {
            if !choices.iter().any(|kept| kept.slot == choice.slot && kept.routes == choice.routes) {
                choices.push(choice);
            }
        }
        coupled.sort_by_key(|choice| choice.cost);
        coupled.truncate(PAIR_CHOICES);
        choices.extend(coupled);
        choices.sort_by_key(|choice| choice.cost);
        Ok(choices)
    }

    /// One coupled route per reachable boundary gap, from a ball position
    /// both vias are corners of.
    fn coupled_choices(
        &self,
        unit: usize,
        slot: usize,
        level: i64,
        member: i64,
        pair_room: i64,
    ) -> Result<Vec<Choice>> {
        let state = &self.layers[slot];
        let mut graph = Graph::default();
        let start = graph.node(Kind::Plain);
        let wiring = graph.wire(&self.field, slot, state, Mode::Coupled { member, pair: pair_room });
        let cells = [self.units[unit].cells[0], self.units[unit].cells[1]];
        for tile in self.field.tiles_around(cells[0]) {
            if !self.field.tiles_around(cells[1]).contains(&tile) {
                continue;
            }
            let number = self.field.tile_index(tile).expect("a tile");
            if wiring.hubs[number].is_none() {
                continue;
            }
            let mut clear = true;
            for m in 0..2 {
                clear &= self.index.can_track(
                    &self.units[unit].nets[m],
                    self.units[unit].vias[m].position,
                    self.field.node(tile),
                    self.units[unit].widths[m],
                    state.layer,
                )?;
            }
            if !clear {
                continue;
            }
            // The pair leaves its first ball position by a side that puts
            // one of its vias on each side of the pair.
            let corners: Vec<(i64, i64)> = cells
                .iter()
                .map(|cell| match self.field.corner(tile, *cell) {
                    Some(1) => (-1, -1),
                    Some(3) => (1, -1),
                    Some(5) => (1, 1),
                    _ => (-1, 1),
                })
                .collect();
            for (side, (dx, dy)) in [(W, (-1, 0)), (N, (0, -1)), (E, (1, 0)), (S, (0, 1))] {
                let (nx, ny) = (-dy, dx);
                let sides: Vec<i64> = corners.iter().map(|(cx, cy)| (nx * cx + ny * cy).signum()).collect();
                if sides[0] == 0 || sides[0] != -sides[1] {
                    continue;
                }
                let Some((gap_in, _)) = wiring.gaps[self.field.gap_index(self.field.side_gap(tile, side))] else {
                    continue;
                };
                let first = graph.node(Kind::Hub(slot, tile));
                graph.edge(start, first, 1, START);
                graph.edge(first, gap_in, 1, 0);
            }
        }
        let adjacency = graph.adjacency();
        let (distance, last) = graph.distances(&adjacency, start);
        let mut choices = Vec::new();
        for (number, entry) in wiring.gaps.iter().enumerate() {
            let gap = self.field.gap_of(number);
            let (Some((_, out)), Some(_)) = (entry, self.field.boundary(gap)) else { continue };
            if distance[*out] >= UNBOUNDED {
                continue;
            }
            let Some((_, route)) = read_route(&graph, &graph.trace(&last, *out)) else { continue };
            let mut choice = Choice { cost: 0, slot, coupled: true, routes: vec![route] };
            let (side, across) = self.choice_exit(&choice);
            choice.cost = self.side_cost(unit, gap)
                + level * self.weights.layer
                + self.position_cost(unit, side, across)
                + distance[*out]
                + BEND * choice.routes[0].bends(&self.field);
            choices.push(choice);
        }
        choices.sort_by_key(|choice| choice.cost);
        choices.truncate(PAIR_CHOICES);
        Ok(choices)
    }

    /// The copper of a pair choice, checked exactly against the board and
    /// the pairs accepted so far; why not, if it fails.
    fn pair_geometry(
        &self,
        unit: usize,
        choice: &Choice,
    ) -> Result<std::result::Result<(PairPath, Vec<TrackSegment>), String>> {
        let rules = self.units[unit].pair.expect("a pair");
        let layer = self.layers[choice.slot].layer;
        let vias = [self.units[unit].vias[0].position, self.units[unit].vias[1].position];
        let exit = choice.routes[0].exit;
        let (side, _) = self.field.boundary(exit).expect("a boundary exit");
        let heading = self.field.side_heading(side);
        let mut failure = String::from("no octilinear member lines");
        for amount in [self.chamfer, 0] {
            let members = if choice.coupled {
                let offset = (rules.coupled_pitch + 1).div_euclid(2);
                let Some([first, second]) = coupled_points(&self.field, vias, &choice.routes[0], offset) else {
                    return Ok(Err("the coupled route does not separate the two vias".to_owned()));
                };
                (first, second)
            } else {
                (
                    chamfered(&member_points(&self.field, vias[0], &choice.routes[0]), amount),
                    chamfered(&member_points(&self.field, vias[1], &choice.routes[1]), amount),
                )
            };
            let Some((first, second, center, sign)) = with_tails(&self.field, heading, rules, members.0, members.1)
            else {
                return Ok(Err("the members do not leave the field side by side".to_owned()));
            };
            let breakout = Some(&self.index.breakout);
            let a = tracks(&self.units[unit].nets[0], &first, rules.width, layer, breakout);
            let b = tracks(&self.units[unit].nets[1], &second, rules.width, layer, breakout);
            match illegal_reason(self.board, self.index, &a, &b, rules.clearance)? {
                None => {
                    let mut copper = a;
                    copper.extend(b);
                    let path = PairPath { layer, first, second, center, heading, sign, coupled: choice.coupled };
                    return Ok(Ok((path, copper)));
                }
                Some(reason) => failure = format!("{reason}{}", blocker_of(self.index, a.iter().chain(&b))?),
            }
            if choice.coupled {
                break;
            }
        }
        Ok(Err(failure))
    }

    /// The ball positions (with the tracks put there) and gaps a choice takes.
    fn choice_use(&self, choice: &Choice) -> (Vec<((i64, i64), i64)>, Vec<Gap>) {
        let weight = if choice.coupled { 2 } else { 1 };
        let tiles =
            choice.routes.iter().flat_map(|route| route.tiles.iter().map(move |tile| (*tile, weight))).collect();
        let gaps = choice.routes.iter().flat_map(|route| route.gaps(&self.field)).collect();
        (tiles, gaps)
    }

    /// Whether a choice still fits beside what other units hold.
    fn fits(&self, unit: usize, choice: &Choice) -> bool {
        let state = &self.layers[choice.slot];
        let member = self.member_unit(unit);
        let (tiles, gaps) = self.choice_use(choice);
        let need = match (choice.coupled, self.units[unit].pair) {
            (true, Some(rules)) => rules.coupled_copper + self.spacing,
            _ => member,
        };
        let free = |holder: Option<usize>| holder.is_none_or(|holder| holder == unit);
        gaps.iter().all(|gap| {
            let slot = self.field.gap_index(*gap);
            free(state.held[slot]) && state.centred[slot] >= need
        }) && tiles.iter().all(|(tile, weight)| {
            let slot = self.field.tile_index(*tile).expect("a tile");
            free(state.taken[slot].map(|(holder, _)| holder)) && state.tile_room[slot] / member.max(1) >= *weight
        })
    }

    fn take(&mut self, unit: usize, choice: &Choice) {
        let (tiles, gaps) = self.choice_use(choice);
        let state = &mut self.layers[choice.slot];
        for (tile, weight) in tiles {
            state.taken[self.field.tile_index(tile).expect("a tile")] = Some((unit, weight));
        }
        for gap in gaps {
            state.held[self.field.gap_index(gap)] = Some(unit);
        }
    }

    fn release(&mut self, unit: usize) {
        for state in &mut self.layers {
            for taken in &mut state.taken {
                if taken.is_some_and(|(holder, _)| holder == unit) {
                    *taken = None;
                }
            }
            for held in &mut state.held {
                if *held == Some(unit) {
                    *held = None;
                }
            }
        }
    }

    fn add_copper(&mut self, copper: &[TrackSegment]) -> Result<()> {
        for piece in copper {
            self.index.add_track(piece.clone(), false, None)?;
        }
        Ok(())
    }

    fn remove_copper(&mut self, unit: usize) {
        for net in self.units[unit].nets.clone() {
            self.index.remove(&net);
        }
    }

    fn accept(&mut self, unit: usize, choice: &Choice, path: PairPath, copper: Vec<TrackSegment>) -> Result<()> {
        self.take(unit, choice);
        self.add_copper(&copper)?;
        self.outcomes[unit] = Outcome {
            slot: Some(choice.slot),
            routes: choice.routes.clone(),
            pair: Some(path),
            copper,
            ..Outcome::default()
        };
        Ok(())
    }

    /// Whether pair `unit` has two disjoint ways to neighbouring boundary
    /// gaps on one of its layers as the assignment stands (at most
    /// `ESCAPE_FLOWS` flows per layer and side, cheapest exits first).
    fn escapes(&self, unit: usize) -> Result<bool> {
        let member = self.member_unit(unit);
        for layer in &self.units[unit].layers {
            let slot = self.slots[layer];
            let mut graph = Graph::default();
            let (source, sink) = (graph.node(Kind::Plain), graph.node(Kind::Plain));
            let wiring = graph.wire(&self.field, slot, &self.layers[slot], Mode::Member { unit: member });
            let vias = [graph.node(Kind::Via(unit, 0)), graph.node(Kind::Via(unit, 1))];
            for (number, node) in vias.iter().enumerate() {
                self.start_edges(&mut graph, &wiring, slot, unit, number, *node, self.units[unit].widths[number])?;
            }
            let adjacency = graph.adjacency();
            let distance = [graph.distances(&adjacency, vias[0]).0, graph.distances(&adjacency, vias[1]).0];
            let mut options = Vec::new();
            for side in 0..4 {
                for k in 0..self.field.side_len(side) - 1 {
                    let ends = [self.field.boundary_gap(side, k), self.field.boundary_gap(side, k + 1)]
                        .map(|gap| wiring.gaps[self.field.gap_index(gap)].map(|(_, out)| out));
                    let [Some(a), Some(b)] = ends else { continue };
                    let both = (distance[0][a] + distance[1][b]).min(distance[0][b] + distance[1][a]);
                    if both < UNBOUNDED {
                        options.push((both, side, a, b));
                    }
                }
            }
            options.sort_unstable();
            let mut tried = [0usize; 4];
            for (_, side, a, b) in options {
                if tried[side] >= ESCAPE_FLOWS {
                    continue;
                }
                tried[side] += 1;
                let extra = [(source, vias[0], 1, 0), (source, vias[1], 1, 0), (a, sink, 1, 0), (b, sink, 1, 0)];
                if graph.flow(&extra, source, sink).len() == 2 {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// How many pairs in `pending` with a via beside the choice's ball
    /// positions taking `choice` leaves without the two disjoint ways they had.
    fn seals(&mut self, unit: usize, choice: &Choice, pending: &[usize]) -> Result<usize> {
        let layer = self.layers[choice.slot].layer;
        let tiles: Vec<(i64, i64)> = choice.routes.iter().flat_map(|route| route.tiles.iter().copied()).collect();
        let (low, high) = tiles.iter().fold(((i64::MAX, i64::MAX), (i64::MIN, i64::MIN)), |(low, high), tile| {
            ((low.0.min(tile.0), low.1.min(tile.1)), (high.0.max(tile.0), high.1.max(tile.1)))
        });
        let near: Vec<usize> = pending
            .iter()
            .copied()
            .filter(|other| {
                *other != unit && self.outcomes[*other].slot.is_none() && self.units[*other].layers.contains(&layer)
            })
            .filter(|other| {
                self.units[*other].cells.iter().any(|(cx, cy)| {
                    *cx + 1 >= low.0 - 1 && *cx <= high.0 + 1 && *cy + 1 >= low.1 - 1 && *cy <= high.1 + 1
                })
            })
            .collect();
        let mut before = Vec::new();
        for other in near {
            if self.escapes(other)? {
                before.push(other);
            }
        }
        if before.is_empty() {
            return Ok(0);
        }
        self.take(unit, choice);
        let after: Result<Vec<bool>> = before.iter().map(|other| self.escapes(*other)).collect();
        self.release(unit);
        Ok(after?.into_iter().filter(|out| !out).count())
    }

    /// The pair repair: a pair left without a path whose way out is closed
    /// by another pair's gaps gets one when that pair moves to another of its
    /// choices and both then have a path (at most `PAIR_REPAIRS` moves tried).
    fn repair_pairs(&mut self, pairs: &[usize], choices: &mut IndexMap<usize, Vec<Choice>>) -> Result<usize> {
        let (mut trials, mut moved) = (0usize, 0usize);
        'failed: for &failed in pairs {
            if self.outcomes[failed].pair.is_some() || self.outcomes[failed].full.is_empty() {
                continue;
            }
            let mut holders: Vec<usize> = Vec::new();
            for channel in &self.outcomes[failed].full {
                for name in &channel.held_by {
                    let found = (0..self.units.len()).find(|unit| {
                        self.units[*unit].pair.is_some()
                            && self.units[*unit].pads.iter().map(pad_name).collect::<Vec<_>>().join("/") == *name
                    });
                    if let Some(unit) = found.filter(|unit| !holders.contains(unit)) {
                        holders.push(unit);
                    }
                }
            }
            for holder in holders {
                let options = choices.get(&holder).cloned().unwrap_or_default();
                for option in options {
                    let current = self.outcomes[holder].clone();
                    if current.slot == Some(option.slot) && current.routes == option.routes {
                        continue;
                    }
                    if trials >= PAIR_REPAIRS {
                        break 'failed;
                    }
                    trials += 1;
                    let (saved, before) = (self.layers.clone(), self.outcomes[failed].clone());
                    self.release(holder);
                    if !self.fits(holder, &option) {
                        self.layers = saved;
                        continue;
                    }
                    self.remove_copper(holder);
                    // A holder keeps the lane order its other end needs and
                    // its place among the other pairs.
                    let wanted = self.units[holder].wanted_sign;
                    let kept = self.units[holder].target.is_none() || self.choice_in_order(holder, &option);
                    let geometry = self.pair_geometry(holder, &option)?;
                    let Some((path, copper)) =
                        geometry.ok().filter(|(path, _)| kept && wanted.is_none_or(|sign| path.sign == sign))
                    else {
                        self.layers = saved;
                        self.add_copper(&current.copper)?;
                        continue;
                    };
                    self.accept(holder, &option, path, copper)?;
                    self.outcomes[failed] = Outcome::default();
                    let again = self.plan_pair(failed, &[])?;
                    if self.outcomes[failed].pair.is_some() {
                        choices.insert(failed, again);
                        moved += 1;
                        continue 'failed;
                    }
                    self.remove_copper(holder);
                    self.layers = saved;
                    self.outcomes[holder] = current.clone();
                    self.outcomes[failed] = before;
                    self.add_copper(&current.copper)?;
                }
            }
        }
        Ok(moved)
    }

    /// Plan one pair: its choices in cost order, the first whose copper passes.
    fn plan_pair(&mut self, unit: usize, pending: &[usize]) -> Result<Vec<Choice>> {
        let choices = self.pair_choices(unit)?;
        let mut failure: Option<String> = None;
        // With the other end planned, the choices whose lane order that end
        // needs come first (E16): a path of the other order gives the pair
        // router two ports it cannot join, wherever they lie. Within those,
        // and with a target, the choices that keep the order of the targets
        // come first: two pairs out of order on one layer cross between the
        // packages. Any other choice is the fallback, so neither preference
        // costs the pair its path.
        let wanted = self.units[unit].wanted_sign;
        let targeted = self.units[unit].target.is_some();
        let in_order: Vec<bool> = choices.iter().map(|choice| targeted && self.choice_in_order(unit, choice)).collect();
        let mut passes: Vec<(bool, bool)> = Vec::new();
        for agreeing in if wanted.is_some() { vec![true, false] } else { vec![false] } {
            for ordered in if targeted { vec![true, false] } else { vec![false] } {
                passes.push((ordered, agreeing));
            }
        }
        type Checked = std::result::Result<(PairPath, Vec<TrackSegment>), String>;
        let mut checked: Vec<Option<Checked>> = vec![None; choices.len()];
        let mut seals: Vec<Option<usize>> = vec![None; choices.len()];
        for (ordered, agreeing) in passes {
            // A choice that leaves pairs still to be planned without the ways
            // out they had is taken only when every choice does, and then the
            // one that seals the fewest.
            let mut sealing: Option<(usize, usize)> = None;
            for (number, choice) in choices.iter().enumerate() {
                if ordered && !in_order[number] {
                    continue;
                }
                if checked[number].is_none() {
                    checked[number] = Some(self.pair_geometry(unit, choice)?);
                }
                match checked[number].as_ref().expect("checked") {
                    Ok((path, _)) if agreeing && Some(path.sign) != wanted => {}
                    Ok(_) => {
                        if seals[number].is_none() {
                            seals[number] = Some(self.seals(unit, choice, pending)?);
                        }
                        let sealed = seals[number].expect("counted");
                        if sealed > 0 {
                            if sealing.is_none_or(|(fewest, _)| sealed < fewest) {
                                sealing = Some((sealed, number));
                            }
                            continue;
                        }
                        sealing = Some((0, number));
                        break;
                    }
                    Err(why) => {
                        failure.get_or_insert(why.clone());
                    }
                }
            }
            if let Some((_, number)) = sealing {
                let Some(Ok((path, copper))) = checked[number].take() else { unreachable!("a checked choice") };
                self.accept(unit, &choices[number], path, copper)?;
                return Ok(choices);
            }
        }
        if targeted {
            // No path with the target: the pair is planned as it is on its own.
            self.units[unit].target = None;
            self.released.push(unit);
            return self.plan_pair(unit, pending);
        }
        self.outcomes[unit].reason = Some(match failure {
            Some(why) => format!("exact check failed: {why}"),
            None => "no disjoint ways to two neighbouring boundary gaps".to_owned(),
        });
        if choices.is_empty() {
            let member = self.member_unit(unit);
            let mut full = Vec::new();
            for layer in self.units[unit].layers.clone() {
                let slot = self.slots[&layer];
                for cell in self.units[unit].cells.clone() {
                    full.extend(
                        self.enclosure(
                            slot,
                            cell,
                            member,
                            &|state: &Layer, gap| state.held[gap].is_none() && state.centred[gap] >= member,
                            &IndexMap::new(),
                        )
                        .1,
                    );
                }
            }
            full.sort_by(|a, b| (a.layer.value(), a.at).cmp(&(b.layer.value(), b.at)));
            full.dedup();
            self.outcomes[unit].full = full;
        }
        Ok(choices)
    }

    /// The single balls' assignment over every layer, with the pairs' use removed.
    fn single_flow(&self, singles: &[usize]) -> Result<IndexMap<usize, (usize, Route)>> {
        let mut graph = Graph::default();
        let (source, sink) = (graph.node(Kind::Plain), graph.node(Kind::Plain));
        let mut wirings = Vec::new();
        for (slot, state) in self.layers.iter().enumerate() {
            let wiring = graph.wire(&self.field, slot, state, Mode::Single { unit: self.single_unit(slot) });
            for (number, entry) in wiring.gaps.iter().enumerate() {
                if let (Some((_, out)), Some(_)) = (entry, self.field.boundary(self.field.gap_of(number))) {
                    graph.edge(*out, sink, UNBOUNDED, 0);
                }
            }
            wirings.push(wiring);
        }
        let mut owner: IndexMap<usize, usize> = IndexMap::new();
        for &unit in singles {
            let node = graph.node(Kind::Plain);
            graph.edge(source, node, 1, 0);
            owner.insert(node, unit);
            for (level, layer) in self.units[unit].layers.iter().enumerate() {
                let slot = self.slots[layer];
                let via = graph.node(Kind::Via(unit, 0));
                graph.edge(node, via, 1, level as i64 * self.weights.layer);
                self.start_edges(&mut graph, &wirings[slot], slot, unit, 0, via, self.units[unit].widths[0])?;
            }
        }
        let mut result = IndexMap::new();
        for nodes in graph.flow(&[], source, sink) {
            let Some(unit) = nodes.get(1).and_then(|node| owner.get(node)) else { continue };
            if let Some(route) = read_route(&graph, &nodes) {
                result.insert(*unit, route);
            }
        }
        Ok(result)
    }

    /// The region a unit at `cell` reaches on layer `slot` through gaps
    /// `open` accepts, whether it reaches the boundary, and the gaps that
    /// close the region with what holds them.
    fn enclosure(
        &self,
        slot: usize,
        cell: (i64, i64),
        unit_width: i64,
        open: &dyn Fn(&Layer, usize) -> bool,
        singles: &IndexMap<usize, Vec<String>>,
    ) -> (bool, Vec<FullChannel>) {
        let state = &self.layers[slot];
        let mut seen: IndexSet<usize> = IndexSet::new();
        let mut queue: Vec<(i64, i64)> = Vec::new();
        for tile in self.field.tiles_around(cell) {
            let number = self.field.tile_index(tile).expect("a tile");
            if state.tile_closed[number].is_none() && seen.insert(number) {
                queue.push(tile);
            }
        }
        let (mut reached, mut frontier) = (false, IndexSet::new());
        while let Some(tile) = queue.pop() {
            for side in [W, N, E, S] {
                let gap = self.field.side_gap(tile, side);
                let number = self.field.gap_index(gap);
                if !open(state, number) {
                    frontier.insert(number);
                    continue;
                }
                if self.field.boundary(gap).is_some() {
                    reached = true;
                    continue;
                }
                let next = match side {
                    W => (tile.0 - 1, tile.1),
                    E => (tile.0 + 1, tile.1),
                    N => (tile.0, tile.1 - 1),
                    _ => (tile.0, tile.1 + 1),
                };
                let next_number = self.field.tile_index(next).expect("an inner gap joins two tiles");
                if state.tile_closed[next_number].is_none() && seen.insert(next_number) {
                    queue.push(next);
                }
            }
        }
        let mut full: Vec<FullChannel> = frontier
            .into_iter()
            .map(|number| {
                let mut held_by: Vec<String> = state.held[number].map_or_else(Vec::new, |holder| {
                    vec![self.units[holder].pads.iter().map(pad_name).collect::<Vec<_>>().join("/")]
                });
                held_by.extend(singles.get(&number).cloned().unwrap_or_default());
                let closed = if held_by.is_empty() {
                    Some(state.closed[number].clone().unwrap_or_else(|| "too narrow for the unit".to_owned()))
                } else {
                    None
                };
                FullChannel {
                    layer: state.layer,
                    at: self.field.gap_point(self.field.gap_of(number)),
                    tracks: state.room[number] / unit_width.max(1),
                    held_by,
                    closed,
                }
            })
            .collect();
        // Full channels first, then closed ones.
        full.sort_by_key(|channel| channel.closed.is_some());
        full.truncate(LISTED);
        (reached, full)
    }
}

impl Planner<'_, '_> {
    /// Gap use of the single balls' routes: per gap the balls on it.
    fn single_use(&self, assignment: &IndexMap<usize, (usize, Route)>) -> Vec<IndexMap<usize, Vec<String>>> {
        let mut used: Vec<IndexMap<usize, Vec<String>>> = vec![IndexMap::new(); self.layers.len()];
        for (unit, (slot, route)) in assignment {
            for gap in route.gaps(&self.field) {
                used[*slot].entry(self.field.gap_index(gap)).or_default().push(pad_name(&self.units[*unit].pads[0]));
            }
        }
        used
    }

    /// Why each unrouted single has no path: the full and closed gaps
    /// around what it reaches on each of its layers.
    fn single_reasons(
        &self,
        singles: &[usize],
        assignment: &IndexMap<usize, (usize, Route)>,
    ) -> IndexMap<usize, (String, Vec<FullChannel>)> {
        let used = self.single_use(assignment);
        let mut result = IndexMap::new();
        for &unit in singles.iter().filter(|unit| !assignment.contains_key(*unit)) {
            let mut full = Vec::new();
            let mut reached = Vec::new();
            for layer in &self.units[unit].layers {
                let slot = self.slots[layer];
                let width = self.single_unit(slot);
                let load = &used[slot];
                let (out, channels) = self.enclosure(
                    slot,
                    self.units[unit].cells[0],
                    width,
                    &|state: &Layer, gap| {
                        state.held[gap].is_none()
                            && state.room[gap] / width.max(1) > load.get(&gap).map_or(0, Vec::len) as i64
                    },
                    load,
                );
                if out {
                    reached.push(layer.value());
                }
                full.extend(channels);
            }
            let reason = if reached.is_empty() {
                "every way out is full or closed".to_owned()
            } else {
                format!("ball positions on the way are full on {}", reached.join(", "))
            };
            result.insert(unit, (reason, full));
        }
        result
    }

    /// The pairs that hold a gap closing an unrouted single's region, most named first.
    fn suspects(&self, reasons: &IndexMap<usize, (String, Vec<FullChannel>)>) -> Vec<usize> {
        let mut count: IndexMap<usize, usize> = IndexMap::new();
        for (unit, (_, full)) in reasons {
            for layer in &self.units[*unit].layers {
                let slot = self.slots[layer];
                for channel in full.iter().filter(|channel| channel.layer == *layer) {
                    let holders = (0..self.field.gaps())
                        .filter(|gap| self.field.gap_point(self.field.gap_of(*gap)) == channel.at)
                        .filter_map(|gap| self.layers[slot].held[gap]);
                    for holder in holders {
                        *count.entry(holder).or_default() += 1;
                    }
                }
            }
        }
        let mut suspects: Vec<(usize, usize)> = count.into_iter().collect();
        suspects.sort_by_key(|(unit, named)| (Reverse(*named), *unit));
        suspects.into_iter().map(|(unit, _)| unit).collect()
    }

    /// The single balls' flow, then the bounded repair: a pair holding a gap
    /// that closes an unrouted single's region moves to another of its
    /// choices when that gives more single balls a path.
    fn plan_singles(
        &mut self,
        singles: &[usize],
        choices: &IndexMap<usize, Vec<Choice>>,
    ) -> Result<(IndexMap<usize, (usize, Route)>, usize)> {
        let mut assignment = self.single_flow(singles)?;
        let (mut flows, mut repairs) = (1usize, 0usize);
        'repair: loop {
            let reasons = self.single_reasons(singles, &assignment);
            let suspects = self.suspects(&reasons);
            let mut improved = false;
            for pair in suspects {
                let Some(options) = choices.get(&pair) else { continue };
                let current = self.outcomes[pair].clone();
                for option in options {
                    if current.slot == Some(option.slot) && current.routes == option.routes {
                        continue;
                    }
                    if flows >= REPAIR_FLOWS {
                        break 'repair;
                    }
                    let saved = self.layers.clone();
                    self.release(pair);
                    if !self.fits(pair, option) {
                        self.layers = saved;
                        continue;
                    }
                    self.remove_copper(pair);
                    let kept = self.units[pair].target.is_none() || self.choice_in_order(pair, option);
                    // Nor does it give up the lane order its other end needs.
                    let agreed = self.units[pair]
                        .wanted_sign
                        .filter(|sign| current.pair.as_ref().is_some_and(|path| path.sign == *sign));
                    let geometry = self
                        .pair_geometry(pair, option)?
                        .ok()
                        .filter(|(path, _)| kept && agreed.is_none_or(|sign| path.sign == sign));
                    let Some((path, copper)) = geometry else {
                        self.layers = saved;
                        self.add_copper(&current.copper)?;
                        continue;
                    };
                    self.take(pair, option);
                    flows += 1;
                    let trial = self.single_flow(singles)?;
                    if trial.len() > assignment.len() {
                        self.add_copper(&copper)?;
                        self.outcomes[pair] = Outcome {
                            slot: Some(option.slot),
                            routes: option.routes.clone(),
                            pair: Some(path),
                            copper,
                            ..Outcome::default()
                        };
                        assignment = trial;
                        repairs += 1;
                        improved = true;
                        break;
                    }
                    self.layers = saved;
                    self.add_copper(&current.copper)?;
                }
                if improved {
                    continue 'repair;
                }
            }
            break;
        }
        Ok((assignment, repairs))
    }

    /// A single ball's path as copper at its width, checked against the board
    /// and the pairs' copper (not against the other single balls).
    fn single_path(&self, unit: usize, slot: usize, route: &Route) -> Result<std::result::Result<Vec<Point>, String>> {
        let layer = self.layers[slot].layer;
        let net = &self.units[unit].nets[0];
        let rule = self.board.net_routing_rules.iter().find(|rule| rule.net == *net);
        let width = crate::via_lattice::requested_width(self.board, rule);
        let mut failure = String::new();
        for amount in [self.chamfer, 0] {
            let points = chamfered(&member_points(&self.field, self.units[unit].vias[0].position, route), amount);
            let pieces = tracks(net, &points, width, layer, Some(&self.index.breakout));
            match illegal_reason(self.board, self.index, &pieces, &[], self.spacing)? {
                None => return Ok(Ok(points)),
                Some(reason) => failure = format!("{reason}{}", blocker_of(self.index, &pieces)?),
            }
        }
        Ok(Err(failure))
    }
}

/// The owner of each via of the lattice in a package: `REF.PAD`.
fn via_owners(package: &PackageLattice) -> IndexMap<Point, String> {
    let mut owners = IndexMap::new();
    for site in &package.sites {
        owners.insert(site.position, pad_name(&site.pad));
    }
    for site in &package.pair_sites {
        owners.insert(site.position, pad_name(&site.pad));
    }
    owners
}

/// The pairs of `package` that stay on the surface (the lattice's surface
/// policy for both balls), ordered by where they lie.
fn surface_pairs(board: &PhysicalBoard, package: &PackageLattice, field: &Field<'_>) -> Vec<SurfacePair> {
    let on_surface = |net: &str| {
        package
            .coverage
            .iter()
            .find(|ball| ball.net == net && ball.status == crate::via_lattice::BallSiteStatus::SurfacePolicy)
    };
    let mut pairs = Vec::new();
    for ball in &package.coverage {
        let partner = board
            .net_routing_rules
            .iter()
            .find(|rule| rule.net == ball.net)
            .and_then(|rule| rule.differential_partner.as_deref())
            .filter(|partner| ball.net.as_str() < *partner);
        let (Some(first), Some(second)) = (on_surface(&ball.net), partner.and_then(on_surface)) else { continue };
        if first.pad != ball.pad {
            continue;
        }
        let (Some(a), Some(b)) = (land_point(board, &first.pad), land_point(board, &second.pad)) else { continue };
        let nets = vec![first.net.clone(), second.net.clone()];
        let (_, facing) = far_sides(board, field, &package.component, &nets);
        pairs.push(SurfacePair {
            pads: vec![first.pad.clone(), second.pad.clone()],
            nets,
            facing: facing.map(|side| field.side_name(side)),
            at: Point::new((a.x_nm + b.x_nm).div_euclid(2), (a.y_nm + b.y_nm).div_euclid(2)),
        });
    }
    pairs.sort_by(|a, b| (a.facing, a.at, &a.pads).cmp(&(b.facing, b.at, &b.pads)));
    pairs
}

/// The ball grid of a package the plan can use: its pose and field, or why not.
fn package_field<'b>(
    board: &'b PhysicalBoard,
    component: &str,
) -> Result<std::result::Result<(&'b Placement, Field<'b>), &'static str>> {
    let Some(pose) = board.placements.iter().find(|pose| pose.reference == component) else {
        return Ok(Err("component not placed"));
    };
    let grid = match ball_grid(board, component) {
        Ok(Some(grid)) => grid,
        Ok(None) | Err(crate::unified_error::Error::Value(_)) => return Ok(Err("no ball grid")),
        Err(error) => return copper_pcb::not_implemented(&error.crash_line()),
    };
    let field = Field::new(pose, &grid);
    if !field.on_axes() {
        return Ok(Err("ball lines not on the board axes"));
    }
    Ok(Ok((pose, field)))
}

/// Every pair's ends at the planned ball grids, by the pair's first net
/// (E16): the pairs with lattice sites and the pairs that stay on the surface.
fn pair_ends(board: &PhysicalBoard, lattice: &LatticeResult) -> Result<IndexMap<String, Vec<PairEnd>>> {
    let mut ends: IndexMap<String, Vec<PairEnd>> = IndexMap::new();
    for package in &lattice.lattices {
        let Ok((_, field)) = package_field(board, &package.component)? else { continue };
        let mut add = |nets: [&String; 2], at: Point, basis: &'static str| {
            let nets = if nets[0] <= nets[1] {
                [nets[0].clone(), nets[1].clone()]
            } else {
                [nets[1].clone(), nets[0].clone()]
            };
            let (_, facing) = far_sides(board, &field, &package.component, &nets);
            ends.entry(nets[0].clone()).or_default().push(PairEnd {
                component: package.component.clone(),
                at,
                heading: facing.map(|side| field.side_heading(side)),
                basis,
            });
        };
        for site in &package.pair_sites {
            let Some(partner) = package.pair_sites.iter().find(|other| other.pad == site.partner) else { continue };
            if site.net >= partner.net {
                continue;
            }
            let (a, b) = (
                land_point(board, &site.pad).unwrap_or(site.position),
                land_point(board, &partner.pad).unwrap_or(partner.position),
            );
            let at = Point::new((a.x_nm + b.x_nm).div_euclid(2), (a.y_nm + b.y_nm).div_euclid(2));
            add([&site.net, &partner.net], at, "balls");
        }
        for pair in surface_pairs(board, package, &field) {
            add([&pair.nets[0], &pair.nets[1]], pair.at, "surface pair");
        }
    }
    Ok(ends)
}

/// What the end of a pair that is planned first is asked for, by the pair's
/// first net, because of what the other end could not adapt to (E16).
#[derive(Clone, Default)]
struct Asks {
    /// The lane order.
    signs: IndexMap<String, i64>,
    /// The layer.
    layers: IndexMap<String, CopperLayer>,
}

/// What a plan leaves the pair router to solve between the packages: per
/// fault the first nets of the pairs that take part in it.
#[derive(Default)]
struct Faults {
    /// Pairs without a path at an end, or with ends of the same lane order:
    /// the router cannot join these from their planned exits.
    open: Vec<Vec<String>>,
    /// Pairs whose packages face each other but which leave one of them by
    /// another side, and two pairs that cross on their layer between them.
    tangled: Vec<Vec<String>>,
    /// Pairs led through a field the long way round.
    detoured: Vec<Vec<String>>,
}

/// Whether a planned path is led the long way round: more than twice the shortest way in 45-degree steps from its
/// via to its end, and at least [`DETOUR_PITCHES`] pitches longer.
fn detours(path: &PairPath, pitch_nm: i64) -> bool {
    [&path.first, &path.second].into_iter().any(|points| {
        let (Some(from), Some(to)) = (points.first(), points.last()) else { return false };
        let length: f64 = points
            .windows(2)
            .map(|ends| ((ends[1].x_nm - ends[0].x_nm) as f64).hypot((ends[1].y_nm - ends[0].y_nm) as f64))
            .sum();
        let (dx, dy) = ((to.x_nm - from.x_nm).abs() as f64, (to.y_nm - from.y_nm).abs() as f64);
        let shortest = dx.max(dy) + (std::f64::consts::SQRT_2 - 1.0) * dx.min(dy);
        length > 2.0 * shortest && length - shortest >= (DETOUR_PITCHES * pitch_nm) as f64
    })
}

impl Faults {
    /// Less is better: a pair that cannot be joined counts as two tangles, and a tangle as two detours (a detour
    /// is long, a crossing cannot be routed on its layer).
    fn score(&self) -> usize {
        4 * self.open.len() + 2 * self.tangled.len() + self.detoured.len()
    }

    fn nets(&self) -> IndexSet<String> {
        self.open.iter().chain(&self.tangled).chain(&self.detoured).flatten().cloned().collect()
    }
}

/// The faults between the two ends of every pair planned at two packages.
fn plan_faults(packages: &[PackageChannels]) -> Faults {
    let mut ends: IndexMap<&String, Vec<(&str, &ChannelUnit)>> = IndexMap::new();
    let mut faults = Faults::default();
    for package in packages {
        for unit in package.units.iter().filter(|unit| unit.is_pair()) {
            ends.entry(&unit.nets[0]).or_default().push((&package.component, unit));
            if unit.pair.as_ref().is_some_and(|path| detours(path, package.pitch_nm)) {
                faults.detoured.push(vec![unit.nets[0].clone()]);
            }
        }
    }
    let opposite = |a: &str, b: &str| a != b && a[1..] == b[1..];
    // Per pair that runs straight between two packages: those, the layer, the
    // side it leaves the first by, and its place along the boundary at both.
    type Lane<'a> = ((&'a str, &'a str, CopperLayer, &'a str), [i64; 2], &'a String);
    let mut lanes: Vec<Lane<'_>> = Vec::new();
    for (net, found) in &ends {
        let [(one, a), (two, b)] = found[..] else { continue };
        let (Some(from), Some(to)) = (a.pair.as_ref(), b.pair.as_ref()) else {
            faults.open.push(vec![(*net).clone()]);
            continue;
        };
        if from.layer != to.layer || from.sign == to.sign {
            faults.open.push(vec![(*net).clone()]);
            continue;
        }
        let (Some(a_side), Some(b_side), Some(a_facing), Some(b_facing)) = (a.side, b.side, a.facing, b.facing) else {
            continue;
        };
        if !opposite(a_facing, b_facing) {
            continue;
        }
        if (a_side, b_side) != (a_facing, b_facing) {
            faults.tangled.push(vec![(*net).clone()]);
            continue;
        }
        let frame = Frame(from.heading);
        let places = [frame.across(from.center), frame.across(to.center)];
        let key = (one, two, from.layer, a_side);
        for (_, theirs, other) in lanes.iter().filter(|lane| lane.0 == key) {
            if (places[0] - theirs[0]).signum() * (places[1] - theirs[1]).signum() < 0 {
                faults.tangled.push(vec![(*other).clone(), (*net).clone()]);
            }
        }
        lanes.push((key, places, net));
    }
    faults
}

/// What a package is planned from besides the board.
struct Others<'a> {
    /// Pairs planned at their other end, by first net.
    exits: &'a IndexMap<String, FarExit>,
    /// What is asked of the end planned first.
    asks: &'a Asks,
    /// Every pair's ends, for the joint exits (E16); None plans the package on its own.
    ends: Option<&'a IndexMap<String, Vec<PairEnd>>>,
    /// Pairs (by first net) planned without their target.
    released: &'a IndexSet<String>,
}

fn plan_package<'b>(
    board: &'b PhysicalBoard,
    index: &mut RoutingClearanceIndex<'b>,
    lattice: &LatticeResult,
    package: &PackageLattice,
    supplies: &IndexSet<String>,
    others: &Others<'_>,
) -> Result<(PackageChannels, Vec<TrackSegment>)> {
    let (far_layers, asks) = (others.exits, others.asks);
    let mut result = PackageChannels {
        component: package.component.clone(),
        pitch_nm: package.pitch_nm,
        skipped: None,
        layers: Vec::new(),
        units: Vec::new(),
        repairs: 0,
        surface_pairs: Vec::new(),
        joint_released: Vec::new(),
        joint_refused: None,
    };
    let (pose, field) = match package_field(board, &package.component)? {
        Ok(found) => found,
        Err(why) => {
            result.skipped = Some(why.to_owned());
            return Ok((result, Vec::new()));
        }
    };
    result.surface_pairs = surface_pairs(board, package, &field);
    let mut units = units(board, lattice, package, &field, pose, supplies);
    if units.is_empty() {
        return Ok((result, Vec::new()));
    }
    // A pair whose other end is planned already leaves on that end's layer:
    // the pair router changes layer once at each end and needs one inner
    // layer for both. It joins the two ends' ports only when their lane
    // orders are opposite, so this end wants the opposite of that end's.
    for unit in units.iter_mut().filter(|unit| unit.pair.is_some()) {
        let far = far_layers.get(&unit.nets[0]).filter(|far| far.component != package.component);
        if let Some(far) = far.filter(|far| unit.layers.contains(&far.layer)) {
            unit.layers = vec![far.layer];
            unit.wanted_sign = Some(-far.sign);
        } else if far.is_none() {
            // Planned first: the order its other end could not adapt to, if any.
            unit.wanted_sign = asks.signs.get(&unit.nets[0]).copied();
            if let Some(layer) = asks.layers.get(&unit.nets[0]).filter(|layer| unit.layers.contains(layer)) {
                unit.layers = vec![*layer];
            }
        }
        // Two packages that face each other (E16): the pair's exit at the
        // other end, or where it lies there, is where it should leave here.
        let (Some(ends), Some(side)) = (others.ends, unit.facing) else { continue };
        let heading = field.side_heading(side);
        let planned = far.map(|far| PairEnd {
            component: far.component.clone(),
            at: far.at,
            heading: Some(far.heading),
            basis: "planned exit",
        });
        let lying = || {
            let mut elsewhere = ends.get(&unit.nets[0])?.iter().filter(|end| end.component != package.component);
            elsewhere.next().filter(|_| elsewhere.next().is_none()).cloned()
        };
        if let Some(end) = planned.or_else(lying).filter(|end| end.heading == Some((heading + 4) % 8)) {
            if others.released.contains(&unit.nets[0]) {
                result.joint_released.push(unit.pads.iter().map(pad_name).collect::<Vec<_>>().join("/"));
                continue;
            }
            unit.target =
                Some(Target { side, across: Frame(heading).across(end.at), with: end.component, basis: end.basis });
        }
    }
    let rules: IndexMap<&str, &NetRoutingRule> =
        board.net_routing_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let spacing = units
        .iter()
        .flat_map(|unit| &unit.nets)
        .map(|net| channel_rules(board, net, rules.get(net.as_str()).copied()).1)
        .fold(board.rules.minimum_clearance_nm, i64::max);
    let used: Vec<CopperLayer> = board
        .stackup
        .copper_layers
        .iter()
        .copied()
        .filter(|layer| units.iter().any(|unit| unit.layers.contains(layer)))
        .collect();
    let probe =
        units.iter().flat_map(|unit| unit.widths.iter().copied()).min().unwrap_or(board.rules.minimum_track_width_nm);
    let owners = via_owners(package);
    let mut layers = Vec::new();
    for layer in &used {
        layers.push(build_layer(board, index, &field, *layer, spacing, probe, &owners)?);
    }
    let slots: IndexMap<CopperLayer, usize> = used.iter().enumerate().map(|(slot, layer)| (*layer, slot)).collect();
    let levels = units.iter().map(|unit| unit.layers.len()).max().unwrap_or(1) as i64;
    let layer_weight = STEP * 4 * (field.nx + field.ny + 2);
    let widest = units.iter().flat_map(|unit| unit.widths.iter().copied()).max().unwrap_or(0);
    let keep = ((board.rules.default_via_size_nm + 1).div_euclid(2) + spacing)
        .max((board.rules.default_via_drill_nm + 1).div_euclid(2) + board.rules.minimum_hole_clearance_nm);
    let chamfer = (field.pitch - ((keep as f64 + widest as f64 / 2.0) * std::f64::consts::SQRT_2).ceil() as i64)
        .clamp(0, field.half);
    let count = units.len();
    let mut planner = Planner {
        board,
        index,
        field,
        units,
        layers,
        slots,
        spacing,
        weights: Weights { side: layer_weight * (levels + 1), layer: layer_weight },
        chamfer,
        outcomes: vec![Outcome::default(); count],
        released: Vec::new(),
    };
    for unit in 0..count {
        if let Some(why) = planner.units[unit].unplannable.clone() {
            planner.outcomes[unit].reason = Some(why);
        } else if planner.units[unit].layers.is_empty() {
            planner.outcomes[unit].reason = Some("no routing layer besides the mounted side".to_owned());
        }
    }
    let initial = planner.layers.clone();
    // Pairs first, the outermost first: a pair beside the field's edge has
    // few ways out, and a deeper pair can bend around it but not the reverse.
    let mut pairs: Vec<usize> = (0..count)
        .filter(|unit| planner.units[*unit].pair.is_some() && planner.outcomes[*unit].reason.is_none())
        .collect();
    pairs.sort_by(|a, b| {
        (planner.units[*a].ring, &planner.units[*a].pads[0]).cmp(&(planner.units[*b].ring, &planner.units[*b].pads[0]))
    });
    let mut choices: IndexMap<usize, Vec<Choice>> = IndexMap::new();
    for (number, pair) in pairs.iter().enumerate() {
        let options = planner.plan_pair(*pair, &pairs[number + 1..])?;
        choices.insert(*pair, options);
    }
    let moved = planner.repair_pairs(&pairs, &mut choices)?;
    let singles: Vec<usize> = (0..count)
        .filter(|unit| planner.units[*unit].pair.is_none() && planner.outcomes[*unit].reason.is_none())
        .collect();
    let (assignment, repairs) = planner.plan_singles(&singles, &choices)?;
    result.repairs = moved + repairs;
    let reasons = planner.single_reasons(&singles, &assignment);
    for &unit in &singles {
        match assignment.get(&unit) {
            Some((slot, route)) => match planner.single_path(unit, *slot, route)? {
                Ok(path) => {
                    planner.outcomes[unit].slot = Some(*slot);
                    planner.outcomes[unit].routes = vec![route.clone()];
                    planner.outcomes[unit].path = path;
                }
                Err(why) => planner.outcomes[unit].reason = Some(format!("exact check failed: {why}")),
            },
            None => {
                let (reason, full) = reasons.get(&unit).cloned().unwrap_or_default();
                planner.outcomes[unit].reason = Some(reason);
                planner.outcomes[unit].full = full;
            }
        }
    }
    // Per layer: units and pairs with a path, exits per side against the boundary's tracks.
    for (slot, state) in initial.iter().enumerate() {
        let unit_width = planner.single_unit(slot);
        let mut exits: Vec<(&'static str, i64, i64)> = Vec::new();
        for side in 0..4 {
            let available: i64 = (0..planner.field.side_len(side))
                .map(|k| state.room[planner.field.gap_index(planner.field.boundary_gap(side, k))] / unit_width.max(1))
                .sum();
            exits.push((planner.field.side_name(side), 0, available));
        }
        let mut use_ = LayerUse { layer: state.layer, units: 0, pairs: 0, exits };
        for (unit, outcome) in planner.outcomes.iter().enumerate() {
            if outcome.slot != Some(slot) || outcome.reason.is_some() {
                continue;
            }
            use_.units += 1;
            let pair = planner.units[unit].pair.is_some();
            use_.pairs += usize::from(pair);
            let (side, _) = planner.field.boundary(outcome.routes[0].exit).expect("a boundary exit");
            let name = planner.field.side_name(side);
            if let Some(entry) = use_.exits.iter_mut().find(|entry| entry.0 == name) {
                entry.1 += if pair { 2 } else { 1 };
            }
        }
        result.layers.push(use_);
    }
    for (number, (unit, outcome)) in planner.units.iter().zip(&planner.outcomes).enumerate() {
        let layer = outcome.slot.filter(|_| outcome.reason.is_none()).map(|slot| planner.layers[slot].layer);
        let side = outcome
            .routes
            .first()
            .filter(|_| layer.is_some())
            .and_then(|route| planner.field.boundary(route.exit))
            .map(|(side, _)| planner.field.side_name(side));
        result.units.push(ChannelUnit {
            pads: unit.pads.clone(),
            nets: unit.nets.clone(),
            ring: unit.ring,
            layer,
            side,
            facing: unit.facing.map(|side| planner.field.side_name(side)),
            path: outcome.path.clone(),
            pair: outcome.pair.clone().filter(|_| layer.is_some()),
            lane_order_agrees: unit
                .wanted_sign
                .zip(outcome.pair.as_ref().filter(|_| layer.is_some()))
                .map(|(wanted, path)| path.sign == wanted),
            joint: unit.target.as_ref().map(|target| {
                let exit = outcome
                    .slot
                    .filter(|_| layer.is_some() && outcome.pair.is_some())
                    .map(|slot| Choice { cost: 0, slot, coupled: false, routes: outcome.routes.clone() })
                    .map(|choice| (choice.slot, planner.choice_exit(&choice)))
                    .filter(|(_, (side, _))| *side == target.side);
                JointExit {
                    with: target.with.clone(),
                    basis: target.basis,
                    target_nm: target.across.abs(),
                    offset_nm: exit.map(|(_, (_, across))| across - target.across),
                    in_order: exit.map(|(slot, (side, across))| planner.in_order(number, slot, side, across)),
                }
            }),
            reason: outcome.reason.clone(),
            full: outcome.full.clone(),
            channels: match layer {
                Some(layer) => {
                    let weight = if outcome.pair.as_ref().is_some_and(|pair| pair.coupled) { 2 } else { 1 };
                    outcome
                        .routes
                        .iter()
                        .flat_map(|route| route.gaps(&planner.field))
                        .map(|gap| (layer, planner.field.gap_point(gap), weight))
                        .collect()
                }
                None => Vec::new(),
            },
        });
    }
    for unit in &planner.released {
        result.joint_released.push(result.units[*unit].name());
    }
    let copper = planner
        .outcomes
        .iter()
        .filter(|outcome| outcome.reason.is_none())
        .flat_map(|outcome| outcome.copper.iter().cloned())
        .collect();
    Ok((result, copper))
}

/// The channel assignment of every ball grid `lattice` planned (E14e, E15),
/// checked against `lattice.board` with the pair sites' vias added.
pub fn plan_field_channels(lattice: &LatticeResult) -> Result<ChannelPlan> {
    let mut check = lattice.board.clone();
    for package in &lattice.lattices {
        for site in &package.pair_sites {
            check.vias.push(site.via.clone());
            check.tracks.extend(site.stubs.iter().cloned());
        }
    }
    let supplies = crate::escape_plan::ball_grid_supply_nets(&check)?;
    let mut index = RoutingClearanceIndex::with_bin_size(&check, crate::nm_from_mm(2), &IndexSet::new())?;
    // The finest pitch first: it has the least room, so its choice of layer
    // per pair binds the coarser package at the pair's other end.
    let mut order: Vec<usize> = (0..lattice.lattices.len()).collect();
    order.sort_by_key(|number| (lattice.lattices[*number].pitch_nm, *number));
    let ends = pair_ends(&check, lattice)?;
    let first = plan_once(&check, &mut index, lattice, &supplies, &order, &Asks::default(), &ends)?;
    // A pair's two ends are planned one after the other, and the end planned
    // second cannot always take the lane order the first needs (its two
    // vias may leave side by side one way only). Then the first end is asked
    // for the order the second has, one pair at a time: a plan with one
    // more such request is kept when fewer pairs disagree and every unit
    // that had a path still has one (E16).
    let wants: IndexMap<String, i64> = first
        .iter()
        .flat_map(|package| &package.units)
        .filter(|unit| unit.lane_order_agrees == Some(false))
        .filter_map(|unit| unit.pair.as_ref().map(|path| (unit.nets[0].clone(), -path.sign)))
        .collect();
    let disagreeing = |packages: &[PackageChannels]| -> usize {
        let nets: IndexSet<&String> = packages
            .iter()
            .flat_map(|package| &package.units)
            .filter(|unit| unit.lane_order_agrees == Some(false))
            .map(|unit| &unit.nets[0])
            .collect();
        nets.len()
    };
    let with_path = |packages: &[PackageChannels]| -> IndexSet<(String, Vec<PadReference>)> {
        packages
            .iter()
            .flat_map(|package| {
                package
                    .units
                    .iter()
                    .filter(|unit| unit.has_path())
                    .map(|unit| (package.component.clone(), unit.pads.clone()))
            })
            .collect()
    };
    let mut best = first;
    let mut granted = Asks::default();
    for (net, sign) in &wants {
        let mut trial = granted.clone();
        trial.signs.insert(net.clone(), *sign);
        // Each plan is checked against the board alone, without another plan's copper.
        let mut index = RoutingClearanceIndex::with_bin_size(&check, crate::nm_from_mm(2), &IndexSet::new())?;
        let plan = plan_once(&check, &mut index, lattice, &supplies, &order, &trial, &ends)?;
        if disagreeing(&plan) < disagreeing(&best) && with_path(&best).is_subset(&with_path(&plan)) {
            best = plan;
            granted = trial;
        }
    }
    // The end planned first also chooses the layer, without knowing whether
    // the other end has a path there that faces it and keeps the order of
    // the pairs beside it. While the plan has such faults, their pairs are
    // tried on their other layers, alone or in exchange for a pair there: a plan with fewer faults
    // in which every unit that had a path still has one is kept (E16).
    // Some faults take several moves to clear, the first of which trade one
    // fault for another or add one: when no move helps, the search goes on
    // from the best of the other plans, and one is kept only if it leads to
    // fewer faults than the best so far.
    let rules: IndexMap<&str, &NetRoutingRule> =
        check.net_routing_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let may_use = |net: &String, layer: CopperLayer| {
        rules
            .get(net.as_str())
            .is_none_or(|rule| rule.allowed_layers.is_empty() || rule.allowed_layers.contains(&layer))
    };
    let layers_of = |packages: &[PackageChannels]| -> Vec<(String, Option<CopperLayer>, Option<i64>)> {
        let mut layers: Vec<_> = packages
            .iter()
            .flat_map(|package| &package.units)
            .filter(|unit| unit.is_pair())
            .map(|unit| (unit.nets[0].clone(), unit.layer, unit.pair.as_ref().map(|path| path.sign)))
            .collect();
        layers.sort();
        layers
    };
    let mut tried = 0;
    let mut level = best.clone();
    let mut seen = IndexSet::from([layers_of(&best)]);
    let mut fewest = plan_faults(&best).score();
    // Plans to search on from, fewest faults first, then in the order found.
    let mut open: BTreeMap<(usize, usize), (Vec<PackageChannels>, Asks)> = BTreeMap::new();
    'moves: loop {
        let faults = plan_faults(&level);
        let nets = faults.nets();
        if nets.is_empty() {
            break;
        }
        // The layer each pair has now, and every layer a package uses.
        let mut planned: IndexMap<String, CopperLayer> = IndexMap::new();
        for unit in level.iter().flat_map(|package| &package.units).filter(|unit| unit.is_pair()) {
            if let Some(layer) = unit.layer {
                planned.entry(unit.nets[0].clone()).or_insert(layer);
            }
        }
        let used: IndexSet<CopperLayer> =
            level.iter().flat_map(|package| &package.layers).map(|layer| layer.layer).collect();
        let ask = |changes: &[(&String, CopperLayer)]| {
            let mut asks = granted.clone();
            asks.layers.extend(changes.iter().map(|(net, layer)| ((*net).clone(), *layer)));
            asks
        };
        // The lane order the second end has; one pair to another layer; then
        // one there in exchange for a pair of that layer.
        let mut moves: Vec<Asks> = Vec::new();
        for unit in level.iter().flat_map(|package| &package.units).filter(|unit| unit.lane_order_agrees == Some(false))
        {
            if let Some(path) = &unit.pair {
                let mut asks = granted.clone();
                asks.signs.insert(unit.nets[0].clone(), -path.sign);
                moves.push(asks);
            }
        }
        let mut exchanges: Vec<Asks> = Vec::new();
        for net in &nets {
            let Some(&from) = planned.get(net) else { continue };
            for &to in used.iter().filter(|to| **to != from && may_use(net, **to)) {
                moves.push(ask(&[(net, to)]));
                for (other, _) in planned.iter().filter(|(other, layer)| **layer == to && may_use(other, from)) {
                    exchanges.push(ask(&[(net, to), (other, from)]));
                }
            }
        }
        // The trials are planned side by side but judged in this order, so
        // the plan does not depend on how many run at once.
        let trials: Vec<Asks> = moves.into_iter().chain(exchanges).collect();
        for batch in trials.chunks(TRIALS_AT_ONCE) {
            let plans: Vec<Result<Vec<PackageChannels>>> = std::thread::scope(|scope| {
                let running: Vec<_> = batch
                    .iter()
                    .map(|trial| {
                        let (check, supplies, order, ends) = (&check, &supplies, &order, &ends);
                        scope.spawn(move || {
                            let mut index =
                                RoutingClearanceIndex::with_bin_size(check, crate::nm_from_mm(2), &IndexSet::new())?;
                            plan_once(check, &mut index, lattice, supplies, order, trial, ends)
                        })
                    })
                    .collect();
                running
                    .into_iter()
                    .map(|plan| plan.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
                    .collect()
            });
            for (trial, plan) in batch.iter().zip(plans) {
                if tried >= LAYER_TRIALS {
                    break 'moves;
                }
                tried += 1;
                let plan = plan?;
                let score = plan_faults(&plan).score();
                if score > fewest + UPHILL || !with_path(&best).is_subset(&with_path(&plan)) {
                    continue;
                }
                if score < fewest {
                    seen.insert(layers_of(&plan));
                    fewest = score;
                    open.retain(|(score, _), _| *score <= fewest + UPHILL);
                    best = plan.clone();
                    level = plan;
                    granted = trial.clone();
                    continue 'moves;
                }
                if seen.insert(layers_of(&plan)) {
                    open.insert((score, tried), (plan, trial.clone()));
                }
            }
        }
        let Some((_, (plan, asks))) = open.pop_first() else { break };
        level = plan;
        granted = asks;
    }
    Ok(ChannelPlan { packages: best })
}

/// One plan of every package in `order`. `asks` asks the end of a pair that
/// is planned first for a lane order or a layer.
///
/// A package with pairs to a facing ball grid is planned with their targets
/// (E16) and, on a copy of the index, on its own; the joint plan is kept
/// unless it drops a path the package has on its own.
fn plan_once<'b>(
    check: &'b PhysicalBoard,
    index: &mut RoutingClearanceIndex<'b>,
    lattice: &LatticeResult,
    supplies: &IndexSet<String>,
    order: &[usize],
    asks: &Asks,
    ends: &IndexMap<String, Vec<PairEnd>>,
) -> Result<Vec<PackageChannels>> {
    let mut exits: IndexMap<String, FarExit> = IndexMap::new();
    let mut copper: Vec<TrackSegment> = Vec::new();
    let mut planned: Vec<Option<PackageChannels>> = vec![None; lattice.lattices.len()];
    // The board and the packages planned so far.
    let fresh = |copper: &[TrackSegment]| -> Result<RoutingClearanceIndex<'b>> {
        let mut index = RoutingClearanceIndex::with_bin_size(check, crate::nm_from_mm(2), &IndexSet::new())?;
        for piece in copper {
            index.add_track(piece.clone(), false, None)?;
        }
        Ok(index)
    };
    for &number in order {
        let source = &lattice.lattices[number];
        let mut released: IndexSet<String> = IndexSet::new();
        let joint = Others { exits: &exits, asks, ends: Some(ends), released: &released };
        let (mut package, mut added) = plan_package(check, index, lattice, source, supplies, &joint)?;
        if package.joint_pairs() > 0 {
            let mut alone = fresh(&copper)?;
            let own = Others { exits: &exits, asks, ends: None, released: &released };
            let (mut package_alone, added_alone) = plan_package(check, &mut alone, lattice, source, supplies, &own)?;
            // A unit that loses its path to the joint exits: the pair itself is
            // planned without its target, else the pair furthest from where it
            // would leave on its own; the package's own plan is the last resort.
            let mut tries = 0;
            loop {
                let dropped = package.dropped_from(&package_alone);
                let Some(lost) = dropped.first() else { break };
                let first_net = |unit: &ChannelUnit| unit.nets[0].clone();
                let targeted = || package.units.iter().filter(|unit| unit.joint.is_some());
                let holders: Vec<&String> =
                    dropped.iter().flat_map(|unit| &unit.full).flat_map(|channel| &channel.held_by).collect();
                let next = dropped
                    .iter()
                    .copied()
                    .find(|unit| unit.joint.is_some())
                    .or_else(|| targeted().find(|unit| holders.contains(&&unit.name())))
                    .or_else(|| {
                        targeted()
                            .max_by_key(|unit| unit.joint.as_ref().and_then(|joint| joint.offset_nm).map(i64::abs))
                    })
                    .map(first_net);
                let Some(next) = next.filter(|_| tries < JOINT_RETRIES) else {
                    package_alone.joint_refused = Some(format!(
                        "{} has a path only without the joint exits ({}; released first: {})",
                        lost.name(),
                        lost.reason.as_deref().unwrap_or("no reason"),
                        if released.is_empty() {
                            "none".to_owned()
                        } else {
                            released.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
                        }
                    ));
                    (package, added) = (package_alone, added_alone);
                    *index = alone;
                    break;
                };
                tries += 1;
                released.insert(next);
                let mut again = fresh(&copper)?;
                let joint = Others { exits: &exits, asks, ends: Some(ends), released: &released };
                (package, added) = plan_package(check, &mut again, lattice, source, supplies, &joint)?;
                *index = again;
            }
        }
        copper.extend(added);
        for unit in package.units.iter().filter(|unit| unit.pair.is_some()) {
            if let (Some(layer), Some(path)) = (unit.layer, &unit.pair) {
                exits.entry(unit.nets[0].clone()).or_insert(FarExit {
                    component: package.component.clone(),
                    layer,
                    sign: path.sign,
                    at: path.center,
                    heading: path.heading,
                });
            }
        }
        planned[number] = Some(package);
    }
    Ok(planned.into_iter().flatten().collect())
}

#[cfg(test)]
#[path = "field_channels_tests.rs"]
mod tests;
