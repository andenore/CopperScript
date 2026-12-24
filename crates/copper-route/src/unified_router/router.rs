//! `_Router`: the net model, the shared negotiation state and the setup of
//! the unified router (obstacles, rasters, net specs and attach candidates).

use crate::routing_lattice::Lattice;
use std::collections::BTreeSet;

use indexmap::{IndexMap, IndexSet};

use copper_drc::connectivity::{Candidate, explicit_copper_connectivity};
use copper_pcb::board::{NetRoutingRule, PadReference, PhysicalBoard, PhysicalNet, TrackSegment, Via};
use copper_pcb::hard_macros::{macro_port_layers, macro_routing_pads, macro_routing_ports, resolved_macro_geometry};
use copper_pcb::keepouts::placement_map;
use copper_pcb::transform::{PlacementTransform, placed_pad_shape, transformed_local_point};
use copper_pcb::zones::routing_layers;
use copper_physical::footprint::PadKind;
use copper_physical::geometry::point_segment_distance_squared;
use copper_physical::pyfloat::{hypot, round_int};
use copper_physical::{CopperLayer, Point};

use super::geometry::spine_distance;
use super::lattice::RouterLattice;
use super::options::UnifiedRouterOptions;
use super::rasters::{FOREIGN, FREE, Obstacle, Rasters};
use crate::package_patterns::{ball_grid, circular_array};
use crate::pin_access::{LocalAccessBounds, LocalAccessStats, SegmentCache, local_access_path};
use crate::pin_escape::{RoutingAccess, checked_access_path, verified_routing_access};
use crate::plane_estimate::label;
use crate::routing_clearance::RoutingClearanceIndex;
use crate::routing_lattice::{NestedLattice, UniformLattice};
use crate::routing_layers::signal_layer_preferences;
use crate::unified_error::{Error, Result, fail};

pub type Lead = Vec<TrackSegment>;
/// An attach candidate: `(node, lead-in copper, cost in pitches)`.
pub type Attach = (i64, Lead, f64);

/// `_NetSpec`.
#[derive(Clone, Debug)]
pub struct NetSpec {
    pub name: String,
    pub nid: i32,
    pub width: i64,
    pub clearance: i64,
    pub via_size: i64,
    pub via_drill: i64,
    pub layers: Vec<usize>,
    pub components: Vec<Vec<Attach>>,
    pub span: i64,
    pub via_factor: f64,
    pub neck_width: i64,
    pub neck_clearance: i64,
    pub plane: IndexSet<i64>,
    pub region: IndexSet<i64>,
    pub neck: IndexSet<i64>,
    pub neck_mid: IndexSet<i64>,
    /// Declared breakouts: the steps between a neck node and a neighbour
    /// outside the region whose exact copper (the neck up to the region's
    /// boundary, the full width beyond) is legal, both ways round, sorted.
    pub neck_exits: Vec<(i64, i64)>,
    /// Declared breakouts: a diagnostic per terminal land whose neck region
    /// has neither a full-width node nor a legal exit (`breakout_neck_sealed`).
    pub sealed_necks: Vec<(PadReference, String)>,
    /// Declared ordinary breakout: its neck is legal only inside the exact
    /// region, which the open-space probe follows (implicit necks keep the
    /// probe at the neck width).
    pub exact_neck: bool,
    pub target_only: Vec<usize>,
    pub optional: usize,
    pub via_budget: Option<i64>,
    pub max_length: Option<i64>,
    pub islands: usize,
    pub joined: IndexMap<usize, IndexSet<i64>>,
    pub explicit: IndexMap<usize, IndexSet<usize>>,
    pub anchors: Vec<Vec<Point>>,
    pub component_pads: Vec<Vec<PadReference>>,
    /// Bounded, report-only evidence captured while preparing each component.
    pub component_access_diagnostics: Vec<Vec<String>>,
}

const ACCESS_CANDIDATE_LIMIT: usize = 12;
const ACCESS_EVENT_LIMIT: usize = 4;
const LOCAL_ATTEMPT_DIAGNOSTIC_LIMIT: usize = 4;

struct PreparedAccess {
    candidates: Vec<Attach>,
    events: Vec<String>,
    omitted_events: usize,
    /// A declared breakout whose every probed anchor layer closed (the probe
    /// ran dry and no local escape was found): the first such layer.
    closed_layer: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenReachStop {
    NoSources,
    OpenRegion,
    FloodLimit,
    FrontierExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpenReachOutcome {
    pub stop: OpenReachStop,
    pub visited: usize,
    pub limit: usize,
}

impl OpenReachOutcome {
    pub(crate) fn reaches_open(self) -> bool {
        matches!(self.stop, OpenReachStop::OpenRegion | OpenReachStop::FloodLimit)
    }
    fn label(self) -> &'static str {
        match self.stop {
            OpenReachStop::NoSources => "no_sources",
            OpenReachStop::OpenRegion => "open_region",
            OpenReachStop::FloodLimit => "flood_cutoff_assumed_open",
            OpenReachStop::FrontierExhausted => "frontier_exhausted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalEscapeOutcome {
    pub stop: &'static str,
    pub tries: i64,
    pub found: i64,
    pub attempts: Vec<(Point, LocalAccessStats)>,
    /// Untried eligible endpoints inside the radius; None when this pass was skipped.
    pub remaining_in_radius_eligible: Option<usize>,
}

impl LocalEscapeOutcome {
    fn skipped(stop: &'static str) -> Self {
        Self { stop, tries: 0, found: 0, attempts: Vec::new(), remaining_in_radius_eligible: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchFailureReason {
    FrontierExhausted,
    ExpansionLimit,
    Deadline,
    MissingSourceAccess,
    MissingTargetAccess,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FailedPadGroup {
    /// Zero-based index in this net's terminal components.
    pub index: usize,
    pub access_count: usize,
    pub locations: Vec<Point>,
    pub pads: Vec<PadReference>,
    pub access_diagnostics: Vec<String>,
}

/// A required connection that remains unresolved on this selected route.
/// Optional contacts and failed attempts superseded by success are not retained.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionFailure {
    pub reason: SearchFailureReason,
    /// Total successor expansions across this connection's attempted windows.
    pub expanded: i64,
    pub searches: usize,
    /// A later window could not start because the outer deadline had passed.
    pub deadline_reached: bool,
    pub source_access_count: usize,
    pub target_access_count: usize,
    /// Terminal groups in the tree that could not reach the remaining targets.
    /// Empty for plane contacts and attempts that did not select a source tree.
    pub source_groups: Vec<FailedPadGroup>,
    pub groups: Vec<FailedPadGroup>,
    /// Lattice nodes of the tree the search grew from and of the targets it
    /// sought, kept for an exhausted frontier only: the final diagnostics
    /// flood them to name the copper that closed the region.
    /// Shared, so cloning a failure (negotiation clones routes) copies no list.
    pub source_nodes: std::rc::Rc<[i64]>,
    pub target_nodes: std::rc::Rc<[i64]>,
    /// The closure check rejected the connection without running A*: the side
    /// whose region it found closed.
    pub closure: Option<super::closure::ClosureSide>,
}

impl ConnectionFailure {
    pub(crate) fn access_diagnostics(&self) -> impl Iterator<Item = String> + '_ {
        self.groups.iter().flat_map(|group| {
            group
                .access_diagnostics
                .iter()
                .map(move |record| format!("unified: access_preparation group={} {record}", group.index))
        })
    }

    pub fn diagnostic(&self) -> String {
        self.diagnostic_with(None)
    }

    /// The diagnostic with the copper that bounds the searched region appended
    /// as further `; key=value` fields (see [`super::walls::WallReport`]).
    pub(crate) fn diagnostic_with(&self, wall: Option<&super::walls::WallReport>) -> String {
        let reason = match self.reason {
            SearchFailureReason::FrontierExhausted => "search frontier exhausted",
            SearchFailureReason::ExpansionLimit => "search expansion limit exhausted",
            SearchFailureReason::Deadline => "time budget exhausted before search",
            SearchFailureReason::MissingSourceAccess => "missing source access",
            SearchFailureReason::MissingTargetAccess => "missing target access",
        };
        let groups = self
            .groups
            .iter()
            .map(|group| {
                let locations = group
                    .locations
                    .iter()
                    .take(3)
                    .map(|point| format!("({},{}) nm", point.x_nm, point.y_nm))
                    .collect::<Vec<_>>()
                    .join(", ");
                let more = if group.locations.len() > 3 {
                    format!(" (+{} more)", group.locations.len() - 3)
                } else {
                    String::new()
                };
                format!(
                    "{}: {} accesses{}{}",
                    group.index,
                    group.access_count,
                    if locations.is_empty() { String::new() } else { format!(" at {locations}") },
                    more
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        // PadReference's Display is a dataclass repr, not the REF.PAD token
        // consumed by issue focus. Keep this machine-readable spelling explicit.
        let pads: IndexSet<String> = self
            .groups
            .iter()
            .flat_map(|group| group.pads.iter().map(|pad| format!("{}.{}", pad.component, pad.pad)))
            .collect();
        let remaining = if pads.is_empty() {
            String::new()
        } else {
            format!("; remaining_pads=[{}]", pads.into_iter().collect::<Vec<_>>().join(","))
        };
        let sources = if self.source_groups.is_empty() {
            String::new()
        } else {
            let groups: Vec<_> = self.source_groups.iter().map(|group| group.index.to_string()).collect();
            let pads: IndexSet<_> = self.source_groups.iter().flat_map(|group| &group.pads).collect();
            let shown = pads.iter().take(8).map(|pad| format!("{}.{}", pad.component, pad.pad)).collect::<Vec<_>>();
            format!(
                "; source_groups=[{}]; source_pads=[{}]{}",
                groups.join(","),
                shown.join(","),
                if pads.len() > shown.len() { format!(" (+{} more)", pads.len() - shown.len()) } else { String::new() }
            )
        };
        format!(
            "{reason}; expanded={} searches={} source_accesses={} target_accesses={} deadline_reached={}; unresolved pad groups (zero-based) [{groups}]{remaining}{sources}{}{}",
            self.expanded,
            self.searches,
            self.source_access_count,
            self.target_access_count,
            self.deadline_reached,
            self.closure.map(|side| format!("; closure_check={}", side.word())).unwrap_or_default(),
            wall.map(super::walls::WallReport::describe).unwrap_or_default()
        )
    }
}

/// `_NetRoute`.
#[derive(Clone, Debug, PartialEq)]
pub struct NetRoute {
    pub paths: Vec<Vec<i64>>,
    pub leads: Vec<Lead>,
    pub nodes: IndexSet<i64>,
    pub via_xy: IndexSet<i64>,
    pub claims: IndexSet<i64>,
    pub via_claims: IndexSet<i64>,
    pub connected: bool,
    pub length: f64,
    pub reason: String,
    pub required_search_failures: Vec<ConnectionFailure>,
    /// Nodes covered by this route's own copper beyond a default-width
    /// track, mapped to the path node or via site owning them.
    pub body: IndexMap<i64, i64>,
}

impl NetRoute {
    pub fn empty(connected: bool, reason: &str) -> NetRoute {
        NetRoute {
            paths: Vec::new(),
            leads: Vec::new(),
            nodes: IndexSet::new(),
            via_xy: IndexSet::new(),
            claims: IndexSet::new(),
            via_claims: IndexSet::new(),
            connected,
            length: 0.0,
            reason: reason.to_owned(),
            required_search_failures: Vec::new(),
            body: IndexMap::new(),
        }
    }

    pub fn search_budget_exhausted(&self) -> bool {
        !self.connected
            && self.required_search_failures.iter().any(|failure| failure.reason == SearchFailureReason::ExpansionLimit)
    }
}

/// `_Occupancy`: shared negotiation state.
#[derive(Clone, Debug)]
pub struct Occupancy {
    pub occ: Vec<i32>,
    pub via_occ: Vec<i32>,
    pub history: Vec<f64>,
    pub via_history: Vec<f64>,
}

impl Occupancy {
    pub fn new(size: usize, plane: usize) -> Occupancy {
        Occupancy {
            occ: vec![0; size],
            via_occ: vec![0; plane],
            history: vec![0.0; size],
            via_history: vec![0.0; plane],
        }
    }

    pub fn copy_history(&mut self, other: &Occupancy) {
        self.history = other.history.clone();
        self.via_history = other.via_history.clone();
    }

    pub fn add(&mut self, route: &NetRoute, sign: i32) {
        for &node in &route.claims {
            self.occ[node as usize] += sign;
        }
        for &xy in &route.via_claims {
            self.via_occ[xy as usize] += sign;
        }
    }
}

/// A grid anchor: `(position, layer indexes, outward axis)`.
pub type Anchor = (Point, Vec<usize>, Option<(i64, i64)>);

fn copper_layer_index(layers: &[CopperLayer], layer: CopperLayer) -> Result<usize> {
    layers
        .iter()
        .position(|l| *l == layer)
        .ok_or_else(|| Error::value(format!("{} is not in list", copper_json::python_str_repr(layer.value()))))
}

/// `_nearest_first`: the cover of `position` +- `reach`, nearest first
/// (stable on ties: the cover's x-major order).
pub fn nearest_first(lattice: &RouterLattice, position: Point, reach: f64) -> Vec<(f64, i64, i64, i64)> {
    let mut near: Vec<(f64, i64, i64, i64)> = lattice
        .cover(
            position.x_nm as f64 - reach,
            position.y_nm as f64 - reach,
            position.x_nm as f64 + reach,
            position.y_nm as f64 + reach,
        )
        .into_iter()
        .map(|(column, x, y)| (hypot((x - position.x_nm) as f64, (y - position.y_nm) as f64), column, x, y))
        .collect();
    near.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("finite distance"));
    near
}

/// The full ball arrays of the board (`_ball_grids`'s grids with points).
pub fn ball_grids(board: &PhysicalBoard) -> Result<Vec<(usize, crate::package_patterns::BallGrid, Vec<Point>)>> {
    let mut result = Vec::new();
    for (index, pose) in board.placements.iter().enumerate() {
        let Ok(Some(grid)) = ball_grid(board, &pose.reference) else { continue };
        let transform = PlacementTransform::new(pose);
        let points = board.footprints[&pose.footprint]
            .pads
            .iter()
            .filter(|p| grid.balls.contains(&p.number))
            .map(|p| transform.apply(p.position))
            .collect();
        result.push((index, grid, points));
    }
    Ok(result)
}

/// `_aligned`: a lattice of `pitch` has nodes on every ball and channel centre line.
pub fn aligned(grid: &crate::package_patterns::BallGrid, points: &[Point], pitch: i64) -> bool {
    let near = |value: i64| {
        let rest = value.rem_euclid(pitch);
        rest.min(pitch - rest) <= grid.tolerance_nm
    };
    near(grid.pitch_nm / 2) && points.iter().all(|p| near(p.x_nm) && near(p.y_nm))
}

/// `_label_nested`: 4-connected labels of a per-column mask of a nested
/// lattice, each block labelled on its own raster and labels of portal twins
/// both in the mask joined; per-column labels (0: outside) and their count.
pub fn label_nested(g: &NestedLattice, mask: &[bool]) -> (Vec<i64>, usize) {
    let mut labels = vec![0i64; g.plane as usize];
    let mut total = 0usize;
    for block in &g.blocks {
        let (start, end) = (block.column_offset as usize, (block.column_offset + block.plane) as usize);
        let (part, count) = label(&mask[start..end], block.ny as usize, block.nx as usize);
        for (slot, &value) in labels[start..end].iter_mut().zip(&part) {
            *slot = if value > 0 { value as i64 + total as i64 } else { value as i64 };
        }
        total += count;
    }
    if total == 0 {
        return (labels, 0);
    }
    let (base, fine) = &g.portal_pairs;
    let mut joins: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (&a, &b) in base.iter().zip(fine) {
        let (a, b) = (labels[a as usize], labels[b as usize]);
        if a > 0 && b > 0 && a != b {
            joins.insert((a as usize, b as usize));
        }
    }
    let mut parent: Vec<usize> = (0..=total).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for (x, y) in joins {
        let (rx, ry) = (find(&mut parent, x), find(&mut parent, y));
        if rx != ry {
            parent[rx.max(ry)] = rx.min(ry);
        }
    }
    let roots: Vec<usize> = (0..=total).map(|x| find(&mut parent, x)).collect();
    // np.unique(roots, return_inverse=True): ranks of the sorted distinct roots.
    let distinct: BTreeSet<usize> = roots.iter().copied().collect();
    let rank: IndexMap<usize, i64> = distinct.iter().enumerate().map(|(i, &r)| (r, i as i64)).collect();
    let compact: Vec<i64> = roots.iter().map(|r| rank[r]).collect();
    let count = *compact.iter().max().expect("labels") as usize;
    (labels.iter().map(|&l| compact[l as usize]).collect(), count)
}

/// `np.bincount(labels, weights=weights, minlength=count + 1)`.
fn weighted_counts(labels: &[i64], weights: &[f64], count: usize) -> Vec<f64> {
    let mut sizes = vec![0.0f64; count + 1];
    for (&l, &w) in labels.iter().zip(weights) {
        sizes[l as usize] += w;
    }
    sizes
}

/// `choose_pitch`.
pub fn choose_pitch(board: &PhysicalBoard, default_nm: i64) -> Result<i64> {
    let mut pitch = default_nm;
    for pose in &board.placements {
        let Ok(Some(array)) = circular_array(board, &pose.reference) else { continue };
        let aligned = crate::fine_regions::array_alignment(&array, pose);
        for candidate in [pitch, pitch.div_euclid(2), pitch.div_euclid(4), 50_000] {
            if candidate > 0 && aligned(candidate) {
                pitch = candidate;
                break;
            }
        }
    }
    Ok(pitch)
}

/// `_same_but_copper`: two boards differ at most in their tracks and vias.
fn same_but_copper(board: &PhysicalBoard, other: &PhysicalBoard) -> bool {
    if std::ptr::eq(board, other) {
        return true;
    }
    // Destructured so that a new board field cannot be left out.
    let PhysicalBoard {
        name,
        outline,
        footprints,
        placements,
        nets,
        stackup,
        rules,
        tracks: _,
        vias: _,
        arcs: _,
        metadata,
        regions,
        keepouts,
        placement_rules,
        relative_rules,
        placement_groups,
        power_domains,
        net_routing_rules,
        zones,
        polygons,
        copper_keepouts,
        rigid_clusters,
        hard_macros,
        materialized_macros,
        via_in_pad_rules,
        mechanical_holes,
        mechanical_slots,
        datums,
        boundary_edges,
        attachments,
        component_heights,
        body_overhangs,
        assembly_envelopes,
        assembly_access,
        match_groups,
        component_hole_clearances,
        component_pad_clearances,
        decoupling_links,
        silkscreen,
        power_feeds,
        mechanical_references,
    } = board;
    *name == other.name
        && *outline == other.outline
        && *footprints == other.footprints
        && *placements == other.placements
        && *nets == other.nets
        && *stackup == other.stackup
        && *rules == other.rules
        && *metadata == other.metadata
        && *regions == other.regions
        && *keepouts == other.keepouts
        && *placement_rules == other.placement_rules
        && *relative_rules == other.relative_rules
        && *placement_groups == other.placement_groups
        && *power_domains == other.power_domains
        && *net_routing_rules == other.net_routing_rules
        && *zones == other.zones
        && *polygons == other.polygons
        && *copper_keepouts == other.copper_keepouts
        && *rigid_clusters == other.rigid_clusters
        && *hard_macros == other.hard_macros
        && *materialized_macros == other.materialized_macros
        && *via_in_pad_rules == other.via_in_pad_rules
        && *mechanical_holes == other.mechanical_holes
        && *mechanical_slots == other.mechanical_slots
        && *datums == other.datums
        && *boundary_edges == other.boundary_edges
        && *attachments == other.attachments
        && *component_heights == other.component_heights
        && *body_overhangs == other.body_overhangs
        && *assembly_envelopes == other.assembly_envelopes
        && *assembly_access == other.assembly_access
        && *match_groups == other.match_groups
        && *component_hole_clearances == other.component_hole_clearances
        && *component_pad_clearances == other.component_pad_clearances
        && *decoupling_links == other.decoupling_links
        && *silkscreen == other.silkscreen
        && *power_feeds == other.power_feeds
        && *mechanical_references == other.mechanical_references
}

/// `_index_holds`: whether `index` answers legality queries as a fresh index
/// of `board`: its own board differs from `board` only in copper, and its
/// additions are `board`'s copper as multisets.
pub(crate) fn index_holds(index: &RoutingClearanceIndex<'_>, board: &PhysicalBoard) -> bool {
    use crate::routing_clearance::Copper;
    if !same_but_copper(index.board, board) {
        return false;
    }
    let mut tracks: IndexMap<&TrackSegment, i64> = IndexMap::new();
    let mut vias: IndexMap<&copper_pcb::board::Via, i64> = IndexMap::new();
    for (item, _) in index.additions() {
        match item {
            Copper::Track(track) => *tracks.entry(track).or_insert(0) += 1,
            Copper::Via(via) => *vias.entry(via).or_insert(0) += 1,
        }
    }
    for track in &board.tracks {
        *tracks.entry(track).or_insert(0) -= 1;
    }
    for via in &board.vias {
        *vias.entry(via).or_insert(0) -= 1;
    }
    tracks.values().all(|count| *count == 0) && vias.values().all(|count| *count == 0)
}

/// `_Router`.
pub struct Router<'p, 'b> {
    pub board: &'p PhysicalBoard,
    pub options: UnifiedRouterOptions,
    pub explicit_pads: IndexSet<PadReference>,
    pub lattice: RouterLattice,
    pub pitch: i64,
    pub via_cost: f64,
    pub rules: IndexMap<String, NetRoutingRule>,
    pub zone_nets: IndexSet<String>,
    pub clearance: Option<RoutingClearanceIndex<'b>>,
    pub net_ids: IndexMap<String, i32>,
    pub rasters: Rasters,
    pub occupancy: Occupancy,
    pub layer_cost: Vec<f64>,
    pub heading: Vec<Option<&'static str>>,
    pub default_width: i64,
    pub seeded_history: Vec<(usize, Vec<i64>, f64)>,
    pub required_accesses: IndexMap<PadReference, RoutingAccess>,
    pub specs: Vec<NetSpec>,
    pub candidate_via_size: i64,
    pub candidate_via_drill: i64,
    pub candidate_clearance: i64,
    pub exit_corridors: IndexMap<String, IndexSet<i64>>,
    /// Per zone net, the thermal-relief landing nodes priced for every other
    /// net and not for it (`thermal_relief_cost`; see `thermal_reliefs.rs`).
    pub thermal_landings: IndexMap<String, Vec<i64>>,
    pub routes: IndexMap<String, NetRoute>,
    /// Nodes along each lead-in with their weight (1 on a uniform lattice;
    /// on a nested one the node's pitch in base pitches).
    pub lead_nodes: IndexMap<Lead, Vec<(i64, f64)>>,
    pub lead_history: IndexMap<TrackSegment, f64>,
    pub present: f64,
    pub conflict_age: IndexMap<String, i64>,
    /// The soft wall-clock deadline of `time_budget_s`.
    pub deadline: Option<std::time::Instant>,
    pub ignore_soft_costs: bool,
    pub open_cache: IndexMap<(i64, i64), Vec<bool>>,
    pub move_cache: Option<Vec<f64>>,
    pub turn_cache: Option<Vec<f64>>,
    /// The connected global routes per net, when `guide_cost` is set (`guides`).
    pub guides: IndexMap<String, Vec<crate::routing::GlobalNetRoute>>,
    /// `_guide_cache`: each net's corridor, or `None`.
    pub guide_cache: IndexMap<String, Option<std::rc::Rc<Corridor>>>,
    /// `_n_guide`: per node, `guide_cost` outside the searched net's corridor.
    pub guide_nodes: Option<Vec<f64>>,
    /// Per net and via span, the via raster narrowed to its required return barrels.
    pub return_via_owners: IndexMap<(String, Option<(usize, usize)>), Vec<i32>>,
    /// `_via_span_cache`: the physical span of each lattice layer change.
    pub via_span_cache: IndexMap<(usize, usize), Option<(CopperLayer, CopperLayer, Option<String>)>>,
    pub local_spent: i64,
    pub segment_cache: Option<SegmentCache>,
    pub escape_bias_cache: IndexMap<String, Option<(Vec<i64>, Vec<f64>)>>,
    pub scratch: super::astar::Scratch,
    pub flags: Vec<u8>,
    pub extra: Vec<f64>,
    /// `(where, layer, blockers, fixed, reason)` of each exact-check rejection.
    pub rejections: IndexMap<String, Vec<(Point, String, Vec<String>, bool, String)>>,
    pub exact_track_conflicts: IndexMap<String, IndexSet<TrackSegment>>,
    pub exact_lead_conflicts: IndexMap<String, IndexSet<TrackSegment>>,
    pub exact_via_conflicts: IndexMap<String, IndexSet<i64>>,
    pub fine_plan: Option<crate::fine_regions::FineRegionPlan>,
    /// The nested lattice's kernel tables (built on its first search).
    pub kernel_tables: Option<crate::routing_lattice::KernelTables>,
    /// Scratch of the closure check (see `closure.rs`).
    pub closure: super::closure::ClosureScratch,
    /// Nets whose last connection search ran dry; the closure check runs first for them.
    pub exhausted_nets: IndexSet<usize>,
}

/// A net's global-route corridor: its nodes, sorted, and their box.
pub struct Corridor {
    pub nodes: Vec<i64>,
    pub bounds: crate::routing_lattice::IndexBox,
}

impl<'p, 'b> Router<'p, 'b> {
    /// `_expired`: the soft deadline has passed.
    pub fn expired(&self) -> bool {
        self.deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
    }

    /// The `guides` of `_Router(..., guides=...)`: each connected global
    /// route with copper or accesses, kept only for a nonzero `guide_cost`.
    pub fn set_guides(&mut self, guides: Option<&crate::routing::GlobalRoutingResult>) {
        let Some(guides) = guides.filter(|_| self.options.guide_cost != 0.0) else { return };
        for route in &guides.routes {
            if route.connected && (!route.segments.is_empty() || !route.accesses.is_empty()) {
                self.guides.entry(route.net.clone()).or_default().push(route.clone());
            }
        }
    }

    /// `_guide_corridor`: the net's global-route corridor as grid nodes, or
    /// `None`. Guide segments on their own layer within their half width plus
    /// `guide_margin_nm`, and pin accesses within the margin square.
    pub fn guide_corridor(&mut self, name: &str) -> Result<Option<std::rc::Rc<Corridor>>> {
        if let Some(cached) = self.guide_cache.get(name) {
            return Ok(cached.clone());
        }
        let mut result = None;
        if let Some(routes) = self.guides.get(name).filter(|routes| !routes.is_empty()) {
            let g = &self.lattice;
            let margin = self.options.guide_margin_nm;
            let index_of = |layer: CopperLayer| g.layers.iter().position(|l| *l == layer).map(|i| i as i64);
            let mut parts: Vec<i64> = Vec::new();
            for route in routes {
                for segment in &route.segments {
                    let Some(layer) = index_of(segment.layer) else { continue };
                    let r = segment.guide_half_width_nm + margin;
                    let (a, b) = (segment.start, segment.end);
                    for block in g.blocks() {
                        let window = block.window(
                            (a.x_nm.min(b.x_nm) - r) as f64,
                            (a.y_nm.min(b.y_nm) - r) as f64,
                            (a.x_nm.max(b.x_nm) + r) as f64,
                            (a.y_nm.max(b.y_nm) + r) as f64,
                        );
                        let (ix0, iy0, ix1, iy1) = window;
                        if ix0 > ix1 || iy0 > iy1 {
                            continue;
                        }
                        let mut inside = Vec::new();
                        for iy in iy0..=iy1 {
                            for ix in ix0..=ix1 {
                                let d = super::geometry::segment_distance(
                                    block.xs[ix as usize],
                                    block.ys[iy as usize],
                                    a.x_nm as f64,
                                    a.y_nm as f64,
                                    b.x_nm as f64,
                                    b.y_nm as f64,
                                );
                                inside.push(d <= r as f64);
                            }
                        }
                        let mask = crate::routing_lattice::Mask { width: (ix1 - ix0 + 1) as usize, values: &inside };
                        parts
                            .extend(block.window_columns(window, Some(&mask)).into_iter().map(|c| c + layer * g.plane));
                    }
                }
                for access in &route.accesses {
                    let Some(layer) = index_of(access.layer) else { continue };
                    let c = access.access_position;
                    for block in g.blocks() {
                        let window = block.window(
                            (c.x_nm - margin) as f64,
                            (c.y_nm - margin) as f64,
                            (c.x_nm + margin) as f64,
                            (c.y_nm + margin) as f64,
                        );
                        let (ix0, iy0, ix1, iy1) = window;
                        if ix0 > ix1 || iy0 > iy1 {
                            continue;
                        }
                        let mut inside = Vec::new();
                        for iy in iy0..=iy1 {
                            for ix in ix0..=ix1 {
                                inside.push(
                                    (block.xs[ix as usize] - c.x_nm as f64).abs() <= margin as f64
                                        && (block.ys[iy as usize] - c.y_nm as f64).abs() <= margin as f64,
                                );
                            }
                        }
                        let mask = crate::routing_lattice::Mask { width: (ix1 - ix0 + 1) as usize, values: &inside };
                        parts
                            .extend(block.window_columns(window, Some(&mask)).into_iter().map(|c| c + layer * g.plane));
                    }
                }
            }
            parts.sort_unstable();
            parts.dedup();
            if !parts.is_empty() {
                let bounds = g.box_of(&parts).expect("corridor nodes");
                result = Some(std::rc::Rc::new(Corridor { nodes: parts, bounds }));
            }
        }
        self.guide_cache.insert(name.to_owned(), result.clone());
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        board: &'p PhysicalBoard,
        options: &UnifiedRouterOptions,
        nets: &[&PhysicalNet],
        explicit_pads: IndexSet<PadReference>,
        required_accesses: Option<&IndexMap<PadReference, RoutingAccess>>,
        clearance: RoutingClearanceIndex<'b>,
    ) -> Result<Self> {
        let fine_plan = super::fine_region_plan(board, options)?;
        let pitch = match &fine_plan {
            None => match options.pitch_nm {
                Some(pitch) if pitch != 0 => pitch,
                _ => choose_pitch(board, super::DEFAULT_PITCH_NM)?,
            },
            Some(plan) => plan.base_pitch_nm,
        };
        let via_cost = options.via_cost_mm * 1_000_000.0 / pitch as f64;
        if let Some(plan) = &fine_plan
            && !plan.patches.is_empty()
            && options.grid_window_nm.is_some()
        {
            let references: Vec<&str> =
                plan.patches.iter().flat_map(|p| p.references.iter().map(String::as_str)).collect();
            return fail(format!(
                "grid_window_nm is not supported with fine_regions patches ({}); set fine_regions=\"off\" for a windowed search",
                references.join(", ")
            ));
        }
        let pcb_error = |error| match error {
            copper_pcb::Error::Value(message) => Error::Value(message),
            copper_pcb::Error::NotImplemented(what) => Error::NotImplemented(what),
        };
        let lattice = match &fine_plan {
            Some(plan) if !plan.patches.is_empty() => {
                RouterLattice::nested(NestedLattice::new(board, pitch, plan, None).map_err(pcb_error)?)
            }
            // No patches: the plain uniform lattice.
            _ => RouterLattice::uniform(UniformLattice::new(board, pitch, options.grid_window_nm).map_err(pcb_error)?),
        };
        if let Some((x0, y0, x1, y1)) = options.grid_window_nm {
            let poses = placement_map(board);
            for net in nets {
                for reference in &net.pads {
                    let pose = &poses[reference.component.as_str()];
                    for land in &board.footprints[&pose.footprint].pads {
                        if land.number != reference.pad
                            || matches!(land.kind, PadKind::Aperture | PadKind::NonPlatedThroughHole)
                        {
                            continue;
                        }
                        let point = transformed_local_point(pose, land.position);
                        if !(x0 <= point.x_nm && point.x_nm <= x1 && y0 <= point.y_nm && point.y_nm <= y1) {
                            return fail(format!(
                                "terminal {}.{} is outside grid_window_nm",
                                reference.component, reference.pad
                            ));
                        }
                    }
                }
            }
        }
        let rules: IndexMap<String, NetRoutingRule> =
            board.net_routing_rules.iter().map(|r| (r.net.clone(), r.clone())).collect();
        let zone_nets: IndexSet<String> = board.zones.iter().map(|z| z.net.clone()).collect();
        // `clearance` may be a shared index (route_unified) that holds
        // exactly this board's copper; commit adds accepted copper to it.
        if !index_holds(&clearance, board) {
            return fail("shared clearance index does not hold this router's board copper");
        }
        let mut net_ids = IndexMap::new();
        for net in &board.nets {
            let next = net_ids.len() as i32;
            net_ids.entry(net.name.clone()).or_insert(next);
        }
        let size = lattice.size as usize;
        let plane = lattice.plane as usize;
        let nl = lattice.nl as usize;
        let mut router = Router {
            board,
            options: options.clone(),
            explicit_pads,
            pitch,
            via_cost,
            rules,
            zone_nets,
            clearance: Some(clearance),
            net_ids,
            rasters: Rasters::new(board, &[], 0, false, Vec::new(), Vec::new(), vec![0], Vec::new()),
            occupancy: Occupancy::new(size, plane),
            layer_cost: Vec::new(),
            heading: Vec::new(),
            default_width: board.rules.default_track_width_nm,
            seeded_history: Vec::new(),
            required_accesses: IndexMap::new(),
            specs: Vec::new(),
            candidate_via_size: 0,
            candidate_via_drill: 0,
            candidate_clearance: 0,
            exit_corridors: IndexMap::new(),
            thermal_landings: IndexMap::new(),
            routes: IndexMap::new(),
            lead_nodes: IndexMap::new(),
            lead_history: IndexMap::new(),
            present: options.present_factor,
            conflict_age: IndexMap::new(),
            deadline: None,
            ignore_soft_costs: false,
            open_cache: IndexMap::new(),
            move_cache: None,
            turn_cache: None,
            guides: IndexMap::new(),
            guide_cache: IndexMap::new(),
            guide_nodes: None,
            return_via_owners: IndexMap::new(),
            via_span_cache: IndexMap::new(),
            local_spent: 0,
            segment_cache: Some(SegmentCache::new()),
            escape_bias_cache: IndexMap::new(),
            scratch: super::astar::Scratch::new(size),
            flags: vec![0; size],
            extra: vec![0.0; size],
            rejections: IndexMap::new(),
            exact_track_conflicts: IndexMap::new(),
            exact_lead_conflicts: IndexMap::new(),
            exact_via_conflicts: IndexMap::new(),
            fine_plan,
            kernel_tables: None,
            closure: Default::default(),
            exhausted_nets: IndexSet::new(),
            lattice,
        };
        let (obstacles, holes) = router.obstacles()?;
        let nested = router.lattice.is_nested();
        let blocks = router.lattice.blocks();
        let margins = match options.raster_margin_nm {
            Some(margin) => vec![margin; blocks.len()],
            None if nested => blocks.iter().map(|block| block.pitch.div_euclid(8)).collect(),
            None => vec![pitch.div_euclid(8); blocks.len()],
        };
        let exact = if options.ball_field_exact { router.ball_field_boxes()? } else { Vec::new() };
        router.rasters = Rasters::new(board, blocks, nl, nested, obstacles, holes, margins, exact);
        if let Some(g) = router.lattice.as_nested() {
            router.rasters.shadowed = g.shadowed.iter().map(|&c| c as usize).collect();
            router.rasters.shadowed_cells = g.shadowed_cells.iter().map(|&c| c as usize).collect();
        }
        if options.ball_field_via_sites {
            router.rasters.via_mask = router.ball_field_via_mask()?;
        }
        let (_, headings) = signal_layer_preferences(board);
        let g = &router.lattice;
        router.layer_cost =
            (0..nl).map(|i| if i == 0 || i == nl - 1 { options.outer_layer_cost } else { 0.0 }).collect();
        router.heading = g.layers.iter().map(|layer| headings.get(layer).copied()).collect();
        router.seed_ball_field_cost()?;
        router.seed_thermal_landings();
        let mut net_by_pad: IndexMap<&PadReference, &str> = IndexMap::new();
        for net in &board.nets {
            for pad in &net.pads {
                net_by_pad.insert(pad, &net.name);
            }
        }
        let selected: IndexSet<&str> = nets.iter().map(|net| net.name.as_str()).collect();
        for (pad, access) in required_accesses.into_iter().flatten() {
            let Some(name) = net_by_pad.get(pad) else {
                return fail(format!("required routing access has no net: {pad}"));
            };
            if !selected.contains(name) {
                continue;
            }
            if verified_routing_access(board, pad, name, access, router.clearance.as_ref().expect("index"))?.is_none() {
                return fail(format!("required routing access is stale or invalid: {pad}"));
            }
            router.required_accesses.insert(pad.clone(), access.clone());
        }
        let mut specs = Vec::new();
        for net in nets {
            if let Some(spec) = router.spec(net)? {
                specs.push(spec);
            }
        }
        router.specs = specs;
        router.segment_cache = None;
        let rules = &board.rules;
        router.candidate_via_size = std::iter::once(rules.default_via_size_nm)
            .chain(router.specs.iter().map(|s| s.via_size))
            .max()
            .expect("one");
        router.candidate_via_drill = std::iter::once(rules.default_via_drill_nm)
            .chain(router.specs.iter().map(|s| s.via_drill))
            .max()
            .expect("one");
        router.candidate_clearance = std::iter::once(rules.minimum_clearance_nm)
            .chain(router.specs.iter().map(|s| s.clearance))
            .max()
            .expect("one");
        router.exit_corridors = router.seed_exit_corridors()?;
        Ok(router)
    }

    // -- setup ------------------------------------------------------------

    fn seed_ball_field_cost(&mut self) -> Result<()> {
        let cost = self.options.ball_field_cost;
        if cost == 0.0 {
            return Ok(());
        }
        let board = self.board;
        for pose in &board.placements {
            let Ok(Some(_)) = circular_array(board, &pose.reference) else { continue };
            let transform = PlacementTransform::new(pose);
            let corners: Vec<Point> =
                board.footprints[&pose.footprint].pads.iter().map(|p| transform.apply(p.position)).collect();
            let bounds = (
                corners.iter().map(|p| p.x_nm).min().expect("pads") as f64,
                corners.iter().map(|p| p.y_nm).min().expect("pads") as f64,
                corners.iter().map(|p| p.x_nm).max().expect("pads") as f64,
                corners.iter().map(|p| p.y_nm).max().expect("pads") as f64,
            );
            let side = if pose.side.value() == "front" { CopperLayer::Front } else { CopperLayer::Back };
            let layer = copper_layer_index(&self.lattice.layers, side)?;
            for block in self.lattice.blocks() {
                let columns = block.window_columns(block.window(bounds.0, bounds.1, bounds.2, bounds.3), None);
                if columns.is_empty() {
                    continue;
                }
                for &column in &columns {
                    self.occupancy.history[(column + layer as i64 * self.lattice.plane) as usize] += cost;
                }
                self.seeded_history.push((layer, columns, cost));
            }
        }
        Ok(())
    }

    /// Price the thermal-relief landing band of every thermally connected
    /// zone pad for the other nets: `thermal_relief_cost` once per node (a
    /// node in several bands is priced once), recorded in `seeded_history`
    /// so the congestion map leaves it out. A node only one net's pads claim
    /// is free for that net again (`escape_bias`).
    fn seed_thermal_landings(&mut self) {
        let cost = self.options.thermal_relief_cost;
        if cost == 0.0 || self.board.zones.is_empty() {
            return;
        }
        // node -> the single zone net claiming it, or None once two do.
        let mut owners: std::collections::BTreeMap<i64, Option<String>> = std::collections::BTreeMap::new();
        for relief in super::thermal_reliefs::thermal_reliefs(self.board, &self.lattice, self.rasters.margin) {
            for node in relief.nodes {
                owners
                    .entry(node)
                    .and_modify(|owner| {
                        if owner.as_deref() != Some(relief.net.as_str()) {
                            *owner = None;
                        }
                    })
                    .or_insert_with(|| Some(relief.net.clone()));
            }
        }
        let plane = self.lattice.plane;
        let mut columns: std::collections::BTreeMap<usize, Vec<i64>> = std::collections::BTreeMap::new();
        for (&node, owner) in &owners {
            self.occupancy.history[node as usize] += cost;
            columns.entry((node / plane) as usize).or_default().push(node % plane);
            if let Some(net) = owner {
                self.thermal_landings.entry(net.clone()).or_default().push(node);
            }
        }
        for (layer, columns) in columns {
            self.seeded_history.push((layer, columns, cost));
        }
    }

    fn seed_exit_corridors(&mut self) -> Result<IndexMap<String, IndexSet<i64>>> {
        let cost = self.options.exit_reservation_cost;
        if cost == 0.0 {
            return Ok(IndexMap::new());
        }
        let board = self.board;
        let g = &self.lattice;
        let routed: IndexSet<&str> = self.specs.iter().map(|spec| spec.name.as_str()).collect();
        let mut net_of: IndexMap<&PadReference, &str> = IndexMap::new();
        for net in &board.nets {
            for pad in &net.pads {
                net_of.insert(pad, &net.name);
            }
        }
        let mut corridors: IndexMap<String, IndexSet<i64>> = IndexMap::new();
        for (index, array, _) in ball_grids(board)? {
            let pose = &board.placements[index];
            let transform = PlacementTransform::new(pose);
            let side = if pose.side.value() == "front" { CopperLayer::Front } else { CopperLayer::Back };
            let Some(layer) = g.layers.iter().position(|l| *l == side) else { continue };
            let (nx, ny, pitch) = (array.xs_nm.len() as i64, array.ys_nm.len() as i64, array.pitch_nm);
            for land in &board.footprints[&pose.footprint].pads {
                let reference = PadReference { component: pose.reference.clone(), pad: land.number.clone() };
                let Some(&net) = net_of.get(&reference) else { continue };
                if !routed.contains(net) || !array.balls.contains(&land.number) {
                    continue;
                }
                let Some((ix, iy)) = array.index(land.position) else {
                    return fail("cannot unpack non-iterable NoneType object");
                };
                let (ix, iy) = (ix as i64, iy as i64);
                let edges = [(ix, (-1, 0)), (nx - 1 - ix, (1, 0)), (iy, (0, -1)), (ny - 1 - iy, (0, 1))];
                let (ring, (ox, oy)) =
                    edges.iter().copied().fold(edges[0], |best, item| if item.0 < best.0 { item } else { best });
                if ring > 1 {
                    continue;
                }
                let (mut x, mut y) = (land.position.x_nm, land.position.y_nm);
                let mut points = vec![(x, y)];
                if ring == 1 {
                    // Into the gap on the side away from the array centre.
                    let along =
                        (if oy != 0 { ix } else { iy }) as f64 - ((if oy != 0 { nx } else { ny }) - 1) as f64 / 2.0;
                    let lateral = if along >= 0.0 { 1 } else { -1 };
                    (x, y) = (
                        x + ox * pitch + (oy * lateral * pitch).div_euclid(2),
                        y + oy * pitch + (ox * lateral * pitch).div_euclid(2),
                    );
                    points.push((x, y));
                }
                points.push((x + (ox * pitch * 3).div_euclid(2), y + (oy * pitch * 3).div_euclid(2)));
                let nodes = corridors.entry(net.to_owned()).or_default();
                for pair in points.windows(2) {
                    let a = transform.apply(Point::new(pair[0].0, pair[0].1));
                    let b = transform.apply(Point::new(pair[1].0, pair[1].1));
                    let length = hypot((b.x_nm - a.x_nm) as f64, (b.y_nm - a.y_nm) as f64);
                    let steps = 1.max((2.0 * length / g.pitch_nm as f64).floor() as i64);
                    for k in 0..=steps {
                        let px = a.x_nm as f64 + ((b.x_nm - a.x_nm) * k) as f64 / steps as f64;
                        let py = a.y_nm as f64 + ((b.y_nm - a.y_nm) * k) as f64 / steps as f64;
                        let point = Point::new(round_int(px), round_int(py));
                        if let Some(node) = g.snap(layer as i64, point) {
                            nodes.insert(node);
                        }
                    }
                }
            }
        }
        for nodes in corridors.values() {
            for &node in nodes {
                self.occupancy.history[node as usize] += cost;
            }
        }
        Ok(corridors)
    }

    /// `_ball_field_via_mask`: inside a full ball array, new vias only at
    /// cell centres (dogbone sites).
    pub(crate) fn ball_field_via_mask(&self) -> Result<Option<Vec<bool>>> {
        let board = self.board;
        let g = &self.lattice;
        let mut masks: Option<Vec<Vec<bool>>> = None;
        for pose in &board.placements {
            let Ok(Some(array)) = circular_array(board, &pose.reference) else { continue };
            let transform = PlacementTransform::new(pose);
            let masks = masks.get_or_insert_with(|| {
                g.blocks().iter().map(|block| vec![true; (block.nx * block.ny) as usize]).collect()
            });
            let points: Vec<Point> =
                board.footprints[&pose.footprint].pads.iter().map(|p| transform.apply(p.position)).collect();
            let x0 = points.iter().map(|p| p.x_nm).min().expect("pads");
            let x1 = points.iter().map(|p| p.x_nm).max().expect("pads");
            let y0 = points.iter().map(|p| p.y_nm).min().expect("pads");
            let y1 = points.iter().map(|p| p.y_nm).max().expect("pads");
            let array_pitch = array.pitch_nm as f64;
            // Cell centres: half a pitch off every ball row and column.
            let centred = |value: f64, origin: i64, pitch: i64| {
                let cells = (value - origin as f64) / array_pitch - 0.5;
                (cells - cells.round_ties_even()).abs() * array_pitch <= pitch as f64 / 4.0
            };
            let band = self.options.ball_field_band;
            // The outer cell rings stay via-free: the surface escapes of the
            // edge balls pass there (the FX10 kit keeps rings 0-1 free).
            let inner = |value: f64, origin: i64, count: i64| {
                let cell = ((value - origin as f64) / array_pitch).floor() as i64;
                cell >= band && cell <= count - 2 - band
            };
            for (block, mask) in g.blocks().iter().zip(masks.iter_mut()) {
                let (ix0, iy0, ix1, iy1) = block.window(x0 as f64, y0 as f64, x1 as f64, y1 as f64);
                if ix0 > ix1 || iy0 > iy1 {
                    continue;
                }
                let on_x: Vec<bool> = (ix0..=ix1)
                    .map(|ix| {
                        let value = block.xs[ix as usize];
                        centred(value, x0, block.pitch) && (band == 0 || inner(value, x0, array.xs_nm.len() as i64))
                    })
                    .collect();
                let on_y: Vec<bool> = (iy0..=iy1)
                    .map(|iy| {
                        let value = block.ys[iy as usize];
                        centred(value, y0, block.pitch) && (band == 0 || inner(value, y0, array.ys_nm.len() as i64))
                    })
                    .collect();
                for iy in iy0..=iy1 {
                    for ix in ix0..=ix1 {
                        mask[(iy * block.nx + ix) as usize] = on_y[(iy - iy0) as usize] && on_x[(ix - ix0) as usize];
                    }
                }
            }
        }
        // (ny, nx) on a uniform lattice; one entry per column on a nested one.
        Ok(masks.map(|masks| masks.concat()))
    }

    fn ball_field_boxes(&self) -> Result<Vec<(i64, i64, i64, i64)>> {
        let mut boxes = Vec::new();
        for (_, array, points) in ball_grids(self.board)? {
            let step = self.lattice.step_nm(self.lattice.nearest(0, points[0]));
            if !aligned(&array, &points, step) {
                continue;
            }
            let grow = self.options.ball_field_exact_reach_nm.filter(|v| *v != 0).unwrap_or(array.pitch_nm);
            boxes.push((
                points.iter().map(|p| p.x_nm).min().expect("balls") - grow,
                points.iter().map(|p| p.y_nm).min().expect("balls") - grow,
                points.iter().map(|p| p.x_nm).max().expect("balls") + grow,
                points.iter().map(|p| p.y_nm).max().expect("balls") + grow,
            ));
        }
        Ok(boxes)
    }

    pub fn net_id(&mut self, name: &str) -> i32 {
        let next = self.net_ids.len() as i32;
        *self.net_ids.entry(name.to_owned()).or_insert(next)
    }

    fn obstacles(&mut self) -> Result<(Vec<Obstacle>, Vec<super::rasters::Hole>)> {
        let layers = self.lattice.layers.clone();
        let index_of = |list: &[CopperLayer]| -> Vec<usize> {
            list.iter().filter_map(|l| layers.iter().position(|x| x == l)).collect()
        };
        let mut obstacles = Vec::new();
        let objects: Vec<_> = self.clearance.as_ref().expect("index").objects().into_iter().cloned().collect();
        for item in &objects {
            let netless = item.net.starts_with('<');
            let rule_floor =
                if netless { 0 } else { self.rules.get(&item.net).map_or(0, |r| r.clearance_nm.unwrap_or(0)) };
            let floor = item.clearance_nm.max(rule_floor);
            let owner = if netless { FOREIGN } else { self.net_id(&item.net) };
            obstacles.push(Obstacle {
                owner,
                layers: index_of(&item.layers),
                spine: item.shape.spine.clone(),
                radius: item.shape.radius_nm,
                clearance: floor,
                is_pad: item.is_pad,
                blocks_tracks: true,
                blocks_vias: true,
                polygon: false,
            });
        }
        for keepout in self.clearance.as_ref().expect("index").keepouts() {
            obstacles.push(Obstacle {
                owner: FOREIGN,
                layers: index_of(&keepout.layers),
                spine: keepout.shape.spine.clone(),
                radius: keepout.shape.radius_nm,
                clearance: keepout.clearance_nm,
                is_pad: false,
                blocks_tracks: keepout.block_tracks,
                blocks_vias: keepout.block_vias,
                polygon: false,
            });
        }
        for (region_layers, shape) in self.clearance.as_ref().expect("index").macro_regions() {
            obstacles.push(Obstacle {
                owner: FOREIGN,
                layers: index_of(region_layers),
                spine: shape.spine.clone(),
                radius: shape.radius_nm,
                clearance: 0,
                is_pad: false,
                blocks_tracks: true,
                blocks_vias: true,
                polygon: false,
            });
        }
        let reservations = &self.clearance.as_ref().expect("index").zone_reservations;
        let zones: Vec<(String, Vec<usize>, Vec<Point>, i64, i64)> = reservations
            .zones
            .iter()
            .map(|(zone, outer)| {
                let floor = reservations
                    .minimum_clearance_nm
                    .max(zone.clearance_nm.unwrap_or(0))
                    .max(reservations.clearances.get(&zone.net).copied().unwrap_or(0));
                (zone.net.clone(), index_of(&zone.layers), outer.spine.clone(), outer.radius_nm, floor)
            })
            .collect();
        for (net, zone_layers, spine, radius, floor) in zones {
            let owner = self.net_id(&net);
            obstacles.push(Obstacle {
                owner,
                layers: zone_layers,
                spine,
                radius,
                clearance: floor,
                is_pad: false,
                blocks_tracks: true,
                blocks_vias: false,
                polygon: true,
            });
        }
        let hole_list: Vec<_> = self.clearance.as_ref().expect("index").holes().into_iter().cloned().collect();
        let mut holes = Vec::new();
        for hole in &hole_list {
            let owner = if hole.net.starts_with('<') { FOREIGN } else { self.net_id(&hole.net) };
            holes.push((owner, hole.position.x_nm as f64, hole.position.y_nm as f64, hole.radius_nm as f64));
        }
        Ok((obstacles, holes))
    }

    fn pad_anchors(&self, pad: &PadReference) -> Result<Vec<Anchor>> {
        let board = self.board;
        let pose = board.placements.iter().find(|p| p.reference == pad.component).expect("placed component");
        let footprint = &board.footprints[&pose.footprint];
        let mut result = Vec::new();
        for land in &footprint.pads {
            if land.number != pad.pad || matches!(land.kind, PadKind::NonPlatedThroughHole | PadKind::Aperture) {
                continue;
            }
            let position = transformed_local_point(pose, land.position);
            let layers = if land.kind == PadKind::Smd {
                let side = if pose.side.value() == "front" { CopperLayer::Front } else { CopperLayer::Back };
                vec![copper_layer_index(&self.lattice.layers, side)?]
            } else {
                (0..self.lattice.nl as usize).collect()
            };
            let (dx, dy) = (position.x_nm - pose.position.x_nm, position.y_nm - pose.position.y_nm);
            let mut outward = None;
            if dx.abs().max(dy.abs()) > self.options.outward_axis_threshold_nm {
                outward = Some(if dx.abs() >= dy.abs() {
                    (if dx > 0 { 1 } else { -1 }, 0)
                } else {
                    (0, if dy > 0 { 1 } else { -1 })
                });
            }
            result.push((position, layers, outward));
        }
        Ok(result)
    }

    fn spec(&mut self, net: &PhysicalNet) -> Result<Option<NetSpec>> {
        let board = self.board;
        let rule = self.rules.get(&net.name).cloned();
        let width =
            rule.as_ref().and_then(|r| r.width_nm).filter(|w| *w != 0).unwrap_or(board.rules.default_track_width_nm);
        let clearance = board.rules.minimum_clearance_nm.max(rule.as_ref().and_then(|r| r.clearance_nm).unwrap_or(0));
        let mut allowed: IndexSet<CopperLayer> = routing_layers(board, &net.name, rule.as_ref()).into_iter().collect();
        if rule.as_ref().is_some_and(|r| r.max_vias == Some(0)) {
            let mut pad_layers = IndexSet::new();
            for pad in &net.pads {
                for (_, indexes, _) in self.pad_anchors(pad)? {
                    pad_layers.extend(indexes.into_iter().map(|i| self.lattice.layers[i]));
                }
            }
            allowed.retain(|layer| pad_layers.contains(layer));
        }
        let mut target_only = Vec::new();
        if self.zone_nets.contains(&net.name) {
            let zone_layers: IndexSet<CopperLayer> =
                board.zones.iter().filter(|z| z.net == net.name).flat_map(|z| z.layers.iter().copied()).collect();
            target_only = self
                .lattice
                .layers
                .iter()
                .enumerate()
                .filter(|(_, l)| zone_layers.contains(*l) && !allowed.contains(*l))
                .map(|(i, _)| i)
                .collect();
            allowed.extend(zone_layers);
        }
        let layers: Vec<usize> =
            self.lattice.layers.iter().enumerate().filter(|(_, l)| allowed.contains(*l)).map(|(i, _)| i).collect();
        if layers.is_empty() {
            return Ok(None);
        }
        let nid = self.net_id(&net.name);
        let mut spec = NetSpec {
            name: net.name.clone(),
            nid,
            width,
            clearance,
            via_size: board.rules.default_via_size_nm,
            via_drill: board.rules.default_via_drill_nm,
            layers,
            components: Vec::new(),
            span: 0,
            via_factor: 1.0,
            neck_width: 0,
            neck_clearance: 0,
            plane: IndexSet::new(),
            region: IndexSet::new(),
            neck: IndexSet::new(),
            neck_mid: IndexSet::new(),
            neck_exits: Vec::new(),
            sealed_necks: Vec::new(),
            exact_neck: false,
            target_only,
            optional: 0,
            via_budget: None,
            max_length: None,
            islands: 0,
            joined: IndexMap::new(),
            explicit: IndexMap::new(),
            anchors: Vec::new(),
            component_pads: Vec::new(),
            component_access_diagnostics: Vec::new(),
        };
        if let Some(rule) = &rule {
            if let Some(max_vias) = rule.max_vias {
                spec.via_factor = self.options.via_budget_factor;
                let existing = board.vias.iter().filter(|via| via.net == net.name).count() as i64;
                spec.via_budget = Some(0.max(max_vias - existing));
            }
            if let Some(length) = rule.max_length_nm.filter(|l| *l != 0) {
                spec.max_length = Some(length);
            }
        }
        let breakout = rule.as_ref().and_then(|r| match (r.breakout_length_nm, r.breakout_width_nm) {
            (Some(length), Some(neck)) if length != 0 && neck != 0 && neck < width => Some((length, neck)),
            _ => None,
        });
        if let Some((length, neck)) = breakout {
            let rule = rule.as_ref().expect("rule");
            spec.neck_width = neck.max(board.rules.minimum_track_width_nm);
            spec.neck_clearance = board
                .rules
                .minimum_clearance_nm
                .max(rule.breakout_clearance_nm.filter(|v| *v != 0).or(rule.clearance_nm).unwrap_or(0));
            self.neck_nodes(net, &mut spec, length)?;
            self.neck_exits(net, &mut spec, length)?;
        } else if self.options.implicit_neck_nm != 0
            && rule.as_ref().is_none_or(|r| r.width_nm.is_none())
            && width > board.rules.minimum_track_width_nm
        {
            spec.neck_width = board.rules.minimum_track_width_nm;
            spec.neck_clearance = clearance;
            let length = self.options.implicit_neck_nm;
            self.neck_nodes(net, &mut spec, length)?;
        }
        spec.components = self.components(net, &mut spec)?;
        if self.zone_nets.contains(&net.name) {
            let (mut planes, islands, optional) = self.zone_regions(&net.name, &spec);
            if self.options.reuse_plane_vias {
                let taps = self.plane_via_taps(&net.name, &spec, &planes)?;
                planes.extend(taps);
            }
            spec.plane = planes;
            spec.islands = islands.len() + optional.len();
            spec.optional = optional.len();
            for island in islands.into_iter().chain(optional) {
                spec.components.push(island.into_iter().map(|node| (node, Vec::new(), 0.0)).collect());
                spec.component_pads.push(Vec::new());
                spec.component_access_diagnostics.push(Vec::new());
            }
        }
        let points: Vec<Point> =
            spec.components.iter().flat_map(|c| c.iter().map(|(node, _, _)| self.lattice.point(*node))).collect();
        spec.span = if points.is_empty() {
            0
        } else {
            let span = points.iter().map(|p| p.x_nm).max().unwrap() - points.iter().map(|p| p.x_nm).min().unwrap()
                + points.iter().map(|p| p.y_nm).max().unwrap()
                - points.iter().map(|p| p.y_nm).min().unwrap();
            span.div_euclid(self.pitch)
        };
        Ok(Some(spec))
    }

    /// `_neck_nodes`: breakout-region nodes and those legal there only at the neck width.
    fn neck_nodes(&mut self, net: &PhysicalNet, spec: &mut NetSpec, length: i64) -> Result<()> {
        let board = self.board;
        let main = self.rasters.track(spec.width, spec.clearance).0.to_vec();
        let main_mid = self.rasters.track(spec.width, spec.clearance).1.to_vec();
        let neck = self.rasters.track(spec.neck_width, spec.neck_clearance).0.to_vec();
        let neck_mid = self.rasters.track(spec.neck_width, spec.neck_clearance).1.to_vec();
        let nid = spec.nid;
        let poses = placement_map(board);
        let free = |owner: i32| owner == FREE || owner == nid;
        for pad in &net.pads {
            let pose = &poses[pad.component.as_str()];
            for land in &board.footprints[&pose.footprint].pads {
                if land.number != pad.pad {
                    continue;
                }
                let shape = placed_pad_shape(transformed_local_point(pose, land.position), land, pose);
                let reach = shape.radius_nm + length;
                let min_x = shape.spine.iter().map(|p| p.x_nm).min().expect("spine");
                let min_y = shape.spine.iter().map(|p| p.y_nm).min().expect("spine");
                let max_x = shape.spine.iter().map(|p| p.x_nm).max().expect("spine");
                let max_y = shape.spine.iter().map(|p| p.y_nm).max().expect("spine");
                for view in &self.rasters.views {
                    let block = &view.block;
                    let window = block.window(
                        (min_x - reach) as f64,
                        (min_y - reach) as f64,
                        (max_x + reach) as f64,
                        (max_y + reach) as f64,
                    );
                    let (ix0, iy0, ix1, iy1) = window;
                    if ix0 > ix1 || iy0 > iy1 {
                        continue;
                    }
                    let limit = (reach - block.pitch.div_euclid(8)) as f64;
                    let mut inside = Vec::new();
                    for iy in iy0..=iy1 {
                        for ix in ix0..=ix1 {
                            let at = (iy * block.nx + ix) as usize;
                            inside.push(spine_distance(&shape.spine, view.px[at], view.py[at]) < limit);
                        }
                    }
                    let mask = crate::routing_lattice::Mask { width: (ix1 - ix0 + 1) as usize, values: &inside };
                    for column in block.window_columns(window, Some(&mask)) {
                        for &layer in &spec.layers {
                            let node = self.lattice.layer_node(column, layer as i64);
                            spec.region.insert(node);
                            let n = node as usize;
                            if !free(main[n]) && free(neck[n]) {
                                spec.neck.insert(node);
                            }
                            if !free(main_mid[n]) && free(neck_mid[n]) {
                                spec.neck_mid.insert(node);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// A declared breakout's exits and sealed lands (`NetSpec::neck_exits`,
    /// `NetSpec::sealed_necks`).
    ///
    /// The breakout region is exact: DRC applies the neck width to copper
    /// within `breakout_length` of a terminal land and the full width beyond.
    /// The lattice approximates it from inside (a region node lies at least an
    /// eighth of a pitch within it), and a node is free for the full width only
    /// with the raster margin to spare. Where the full width fits only just
    /// past the region's end (a wide track leaving a narrow bar pad between
    /// close neighbours), no node is both, and the kernel, which leaves a neck
    /// only through such a node, found no way out. A step from a neck node to
    /// a full-width node outside the region is therefore an exit when the
    /// copper written for it (`Router::copper`: the neck to the region's
    /// boundary, the full width beyond) passes the exact check.
    fn neck_exits(&mut self, net: &PhysicalNet, spec: &mut NetSpec, length: i64) -> Result<()> {
        let index = self.clearance.as_ref().expect("index");
        // Only ordinary breakout copper is cut at the region's boundary.
        if !index.breakout.ordinary.contains(&spec.name) {
            return Ok(());
        }
        spec.exact_neck = true;
        if spec.neck.is_empty() {
            return Ok(());
        }
        let main = self.rasters.track(spec.width, spec.clearance).0.to_vec();
        let vias = self.rasters.via(spec.via_size, spec.via_drill, spec.clearance, None).to_vec();
        let index = self.clearance.as_ref().expect("index");
        let g = &self.lattice;
        let nid = spec.nid;
        let free = |owner: i32| owner == FREE || owner == nid;
        let mut exits = Vec::new();
        for &a in &spec.neck {
            let layer = g.layer_of(a);
            for (b, _) in g.neighbours(a, true) {
                if g.layer_of(b) != layer || spec.region.contains(&b) || !free(main[b as usize]) {
                    continue;
                }
                let step = TrackSegment {
                    net: spec.name.clone(),
                    start: g.point(a),
                    end: g.point(b),
                    width_nm: spec.neck_width,
                    layer: g.layers[layer as usize],
                };
                let mut legal = true;
                for piece in index.breakout.neck_down(std::slice::from_ref(&step)) {
                    if !index.can_track(&piece.net, piece.start, piece.end, piece.width_nm, piece.layer)? {
                        legal = false;
                        break;
                    }
                }
                if legal {
                    exits.push((a, b));
                    exits.push((b, a));
                }
            }
        }
        exits.sort_unstable();
        exits.dedup();
        spec.neck_exits = exits;
        // A land is sealed when no node of its region the kernel can reach
        // from the land holds the full width, leaves by an exit, or changes
        // layer to a full-width node.
        let board = self.board;
        let poses = placement_map(board);
        let mut sealed = Vec::new();
        for pad in &net.pads {
            let pose = &poses[pad.component.as_str()];
            for land in &board.footprints[&pose.footprint].pads {
                if land.number != pad.pad || !land.kind.is_electrical() {
                    continue;
                }
                let shape = placed_pad_shape(transformed_local_point(pose, land.position), land, pose);
                let side = if pose.side.value() == "front" { CopperLayer::Front } else { CopperLayer::Back };
                let (x0, y0, x1, y1) = (
                    shape.spine.iter().map(|p| p.x_nm).min().expect("spine") - shape.radius_nm,
                    shape.spine.iter().map(|p| p.y_nm).min().expect("spine") - shape.radius_nm,
                    shape.spine.iter().map(|p| p.x_nm).max().expect("spine") + shape.radius_nm,
                    shape.spine.iter().map(|p| p.y_nm).max().expect("spine") + shape.radius_nm,
                );
                for &layer in &spec.layers {
                    if land.kind == PadKind::Smd && g.layers[layer] != side {
                        continue;
                    }
                    let seeds: Vec<i64> = g
                        .nodes_in(layer as i64, x0 as f64, y0 as f64, x1 as f64, y1 as f64)
                        .into_iter()
                        .filter(|&node| {
                            let p = g.point(node);
                            spec.region.contains(&node)
                                && spine_distance(&shape.spine, p.x_nm as f64, p.y_nm as f64) <= shape.radius_nm as f64
                        })
                        .collect();
                    if seeds.is_empty() {
                        continue;
                    }
                    let mut visited: IndexSet<i64> = seeds.iter().copied().collect();
                    let mut stack = seeds;
                    let mut leaves = false;
                    while let Some(node) = stack.pop() {
                        let column = g.column(node);
                        let via_out = free(vias[column as usize])
                            && spec.layers.iter().any(|&other| {
                                other != layer && free(main[g.layer_node(column, other as i64) as usize])
                            });
                        if free(main[node as usize])
                            || via_out
                            || spec.neck_exits.binary_search_by(|(a, _)| a.cmp(&node)).is_ok()
                        {
                            leaves = true;
                            break;
                        }
                        for (next, _) in g.neighbours(node, true) {
                            if g.layer_of(next) == layer as i64
                                && spec.region.contains(&next)
                                && (free(main[next as usize]) || spec.neck.contains(&next))
                                && visited.insert(next)
                            {
                                stack.push(next);
                            }
                        }
                    }
                    if !leaves {
                        let text = self.sealed_neck_text(spec, pad, &shape, g.layers[layer], length)?;
                        sealed.push((pad.clone(), text));
                        break;
                    }
                }
            }
        }
        spec.sealed_necks = sealed;
        Ok(())
    }

    /// Records the lands of a terminal group of a declared breakout as sealed
    /// when access preparation found its full-width open space out of reach
    /// on every layer it probed (see `attach`).
    fn seal_closed_lands(&self, spec: &mut NetSpec, pads: &[PadReference], layer: Option<usize>) -> Result<()> {
        let Some(layer) = layer else { return Ok(()) };
        let Some(length) = self.rules.get(&spec.name).and_then(|rule| rule.breakout_length_nm) else {
            return Ok(());
        };
        let board = self.board;
        let poses = placement_map(board);
        for pad in pads {
            if spec.sealed_necks.iter().any(|(sealed, _)| sealed == pad) {
                continue;
            }
            let pose = &poses[pad.component.as_str()];
            let Some(land) = board.footprints[&pose.footprint]
                .pads
                .iter()
                .find(|land| land.number == pad.pad && land.kind.is_electrical())
            else {
                continue;
            };
            let shape = placed_pad_shape(transformed_local_point(pose, land.position), land, pose);
            let text = self.sealed_neck_text(spec, pad, &shape, self.lattice.layers[layer], length)?;
            spec.sealed_necks.push((pad.clone(), text));
        }
        Ok(())
    }

    /// The diagnostic of a sealed breakout land, with the shortest neck after
    /// which the full width can start on a straight exit, by exact geometry:
    /// along each of the eight octilinear directions from the land's centre,
    /// the neck up to that point and a short full-width stub there, checked
    /// against the copper of the board at this pass (fixed copper and, in a
    /// repair pass, the routes accepted so far). Where the full width goes on
    /// from there is the search's business.
    fn sealed_neck_text(
        &self,
        spec: &NetSpec,
        pad: &PadReference,
        shape: &copper_physical::RoundedConvexShape,
        layer: CopperLayer,
        length: i64,
    ) -> Result<String> {
        const SEARCH_NM: i64 = 3_000_000;
        // The full width's start: a short full-width stub where the neck ends.
        const START_NM: f64 = 10_000.0;
        const STEP_NM: i64 = 10_000;
        let index = self.clearance.as_ref().expect("index");
        let count = shape.spine.len() as f64;
        let centre = (
            shape.spine.iter().map(|p| p.x_nm as f64).sum::<f64>() / count,
            shape.spine.iter().map(|p| p.y_nm as f64).sum::<f64>() / count,
        );
        // Distance of a point from the land's copper (negative inside).
        let outside = |x: f64, y: f64| spine_distance(&shape.spine, x, y) - shape.radius_nm as f64;
        let diagonal = std::f64::consts::FRAC_1_SQRT_2;
        let directions = [
            ((1.0, 0.0), "+x"),
            ((-1.0, 0.0), "-x"),
            ((0.0, 1.0), "+y"),
            ((0.0, -1.0), "-y"),
            ((diagonal, diagonal), "+x+y"),
            ((diagonal, -diagonal), "+x-y"),
            ((-diagonal, diagonal), "-x+y"),
            ((-diagonal, -diagonal), "-x-y"),
        ];
        let at = |(ux, uy): (f64, f64), s: f64| Point::new(round_int(centre.0 + ux * s), round_int(centre.1 + uy * s));
        let mut best: Option<(i64, &str)> = None;
        for (u, name) in directions {
            // How far from the centre the ray is `neck` away from the copper.
            let reach = |neck: i64| {
                let (mut low, mut high) = (0.0f64, 50_000_000.0f64);
                while high - low > 500.0 {
                    let middle = (low + high) / 2.0;
                    if outside(centre.0 + u.0 * middle, centre.1 + u.1 * middle) >= neck as f64 {
                        high = middle;
                    } else {
                        low = middle;
                    }
                }
                high
            };
            let legal = |neck: i64| -> Result<bool> {
                let s = reach(neck);
                let (start, end) = (at(u, s), at(u, s + START_NM));
                Ok(index.can_track(&spec.name, at(u, 0.0), start, spec.neck_width, layer)?
                    && index.can_track(&spec.name, start, end, spec.width, layer)?)
            };
            // The first legal start, in 10 um steps: legality is not monotonic
            // (further out the stub can meet other copper).
            let mut neck = 0;
            while neck <= length + SEARCH_NM && !legal(neck)? {
                neck += STEP_NM;
            }
            if neck <= length + SEARCH_NM && best.is_none_or(|(least, _)| neck < least) {
                best = Some((neck, name));
            }
        }
        let text = copper_drc::legality::mm_text;
        // Steps of 10 um: the stated length is enough.
        let round_up = |nm: i64| (nm + 9_999).div_euclid(10_000) * 10_000;
        let need = match best {
            Some((neck, direction)) if neck <= length => format!(
                "the full width can already start {} out on a straight {direction} exit, so the lattice missed a legal exit",
                text(round_up(neck))
            ),
            Some((neck, direction)) => {
                format!(
                    "the full width can start on a straight exit only with breakout_length >= {} ({direction})",
                    text(round_up(neck))
                )
            }
            None => format!(
                "the full width cannot start on a straight exit within {} of the land",
                text(length + SEARCH_NM)
            ),
        };
        Ok(format!(
            "breakout_neck_sealed pad={}.{} layer={}: the full width has no way out of the land's breakout region (width={}, breakout_width={}, breakout_length={}); {need}",
            pad.component,
            pad.pad,
            layer.value(),
            text(spec.width),
            text(spec.neck_width),
            text(length),
        ))
    }

    /// `_components`: group already-joined pads; attach candidates per group.
    fn components(&mut self, net: &PhysicalNet, spec: &mut NetSpec) -> Result<Vec<Vec<Attach>>> {
        let board = self.board;
        let only: IndexSet<String> = IndexSet::from([net.name.clone()]);
        let graph = explicit_copper_connectivity(board, Candidate { only_nets: Some(&only), ..Candidate::default() })?;
        let pads = macro_routing_pads(board, net)?;
        let mut groups: IndexMap<String, Vec<PadReference>> = IndexMap::new();
        for pad in &pads {
            let root = match graph.pad_nodes.get(pad).and_then(|nodes| nodes.first()) {
                Some(node) => graph.roots[node].clone(),
                None => format!("pad:{}.{}", pad.component, pad.pad),
            };
            groups.entry(root).or_default().push(pad.clone());
        }
        let ports = macro_routing_ports(board, &net.name)?;
        // `macro_owned_pads` for zone nets.
        let owned: IndexSet<&PadReference> = if self.zone_nets.contains(&net.name) {
            board
                .hard_macros
                .iter()
                .filter(|m| board.materialized_macros.contains(&m.cluster))
                .flat_map(|m| m.pad_bindings.iter().map(|(pad, _)| pad))
                .collect()
        } else {
            IndexSet::new()
        };
        let mut macro_tracks: IndexSet<TrackSegment> = IndexSet::new();
        let mut macro_vias: IndexSet<Via> = IndexSet::new();
        let poses_by_ref = placement_map(board);
        for hard in &board.hard_macros {
            if board.materialized_macros.contains(&hard.cluster) {
                let geometry = resolved_macro_geometry(board, hard, &poses_by_ref)?;
                macro_tracks.extend(geometry.tracks);
                macro_vias.extend(geometry.vias);
            }
        }
        let mut components = Vec::new();
        let mut separate: Vec<(Vec<Anchor>, PadReference)> = Vec::new();
        let mut ordered: Vec<(String, Vec<PadReference>)> = groups.into_iter().collect();
        ordered.sort_by_key(|(_, members)| members[0].to_string());
        let layers = self.lattice.layers.clone();
        for (root, members) in ordered {
            if !owned.is_empty()
                && members.iter().all(|pad| owned.contains(pad))
                && !members.iter().any(|pad| ports.contains_key(pad))
            {
                continue;
            }
            let mut anchors: Vec<Anchor> = Vec::new();
            for pad in &members {
                if let Some(port) = ports.get(pad) {
                    let indexes = macro_port_layers(board, port)?
                        .iter()
                        .map(|l| copper_layer_index(&layers, *l))
                        .collect::<Result<_>>()?;
                    anchors.push((port.position, indexes, None));
                    continue;
                }
                let mut pad_anchors = self.pad_anchors(pad)?;
                for piece in self.separate_land_pieces(pad)? {
                    separate
                        .push((pad_anchors.iter().filter(|a| piece.contains(&a.0)).cloned().collect(), pad.clone()));
                    pad_anchors.retain(|a| !piece.contains(&a.0));
                }
                anchors.extend(pad_anchors);
            }
            let mut joined: IndexSet<i64> = IndexSet::new();
            let mut host_anchors: Vec<Anchor> = Vec::new();
            let mut host_joined: IndexSet<i64> = IndexSet::new();
            let mut host_tracks: Vec<(TrackSegment, usize)> = Vec::new();
            for (index, via) in board.vias.iter().enumerate() {
                if via.net != net.name || graph.roots.get(&format!("via:{index}")) != Some(&root) {
                    continue;
                }
                let a = copper_layer_index(&layers, via.from_layer)?;
                let b = copper_layer_index(&layers, via.to_layer)?;
                let span: Vec<usize> = (a.min(b)..=a.max(b)).collect();
                anchors.push((via.position, span.clone(), None));
                let nodes: Vec<i64> = match self.lattice.snap(0, via.position) {
                    None => Vec::new(),
                    Some(site) => {
                        span.iter().map(|&l| self.lattice.layer_node(self.lattice.column(site), l as i64)).collect()
                    }
                };
                joined.extend(nodes.iter().copied());
                if !macro_vias.contains(via) {
                    host_anchors.push((via.position, span, None));
                    host_joined.extend(nodes);
                }
            }
            for (index, track) in board.tracks.iter().enumerate() {
                if track.net == net.name && graph.roots.get(&format!("track:{index}")) == Some(&root) {
                    let layer = copper_layer_index(&layers, track.layer)?;
                    anchors.push((track.start, vec![layer], None));
                    anchors.push((track.end, vec![layer], None));
                    if !macro_tracks.contains(track) {
                        host_anchors.push((track.start, vec![layer], None));
                        host_anchors.push((track.end, vec![layer], None));
                        host_tracks.push((track.clone(), layer));
                    }
                }
            }
            let boundary: Vec<&copper_pcb::board::MacroPort> =
                members.iter().filter_map(|pad| ports.get(pad)).collect();
            if !boundary.is_empty() {
                anchors = boundary
                    .iter()
                    .map(|port| {
                        let indexes = macro_port_layers(board, port)?
                            .iter()
                            .map(|l| copper_layer_index(&layers, *l))
                            .collect::<Result<Vec<_>>>()?;
                        Ok((port.position, indexes, None))
                    })
                    .collect::<Result<_>>()?;
                let mut public: IndexSet<i64> = IndexSet::new();
                for (position, indexes, _) in &anchors {
                    for &l in indexes {
                        if let Some(node) = self.lattice.snap(l as i64, *position) {
                            public.insert(node);
                        }
                    }
                }
                joined.retain(|node| public.contains(node) || host_joined.contains(node));
                anchors.extend(host_anchors);
            }
            let required: Vec<&RoutingAccess> =
                members.iter().filter_map(|pad| self.required_accesses.get(pad)).collect();
            if !required.is_empty() {
                anchors = required
                    .iter()
                    .map(|access| {
                        let destinations =
                            if access.via_layers.is_empty() { vec![access.layer] } else { access.via_layers.clone() };
                        let indexes = destinations
                            .iter()
                            .map(|layer| copper_layer_index(&layers, *layer))
                            .collect::<Result<Vec<_>>>()?;
                        Ok((access.position, indexes, None))
                    })
                    .collect::<Result<_>>()?;
                host_tracks.clear();
                // Required ports replace every alternate attachment to this
                // existing pad tree, including the original surface launch.
                // Otherwise joined copper lets search bypass the held barrel.
                if required.iter().any(|access| !access.via_layers.is_empty()) {
                    joined.clear();
                    for (position, indexes, _) in &anchors {
                        for &layer in indexes {
                            if let Some(node) = self.lattice.snap(layer as i64, *position) {
                                joined.insert(node);
                            }
                        }
                    }
                }
            }
            if !joined.is_empty() {
                spec.joined.insert(components.len(), joined);
            }
            let PreparedAccess { candidates: mut component, events, omitted_events, closed_layer } =
                self.attach(&anchors, spec)?;
            self.seal_closed_lands(spec, &members, closed_layer)?;
            let taps = self.track_taps(&host_tracks, spec);
            if !taps.is_empty() {
                component.retain(|c| !taps.contains(&c.0));
                component.extend(taps.iter().map(|&node| (node, Vec::new(), 0.0)));
            }
            let diagnostics = self.access_diagnostics(&component, spec, events, omitted_events);
            spec.component_access_diagnostics.push(diagnostics);
            components.push(component);
            spec.anchors.push(anchors.iter().map(|a| a.0).collect());
            spec.component_pads.push(members.clone());
            if !self.explicit_pads.is_empty() && members.iter().any(|pad| self.explicit_pads.contains(pad)) {
                let exclusion = self.explicit_exclusion(&members)?;
                spec.explicit.insert(components.len() - 1, exclusion);
            }
        }
        for (anchors, pad) in separate {
            let PreparedAccess { candidates: component, events, omitted_events, closed_layer } =
                self.attach(&anchors, spec)?;
            self.seal_closed_lands(spec, std::slice::from_ref(&pad), closed_layer)?;
            let diagnostics = self.access_diagnostics(&component, spec, events, omitted_events);
            spec.component_access_diagnostics.push(diagnostics);
            components.push(component);
            spec.anchors.push(anchors.iter().map(|a| a.0).collect());
            spec.component_pads.push(vec![pad]);
        }
        Ok(components)
    }

    /// `_separate_land_pieces`: land positions of each piece not joined to the first land.
    fn separate_land_pieces(&self, pad: &PadReference) -> Result<Vec<IndexSet<Point>>> {
        let board = self.board;
        let pose = board.placements.iter().find(|p| p.reference == pad.component).expect("placed component");
        let footprint = &board.footprints[&pose.footprint];
        if footprint.internal_pad_groups.iter().any(|group| group.numbers.contains(&pad.pad)) {
            return Ok(Vec::new());
        }
        Ok(crate::detailed::land_pieces(pose, footprint, &pad.pad)?
            .into_iter()
            .skip(1)
            .map(|piece| piece.into_iter().map(|(_, position)| position).collect())
            .collect())
    }

    /// `_track_taps`: grid nodes inside existing same-net tracks.
    fn track_taps(&mut self, tracks: &[(TrackSegment, usize)], spec: &NetSpec) -> BTreeSet<i64> {
        let owner = self.rasters.track(spec.width, spec.clearance).0;
        let g = &self.lattice;
        let mut taps = BTreeSet::new();
        for (track, layer) in tracks {
            if !spec.layers.contains(layer) {
                continue;
            }
            let (start, end) = (track.start, track.end);
            let half = track.width_nm.div_euclid(2) as i128;
            let length = hypot((end.x_nm - start.x_nm) as f64, (end.y_nm - start.y_nm) as f64);
            let steps = 1.max((2.0 * length / g.pitch_nm as f64).ceil() as i64);
            for i in 0..=steps {
                let sample = Point::new(
                    start.x_nm + ((end.x_nm - start.x_nm) * i).div_euclid(steps),
                    start.y_nm + ((end.y_nm - start.y_nm) * i).div_euclid(steps),
                );
                let node = g.nearest(*layer as i64, sample);
                let o = owner[node as usize];
                if taps.contains(&node) || (o != FREE && o != spec.nid && !spec.neck.contains(&node)) {
                    continue;
                }
                let squared = point_segment_distance_squared(g.point(node), start, end);
                if squared <= copper_physical::geometry::rational(half * half) {
                    taps.insert(node);
                }
            }
        }
        taps
    }

    /// `_explicit_exclusion`: the surface layers of these pads.
    fn explicit_exclusion(&self, pads: &[PadReference]) -> Result<IndexSet<usize>> {
        let poses = placement_map(self.board);
        let mut result = IndexSet::new();
        for pad in pads {
            if let Some(pose) = poses.get(&pad.component) {
                let side = if pose.side.value() == "front" { CopperLayer::Front } else { CopperLayer::Back };
                result.insert(copper_layer_index(&self.lattice.layers, side)?);
            }
        }
        Ok(result)
    }

    /// `_zone_regions`: plane target nodes of a zone net, its separate pours and fragments.
    pub(crate) fn zone_regions(&mut self, name: &str, spec: &NetSpec) -> (IndexSet<i64>, Vec<Vec<i64>>, Vec<Vec<i64>>) {
        let (fill_width, fill_clearance) = if self.options.plane_fill_width {
            (self.board.rules.minimum_track_width_nm, self.board.rules.minimum_clearance_nm)
        } else {
            (spec.width, spec.clearance)
        };
        let owner = self.rasters.track(fill_width, fill_clearance).0.to_vec();
        if self.lattice.is_nested() {
            return self.zone_regions_nested(name, spec, &owner);
        }
        let g = &self.lattice;
        let (nl, ny, nx) = (g.nl as usize, g.ny as usize, g.nx as usize);
        let plane = nx * ny;
        let view = &self.rasters.views[0];
        let mut per_layer: IndexMap<usize, Vec<bool>> = IndexMap::new();
        for zone in self.board.zones.iter().filter(|z| z.net == name) {
            let inside: Vec<bool> = (0..plane)
                .map(|at| {
                    let (x, y) = (view.px[at], view.py[at]);
                    super::geometry::polygon_inside(&zone.outer, x, y)
                        && zone.holes.iter().all(|hole| !super::geometry::polygon_inside(hole, x, y))
                })
                .collect();
            for layer in &zone.layers {
                let index = g.layers.iter().position(|l| l == layer).expect("zone layer");
                let mask: Vec<bool> = (0..plane)
                    .map(|at| {
                        let o = owner[index * plane + at];
                        inside[at] && (o == FREE || o == spec.nid)
                    })
                    .collect();
                match per_layer.get_mut(&index) {
                    Some(existing) => {
                        for (e, m) in existing.iter_mut().zip(mask) {
                            *e |= m;
                        }
                    }
                    None => {
                        per_layer.insert(index, mask);
                    }
                }
            }
        }
        let _ = nl;
        let minimum = 4.max(self.options.plane_piece_area_nm2.div_euclid(g.pitch * g.pitch));
        let mut pieces: IndexMap<usize, Vec<Vec<i64>>> = IndexMap::new();
        for (&index, mask) in &per_layer {
            let (labels, count) = label(mask, ny, nx);
            if count == 0 {
                continue;
            }
            let mut sizes = vec![0i64; count + 1];
            for &l in &labels {
                sizes[l as usize] += 1;
            }
            // np.argsort(-sizes[1:]): ties keep label order.
            let mut order: Vec<usize> = (1..=count).collect();
            order.sort_by_key(|&l| -sizes[l]);
            let mut found = Vec::new();
            for (k, &l) in order.iter().enumerate() {
                if sizes[l] < minimum && k != 0 {
                    break;
                }
                found.push(
                    labels
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| **v as usize == l)
                        .map(|(at, _)| g.layer_node(at as i64, index as i64))
                        .collect::<Vec<i64>>(),
                );
            }
            pieces.insert(index, found);
        }
        if pieces.is_empty() {
            return (IndexSet::new(), Vec::new(), Vec::new());
        }
        let largest = pieces.values().map(|p| p[0].len()).max().expect("pieces") as f64;
        let mut planes = IndexSet::new();
        let (mut islands, mut optional) = (Vec::new(), Vec::new());
        for found in pieces.values() {
            let first = &found[0];
            if first.len() as f64 >= largest * self.options.plane_piece_fraction {
                planes.extend(first.iter().copied());
            } else {
                islands.push(first.clone());
            }
            optional.extend(found[1..].iter().cloned());
        }
        (planes, islands, optional)
    }

    /// `_zone_regions_nested`: `_zone_regions` on a nested lattice; pieces
    /// labelled per block and joined across portals, sized in base cells.
    fn zone_regions_nested(
        &self,
        name: &str,
        spec: &NetSpec,
        owner: &[i32],
    ) -> (IndexSet<i64>, Vec<Vec<i64>>, Vec<Vec<i64>>) {
        let g = self.lattice.as_nested().expect("nested lattice");
        let plane = g.plane as usize;
        let mut per_layer: IndexMap<usize, Vec<bool>> = IndexMap::new();
        for zone in self.board.zones.iter().filter(|z| z.net == name) {
            let inside: Vec<bool> = (0..plane)
                .map(|at| {
                    let (x, y) = (g.column_x[at] as f64, g.column_y[at] as f64);
                    super::geometry::polygon_inside(&zone.outer, x, y)
                        && zone.holes.iter().all(|hole| !super::geometry::polygon_inside(hole, x, y))
                })
                .collect();
            for layer in &zone.layers {
                let index = g.layers.iter().position(|l| l == layer).expect("zone layer");
                let mask: Vec<bool> = (0..plane)
                    .map(|at| {
                        let o = owner[index * plane + at];
                        inside[at] && (o == FREE || o == spec.nid)
                    })
                    .collect();
                match per_layer.get_mut(&index) {
                    Some(existing) => {
                        for (e, m) in existing.iter_mut().zip(mask) {
                            *e |= m;
                        }
                    }
                    None => {
                        per_layer.insert(index, mask);
                    }
                }
            }
        }
        let minimum = 4.max(self.options.plane_piece_area_nm2.div_euclid(g.pitch * g.pitch)) as f64;
        let weights = g.column_weight();
        let mut pieces: IndexMap<usize, Vec<(f64, Vec<i64>)>> = IndexMap::new();
        for (&index, mask) in &per_layer {
            let (labels, count) = label_nested(g, mask);
            if count == 0 {
                continue;
            }
            let sizes = weighted_counts(&labels, &weights, count);
            let mut order: Vec<usize> = (1..=count).collect();
            order.sort_by(|a, b| sizes[*b].partial_cmp(&sizes[*a]).expect("finite"));
            let mut found = Vec::new();
            for (k, &l) in order.iter().enumerate() {
                if sizes[l] < minimum && k != 0 {
                    break;
                }
                let nodes = labels
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| **v as usize == l)
                    .map(|(at, _)| at as i64 + index as i64 * g.plane)
                    .collect();
                found.push((sizes[l], nodes));
            }
            pieces.insert(index, found);
        }
        if pieces.is_empty() {
            return (IndexSet::new(), Vec::new(), Vec::new());
        }
        let largest = pieces.values().map(|p| p[0].0).fold(f64::NEG_INFINITY, f64::max);
        let mut planes = IndexSet::new();
        let (mut islands, mut optional) = (Vec::new(), Vec::new());
        for found in pieces.values() {
            let (area, first) = &found[0];
            if *area >= largest * self.options.plane_piece_fraction {
                planes.extend(first.iter().copied());
            } else {
                islands.push(first.clone());
            }
            optional.extend(found[1..].iter().map(|(_, nodes)| nodes.clone()));
        }
        (planes, islands, optional)
    }

    /// `_plane_via_taps`: nodes at existing plane vias that already land in the plane.
    pub(crate) fn plane_via_taps(&self, name: &str, spec: &NetSpec, planes: &IndexSet<i64>) -> Result<IndexSet<i64>> {
        let g = &self.lattice;
        let layers_all = &g.layers;
        let mut taps = IndexSet::new();
        for via in &self.board.vias {
            if via.net != name {
                continue;
            }
            let Some(site) = g.snap(0, via.position) else { continue };
            let column = g.column(site);
            let (a, b) =
                (copper_layer_index(layers_all, via.from_layer)?, copper_layer_index(layers_all, via.to_layer)?);
            let span: Vec<usize> = (a..=b).collect();
            let step = g.step_nm(site) as f64;
            let reach = 1
                .max(copper_physical::pyfloat::round_int((via.size_nm as f64 / 2.0 + spec.clearance as f64) / step))
                + 1;
            let around = [(reach, 0), (-reach, 0), (0, reach), (0, -reach)];
            let touch = 1.max((via.size_nm as f64 / 2.0 / step).ceil() as i64);
            let square: Vec<(i64, i64)> =
                (-touch..=touch).flat_map(|dx| (-touch..=touch).map(move |dy| (dx, dy))).collect();
            let surrounded = |index: usize| {
                let node = g.layer_node(column, index as i64);
                if self.options.plane_fill_width {
                    return g.offset_nodes(node, &square).iter().filter(|n| planes.contains(*n)).count() >= 2;
                }
                let ring = g.offset_nodes(node, &around);
                ring.len() == around.len() && ring.iter().all(|n| planes.contains(n))
            };
            if !span.iter().any(|&index| surrounded(index)) {
                continue;
            }
            for &index in &span {
                if spec.layers.contains(&index) {
                    taps.insert(g.layer_node(column, index as i64));
                }
            }
        }
        Ok(taps)
    }

    /// Record candidates without changing their order or querying another search policy.
    fn access_diagnostics(
        &mut self,
        candidates: &[Attach],
        spec: &NetSpec,
        events: Vec<String>,
        omitted_events: usize,
    ) -> Vec<String> {
        let owner = self.rasters.track(spec.width, spec.clearance).0;
        let layers = spec.layers.iter().map(|&layer| self.lattice.layers[layer].value()).collect::<Vec<_>>().join(",");
        let mut records = vec![format!(
            "width_nm={} clearance_nm={} neck_width_nm={} neck_clearance_nm={} allowed_layers=[{layers}] candidates={} shown={} omitted_events={omitted_events}; owner/region flags describe candidate nodes, not onward connectivity",
            spec.width,
            spec.clearance,
            spec.neck_width,
            spec.neck_clearance,
            candidates.len(),
            candidates.len().min(ACCESS_CANDIDATE_LIMIT)
        )];
        for (chunk, candidates) in
            candidates.iter().take(ACCESS_CANDIDATE_LIMIT).collect::<Vec<_>>().chunks(6).enumerate()
        {
            let points = candidates
                .iter()
                .map(|(node, lead, _)| {
                    let at = self.lattice.point(*node);
                    let layer = self.lattice.layer_of(*node) as usize;
                    let widths = match (
                        lead.iter().map(|track| track.width_nm).min(),
                        lead.iter().map(|track| track.width_nm).max(),
                    ) {
                        (Some(low), Some(high)) => format!("{low}..{high}"),
                        _ => "none".to_owned(),
                    };
                    format!(
                        "({},{})nm@{} lead_width_nm={} nominal_owner_ok={} region={} neck={} target_only={}",
                        at.x_nm,
                        at.y_nm,
                        self.lattice.layers[layer].value(),
                        widths,
                        owner[*node as usize] == FREE || owner[*node as usize] == spec.nid,
                        spec.region.contains(node),
                        spec.neck.contains(node),
                        spec.target_only.contains(&layer)
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            records.push(format!("candidates_chunk={chunk} [{points}]"));
        }
        records.extend(events);
        records
    }

    /// `_attach`: grid nodes reachable from anchors with exact, checked lead-ins.
    fn attach(&mut self, anchors: &[Anchor], spec: &NetSpec) -> Result<PreparedAccess> {
        let owner = self.rasters.track(spec.width, spec.clearance).0.to_vec();
        let radius = self.options.attach_radius_nm;
        let mut seen: IndexMap<i64, Attach> = IndexMap::new();
        let mut events = Vec::new();
        let mut omitted_events = 0;
        // Keep bounded blocker details separate so they do not consume the
        // existing anchor-observation allowance. Only one anchor's first local
        // attempt is expanded into at most three <=900-byte records.
        let mut first_step_details = Vec::new();
        let (mut closed_layer, mut open_layer) = (None, false);
        for (position, layers, outward) in anchors {
            let near = nearest_first(&self.lattice, *position, radius as f64);
            for &layer in layers {
                if !spec.layers.contains(&layer) {
                    continue;
                }
                let copper = self.lattice.layers[layer];
                let mut found = 0;
                for &(distance, column, x, y) in &near {
                    if distance > radius as f64 || found >= self.options.attach_candidates {
                        break;
                    }
                    let node = self.lattice.layer_node(column, layer as i64);
                    let o = owner[node as usize];
                    if o != FREE && o != spec.nid && !spec.neck.contains(&node) {
                        continue;
                    }
                    let target = Point::new(x, y);
                    let mut path = None;
                    if !spec.neck.contains(&node) {
                        path = checked_access_path(
                            self.board,
                            self.clearance.as_ref().expect("index"),
                            &spec.name,
                            *position,
                            target,
                            spec.width,
                            copper,
                            false,
                            true,
                            None,
                        )?;
                    }
                    if path.is_none() && spec.neck_width != 0 {
                        path = checked_access_path(
                            self.board,
                            self.clearance.as_ref().expect("index"),
                            &spec.name,
                            *position,
                            target,
                            spec.neck_width,
                            copper,
                            false,
                            true,
                            None,
                        )?;
                        if let Some(lead) = &path
                            && !self.lead_as_written(spec, lead)?
                        {
                            path = None;
                        }
                    }
                    let Some(path) = path else { continue };
                    let cost = distance / self.pitch as f64;
                    if seen.get(&node).is_none_or(|s| s.2 > cost) {
                        seen.insert(node, (node, path, cost));
                    }
                    found += 1;
                }
                let before_extended = seen.len();
                if found < 2 && outward.is_some() {
                    self.attach_extended(*position, outward.expect("outward"), layer, spec, &owner, &mut seen)?;
                }
                let extended_added = seen.len() - before_extended;
                let spent_before = self.local_spent;
                let mut probe = None;
                let mut local = LocalEscapeOutcome::skipped("disabled");
                if self.options.local_escape_radius_nm != 0 {
                    let on_layer: Vec<i64> =
                        seen.keys().copied().filter(|n| self.lattice.layer_of(*n) == layer as i64).collect();
                    let outcome = self.reaches_open(&on_layer, spec, None);
                    if !outcome.reaches_open() {
                        local = self.attach_local(*position, layer, spec, &mut seen, *outward)?;
                    } else {
                        local.stop = "skipped_probe_assumes_open";
                    }
                    if spec.exact_neck && !outcome.reaches_open() && local.found == 0 {
                        closed_layer.get_or_insert(layer);
                    } else {
                        open_layer = true;
                    }
                    probe = Some(outcome);
                }
                if events.len() < ACCESS_EVENT_LIMIT {
                    let probe = probe.map_or_else(
                        || "not_run".to_owned(),
                        |outcome| format!("{} visited={} limit={}", outcome.label(), outcome.visited, outcome.limit),
                    );
                    let (probe_width, probe_clearance) = Self::probe_class(spec);
                    let direction = outward.map_or_else(|| "none".to_owned(), |(x, y)| format!("({x},{y})"));
                    let remaining = local
                        .remaining_in_radius_eligible
                        .map_or_else(|| "not_applicable".to_owned(), |count| count.to_string());
                    let attempts = local
                        .attempts
                        .iter()
                        .map(|(target, stats)| {
                            format!(
                                "({},{})nm:{} expanded={} discovered={}",
                                target.x_nm, target.y_nm, stats.outcome, stats.expanded_states, stats.discovered_nodes
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ");
                    events.push(format!(
                        "anchor=({},{})nm@{} nearby_accepted={} extended_added={} open_probe={} probe_width_nm={} probe_clearance_nm={} local_escape={} tries={} found={} global_spent_before={} global_spent_after={} global_limit={} outward={} radius_nm={} step_nm={} detour_nm={} maximum_states={} remaining_in_radius_eligible={} attempts=[{}] omitted_attempts={}",
                        position.x_nm, position.y_nm, copper.value(), found, extended_added, probe, probe_width,
                        probe_clearance, local.stop, local.tries, local.found, spent_before, self.local_spent, self.options.local_escape_limit,
                        direction, self.options.local_escape_radius_nm, self.options.local_escape_step_nm,
                        self.options.local_escape_detour_nm, self.options.local_escape_states, remaining, attempts,
                        local.tries as usize - local.attempts.len()
                    ));
                    if first_step_details.is_empty()
                        && let Some((_, stats)) = local.attempts.first()
                    {
                        first_step_details = stats.first_step_diagnostics(local.tries.saturating_sub(1) as usize);
                    }
                } else {
                    omitted_events += 1;
                }
            }
        }
        events.extend(first_step_details);
        let closed_layer = closed_layer.filter(|_| !open_layer);
        Ok(PreparedAccess { candidates: seen.into_values().collect(), events, omitted_events, closed_layer })
    }

    /// Nodes in a large region free for the probe width: the full width for a
    /// declared breakout, whose neck is legal only inside its exact region
    /// (`reaches_open` crosses the necks), else the neck width when the net has
    /// an (implicit) neck.
    fn open_space(&mut self, spec: &NetSpec) -> &[bool] {
        let key = Self::probe_class(spec);
        let (width, clearance) = key;
        if !self.open_cache.contains_key(&key) && self.lattice.is_nested() {
            let minimum = 16.max(self.options.open_space_area_nm2.div_euclid(self.pitch * self.pitch)) as f64;
            let owner = self.rasters.track(width, clearance).0.to_vec();
            let g = self.lattice.as_nested().expect("nested lattice");
            let (nl, plane) = (g.nl as usize, g.plane as usize);
            let weights = g.column_weight();
            let mut result = vec![false; nl * plane];
            for layer in 0..nl {
                let mask: Vec<bool> = owner[layer * plane..(layer + 1) * plane].iter().map(|&o| o == FREE).collect();
                let (labels, count) = label_nested(g, &mask);
                if count == 0 {
                    continue;
                }
                let sizes = weighted_counts(&labels, &weights, count);
                for (at, &l) in labels.iter().enumerate() {
                    result[layer * plane + at] = l != 0 && sizes[l as usize] >= minimum;
                }
            }
            self.open_cache.insert(key, result);
        }
        if !self.open_cache.contains_key(&key) {
            let g = &self.lattice;
            let (nl, ny, nx) = (g.nl as usize, g.ny as usize, g.nx as usize);
            let plane = g.plane as usize;
            let minimum = 16.max(self.options.open_space_area_nm2.div_euclid(g.pitch * g.pitch));
            let owner = self.rasters.track(width, clearance).0;
            let mut result = vec![false; nl * plane];
            for layer in 0..nl {
                let mask: Vec<bool> = owner[layer * plane..(layer + 1) * plane].iter().map(|&o| o == FREE).collect();
                let (labels, count) = label(&mask, ny, nx);
                if count == 0 {
                    continue;
                }
                let mut sizes = vec![0i64; count + 1];
                for &l in &labels {
                    sizes[l as usize] += 1;
                }
                for (at, &l) in labels.iter().enumerate() {
                    result[layer * plane + at] = l != 0 && sizes[l as usize] >= minimum;
                }
            }
            self.open_cache.insert(key, result);
        }
        &self.open_cache[&key]
    }

    /// The `(width, clearance)` of the open-space probe (see `open_space`).
    fn probe_class(spec: &NetSpec) -> (i64, i64) {
        if spec.exact_neck || spec.neck_width == 0 {
            (spec.width, spec.clearance)
        } else {
            (spec.neck_width, if spec.neck_clearance != 0 { spec.neck_clearance } else { spec.clearance })
        }
    }

    /// `_reaches_open`: a short flood from `nodes` reaches open space.
    pub(crate) fn reaches_open(&mut self, nodes: &[i64], spec: &NetSpec, limit: Option<usize>) -> OpenReachOutcome {
        let limit = limit.unwrap_or(self.options.open_flood_limit as usize);
        if nodes.is_empty() {
            return OpenReachOutcome { stop: OpenReachStop::NoSources, visited: 0, limit };
        }
        let open = self.open_space(spec).to_vec();
        let (width, clearance) = Self::probe_class(spec);
        let owner = self.rasters.track(width, clearance).0;
        // A declared breakout follows the kernel's moves: onto full-width nodes,
        // onto neck nodes from inside the region, and out of a neck only by an
        // exit. Otherwise every node free at the probe width is open to it.
        let free = |node: i64| owner[node as usize] == FREE || owner[node as usize] == spec.nid;
        let exit = |from: i64, to: i64| spec.neck_exits.binary_search(&(from, to)).is_ok();
        let mut stack: Vec<i64> = nodes.to_vec();
        let mut visited: IndexSet<i64> = nodes.iter().copied().collect();
        while !stack.is_empty() && visited.len() < limit {
            let node = stack.pop().expect("non-empty");
            if open[node as usize] {
                return OpenReachOutcome { stop: OpenReachStop::OpenRegion, visited: visited.len(), limit };
            }
            let in_region = spec.region.contains(&node);
            let neck_only = in_region && spec.neck.contains(&node);
            for (other, _) in self.lattice.neighbours(node, false) {
                let enters = if !spec.exact_neck {
                    free(other)
                } else if free(other) {
                    !neck_only || spec.region.contains(&other) || exit(node, other)
                } else {
                    (in_region && spec.neck.contains(&other)) || exit(node, other)
                };
                if enters && !visited.contains(&other) {
                    visited.insert(other);
                    stack.push(other);
                }
            }
        }
        OpenReachOutcome {
            stop: if visited.len() >= limit { OpenReachStop::FloodLimit } else { OpenReachStop::FrontierExhausted },
            visited: visited.len(),
            limit,
        }
    }

    /// `_attach_local`: an exact-geometry escape for a pin in a pocket.
    pub(crate) fn attach_local(
        &mut self,
        position: Point,
        layer: usize,
        spec: &NetSpec,
        seen: &mut IndexMap<i64, Attach>,
        outward: Option<(i64, i64)>,
    ) -> Result<LocalEscapeOutcome> {
        if self.local_spent >= self.options.local_escape_limit {
            return Ok(LocalEscapeOutcome::skipped("global_allowance_exhausted"));
        }
        self.local_spent += 1;
        let open = self.open_space(spec).to_vec();
        let width = if spec.neck_width != 0 { spec.neck_width } else { spec.width };
        let reach = self.options.local_escape_radius_nm;
        let owner = self.rasters.track(spec.width, spec.clearance).0.to_vec();
        let mut near: Vec<(f64, f64, i64, i64, i64)> = self
            .lattice
            .cover(
                (position.x_nm - reach) as f64,
                (position.y_nm - reach) as f64,
                (position.x_nm + reach) as f64,
                (position.y_nm + reach) as f64,
            )
            .into_iter()
            .map(|(column, x, y)| {
                let (dx, dy) = (x - position.x_nm, y - position.y_nm);
                let distance = hypot(dx as f64, dy as f64);
                let behind = outward.is_some_and(|(ox, oy)| dx * ox + dy * oy < 0);
                (distance * if behind { 2.0 } else { 1.0 }, distance, column, x, y)
            })
            .collect();
        // Raw reach is a geometric bound; the directional preference below is
        // not monotonic in raw distance. An outside-radius point must not hide
        // a later, in-radius endpoint behind the package.
        near.retain(|&(_, distance, _, _, _)| distance <= reach as f64);
        near.sort_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).expect("finite"));
        let (mut found, mut tries, mut misses) = (0, 0, 0);
        let mut stop = "candidate_list_exhausted";
        let mut attempts = Vec::new();
        let mut remaining_in_radius_eligible = Some(0);
        let copper = self.lattice.layers[layer];
        for (candidate_index, &(_, distance, column, x, y)) in near.iter().enumerate() {
            if found >= 3 || tries >= 12 || misses >= 4 {
                remaining_in_radius_eligible = Some(
                    near.iter()
                        .skip(candidate_index)
                        .filter(|&&(_, _, column, _, _)| {
                            let node = self.lattice.layer_node(column, layer as i64) as usize;
                            open[node] && owner[node] == FREE
                        })
                        .count(),
                );
                stop = if found >= 3 {
                    "found_limit"
                } else if tries >= 12 {
                    "attempt_limit"
                } else {
                    "consecutive_miss_limit"
                };
                break;
            }
            let node = self.lattice.layer_node(column, layer as i64);
            if !open[node as usize] || owner[node as usize] != FREE {
                continue;
            }
            tries += 1;
            let bounds = LocalAccessBounds {
                step_nm: self.options.local_escape_step_nm,
                detour_nm: self.options.local_escape_detour_nm,
                maximum_states: self.options.local_escape_states,
            };
            let mut stats = LocalAccessStats::default();
            let path = local_access_path(
                self.board,
                self.clearance.as_ref().expect("index"),
                &spec.name,
                position,
                Point::new(x, y),
                copper,
                width,
                bounds,
                Some(&mut stats),
                self.segment_cache.as_mut(),
            )?;
            if attempts.len() < LOCAL_ATTEMPT_DIAGNOSTIC_LIMIT {
                attempts.push((Point::new(x, y), stats));
            }
            let path = match path.filter(|p| !p.is_empty()) {
                Some(path) if self.lead_as_written(spec, &path)? => Some(path),
                _ => None,
            };
            let Some(path) = path else {
                misses += 1;
                continue;
            };
            misses = 0;
            let cost = 2.0 * distance / self.pitch as f64;
            if seen.get(&node).is_none_or(|s| s.2 > cost) {
                seen.insert(node, (node, path, cost));
            }
            found += 1;
        }
        Ok(LocalEscapeOutcome { stop, tries, found, attempts, remaining_in_radius_eligible })
    }

    /// Whether a neck-width lead-in of a declared breakout stays legal as
    /// `Router::copper` writes it: `neck_down` widens its parts outside the
    /// breakout region to the full width, which the neck-width check did not see.
    fn lead_as_written(&self, spec: &NetSpec, lead: &[TrackSegment]) -> Result<bool> {
        let index = self.clearance.as_ref().expect("index");
        if spec.neck_width == 0 || !index.breakout.ordinary.contains(&spec.name) {
            return Ok(true);
        }
        for piece in index.breakout.neck_down(lead) {
            if !index.can_track(&piece.net, piece.start, piece.end, piece.width_nm, piece.layer)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `_attach_extended`: straight out along the pad's outward axis, then a checked lead-in.
    fn attach_extended(
        &mut self,
        position: Point,
        outward: (i64, i64),
        layer: usize,
        spec: &NetSpec,
        owner: &[i32],
        seen: &mut IndexMap<i64, Attach>,
    ) -> Result<()> {
        let copper = self.lattice.layers[layer];
        let mut widths = vec![spec.width];
        if spec.neck_width != 0 {
            widths.push(spec.neck_width);
        }
        let reach = self.options.attach_extension_reach_nm;
        for &extension in &self.options.attach_extension_steps_nm.clone() {
            let corner = Point::new(position.x_nm + outward.0 * extension, position.y_nm + outward.1 * extension);
            for &width in &widths {
                if !self.clearance.as_ref().expect("index").can_track(&spec.name, position, corner, width, copper)? {
                    continue;
                }
                let stem = TrackSegment {
                    net: spec.name.clone(),
                    start: position,
                    end: corner,
                    width_nm: width,
                    layer: copper,
                };
                let mut found = 0;
                for (distance, column, x, y) in nearest_first(&self.lattice, corner, reach as f64) {
                    if found >= 3 {
                        break;
                    }
                    let node = self.lattice.layer_node(column, layer as i64);
                    let o = owner[node as usize];
                    if o != FREE && o != spec.nid {
                        continue;
                    }
                    let path = checked_access_path(
                        self.board,
                        self.clearance.as_ref().expect("index"),
                        &spec.name,
                        corner,
                        Point::new(x, y),
                        width,
                        copper,
                        false,
                        true,
                        None,
                    )?;
                    let Some(path) = path else { continue };
                    let cost = (extension as f64 + distance) / self.pitch as f64;
                    let mut lead = vec![stem.clone()];
                    lead.extend(path);
                    if width != spec.width && !self.lead_as_written(spec, &lead)? {
                        continue;
                    }
                    if seen.get(&node).is_none_or(|s| s.2 > cost) {
                        seen.insert(node, (node, lead, cost));
                    }
                    found += 1;
                }
                if found != 0 {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}
