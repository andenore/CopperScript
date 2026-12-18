//! Joint choice of the dogbone via sites, the inner layer and the lane out
//! of the field for every differential pair whose two lands are balls of one
//! grid.
//!
//! Routing such pairs one at a time lets an early pair take vias and copper
//! a later pair has no alternative to. The escape literature plans the pairs
//! of a package together (Yan, Wu, Ma, Wong, "On the escape routing of
//! differential pairs", ICCAD 2010: a simultaneous assignment first, single
//! pairs only for repair). A pair here needs two neighbouring ball lines on
//! one layer rather than one unit of flow, so the assignment is an exact
//! bounded search over each pair's few (site pair, layer, lane) choices:
//! most pairs placed first, then least cost (the first inner layer, headings
//! out of the package, short lanes).
//!
//! Where a via lattice is planned for the package (escape plan E14c), the
//! lattice chooses the pair sites in the same assignment as every other
//! ball's, and the plan takes them from it (`use_lattice_pairs`): no lane, no
//! search, and no plan for a pair the lattice left without sites. The field
//! channel assignment (E15, `field_channels`) adds each such pair's planned
//! path on its inner layer where it found one.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use indexmap::{IndexMap, IndexSet};

use copper_pcb::board::{PadReference, PhysicalBoard};
use copper_physical::{CopperLayer, Point};

use super::{FIELD_LANE_TAIL_NM, FieldLane, clearance_of, field_lanes, field_site_choices, width_of};
use crate::Result;
use crate::field_channels::{ChannelPlan, PairPath};
use crate::routing_layers::routing_layers;

/// The lane of a planned pair: its layer, the two ball lines (the first for
/// the first site), half the grid pitch and the reach of its keepouts.
#[derive(Clone, Debug)]
pub(crate) struct PlannedLane {
    pub layer: CopperLayer,
    pub lane: FieldLane,
    pub half: i64,
    pub reach: i64,
}

impl PlannedLane {
    /// The lane's copper as (from, to, low, high) areas along and across its
    /// heading, widened by `reach`: the taper beyond the field, each member's
    /// ball line and, with `stubs`, each member's way from its via to its line.
    pub(crate) fn areas(&self, sites: (Point, Point), reach: i64, stubs: bool) -> Vec<(i64, i64, i64, i64)> {
        let lane = &self.lane;
        let (low, high) = (lane.channels.0.min(lane.channels.1) - reach, lane.channels.0.max(lane.channels.1) + reach);
        let mut areas = vec![(lane.edge, lane.edge + self.half + FIELD_LANE_TAIL_NM + reach, low, high)];
        for (site, line) in [(sites.0, lane.channels.0), (sites.1, lane.channels.1)] {
            let start = lane.along(site) + self.half;
            areas.push((start, lane.edge, line - reach, line + reach));
            if stubs {
                let across = lane.across(site);
                areas.push((lane.along(site), start, across.min(line) - reach, across.max(line) + reach));
            }
        }
        areas.into_iter().filter(|area| area.0 < area.1).collect()
    }

    /// The same lane with its two members exchanged.
    fn swapped(&self) -> PlannedLane {
        let mut other = self.clone();
        other.lane.channels = (self.lane.channels.1, self.lane.channels.0);
        other
    }
}

/// The planned escape of one pair at one component: `lands` and `sites` name
/// `net` first, then `partner`.
#[derive(Clone, Debug)]
pub(crate) struct FieldPairPlan {
    pub net: String,
    pub component: String,
    pub mounted: CopperLayer,
    pub lands: (Point, Point),
    pub sites: (Point, Point),
    pub lane: Option<PlannedLane>,
    /// The sites are a via lattice's (escape plan E14c): the pair takes these
    /// per-ball dogbones and no other transition, since every other cell of
    /// the grid is another ball's.
    pub fixed: bool,
    /// The planned path of a lattice-sited pair on its inner layer (E15),
    /// members in the order of `lands`.
    pub path: Option<PairPath>,
}

/// An axis-aligned rectangle on the board: its low and high corners.
type Rect = (Point, Point);

fn rect(lane: &FieldLane, (from, to, low, high): (i64, i64, i64, i64)) -> Rect {
    let (a, b) = (lane.point(from, low), lane.point(to, high));
    (Point::new(a.x_nm.min(b.x_nm), a.y_nm.min(b.y_nm)), Point::new(a.x_nm.max(b.x_nm), a.y_nm.max(b.y_nm)))
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    a.0.x_nm < b.1.x_nm && b.0.x_nm < a.1.x_nm && a.0.y_nm < b.1.y_nm && b.0.y_nm < a.1.y_nm
}

struct Choice {
    sites: (Point, Point),
    lane: Option<PlannedLane>,
    cost: i64,
    /// The lane's copper at half the spacing two lanes keep.
    narrow: Vec<Rect>,
    /// The lane's copper at the spacing a foreign via keeps from it.
    wide: Vec<Rect>,
}

struct Unit {
    plan: FieldPairPlan,
    choices: Vec<Choice>,
    /// At a component with a lattice: the lattice's sites (one choice) or,
    /// for a pair it left on the surface, this plan's own choices.
    fixed: bool,
}

/// The most choices kept for one pair, cheapest first.
const CHOICES: usize = 32;
/// The most assignments tried for one component.
const NODES: usize = 2_000_000;
/// A choice without a lane, for a pair that needs one, costs more than any lane.
const NO_LANE_COST: i64 = 1_000_000_000_000;

fn conflict(a: &Choice, b: &Choice, via_half: i64) -> bool {
    let sites = |choice: &Choice| [choice.sites.0, choice.sites.1];
    if sites(a).iter().any(|site| sites(b).contains(site)) {
        return true;
    }
    let square = |site: Point| {
        (Point::new(site.x_nm - via_half, site.y_nm - via_half), Point::new(site.x_nm + via_half, site.y_nm + via_half))
    };
    let crosses = |lane: &Choice, other: &Choice| {
        sites(other).iter().any(|site| lane.wide.iter().any(|area| overlap(area, &square(*site))))
    };
    if crosses(a, b) || crosses(b, a) {
        return true;
    }
    match (&a.lane, &b.lane) {
        (Some(first), Some(second)) if first.layer == second.layer => {
            a.narrow.iter().any(|area| b.narrow.iter().any(|other| overlap(area, other)))
        }
        _ => false,
    }
}

/// The exact assignment of one component's units: most units given a choice,
/// then least total cost, within `NODES` tried assignments.
fn assign(units: &[&Unit], via_half: i64) -> Vec<Option<usize>> {
    let offsets: Vec<usize> = units
        .iter()
        .scan(0usize, |total, unit| {
            let offset = *total;
            *total += unit.choices.len();
            Some(offset)
        })
        .collect();
    let total: usize = units.iter().map(|unit| unit.choices.len()).sum();
    let mut conflicts: Vec<Vec<usize>> = vec![Vec::new(); total];
    for (i, first) in units.iter().enumerate() {
        for (j, second) in units.iter().enumerate().skip(i + 1) {
            for (a, choice) in first.choices.iter().enumerate() {
                for (b, other) in second.choices.iter().enumerate() {
                    if conflict(choice, other, via_half) {
                        conflicts[offsets[i] + a].push(offsets[j] + b);
                        conflicts[offsets[j] + b].push(offsets[i] + a);
                    }
                }
            }
        }
    }
    // The cheapest choice of each unit bounds what the unplaced ones can add.
    let cheapest: Vec<i64> =
        units.iter().map(|unit| unit.choices.iter().map(|choice| choice.cost).min().unwrap_or(0)).collect();
    struct Search<'a> {
        units: &'a [&'a Unit],
        offsets: &'a [usize],
        conflicts: &'a [Vec<usize>],
        cheapest: &'a [i64],
        blocked: Vec<u32>,
        placed: Vec<bool>,
        chosen: Vec<Option<usize>>,
        best: Vec<Option<usize>>,
        best_key: (usize, i64),
        nodes: usize,
    }
    impl Search<'_> {
        fn open(&self, unit: usize) -> usize {
            (0..self.units[unit].choices.len()).filter(|choice| self.blocked[self.offsets[unit] + choice] == 0).count()
        }

        fn run(&mut self, left: usize, skipped: usize, cost: i64, least: i64) {
            if (skipped, cost + least) >= self.best_key || self.nodes >= NODES {
                return;
            }
            self.nodes += 1;
            if left == 0 {
                self.best_key = (skipped, cost);
                self.best = self.chosen.clone();
                return;
            }
            // The unit with the fewest choices still open comes next.
            let Some(unit) =
                (0..self.units.len()).filter(|unit| !self.placed[*unit]).min_by_key(|unit| self.open(*unit))
            else {
                return;
            };
            let least = least - self.cheapest[unit];
            self.placed[unit] = true;
            for choice in 0..self.units[unit].choices.len() {
                let id = self.offsets[unit] + choice;
                if self.blocked[id] != 0 {
                    continue;
                }
                for other in &self.conflicts[id] {
                    self.blocked[*other] += 1;
                }
                self.chosen[unit] = Some(choice);
                self.run(left - 1, skipped, cost + self.units[unit].choices[choice].cost, least);
                for other in &self.conflicts[id] {
                    self.blocked[*other] -= 1;
                }
            }
            self.chosen[unit] = None;
            self.run(left - 1, skipped + 1, cost, least);
            self.placed[unit] = false;
        }
    }
    let mut search = Search {
        units,
        offsets: &offsets,
        conflicts: &conflicts,
        cheapest: &cheapest,
        blocked: vec![0; total],
        placed: vec![false; units.len()],
        chosen: vec![None; units.len()],
        best: vec![None; units.len()],
        best_key: (usize::MAX, i64::MAX),
        nodes: 0,
    };
    search.run(units.len(), 0, 0, cheapest.iter().sum());
    search.best
}

/// The pair via sites a via lattice chose (escape plan E14c): the packages it
/// planned, each sited ball's site and partner ball, every site it holds and
/// the balls it leaves on the surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LatticePairs {
    pub components: Vec<String>,
    pub sites: IndexMap<PadReference, (Point, PadReference)>,
    pub held: IndexSet<Point>,
    pub surface: IndexSet<PadReference>,
    /// Per ball of a pair with a planned path: the path, that ball's member first.
    pub paths: IndexMap<PadReference, PairPath>,
}

impl LatticePairs {
    pub(crate) fn new(packages: &[crate::via_lattice::PackageLattice]) -> Self {
        LatticePairs {
            components: packages.iter().map(|package| package.component.clone()).collect(),
            sites: packages
                .iter()
                .flat_map(|package| &package.pair_sites)
                .map(|site| (site.pad.clone(), (site.position, site.partner.clone())))
                .collect(),
            held: packages
                .iter()
                .flat_map(|package| {
                    package
                        .sites
                        .iter()
                        .map(|site| site.position)
                        .chain(package.pair_sites.iter().map(|site| site.position))
                })
                .collect(),
            surface: packages
                .iter()
                .flat_map(|package| &package.coverage)
                .filter(|ball| ball.status == crate::via_lattice::BallSiteStatus::SurfacePolicy)
                .map(|ball| ball.pad.clone())
                .collect(),
            paths: IndexMap::new(),
        }
    }

    /// The same with the planned pair paths of `channels` (E15).
    pub(crate) fn with_paths(mut self, channels: &ChannelPlan) -> Self {
        for (first, second, path) in channels.pair_paths() {
            self.paths.insert(first.clone(), path.clone());
            self.paths.insert(second.clone(), path.swapped());
        }
        self
    }

    /// The lattice's sites of the pair on lands `a` and `b`, in that order.
    fn sites(&self, a: &PadReference, b: &PadReference) -> Option<(Point, Point)> {
        let (first, partner) = self.sites.get(a)?;
        let (second, back) = self.sites.get(b)?;
        (partner == b && back == a).then_some((*first, *second))
    }

    fn hash_into(&self, hasher: &mut DefaultHasher) {
        self.components.hash(hasher);
        for (pad, (site, partner)) in &self.sites {
            pad.hash(hasher);
            site.hash(hasher);
            partner.hash(hasher);
        }
        for site in &self.held {
            site.hash(hasher);
        }
        for pad in &self.surface {
            pad.hash(hasher);
        }
        for (pad, path) in &self.paths {
            pad.hash(hasher);
            path.hash(hasher);
        }
    }
}

thread_local! {
    static LATTICE_PAIRS: RefCell<Option<Rc<LatticePairs>>> = const { RefCell::new(None) };
}

/// While it lives, the pair plan of every package in `pairs.components`
/// takes its sites from the lattice; when dropped, what was in use before
/// is restored. `None` means no lattice: every package is planned here.
pub(crate) struct LatticePairsInUse {
    previous: Option<Rc<LatticePairs>>,
}

impl Drop for LatticePairsInUse {
    fn drop(&mut self) {
        let previous = self.previous.take();
        LATTICE_PAIRS.with(|cell| *cell.borrow_mut() = previous);
    }
}

pub(crate) fn use_lattice_pairs(pairs: Option<LatticePairs>) -> LatticePairsInUse {
    let previous = LATTICE_PAIRS.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), pairs.map(Rc::new)));
    LatticePairsInUse { previous }
}

/// The planned path of the pair of ball `pad`, that ball's member first, in
/// the via lattice in use (E15).
pub(crate) fn planned_member_path(pad: &PadReference) -> Option<PairPath> {
    lattice_pairs().and_then(|pairs| pairs.paths.get(pad).cloned())
}

fn lattice_pairs() -> Option<Rc<LatticePairs>> {
    LATTICE_PAIRS.with(|cell| cell.borrow().clone())
}

/// A pair at a component the lattice planned and sited: its lattice sites as
/// the one choice.
fn lattice_unit(plan: FieldPairPlan, sites: (Point, Point)) -> Unit {
    Unit {
        plan,
        choices: vec![Choice { sites, lane: None, cost: 0, narrow: Vec::new(), wide: Vec::new() }],
        fixed: true,
    }
}

fn units(board: &PhysicalBoard, lattice: Option<&LatticePairs>) -> Result<Vec<Unit>> {
    let nets: IndexMap<&str, _> = board.nets.iter().map(|net| (net.name.as_str(), net)).collect();
    let poses: IndexMap<&str, &copper_pcb::board::Placement> =
        board.placements.iter().map(|pose| (pose.reference.as_str(), pose)).collect();
    let position = |pad: &PadReference| -> Option<Point> {
        let pose = poses.get(pad.component.as_str())?;
        let land = board.footprints.get(&pose.footprint)?.pads.iter().find(|land| land.number == pad.pad)?;
        Some(copper_pcb::transform::transformed_local_point(pose, land.position))
    };
    let mut units = Vec::new();
    for rule in &board.net_routing_rules {
        let Some(partner) = rule.differential_partner.as_deref() else { continue };
        if rule.net.as_str() >= partner || rule.max_vias == Some(0) {
            continue;
        }
        let (Some(first), Some(second)) = (nets.get(rule.net.as_str()), nets.get(partner)) else { continue };
        let second_rule = board.net_routing_rules.iter().find(|other| other.net == partner);
        let theirs = second_rule.map(|other| routing_layers(board, &other.net, Some(other)));
        let clearance = second_rule.map_or(board.rules.minimum_clearance_nm, |other| clearance_of(board, rule, other));
        let width = width_of(board, rule);
        // Where a coupled pair fits between two vias of the grid it needs no lane of its own.
        let coupled = 2 * rule.breakout_width_nm.unwrap_or(width)
            + rule.breakout_gap_nm.or(rule.pair_gap_nm).unwrap_or(clearance)
            + 2 * clearance;
        for a in &first.pads {
            for b in second.pads.iter().filter(|b| b.component == a.component) {
                let (Some(pa), Some(pb)) = (position(a), position(b)) else { continue };
                let mounted = if poses[a.component.as_str()].side == copper_physical::BoardSide::Front {
                    CopperLayer::Front
                } else {
                    CopperLayer::Back
                };
                if let Some(lattice) = lattice.filter(|lattice| lattice.components.contains(&a.component)) {
                    if let Some(sites) = lattice.sites(a, b) {
                        let plan = FieldPairPlan {
                            net: rule.net.clone(),
                            component: a.component.clone(),
                            mounted,
                            lands: (pa, pb),
                            sites: (pa, pb),
                            lane: None,
                            fixed: true,
                            path: lattice.paths.get(a).filter(|path| path.first.first() == Some(&sites.0)).cloned(),
                        };
                        units.push(lattice_unit(plan, sites));
                        continue;
                    }
                    // A pair the lattice left pending has no plan; one it left
                    // on the surface keeps this plan's choices, off its sites.
                    if !(lattice.surface.contains(a) && lattice.surface.contains(b)) {
                        continue;
                    }
                }
                let sites = field_site_choices(board, (pa, pb), &a.component, &b.component, None)?;
                if sites.is_empty() {
                    continue;
                }
                let inner: Vec<CopperLayer> = routing_layers(board, &rule.net, Some(rule))
                    .into_iter()
                    .filter(|layer| *layer != mounted && theirs.as_ref().is_none_or(|theirs| theirs.contains(layer)))
                    .collect();
                let mut choices = Vec::new();
                let mut bare = Vec::new();
                for (rank, (sa, sb)) in sites.into_iter().enumerate() {
                    let field = field_lanes(board, (sa, sb), &a.component)?;
                    // Between two vias the pair's copper has what their keep-outs leave: the pad
                    // with the clearance or the drill with the hole clearance, whichever is larger.
                    let fits =
                        crate::escape_plan::via_channel_nm(board, 2 * field.half, clearance) >= coupled - 2 * clearance;
                    let bare_choice = |cost: i64| Choice {
                        sites: (sa, sb),
                        lane: None,
                        cost: cost + rank as i64,
                        narrow: Vec::new(),
                        wide: Vec::new(),
                    };
                    if fits || inner.is_empty() {
                        choices.push(bare_choice(0));
                        continue;
                    }
                    bare.push(bare_choice(NO_LANE_COST));
                    for (level, layer) in inner.iter().enumerate() {
                        for lane in &field.lanes {
                            let start = lane.along(sa).max(lane.along(sb));
                            if start + field.half > lane.edge {
                                continue;
                            }
                            let planned = PlannedLane {
                                layer: *layer,
                                lane: lane.clone(),
                                half: field.half,
                                reach: width.div_euclid(2) + clearance,
                            };
                            let rects = |reach: i64| -> Vec<Rect> {
                                planned.areas((sa, sb), reach, true).into_iter().map(|area| rect(lane, area)).collect()
                            };
                            let length = 2 * lane.edge - lane.along(sa) - lane.along(sb);
                            choices.push(Choice {
                                sites: (sa, sb),
                                cost: level as i64 * 16_000_000_000
                                    + lane.order as i64 * 4_000_000_000
                                    + length
                                    + rank as i64 * 1_000,
                                narrow: rects((width + clearance + 1).div_euclid(2)),
                                wide: rects(width.div_euclid(2) + clearance),
                                lane: Some(planned),
                            });
                        }
                    }
                }
                if choices.is_empty() {
                    choices = bare;
                }
                // The cheapest of each layer are kept, so that a crowded first
                // layer leaves a pair its choices on the next.
                choices.sort_by_key(|choice| choice.cost);
                let quota = CHOICES.div_ceil(inner.len().max(1));
                let mut kept: IndexMap<Option<CopperLayer>, usize> = IndexMap::new();
                choices.retain(|choice| {
                    let count = kept.entry(choice.lane.as_ref().map(|lane| lane.layer)).or_insert(0);
                    *count += 1;
                    *count <= quota
                });
                units.push(Unit {
                    plan: FieldPairPlan {
                        net: rule.net.clone(),
                        component: a.component.clone(),
                        mounted,
                        lands: (pa, pb),
                        sites: (pa, pb),
                        lane: None,
                        fixed: false,
                        path: None,
                    },
                    choices,
                    fixed: false,
                });
            }
        }
    }
    Ok(units)
}

fn planned(board: &PhysicalBoard, lattice: Option<&LatticePairs>) -> Result<Vec<FieldPairPlan>> {
    let units = units(board, lattice)?;
    // A lane's held area reaches the clearance beyond its copper; a foreign via
    // keeps its whole keep-out (pad or drill rule) from that copper.
    let clearance = board.rules.minimum_clearance_nm;
    let via_half = crate::escape_plan::through_via_keepout_nm(board, clearance) - clearance;
    let mut components: Vec<&str> = Vec::new();
    for unit in &units {
        if !components.contains(&unit.plan.component.as_str()) {
            components.push(&unit.plan.component);
        }
    }
    let mut plans: Vec<(usize, FieldPairPlan)> = Vec::new();
    for component in components {
        let members: Vec<usize> = (0..units.len()).filter(|unit| units[*unit].plan.component == component).collect();
        let group: Vec<&Unit> = members.iter().map(|unit| &units[*unit]).collect();
        // At a component with a lattice, a pair it left on the surface
        // chooses among the sites the lattice does not hold and the choices
        // that keep clear of the lattice's pair sites, which stay fixed.
        let filtered: Vec<Unit>;
        let group: Vec<&Unit> = match lattice.filter(|lattice| lattice.components.iter().any(|name| name == component))
        {
            Some(lattice) => {
                let fixed: Vec<&Choice> =
                    group.iter().filter(|unit| unit.fixed).flat_map(|unit| &unit.choices).collect();
                filtered = group
                    .iter()
                    .map(|unit| Unit {
                        plan: unit.plan.clone(),
                        fixed: unit.fixed,
                        choices: unit
                            .choices
                            .iter()
                            .filter(|choice| {
                                unit.fixed
                                    || (!lattice.held.contains(&choice.sites.0)
                                        && !lattice.held.contains(&choice.sites.1)
                                        && fixed.iter().all(|other| !conflict(choice, other, via_half)))
                            })
                            .map(|choice| Choice {
                                sites: choice.sites,
                                lane: choice.lane.clone(),
                                cost: choice.cost,
                                narrow: choice.narrow.clone(),
                                wide: choice.wide.clone(),
                            })
                            .collect(),
                    })
                    .collect();
                filtered.iter().collect()
            }
            None => group,
        };
        for (index, choice) in assign(&group, via_half).into_iter().enumerate() {
            let Some(choice) = choice else { continue };
            let choice = &group[index].choices[choice];
            let mut plan = group[index].plan.clone();
            plan.sites = choice.sites;
            plan.lane = choice.lane.clone();
            plans.push((members[index], plan));
        }
    }
    plans.sort_by_key(|(unit, _)| *unit);
    Ok(plans.into_iter().map(|(_, plan)| plan).collect())
}

type Cached = Option<(u64, Rc<Vec<FieldPairPlan>>)>;

thread_local! {
    static PLANS: RefCell<Cached> = const { RefCell::new(None) };
}

/// The planned field escapes of `board`'s pairs, in rule order. The plan
/// reads placements, footprints, nets and rules only, never routed copper,
/// so every stage of one run sees the same one; at a package with a via
/// lattice in use it reads the lattice's sites (`use_lattice_pairs`).
pub(crate) fn field_pair_plans(board: &PhysicalBoard) -> Result<Rc<Vec<FieldPairPlan>>> {
    let lattice = lattice_pairs();
    let mut hasher = DefaultHasher::new();
    if let Some(lattice) = &lattice {
        lattice.hash_into(&mut hasher);
    }
    board.placements.hash(&mut hasher);
    format!("{:?}", board.net_routing_rules).hash(&mut hasher);
    format!("{:?}", board.rules).hash(&mut hasher);
    board.stackup.copper_layers.hash(&mut hasher);
    for net in &board.nets {
        net.name.hash(&mut hasher);
        net.pads.hash(&mut hasher);
    }
    let key = hasher.finish();
    if let Some(plans) =
        PLANS.with(|cell| cell.borrow().as_ref().filter(|(cached, _)| *cached == key).map(|(_, plans)| plans.clone()))
    {
        return Ok(plans);
    }
    let plans = Rc::new(planned(board, lattice.as_deref())?);
    PLANS.with(|cell| *cell.borrow_mut() = Some((key, plans.clone())));
    Ok(plans)
}

/// What `plan_for` gives: the sites and the lane in the order of the lands,
/// whether the sites are a via lattice's, and the planned path (E15).
type PlanFor = ((Point, Point), Option<PlannedLane>, bool, Option<PairPath>);

/// The planned via sites, lane and path of the pair whose lands at
/// `component` are `lands`, in the order of `lands`, and whether the sites
/// are a via lattice's (`FieldPairPlan::fixed`).
pub(crate) fn plan_for(board: &PhysicalBoard, component: &str, lands: (Point, Point)) -> Result<Option<PlanFor>> {
    for plan in field_pair_plans(board)?.iter().filter(|plan| plan.component == component) {
        if plan.lands == lands {
            return Ok(Some((plan.sites, plan.lane.clone(), plan.fixed, plan.path.clone())));
        }
        if plan.lands == (lands.1, lands.0) {
            return Ok(Some((
                (plan.sites.1, plan.sites.0),
                plan.lane.as_ref().map(PlannedLane::swapped),
                plan.fixed,
                plan.path.as_ref().map(PairPath::swapped),
            )));
        }
    }
    Ok(None)
}
