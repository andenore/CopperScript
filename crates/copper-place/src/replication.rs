//! Channel replication (placement structure plan, step S6): the channels of a
//! replica set (`crate::repeats`) are placed as units, all with one arrangement,
//! before ordinary legalization.
//!
//! Per seed, after rigid clusters and before legalization:
//!
//! 1. A replica set of at least [`MIN_REPLICAS`] eligible channels gets an
//!    anchor slot: the slot that is fixed in most channels, else the member
//!    with the largest courtyard. A channel whose anchor member is fixed is
//!    *anchored*; a channel with no fixed member is *free*.
//! 2. One prototype arrangement is built per [`Variant`] (growth direction
//!    from the anchor times stacked or side-by-side aspect): members are added
//!    in hop order from the anchor, each at the grid pose in the anchor's frame
//!    that is legal at the build channel and clear of the copies at every pitch
//!    of the set, legal at the most other anchored channels, with the least
//!    escape deficit, then the shortest internal wiring, aspect, box area and
//!    hub pads farthest along the growth direction.
//! 3. Each variant is applied to every eligible channel through the slot
//!    correspondence: anchored channels at their fixed anchor pose (a rotated
//!    anchor turns the arrangement with it), free channels at the grid point
//!    nearest their analytical-seed centroid where every member is legal.
//!    Application is transactional per channel: a member that is illegal, a
//!    rotation the member does not allow, or a fixed non-anchor member that
//!    the arrangement would move sends that channel back to ordinary
//!    per-component legalization (a fallback). The variant with the fewest
//!    fallbacks, then the least escape deficit of the copies, then the
//!    shortest half-perimeter wirelength, is kept. A set whose anchored
//!    channels mostly cannot take a right-angle copy (a ring) is left alone.
//! 4. Applied members are locked for the rest of the seed exactly like
//!    rigid-cluster members (phase `fixed_references`), so legalization places
//!    everything else around them and refinement, escape spacing, row snapping
//!    and decoupling access cannot shred a channel. The planner reruns a seed
//!    without replication when the replicated one fails or has an escape
//!    deficit on a copied member, and keeps the better of the two.
//!
//! The exact rule is in `docs/placement-internals.md`, "Channel replication".

use std::cell::Cell;
use std::collections::VecDeque;

use indexmap::{IndexMap, IndexSet};

use copper_pcb::Result;
use copper_pcb::board::Placement;
use copper_pcb::transform::transformed_local_point;
use copper_physical::Point;
use copper_units::Decimal;

use crate::escape::EscapeSpacingModel;
use crate::legalize::candidate_positions;
use crate::metrics::hpwl;
use crate::options::PlannerOptions;
use crate::scene::{Poses, Scene, point_bounds};

/// The fewest eligible channels a replica set needs to be replicated.
pub const MIN_REPLICAS: usize = crate::repeats::MIN_REPEAT;

/// Candidate poses examined per member while building one prototype: the
/// poses are visited best internal wiring first, so the budget only cuts the
/// search for a pose that also fits the other anchors.
pub const PROTOTYPE_PROBES: usize = 1500;

/// Upper bound of the prototype's search radius around the anchor.
const MAX_RADIUS_NM: i64 = 40_000_000;

/// Growth directions in the anchor's local frame: +x, +y, -x, -y.
const DIRECTIONS: [(i64, i64); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

/// How a prototype is shaped across its growth direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aspect {
    /// Narrow across the growth direction: a column away from the anchor.
    Stacked,
    /// Short along the growth direction: members beside one another.
    SideBySide,
}

/// One prototype variant: a growth direction (index into +x, +y, -x, -y of
/// the anchor's frame) and an aspect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Variant {
    pub direction: usize,
    pub aspect: Aspect,
}

impl Variant {
    /// `+y stacked`, `-x side-by-side`, ...
    pub fn name(&self) -> String {
        let direction = ["+x", "+y", "-x", "-y"][self.direction];
        let aspect = match self.aspect {
            Aspect::Stacked => "stacked",
            Aspect::SideBySide => "side-by-side",
        };
        format!("{direction} {aspect}")
    }
}

/// The variants tried for every replica set, in tie-break order.
pub fn variants() -> Vec<Variant> {
    let mut result = Vec::new();
    for aspect in [Aspect::Stacked, Aspect::SideBySide] {
        for direction in 0..DIRECTIONS.len() {
            result.push(Variant { direction, aspect });
        }
    }
    result
}

/// One channel arrangement: per slot, the member origin in the anchor's local
/// frame and the member rotation relative to the anchor's.
#[derive(Clone, Debug, PartialEq)]
pub struct Prototype {
    pub variant: Variant,
    pub slots: Vec<(Point, Decimal)>,
}

/// What replication did with one replica set in one seed.
#[derive(Clone, Debug, PartialEq)]
pub struct SetReplication {
    /// Index into `RepeatStructure::replica_sets`.
    pub replica_set: usize,
    /// First member of the channel the prototype was built at.
    pub prototype: Option<String>,
    /// The chosen variant, when one could be built.
    pub variant: Option<String>,
    /// Eligible channels with a fixed anchor member.
    pub anchored: i64,
    /// Channels placed as copies of the prototype.
    pub applied: i64,
    /// Channels left to ordinary per-component legalization: not eligible,
    /// blocked, or with a fixed member the arrangement would move.
    pub fallen_back: i64,
}

/// Replication of one seed, reported with the candidate's structure metrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReplicationReport {
    pub sets: Vec<SetReplication>,
    /// Set when the seed's replicated result was discarded for the
    /// unreplicated one: why.
    pub unreplicated: Option<String>,
}

impl ReplicationReport {
    pub fn applied(&self) -> i64 {
        self.sets.iter().map(|s| s.applied).sum()
    }

    pub fn fallen_back(&self) -> i64 {
        self.sets.iter().map(|s| s.fallen_back).sum()
    }
}

/// The seed state after replication.
pub(crate) struct Replicated {
    pub targets: Poses,
    pub original: Poses,
    pub phase: PlannerOptions,
    /// Members placed by replication, now locked.
    pub members: IndexSet<String>,
    pub report: ReplicationReport,
}

thread_local! {
    static REPLICATION: Cell<bool> = const { Cell::new(true) };
}

/// Whether channel replication runs on this thread: always true outside
/// [`without_channel_replication`].
pub(crate) fn channel_replication_enabled() -> bool {
    REPLICATION.with(Cell::get)
}

/// Run `f` with channel replication off, which is the planner as it was
/// before plan step S6: the test hook, and what
/// [`PlacementAblation::replication`](crate::options::PlacementAblation) sets.
#[doc(hidden)]
pub fn without_channel_replication<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            REPLICATION.with(|enabled| enabled.set(self.0));
        }
    }
    let _restore = Restore(REPLICATION.with(|enabled| enabled.replace(false)));
    f()
}

fn angle(value: i64) -> Decimal {
    Decimal::from_i64(value)
}

fn compose(anchor: &Decimal, relative: &Decimal) -> Decimal {
    copper_pcb::board::positive_rem(&anchor.add(relative).expect("finite rotation")).expect("finite rotation")
}

/// A member pose from its anchor's pose and its prototype slot.
fn slot_pose(template: &Placement, anchor: &Placement, offset: Point, relative: &Decimal) -> Placement {
    Placement {
        position: transformed_local_point(anchor, offset),
        rotation_degrees: compose(&anchor.rotation_degrees, relative),
        side: anchor.side,
        ..template.clone()
    }
}

/// One eligible replica set.
struct SetPlan {
    set: usize,
    /// Eligible channels: members in slot order.
    channels: Vec<Vec<String>>,
    anchor_slot: usize,
    /// Per eligible channel: the anchor member is fixed.
    anchored: Vec<bool>,
    /// Channels of the set that are not eligible.
    ineligible: usize,
}

/// The nets of one channel as slots: internal nets (two or more pads of the
/// channel, no pad of another channel of the set) and the hub pads (pads on
/// nets that leave the channel to parts outside the set).
struct ChannelNets {
    internal: Vec<Vec<(usize, String)>>,
    hub_pads: Vec<(usize, String)>,
    /// Slots in hop order from the anchor over internal nets.
    order: Vec<usize>,
}

fn channel_nets(scene: &Scene, plan: &SetPlan, channel: usize) -> ChannelNets {
    let members = &plan.channels[channel];
    let slot_of: IndexMap<&str, usize> = members.iter().enumerate().map(|(i, r)| (r.as_str(), i)).collect();
    let others: IndexSet<&str> = plan
        .channels
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != channel)
        .flat_map(|(_, list)| list.iter().map(String::as_str))
        .collect();
    let mut internal = Vec::new();
    let mut hub_pads = Vec::new();
    for net in &scene.board.nets {
        let own: Vec<(usize, String)> = net
            .pads
            .iter()
            .filter_map(|pad| slot_of.get(pad.component.as_str()).map(|slot| (*slot, pad.pad.clone())))
            .collect();
        if own.is_empty() {
            continue;
        }
        let shared = net.pads.iter().any(|pad| others.contains(pad.component.as_str()));
        let outside = net.pads.iter().any(|pad| !slot_of.contains_key(pad.component.as_str()));
        if own.len() >= 2 && !shared {
            internal.push(own);
        } else if !shared && outside {
            hub_pads.extend(own);
        }
    }
    let mut order = vec![plan.anchor_slot];
    let mut queue = VecDeque::from([plan.anchor_slot]);
    while let Some(slot) = queue.pop_front() {
        for net in &internal {
            if !net.iter().any(|(s, _)| *s == slot) {
                continue;
            }
            let mut reached: Vec<usize> = net.iter().map(|(s, _)| *s).filter(|s| !order.contains(s)).collect();
            reached.sort_unstable();
            reached.dedup();
            for next in reached {
                order.push(next);
                queue.push_back(next);
            }
        }
    }
    for slot in 0..members.len() {
        if !order.contains(&slot) {
            order.push(slot);
        }
    }
    ChannelNets { internal, hub_pads, order }
}

/// Components that replication never places: rigid-cluster (and hard-macro)
/// members, members with a named region, targets of relative rules and
/// decoupling capacitors, whose poses belong to other passes.
fn excluded(scene: &Scene) -> IndexSet<String> {
    let board = scene.board;
    let mut result: IndexSet<String> =
        board.rigid_clusters.iter().flat_map(|c| c.members.iter().map(|m| m.reference.clone())).collect();
    result.extend(board.placement_rules.iter().filter(|r| r.region.is_some()).map(|r| r.reference.clone()));
    result.extend(scene.relative.iter().flat_map(|rule| rule.targets.iter().map(|t| t.reference.clone())));
    result.extend(board.decoupling_links.iter().map(|link| link.capacitor.component.clone()));
    result
}

fn courtyard_area(scene: &Scene, pose: &Placement) -> i128 {
    copper_physical::mechanical::signed_area_twice(&scene.rotated_courtyard(pose)).abs()
}

/// A channel's wiring as slots: its internal nets and hub pads with every
/// pad named, except on a two-pad part, whose pads the repeat inference
/// treats as interchangeable (`repeats`).
fn wiring_signature(
    scene: &Scene,
    plan: &SetPlan,
    channel: usize,
) -> (Vec<Vec<(usize, String)>>, Vec<(usize, String)>) {
    let members = &plan.channels[channel];
    let two_pad: Vec<bool> = members
        .iter()
        .map(|member| {
            let footprint =
                scene.board.placements.iter().find(|pose| &pose.reference == member).map(|pose| &pose.footprint);
            footprint
                .and_then(|name| scene.board.footprints.get(name))
                .is_some_and(|footprint| footprint.pads.len() == 2)
        })
        .collect();
    let key = |(slot, pad): &(usize, String)| (*slot, if two_pad[*slot] { String::new() } else { pad.clone() });
    let nets = channel_nets(scene, plan, channel);
    let mut internal: Vec<Vec<(usize, String)>> = nets
        .internal
        .iter()
        .map(|net| {
            let mut pads: Vec<(usize, String)> = net.iter().map(key).collect();
            pads.sort();
            pads
        })
        .collect();
    internal.sort();
    let mut hub_pads: Vec<(usize, String)> = nets.hub_pads.iter().map(key).collect();
    hub_pads.sort();
    (internal, hub_pads)
}

/// The channels (members in slot order) whose wiring between slots is the
/// most common one among `channels` (the earliest on a tie): their indices,
/// ascending. Public for tests: inference rarely produces a mismatch itself.
#[doc(hidden)]
pub fn wiring_consistent_channels(scene: &Scene, channels: &[Vec<String>], anchor_slot: usize) -> Vec<usize> {
    let plan = SetPlan {
        set: 0,
        channels: channels.to_vec(),
        anchor_slot,
        anchored: vec![false; channels.len()],
        ineligible: 0,
    };
    let signatures: Vec<_> = (0..channels.len()).map(|channel| wiring_signature(scene, &plan, channel)).collect();
    let count = |index: usize| signatures.iter().filter(|other| **other == signatures[index]).count();
    let Some(reference) = (0..channels.len()).max_by_key(|index| (count(*index), std::cmp::Reverse(*index))) else {
        return Vec::new();
    };
    (0..channels.len()).filter(|index| signatures[*index] == signatures[reference]).collect()
}

fn same_wiring<'a>(scene: &Scene, kept: Vec<&'a Vec<String>>, anchor_slot: usize) -> Vec<&'a Vec<String>> {
    let channels: Vec<Vec<String>> = kept.iter().map(|members| (*members).clone()).collect();
    let consistent = wiring_consistent_channels(scene, &channels, anchor_slot);
    kept.into_iter().enumerate().filter(|(index, _)| consistent.contains(index)).map(|(_, members)| members).collect()
}

/// The eligible replica sets of the board, or none.
fn set_plans(scene: &Scene, targets: &Poses, fixed: &Poses) -> Vec<SetPlan> {
    let repeats = scene.repeats();
    let excluded = excluded(scene);
    let mut plans = Vec::new();
    for (set, list) in repeats.replica_sets.iter().enumerate() {
        let channels: Vec<&Vec<String>> = list.iter().map(|c| &repeats.channels[*c].members).collect();
        let eligible: Vec<&Vec<String>> = channels
            .iter()
            .copied()
            .filter(|members| {
                members.iter().all(|m| targets.contains_key(m) && !excluded.contains(m))
                    && members.iter().any(|m| !fixed.contains_key(m))
                    && members.iter().all(|m| targets[m].side == targets[&members[0]].side)
            })
            .collect();
        if eligible.len() < MIN_REPLICAS {
            continue;
        }
        let slots = eligible[0].len();
        let mut fixed_count = vec![0usize; slots];
        for members in &eligible {
            for (slot, member) in members.iter().enumerate() {
                if fixed.contains_key(member) {
                    fixed_count[slot] += 1;
                }
            }
        }
        let anchor_slot = if fixed_count.iter().any(|count| *count > 0) {
            (0..slots).max_by_key(|slot| (fixed_count[*slot], std::cmp::Reverse(*slot))).expect("slots")
        } else {
            (0..slots)
                .max_by_key(|slot| (courtyard_area(scene, &targets[&eligible[0][*slot]]), std::cmp::Reverse(*slot)))
                .expect("slots")
        };
        // A channel with a fixed member that is not its anchor stays with
        // ordinary placement only when the anchor is not fixed: an anchored
        // channel's other fixed members are checked against the arrangement.
        let kept: Vec<&Vec<String>> = eligible
            .into_iter()
            .filter(|members| {
                fixed.contains_key(&members[anchor_slot]) || members.iter().all(|m| !fixed.contains_key(m))
            })
            .collect();
        if kept.len() < MIN_REPLICAS {
            continue;
        }
        // The slot correspondence (class, then reference order) is inferred,
        // not proven: keep only the channels whose wiring between slots is
        // the same as most of the set's, so that a copy of the prototype is
        // a copy of the same circuit.
        let kept = same_wiring(scene, kept, anchor_slot);
        if kept.len() < MIN_REPLICAS {
            continue;
        }
        let anchored = kept.iter().map(|members| fixed.contains_key(&members[anchor_slot])).collect();
        // Every channel of the set that is not replicated for structural
        // reasons (a member owned by another pass, a fixed non-anchor member
        // without a fixed anchor) counts as fallen back; fully fixed channels too.
        plans.push(SetPlan {
            set,
            ineligible: channels.len() - kept.len(),
            channels: kept.into_iter().cloned().collect(),
            anchor_slot,
            anchored,
        });
    }
    plans
}

/// The courtyard bounds of `poses`.
fn bounds_of(scene: &Scene, poses: &[&Placement]) -> (i64, i64, i64, i64) {
    let mut result = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    for pose in poses {
        let b = point_bounds(&scene.polygon(pose));
        result = (result.0.min(b.0), result.1.min(b.1), result.2.max(b.2), result.3.max(b.3));
    }
    result
}

/// Poses of `world` whose origin lies within `radius` of `center` (L-infinity).
fn near(world: &Poses, center: Point, radius: i64) -> Poses {
    world
        .iter()
        .filter(|(_, p)| {
            (p.position.x_nm - center.x_nm).abs() <= radius && (p.position.y_nm - center.y_nm).abs() <= radius
        })
        .map(|(r, p)| (r.clone(), p.clone()))
        .collect()
}

struct Site {
    channel: usize,
    anchor: Placement,
}

/// Build one prototype of `variant` at `sites[0]`, fitting copies at the other
/// sites. `None` when some member has no legal pose at the build site.
#[allow(clippy::too_many_arguments)]
fn build_prototype(
    scene: &Scene,
    plan: &SetPlan,
    nets: &ChannelNets,
    sites: &[Site],
    placed: &Poses,
    targets: &Poses,
    variant: Variant,
    options: &PlannerOptions,
    spacing: &EscapeSpacingModel,
) -> Result<Option<Prototype>> {
    let build = &sites[0];
    let members = &plan.channels[build.channel];
    let step = options.grid_step_nm;
    let half_extent = |reference: &str| {
        let (w, h) = scene.half_extents(&targets[reference]);
        w.max(h)
    };
    let radius_raw: i64 = members.iter().map(|m| 2 * half_extent(m)).sum::<i64>();
    let radius = (radius_raw.min(MAX_RADIUS_NM) + step - 1).div_euclid(step) * step;
    let reach = 2 * radius + step;
    // Board-frame direction of the variant's local growth axis at the build site.
    let (lx, ly) = DIRECTIONS[variant.direction];
    let tip = transformed_local_point(&build.anchor, Point::new(lx * 1_000_000, ly * 1_000_000));
    let (bx, by) = (tip.x_nm - build.anchor.position.x_nm, tip.y_nm - build.anchor.position.y_nm);
    let along_x = bx.abs() >= by.abs();
    let sign = if along_x { bx.signum() } else { by.signum() };
    // Obstacles near each site and the neighbouring sites whose copies interact.
    let mut local: Vec<Poses> = sites
        .iter()
        .map(|site| {
            let mut obstacles = near(placed, site.anchor.position, reach);
            // A site's own fixed members are no obstacles to the candidates
            // for their slots (a member is never checked against itself):
            // `try_channel` keeps a fixed member where it is and lets the
            // channel fall back when the arrangement would move it.
            for member in &plan.channels[site.channel] {
                obstacles.shift_remove(member);
            }
            // A free build site's provisional anchor is not held yet.
            obstacles.insert(site.anchor.reference.clone(), site.anchor.clone());
            obstacles
        })
        .collect();
    let neighbours: Vec<Vec<usize>> = sites
        .iter()
        .map(|site| {
            (0..sites.len())
                .filter(|other| {
                    let a = sites[*other].anchor.position;
                    (a.x_nm - site.anchor.position.x_nm).abs() <= 2 * reach
                        && (a.y_nm - site.anchor.position.y_nm).abs() <= 2 * reach
                })
                .collect()
        })
        .collect();
    // Virtual neighbours: every pose of one copy site's anchor relative to
    // another's within reach, carried to the build site. The prototype must
    // keep clear of, and leave escape room to, the copies at every pitch the
    // set has, wherever the build channel itself sits. Their members take the
    // references of another channel (same classes, distinct names).
    let other = (0..plan.channels.len()).find(|c| *c != build.channel).expect("several channels");
    let mut virtuals: Vec<Placement> = Vec::new();
    for a in sites {
        for b in sites {
            let (pa, pb) = (a.anchor.position, b.anchor.position);
            if std::ptr::eq(a, b)
                || a.anchor.side != b.anchor.side
                || (pa.x_nm - pb.x_nm).abs() > reach
                || (pa.y_nm - pb.y_nm).abs() > reach
            {
                continue;
            }
            let offset = local_point(&a.anchor, pb);
            let relative = compose(&b.anchor.rotation_degrees, &a.anchor.rotation_degrees.neg().expect("finite"));
            let anchor = Placement {
                position: transformed_local_point(&build.anchor, offset),
                rotation_degrees: compose(&build.anchor.rotation_degrees, &relative),
                ..targets[&plan.channels[other][plan.anchor_slot]].clone()
            };
            let anchor = Placement { side: build.anchor.side, ..anchor };
            if !virtuals.contains(&anchor) {
                virtuals.push(anchor);
            }
        }
    }
    let virtual_pose = |anchor: &Placement, slot: usize, offset: Point, relative: &Decimal| {
        slot_pose(&targets[&plan.channels[other][slot]], anchor, offset, relative)
    };
    // The members already built at every virtual neighbour (their anchors first).
    let mut virtual_world: Vec<Placement> = virtuals.clone();
    // Fixed geometry near the build site, for the escape deficit.
    let mut held = near(placed, build.anchor.position, reach);
    for member in members {
        held.shift_remove(member);
    }
    let mut broken = vec![false; sites.len()];
    let mut slots: Vec<Option<(Point, Decimal)>> = vec![None; members.len()];
    slots[plan.anchor_slot] = Some((Point::new(0, 0), angle(0)));
    // Poses of the build channel so far, for wiring and shape.
    let mut built: IndexMap<usize, Placement> = IndexMap::new();
    built.insert(plan.anchor_slot, build.anchor.clone());
    let pose_at = |site: &Site, slot: usize, offset: Point, relative: &Decimal| {
        let reference = &plan.channels[site.channel][slot];
        slot_pose(&targets[reference], &site.anchor, offset, relative)
    };
    for &slot in nets.order.iter().filter(|s| **s != plan.anchor_slot) {
        let template = &targets[&members[slot]];
        let mut candidates: Vec<((i64, i64, i128, i64, i64, i64, i64, i64), Point, Decimal)> = Vec::new();
        for relative in [0, 90, 180, 270] {
            let relative = angle(relative);
            let mut y = -radius;
            while y <= radius {
                let mut x = -radius;
                while x <= radius {
                    if x * lx + y * ly >= 0 {
                        let offset = Point::new(x, y);
                        let pose = slot_pose(template, &build.anchor, offset, &relative);
                        // Internal wiring with the members built so far.
                        let mut wiring = 0;
                        for net in &nets.internal {
                            if !net.iter().any(|(s, _)| *s == slot) {
                                continue;
                            }
                            let mut xs = Vec::new();
                            let mut ys = Vec::new();
                            for (s, pad) in net {
                                let point = if *s == slot {
                                    Some(scene.pad_position(&pose, pad)?)
                                } else {
                                    match built.get(s) {
                                        Some(other) => Some(scene.pad_position(other, pad)?),
                                        None => None,
                                    }
                                };
                                if let Some(point) = point {
                                    xs.push(point.x_nm);
                                    ys.push(point.y_nm);
                                }
                            }
                            if xs.len() >= 2 {
                                wiring += xs.iter().max().unwrap() - xs.iter().min().unwrap()
                                    + ys.iter().max().unwrap()
                                    - ys.iter().min().unwrap();
                            }
                        }
                        let mut poses: Vec<&Placement> = built.values().collect();
                        poses.push(&pose);
                        let (x0, y0, x1, y1) = bounds_of(scene, &poses);
                        let (along, across) = if along_x { (x1 - x0, y1 - y0) } else { (y1 - y0, x1 - x0) };
                        let aspect = match variant.aspect {
                            Aspect::Stacked => across,
                            Aspect::SideBySide => along,
                        };
                        let area = i128::from(x1 - x0) * i128::from(y1 - y0);
                        let mut outward = 0;
                        for (_, pad) in nets.hub_pads.iter().filter(|(s, _)| *s == slot) {
                            let point = scene.pad_position(&pose, pad)?;
                            outward += sign
                                * if along_x {
                                    point.x_nm - build.anchor.position.x_nm
                                } else {
                                    point.y_nm - build.anchor.position.y_nm
                                };
                        }
                        let lateral = if lx != 0 { y.abs() } else { x.abs() };
                        candidates.push((
                            (wiring, aspect, area, -outward, lateral, y, x, relative.to_i64().unwrap_or(0)),
                            offset,
                            relative.clone(),
                        ));
                    }
                    x += step;
                }
                y += step;
            }
        }
        candidates.sort_by_key(|c| c.0);
        // Best so far: (candidate index, illegal sites, escape deficit, legality per site).
        let mut best: Option<(usize, usize, i64, Vec<bool>)> = None;
        for (index, (_, offset, relative)) in candidates.iter().enumerate().take(PROTOTYPE_PROBES) {
            let at_build = pose_at(build, slot, *offset, relative);
            if !scene.legal(&at_build, &local[0])? {
                continue;
            }
            // Clear of the virtual neighbours' members, and their copies of
            // this member clear of the build channel.
            let copies_virtual: Vec<Placement> =
                virtuals.iter().map(|v| virtual_pose(v, slot, *offset, relative)).collect();
            let mut clear = true;
            for other_pose in &virtual_world {
                if !courtyards_clear(scene, &at_build, other_pose, options)? {
                    clear = false;
                    break;
                }
            }
            if clear {
                'copies: for copy in &copies_virtual {
                    for own in built.values().chain(std::iter::once(&at_build)) {
                        if !courtyards_clear(scene, copy, own, options)? {
                            clear = false;
                            break 'copies;
                        }
                    }
                }
            }
            if !clear {
                continue;
            }
            // Escape deficit at the build site: the new member against the
            // held geometry, the channel built so far, the virtual
            // neighbours' members and its own copies there; and those copies
            // against the channel built so far.
            let mut deficit = 0;
            for other_pose in held.values().chain(built.values()).chain(&virtual_world).chain(&copies_virtual) {
                deficit += pair_deficit(spacing, &at_build, other_pose);
            }
            for copy in &copies_virtual {
                for own in built.values() {
                    deficit += pair_deficit(spacing, copy, own);
                }
            }
            let copies: Vec<Placement> = sites.iter().map(|site| pose_at(site, slot, *offset, relative)).collect();
            let (best_illegal, best_deficit) = best.as_ref().map_or((usize::MAX, i64::MAX), |b| (b.1, b.2));
            // Ties go to the earlier candidate (the better secondary key), so a
            // candidate must improve (illegal sites, deficit) to win.
            if best_illegal == 0 && deficit >= best_deficit {
                continue;
            }
            let mut legal = vec![false; sites.len()];
            legal[0] = true;
            let mut illegal = 0;
            let limit = if deficit < best_deficit { best_illegal.saturating_add(1) } else { best_illegal };
            let mut rejected = false;
            for site in 0..sites.len() {
                if broken[site] {
                    continue;
                }
                let mut obstacles = local[site].clone();
                for neighbour in &neighbours[site] {
                    if *neighbour != site && !broken[*neighbour] {
                        obstacles.insert(copies[*neighbour].reference.clone(), copies[*neighbour].clone());
                    }
                }
                if scene.legal(&copies[site], &obstacles)? {
                    legal[site] = true;
                } else {
                    if site == 0 {
                        rejected = true;
                        break;
                    }
                    illegal += 1;
                    if illegal >= limit {
                        rejected = true;
                        break;
                    }
                }
            }
            if rejected {
                continue;
            }
            best = Some((index, illegal, deficit, legal));
            if illegal == 0 && deficit == 0 {
                break;
            }
        }
        let Some((index, _, _, legal)) = best else { return Ok(None) };
        let (_, offset, relative) = &candidates[index];
        for (site, legal) in legal.iter().enumerate() {
            if broken[site] {
                continue;
            }
            if !legal {
                broken[site] = true;
                continue;
            }
            let copy = pose_at(&sites[site], slot, *offset, relative);
            for (other, obstacles) in local.iter_mut().enumerate() {
                let a = sites[other].anchor.position;
                if (copy.position.x_nm - a.x_nm).abs() <= reach && (copy.position.y_nm - a.y_nm).abs() <= reach {
                    obstacles.insert(copy.reference.clone(), copy.clone());
                }
            }
        }
        virtual_world.extend(virtuals.iter().map(|v| virtual_pose(v, slot, *offset, relative)));
        built.insert(slot, pose_at(build, slot, *offset, relative));
        slots[slot] = Some((*offset, relative.clone()));
    }
    Ok(Some(Prototype { variant, slots: slots.into_iter().map(|s| s.expect("every slot built")).collect() }))
}

/// The escape-channel deficit between two poses (as
/// `EscapeSpacingModel::deficit_nm` sums it per pair); zero for one reference.
fn pair_deficit(spacing: &EscapeSpacingModel, a: &Placement, b: &Placement) -> i64 {
    if a.reference == b.reference {
        return 0;
    }
    let mut pair = Poses::new();
    pair.insert(a.reference.clone(), a.clone());
    pair.insert(b.reference.clone(), b.clone());
    spacing.channels(&pair, false).iter().map(|c| c.deficit_nm()).sum()
}

/// The larger side of the courtyard box of `poses` (a channel's reach).
fn prototype_reach(scene: &Scene, poses: &[Placement]) -> i64 {
    let (x0, y0, x1, y1) = bounds_of(scene, &poses.iter().collect::<Vec<_>>());
    (x1 - x0).max(y1 - y0)
}

/// Whether two poses keep their required courtyard gap (different sides always do).
fn courtyards_clear(scene: &Scene, a: &Placement, b: &Placement, options: &PlannerOptions) -> Result<bool> {
    if a.side != b.side {
        return Ok(true);
    }
    let gap = scene.courtyard_gap(&a.reference, &b.reference, options.component_clearance_nm)?;
    Ok(!copper_drc::legality::courtyards_too_close(&scene.polygon(a), &scene.polygon(b), gap))
}

/// `point` in the local frame of `frame` (the inverse of `transformed_local_point`).
fn local_point(frame: &Placement, point: Point) -> Point {
    let unrotate = Placement {
        position: Point::new(0, 0),
        rotation_degrees: frame.rotation_degrees.neg().expect("finite rotation"),
        side: copper_physical::BoardSide::Front,
        ..frame.clone()
    };
    let local = transformed_local_point(
        &unrotate,
        Point::new(point.x_nm - frame.position.x_nm, point.y_nm - frame.position.y_nm),
    );
    if frame.side == copper_physical::BoardSide::Back { Point::new(-local.x_nm, local.y_nm) } else { local }
}

/// The application of one prototype to every eligible channel of a set.
struct Application {
    poses: Poses,
    applied: i64,
    fallen_back: i64,
}

/// The member poses of `channel` with its anchor at `anchor`, when every
/// member is legal against `placed`; fixed members must already be there.
#[allow(clippy::too_many_arguments)]
fn try_channel(
    scene: &Scene,
    plan: &SetPlan,
    channel: usize,
    prototype: &Prototype,
    anchor: &Placement,
    placed: &Poses,
    targets: &Poses,
    fixed: &Poses,
) -> Result<Option<Vec<Placement>>> {
    let members = &plan.channels[channel];
    let mut trial = placed.clone();
    let mut poses = Vec::new();
    for (slot, member) in members.iter().enumerate() {
        let (offset, relative) = &prototype.slots[slot];
        let pose = if slot == plan.anchor_slot {
            anchor.clone()
        } else {
            slot_pose(&targets[member], anchor, *offset, relative)
        };
        if let Some(held) = fixed.get(member) {
            if *held != pose {
                return Ok(None);
            }
            continue;
        }
        if !scene.legal(&pose, &trial)? {
            return Ok(None);
        }
        trial.insert(member.clone(), pose.clone());
        poses.push(pose);
    }
    Ok(Some(poses))
}

/// Apply `prototype` to every channel of `plan`: anchored channels at their
/// fixed anchors first, then free channels near their seed centroids.
#[allow(clippy::too_many_arguments)]
fn apply(
    scene: &Scene,
    plan: &SetPlan,
    prototype: &Prototype,
    free_rotation: &Decimal,
    placed: &Poses,
    targets: &Poses,
    fixed: &Poses,
    options: &PlannerOptions,
    spacing: &EscapeSpacingModel,
) -> Result<Application> {
    let mut world = placed.clone();
    let mut result = Application { poses: Poses::new(), applied: 0, fallen_back: plan.ineligible as i64 };
    let order: Vec<usize> = (0..plan.channels.len())
        .filter(|c| plan.anchored[*c])
        .chain((0..plan.channels.len()).filter(|c| !plan.anchored[*c]))
        .collect();
    for channel in order {
        let members = &plan.channels[channel];
        let anchor_reference = &members[plan.anchor_slot];
        let poses = if plan.anchored[channel] {
            try_channel(scene, plan, channel, prototype, &fixed[anchor_reference], &world, targets, fixed)?
        } else {
            // The arrangement's courtyard centre lands on the seed centroid.
            let template = Placement { rotation_degrees: free_rotation.clone(), ..targets[anchor_reference].clone() };
            let probe: Vec<Placement> = members
                .iter()
                .enumerate()
                .map(|(slot, member)| {
                    if slot == plan.anchor_slot {
                        template.clone()
                    } else {
                        let (offset, relative) = &prototype.slots[slot];
                        slot_pose(&targets[member], &template, *offset, relative)
                    }
                })
                .collect();
            let (x0, y0, x1, y1) = bounds_of(scene, &probe.iter().collect::<Vec<_>>());
            let count = members.len() as i64;
            let centroid = Point::new(
                members.iter().map(|m| targets[m].position.x_nm).sum::<i64>().div_euclid(count),
                members.iter().map(|m| targets[m].position.y_nm).sum::<i64>().div_euclid(count),
            );
            let center = Point::new((x0 + x1).div_euclid(2), (y0 + y1).div_euclid(2));
            let step = options.grid_step_nm;
            let snap = |v: i64| (v + step.div_euclid(2)).div_euclid(step) * step;
            let start = Point::new(
                snap(template.position.x_nm + centroid.x_nm - center.x_nm),
                snap(template.position.y_nm + centroid.y_nm - center.y_nm),
            );
            let anchor = Placement { position: start, ..template };
            // The nearest legal position, preferring one without an escape
            // deficit against what is already held.
            let mut found: Option<(i64, Vec<Placement>)> = None;
            for point in
                candidate_positions(scene, &anchor, options).into_iter().take(options.legalization_candidates as usize)
            {
                let candidate = Placement { position: point, ..anchor.clone() };
                let Some(poses) = try_channel(scene, plan, channel, prototype, &candidate, &world, targets, fixed)?
                else {
                    continue;
                };
                let nearby = near(&world, point, 2 * prototype_reach(scene, &poses));
                let deficit: i64 =
                    poses.iter().map(|pose| nearby.values().map(|o| pair_deficit(spacing, pose, o)).sum::<i64>()).sum();
                if found.as_ref().is_none_or(|(best, _)| deficit < *best) {
                    found = Some((deficit, poses));
                }
                if deficit == 0 {
                    break;
                }
            }
            found.map(|(_, poses)| poses)
        };
        match poses {
            Some(poses) => {
                for pose in poses {
                    world.insert(pose.reference.clone(), pose.clone());
                    result.poses.insert(pose.reference.clone(), pose);
                }
                result.applied += 1;
            }
            None => result.fallen_back += 1,
        }
    }
    Ok(result)
}

/// Replicate the channels of every eligible replica set; `None` when no set
/// qualifies (the seed then continues exactly as without replication).
pub(crate) fn replicate_channels(
    scene: &Scene,
    targets: &Poses,
    original: &Poses,
    reservations: &Poses,
    phase: &PlannerOptions,
    spacing: &EscapeSpacingModel,
) -> Result<Option<Replicated>> {
    if !channel_replication_enabled() || scene.repeats().replica_sets.is_empty() {
        return Ok(None);
    }
    let fixed = scene.fixed_placements(original, &phase.fixed_references);
    let plans = set_plans(scene, targets, &fixed);
    if plans.is_empty() {
        return Ok(None);
    }
    scene.progress("channel_replication");
    let mut placed: Poses = fixed.clone();
    for (reference, pose) in reservations {
        placed.insert(reference.clone(), pose.clone());
    }
    let mut targets = targets.clone();
    let mut original = original.clone();
    let mut phase = phase.clone();
    let mut members = IndexSet::new();
    let mut report = ReplicationReport::default();
    for plan in &plans {
        scene.progress(&format!("channel_replication:{}", plan.channels[0][0]));
        // Free channels share the anchor rotation most of their seeds chose.
        let mut rotations: IndexMap<Decimal, usize> = IndexMap::new();
        for (channel, members) in plan.channels.iter().enumerate() {
            if !plan.anchored[channel] {
                *rotations.entry(targets[&members[plan.anchor_slot]].rotation_degrees.clone()).or_default() += 1;
            }
        }
        let free_rotation = rotations
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
            .map_or_else(|| angle(0), |(rotation, _)| rotation.clone());
        // Build at the first anchored channel with every anchored channel as
        // a copy site; without anchors, at a free channel's seed centroid.
        let anchored: Vec<usize> = (0..plan.channels.len()).filter(|c| plan.anchored[*c]).collect();
        // Build at, and fit copies to, the anchored channels whose other
        // members are all movable: a fixed member's own pose and rotation
        // rule would otherwise steer the shape of every copy.
        let extra_fixed = |c: &usize| {
            plan.channels[*c].iter().enumerate().any(|(slot, m)| slot != plan.anchor_slot && fixed.contains_key(m))
        };
        let mut build_order: Vec<usize> = anchored.iter().copied().filter(|c| !extra_fixed(c)).collect();
        if build_order.is_empty() {
            build_order = anchored.clone();
        }
        // A copy turns with its anchor by right angles only: a channel whose
        // members allow none of the build channel's relative rotations at
        // its anchor's angle (a resistor next to a 30-degree LED) cannot take
        // a copy, and is no copy site. A set where most anchored channels are
        // like that is a rotated structure (a ring), which replication leaves
        // alone entirely rather than copying a few of its channels.
        let relative_turns = |c: usize| -> Vec<Vec<bool>> {
            let anchor = &fixed[&plan.channels[c][plan.anchor_slot]];
            plan.channels[c]
                .iter()
                .map(|member| {
                    let allowed = scene.allowed_orientations(member);
                    [0, 90, 180, 270]
                        .iter()
                        .map(|r| allowed.contains(&compose(&anchor.rotation_degrees, &angle(*r))))
                        .collect()
                })
                .collect()
        };
        if let Some(&first) = build_order.first() {
            let reference = relative_turns(first);
            build_order.retain(|c| {
                let turns = relative_turns(*c);
                (0..turns.len())
                    .filter(|slot| *slot != plan.anchor_slot)
                    .all(|slot| (0..4).any(|r| reference[slot][r] && turns[slot][r]))
            });
            if build_order.len() < MIN_REPLICAS.max(anchored.len().div_ceil(2)) {
                report.sets.push(SetReplication {
                    replica_set: plan.set,
                    prototype: None,
                    variant: None,
                    anchored: anchored.len() as i64,
                    applied: 0,
                    fallen_back: (plan.channels.len() + plan.ineligible) as i64,
                });
                continue;
            }
        }
        let sites: Vec<Vec<Site>> = if anchored.is_empty() {
            (0..plan.channels.len().min(3))
                .map(|channel| {
                    let members = &plan.channels[channel];
                    let count = members.len() as i64;
                    let step = phase.grid_step_nm;
                    let snap = |v: i64| (v + step.div_euclid(2)).div_euclid(step) * step;
                    let position = Point::new(
                        snap(members.iter().map(|m| targets[m].position.x_nm).sum::<i64>().div_euclid(count)),
                        snap(members.iter().map(|m| targets[m].position.y_nm).sum::<i64>().div_euclid(count)),
                    );
                    let anchor = Placement {
                        position,
                        rotation_degrees: free_rotation.clone(),
                        ..targets[&members[plan.anchor_slot]].clone()
                    };
                    vec![Site { channel, anchor }]
                })
                .collect()
        } else {
            let all: Vec<Site> = build_order
                .iter()
                .map(|c| Site { channel: *c, anchor: fixed[&plan.channels[*c][plan.anchor_slot]].clone() })
                .collect();
            vec![all]
        };
        let mut best: Option<((i64, i64, i64, usize), Prototype, Application, usize)> = None;
        for site_list in &sites {
            let nets = channel_nets(scene, plan, site_list[0].channel);
            for (index, variant) in variants().into_iter().enumerate() {
                let Some(prototype) =
                    build_prototype(scene, plan, &nets, site_list, &placed, &targets, variant, &phase, spacing)?
                else {
                    continue;
                };
                let application =
                    apply(scene, plan, &prototype, &free_rotation, &placed, &targets, &fixed, &phase, spacing)?;
                let mut merged = targets.clone();
                for (reference, pose) in &application.poses {
                    merged.insert(reference.clone(), pose.clone());
                }
                // Escape deficits that involve a copied member, against
                // everything held once the set is applied.
                let mut world = placed.clone();
                world.extend(application.poses.iter().map(|(r, p)| (r.clone(), p.clone())));
                let deficit: i64 = spacing
                    .channels(&world, false)
                    .iter()
                    .filter(|c| application.poses.contains_key(&c.left) || application.poses.contains_key(&c.right))
                    .map(|c| c.deficit_nm())
                    .sum();
                let rank = (application.fallen_back, deficit, hpwl(scene, &merged)?, index);
                if best.as_ref().is_none_or(|(key, ..)| rank < *key) {
                    best = Some((rank, prototype, application, site_list[0].channel));
                }
            }
            if best.is_some() {
                break;
            }
        }
        let total = (plan.channels.len() + plan.ineligible) as i64;
        let Some((_, prototype, application, build)) = best else {
            report.sets.push(SetReplication {
                replica_set: plan.set,
                prototype: None,
                variant: None,
                anchored: anchored.len() as i64,
                applied: 0,
                fallen_back: total,
            });
            continue;
        };
        for (reference, pose) in &application.poses {
            placed.insert(reference.clone(), pose.clone());
            targets.insert(reference.clone(), pose.clone());
            original.insert(reference.clone(), pose.clone());
            phase.fixed_references.insert(reference.clone());
            members.insert(reference.clone());
        }
        report.sets.push(SetReplication {
            replica_set: plan.set,
            prototype: Some(plan.channels[build][0].clone()),
            variant: Some(prototype.variant.name()),
            anchored: anchored.len() as i64,
            applied: application.applied,
            fallen_back: application.fallen_back,
        });
        if scene.observed() {
            scene.progress(&format!(
                "channel_replication_set:{}:{}:{}:{}",
                plan.set,
                prototype.variant.name(),
                application.applied,
                application.fallen_back
            ));
        }
    }
    Ok(Some(Replicated { targets, original, phase, members, report }))
}
