//! Package via-site lattices, reserved before anything else is routed
//! (`pcbir.via_lattice`, escape plan E7).
//!
//! Every connected recognized ball has an explicit local-site coverage state.
//! Inner balls need a dogbone independently of abstract surface-flow hints;
//! outer surface exceptions remain visibly unverified. The sites are
//! chosen jointly: each ball may use one of the cell centres around it (an
//! edge ball also the cells just outside the array), a cell holds one via,
//! and an integer min-cost assignment gives the most balls a site, preferring
//! the outward diagonal and keeping signal vias out of the outer cell rings.
//! Every site and stub is checked exactly against the board.

use indexmap::{IndexMap, IndexSet};
use std::ops::Range;

use copper_json::Value;
use copper_pcb::board::{NetRoutingRule, PadReference, PhysicalBoard, Placement, RouteKind, TrackSegment, Via};
use copper_pcb::transform::transformed_local_point;
use copper_pcb::zones::routing_layers;
use copper_physical::footprint::FootprintPad;
use copper_physical::geometry::capsules_clear;
use copper_physical::{BoardSide, CopperLayer, Point};

use crate::Result;
use crate::escape_plan::MinCostFlow;
use crate::package_patterns::ball_grid;
use crate::pair_terminals::macro_owned_pads;
use crate::pin_escape::verified_via_launch;
use crate::return_paths::existing_returns_permit;
use crate::routing_clearance::RoutingClearanceIndex;
use crate::routing_vias::physical_via_span;
use crate::surface_path::{track_inside_board, via_inside_board};

/// Local site coverage only; none of these states proves a boundary channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BallSiteStatus {
    Allocated,
    /// Exact occurrences in the untouched input board, freshly checked here.
    ExistingSourceLaunch {
        via_occurrence: usize,
        track_occurrences: Vec<usize>,
    },
    /// An outer ball may remain on the surface; its physical path is unverified.
    SurfacePolicy,
    /// A ball of a pair: its site is held for the pair router, which makes
    /// the copper (`PackageLattice::pair_sites`, E14c).
    PairSite {
        partner: PadReference,
    },
    Pending(String),
}

/// An object that refuses a candidate via site (diagnostics only).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SiteBlocker {
    /// A pad within clearance of the via or its stub.
    Pad {
        pad: PadReference,
        net: String,
    },
    /// A ball of the same package that holds the cell in the assignment.
    Ball {
        pad: PadReference,
    },
    /// An existing via (or its drill) at or near the site.
    Via {
        net: String,
        at: (i64, i64),
    },
    /// An existing track; `at` is its start.
    Track {
        net: String,
        at: (i64, i64),
    },
    /// A non-plated hole.
    Hole {
        at: (i64, i64),
    },
    Keepout {
        id: String,
    },
    MacroRegion {
        id: String,
    },
    /// A zone that reserves routing on the stub's layer.
    ZoneReservation {
        id: String,
        net: String,
    },
    BoardEdge,
    /// A stub piece narrower than the board's minimum track width.
    MinimumWidth,
}

impl SiteBlocker {
    fn kind(&self) -> &'static str {
        match self {
            SiteBlocker::Pad { .. } => "pad",
            SiteBlocker::Ball { .. } => "ball",
            SiteBlocker::Via { .. } => "via",
            SiteBlocker::Track { .. } => "track",
            SiteBlocker::Hole { .. } => "hole",
            SiteBlocker::Keepout { .. } => "keepout",
            SiteBlocker::MacroRegion { .. } => "macro_region",
            SiteBlocker::ZoneReservation { .. } => "zone_reservation",
            SiteBlocker::BoardEdge => "board_edge",
            SiteBlocker::MinimumWidth => "minimum_width",
        }
    }

    /// The object itself: `REF.PAD`, `via NET`, a keep-out id.
    pub fn name(&self) -> String {
        match self {
            SiteBlocker::Pad { pad, .. } | SiteBlocker::Ball { pad } => format!("{}.{}", pad.component, pad.pad),
            SiteBlocker::Via { net, .. } => format!("via {net}"),
            SiteBlocker::Track { net, .. } => format!("track {net}"),
            SiteBlocker::Hole { .. } => "non-plated hole".to_owned(),
            SiteBlocker::Keepout { id } | SiteBlocker::MacroRegion { id } | SiteBlocker::ZoneReservation { id, .. } => {
                id.clone()
            }
            SiteBlocker::BoardEdge => "board edge".to_owned(),
            SiteBlocker::MinimumWidth => "minimum track width".to_owned(),
        }
    }

    /// The `site_blockers` entry it counts towards: a pad's component,
    /// `balls of REF` for cells held in the assignment, `keep-out ID`,
    /// `via NET`, and so on.
    pub fn owner(&self) -> (String, &'static str) {
        match self {
            SiteBlocker::Pad { pad, .. } => (pad.component.clone(), "component"),
            SiteBlocker::Ball { pad } => (format!("balls of {}", pad.component), "ball"),
            SiteBlocker::Keepout { id } => (format!("keep-out {id}"), "keepout"),
            SiteBlocker::MacroRegion { id } => (format!("macro region {id}"), "macro_region"),
            SiteBlocker::ZoneReservation { id, .. } => (format!("zone {id}"), "zone_reservation"),
            other => (other.name(), other.kind()),
        }
    }

    fn report(&self) -> Value {
        let mut fields = vec![("kind", Value::from(self.kind())), ("name", Value::from(self.name()))];
        match self {
            SiteBlocker::Pad { net, .. } | SiteBlocker::ZoneReservation { net, .. } => {
                fields.push(("net", Value::from(net.as_str())));
            }
            SiteBlocker::Via { net, at } | SiteBlocker::Track { net, at } => {
                fields.push(("net", Value::from(net.as_str())));
                fields.push(("position_nm", pair(*at)));
            }
            SiteBlocker::Hole { at } => fields.push(("position_nm", pair(*at))),
            _ => {}
        }
        object(fields)
    }
}

fn pair((x, y): (i64, i64)) -> Value {
    Value::Array(vec![Value::from(x), Value::from(y)])
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

/// Why a candidate cell of a ball was refused. The strings are stable report values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellRefusal {
    /// A signal ball leaves the array on the surface, not through an outside cell.
    SignalOutsideArray,
    /// An existing via already sits on the site.
    ViaPresent,
    OutsideBoard,
    /// The exact via check failed.
    ViaBlocked,
    /// The dogbone stub from the ball to the site failed.
    StubBlocked,
    /// A required existing return via is missing.
    ReturnVia,
    /// The ball had the cell as a candidate; another ball holds it in the assignment.
    SiteTaken,
    /// The cell is legal for a ball of a pair, but no legal free cell of its
    /// partner lies beside it.
    NoPartnerSite,
}

impl CellRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            CellRefusal::SignalOutsideArray => "signal_outside_array",
            CellRefusal::ViaPresent => "via_present",
            CellRefusal::OutsideBoard => "outside_board",
            CellRefusal::ViaBlocked => "via_blocked",
            CellRefusal::StubBlocked => "stub_blocked",
            CellRefusal::ReturnVia => "return_via",
            CellRefusal::SiteTaken => "site_taken",
            CellRefusal::NoPartnerSite => "no_partner_site",
        }
    }
}

/// One candidate cell of a ball and why it is not the ball's site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellRejection {
    pub cell: (i64, i64),
    pub site: Point,
    pub reason: CellRefusal,
    /// Sorted and unique; empty where the reason names no object.
    pub blockers: Vec<SiteBlocker>,
}

impl CellRejection {
    fn report(&self) -> Value {
        object(vec![
            ("cell", pair(self.cell)),
            ("site_nm", pair((self.site.x_nm, self.site.y_nm))),
            ("reason", Value::from(self.reason.as_str())),
            ("blockers", Value::Array(self.blockers.iter().map(SiteBlocker::report).collect())),
        ])
    }
}

/// `site_blockers` of a package: one object's share of the unsited balls' candidate cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockerSummary {
    /// A component reference, `keep-out ID`, `via NET`, ...
    pub name: String,
    pub kind: &'static str,
    /// The component's footprint, for a component.
    pub footprint: Option<String>,
    /// Distinct candidate cells it refused.
    pub cells: usize,
    /// Distinct unsited balls among whose candidate cells it appears.
    pub balls: usize,
}

impl BlockerSummary {
    fn report(&self) -> Value {
        let mut fields = vec![("name", Value::from(self.name.as_str())), ("kind", Value::from(self.kind))];
        if let Some(footprint) = &self.footprint {
            fields.push(("footprint", Value::from(footprint.as_str())));
        }
        fields.push(("cells", Value::from(self.cells as i64)));
        fields.push(("balls", Value::from(self.balls as i64)));
        object(fields)
    }
}

/// The `site_blockers` of the unsited balls in `coverage`, by cells
/// (descending) then name.
fn site_blockers(board: &PhysicalBoard, coverage: &[BallCoverage]) -> Vec<BlockerSummary> {
    type Tally = (&'static str, IndexSet<(i64, i64)>, IndexSet<PadReference>);
    let mut owners: std::collections::BTreeMap<String, Tally> = std::collections::BTreeMap::new();
    for ball in coverage.iter().filter(|ball| matches!(ball.status, BallSiteStatus::Pending(_))) {
        for rejection in &ball.rejections {
            for blocker in &rejection.blockers {
                let (name, kind) = blocker.owner();
                let entry = owners.entry(name).or_insert_with(|| (kind, IndexSet::new(), IndexSet::new()));
                entry.1.insert(rejection.cell);
                entry.2.insert(ball.pad.clone());
            }
        }
    }
    let mut summary: Vec<BlockerSummary> = owners
        .into_iter()
        .map(|(name, (kind, cells, balls))| BlockerSummary {
            footprint: (kind == "component")
                .then(|| board.placements.iter().find(|pose| pose.reference == name).map(|pose| pose.footprint.clone()))
                .flatten(),
            name,
            kind,
            cells: cells.len(),
            balls: balls.len(),
        })
        .collect();
    summary.sort_by(|a, b| b.cells.cmp(&a.cells).then_with(|| a.name.cmp(&b.name)));
    summary
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BallCoverage {
    pub pad: PadReference,
    pub net: String,
    pub ring: i64,
    pub mandatory_inner: bool,
    /// Supply destinations masked by a current foreign dedicated plane.
    /// A local contact may precede island generation; plane access is pending.
    pub pending_plane_layers: Vec<CopperLayer>,
    pub status: BallSiteStatus,
    /// For a ball without a site that had candidate cells: each refused or
    /// lost cell, in candidate order. Empty for every other ball.
    pub rejections: Vec<CellRejection>,
}

impl BallCoverage {
    fn report(&self) -> Value {
        let (status, reason) = match &self.status {
            BallSiteStatus::Allocated => ("allocated", Value::Null),
            BallSiteStatus::ExistingSourceLaunch { .. } => ("verified_source_launch", Value::Null),
            BallSiteStatus::SurfacePolicy => ("outer_surface_policy_unverified", Value::Null),
            BallSiteStatus::PairSite { .. } => ("pair_site", Value::Null),
            BallSiteStatus::Pending(reason) => ("pending", Value::from(reason.as_str())),
        };
        let mut fields = vec![
            ("pad", Value::from(format!("{}.{}", self.pad.component, self.pad.pad))),
            ("net", Value::from(self.net.as_str())),
            ("ring", Value::from(self.ring)),
            ("mandatory_inner", Value::from(self.mandatory_inner)),
            (
                "pending_plane_layers",
                Value::Array(self.pending_plane_layers.iter().map(|layer| Value::from(layer.value())).collect()),
            ),
            ("status", Value::from(status)),
            ("reason", reason),
        ];
        if let BallSiteStatus::PairSite { partner } = &self.status {
            fields.push(("pair_partner", Value::from(format!("{}.{}", partner.component, partner.pad))));
        }
        if let BallSiteStatus::ExistingSourceLaunch { via_occurrence, track_occurrences } = &self.status {
            fields.push(("source_via_occurrence", Value::from(*via_occurrence as i64)));
            fields.push((
                "source_track_occurrences",
                Value::Array(track_occurrences.iter().map(|n| Value::from(*n as i64)).collect()),
            ));
        }
        fields.push(("rejections", Value::Array(self.rejections.iter().map(CellRejection::report).collect())));
        Value::Object(fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
    }
}

/// `LatticeSite`: a ball's via site; `cell` -1 or n-1 lies just outside the array.
#[derive(Clone, Debug)]
pub struct LatticeSite {
    pub pad: PadReference,
    pub net: String,
    pub position: Point,
    pub cell: (i64, i64),
    /// The outward (quadrant-to-corner) diagonal.
    pub preferred: bool,
    /// Exact occurrences in LatticeResult.tracks/vias (not board indices).
    /// These locate the emitted pieces; they are not cached admission proof.
    pub track_range: Range<usize>,
    pub via_occurrence: usize,
}

/// The via site of one ball of a pair (E14c), chosen in the lattice's
/// assignment together with its partner's on a neighbouring cell. The site is
/// held while the lattice plans; its via and stub are the checked dogbone,
/// not emitted as copper: the pair router makes the pair's copper and the
/// pair plan reads its sites from here.
#[derive(Clone, Debug)]
pub struct PairSite {
    pub pad: PadReference,
    pub net: String,
    /// The other ball of the pair.
    pub partner: PadReference,
    pub position: Point,
    pub cell: (i64, i64),
    /// The outward (quadrant-to-corner) diagonal.
    pub preferred: bool,
    pub via: Via,
    pub stubs: Vec<TrackSegment>,
}

/// `PackageLattice`: the sites of one package, and its balls without one.
#[derive(Clone, Debug)]
pub struct PackageLattice {
    pub component: String,
    pub pitch_nm: i64,
    pub sites: Vec<LatticeSite>,
    /// The sites of the pairs' balls, two per pair, in pair order.
    pub pair_sites: Vec<PairSite>,
    /// Every pending local-site requirement, including unsupported rule/source proof.
    pub unsited: Vec<(PadReference, String)>,
    /// Every connected recognized ball, including source launches and policy exceptions.
    pub coverage: Vec<BallCoverage>,
    /// The objects that refused the unsited balls' candidate cells, most cells first.
    pub site_blockers: Vec<BlockerSummary>,
}

impl PackageLattice {
    fn report(&self) -> Value {
        Value::Object(
            [
                ("component", Value::from(self.component.as_str())),
                ("sites", Value::from(self.sites.len() as i64)),
                ("pair_sites", Value::from(self.pair_sites.len() as i64)),
                ("connected_balls", Value::from(self.coverage.len() as i64)),
                ("coverage_scope", Value::from("local_dogbones_and_sites_only")),
                ("boundary_channel_verification", Value::from("not_performed")),
                ("coverage", Value::Array(self.coverage.iter().map(BallCoverage::report).collect())),
                ("preferred", Value::from(self.sites.iter().filter(|site| site.preferred).count() as i64)),
                (
                    "unsited",
                    Value::Array(
                        self.unsited
                            .iter()
                            .map(|(pad, reason)| Value::from(format!("{}.{}: {reason}", pad.component, pad.pad)))
                            .collect(),
                    ),
                ),
                ("site_blockers", Value::Array(self.site_blockers.iter().map(BlockerSummary::report).collect())),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        )
    }
}

/// `LatticeResult`: the board with the stubs and vias added.
#[derive(Clone, Debug)]
pub struct LatticeResult {
    pub board: PhysicalBoard,
    pub lattices: Vec<PackageLattice>,
    pub tracks: Vec<TrackSegment>,
    pub vias: Vec<Via>,
}

impl LatticeResult {
    /// `report()`, in keyword order.
    pub fn report(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("packages", Value::Array(self.lattices.iter().map(PackageLattice::report).collect())),
            ("new_vias", Value::from(self.vias.len() as i64)),
            ("new_tracks", Value::from(self.tracks.len() as i64)),
        ]
    }
}

/// The sites a lattice plan allocated (each via with its dogbone stub), and
/// whether a part's pose would make any of them illegal (escape plan E14b).
/// Planned with the movable decoupling parts left out, these are the sites
/// the balls need; a pose that refuses none of them keeps that whole
/// assignment feasible.
pub(crate) struct NeededSites {
    /// Per allocated site: the via, its stub pieces and the bounds of both.
    sites: Vec<(Via, Vec<TrackSegment>, copper_physical::geometry::Bounds)>,
    /// Per planned package: the component and its pitch.
    pub packages: Vec<(String, i64)>,
}

impl NeededSites {
    pub(crate) fn new(plan: &LatticeResult) -> Self {
        let mut sites = Vec::new();
        for package in &plan.lattices {
            let singles = package
                .sites
                .iter()
                .map(|site| (plan.vias[site.via_occurrence].clone(), plan.tracks[site.track_range.clone()].to_vec()));
            // A pair's sites are needed as much as a single ball's (E14c).
            let pairs = package.pair_sites.iter().map(|site| (site.via.clone(), site.stubs.clone()));
            for (via, stubs) in singles.chain(pairs) {
                let radius = via.size_nm.div_euclid(2);
                let mut bounds = copper_physical::geometry::Bounds {
                    min_x: via.position.x_nm - radius,
                    min_y: via.position.y_nm - radius,
                    max_x: via.position.x_nm + radius,
                    max_y: via.position.y_nm + radius,
                };
                for stub in &stubs {
                    let half = stub.width_nm.div_euclid(2) + 1;
                    bounds.min_x = bounds.min_x.min(stub.start.x_nm.min(stub.end.x_nm) - half);
                    bounds.min_y = bounds.min_y.min(stub.start.y_nm.min(stub.end.y_nm) - half);
                    bounds.max_x = bounds.max_x.max(stub.start.x_nm.max(stub.end.x_nm) + half);
                    bounds.max_y = bounds.max_y.max(stub.start.y_nm.max(stub.end.y_nm) + half);
                }
                sites.push((via, stubs, bounds));
            }
        }
        let packages = plan.lattices.iter().map(|package| (package.component.clone(), package.pitch_nm)).collect();
        NeededSites { sites, packages }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }

    /// How many sites `pose` refuses: its pads touch the via, or come within
    /// the clearance (or the drill's hole clearance) of it or of its stub, by
    /// the checks `can_via` and `can_track` make. `index` supplies the rules.
    pub(crate) fn refused(
        &self,
        index: &RoutingClearanceIndex<'_>,
        nets: &crate::routing_clearance::PadNets<'_>,
        pose: &Placement,
    ) -> Result<usize> {
        if self.sites.is_empty() {
            return Ok(0);
        }
        let (pads, holes) = index.placed_pads(pose, nets);
        let Some(first) = pads.first() else { return Ok(0) };
        let mut reach = first.shape.bounds;
        for pad in &pads {
            let bounds = pad.shape.bounds;
            reach.min_x = reach.min_x.min(bounds.min_x);
            reach.min_y = reach.min_y.min(bounds.min_y);
            reach.max_x = reach.max_x.max(bounds.max_x);
            reach.max_y = reach.max_y.max(bounds.max_y);
        }
        // A site whose bounds stay beyond every clearance of the pads is clear.
        let reach = reach.expanded(index.clearance_reach_nm());
        let mut refused = 0;
        for (via, stubs, bounds) in &self.sites {
            if !reach.intersects(*bounds) {
                continue;
            }
            if !index.via_clears_pads(via, &pads, &holes)? {
                refused += 1;
                continue;
            }
            for stub in stubs {
                if !index.track_clears_pads(stub, &pads)? {
                    refused += 1;
                    break;
                }
            }
        }
        Ok(refused)
    }
}

/// One via site a lattice plan gives a ball: the ball, its net, the via and
/// stub of its dogbone, and whether the pair router makes its copper.
#[derive(Clone, Debug)]
pub(crate) struct SiteClaim {
    pub pad: PadReference,
    pub net: String,
    pub via: Via,
    pub stubs: Vec<TrackSegment>,
    pub pair: bool,
}

/// Two positions within this distance are one via site (the lattice and the
/// fan-out candidates compute cell centres the same way; this absorbs rounding).
const SAME_SITE_NM: i64 = 1_000;
/// The bin size of the claim index.
const CLAIM_BIN_NM: i64 = 2_000_000;
/// How far a claim's copper and its clearance reach from its via centre, at
/// most: a dogbone stub, the via pad and the clearances of the query.
const CLAIM_REACH_NM: i64 = 3_000_000;

/// The via sites of every ball grid a lattice planned, by owner (escape plan
/// E14d, one fan-out). Inside such a grid a ball's via site comes from here
/// and nowhere else: a ball with a site launches to that site only, and no
/// via or track of another net comes within clearance of a site whose net
/// is not released (routed or given up). Balls the lattice left without a
/// site keep every cell no ball holds. The fan-out allocators read the
/// claims in use (`use_site_claims`); without them they behave as before.
#[derive(Clone, Debug, Default)]
pub(crate) struct SiteClaims {
    claims: Vec<SiteClaim>,
    /// Per placed land position of a ball with a site: its claim.
    by_land: IndexMap<Point, usize>,
    by_pad: IndexMap<PadReference, usize>,
    bins: IndexMap<(i64, i64), Vec<usize>>,
    /// Nets whose claims no longer hold: their router has finished.
    released: IndexSet<String>,
    layers: Vec<CopperLayer>,
    clearance_nm: i64,
    hole_clearance_nm: i64,
}

impl SiteClaims {
    /// The claims of `packages`: every allocated site (its via and stub at
    /// the occurrences in `tracks` and `vias`) and every pair site.
    pub(crate) fn new(
        board: &PhysicalBoard,
        packages: &[PackageLattice],
        tracks: &[TrackSegment],
        vias: &[Via],
    ) -> Self {
        let mut claims = SiteClaims {
            layers: board.stackup.copper_layers.clone(),
            clearance_nm: board.rules.minimum_clearance_nm,
            hole_clearance_nm: board.rules.minimum_hole_clearance_nm,
            ..SiteClaims::default()
        };
        let poses: IndexMap<&str, &Placement> =
            board.placements.iter().map(|pose| (pose.reference.as_str(), pose)).collect();
        for package in packages {
            let singles = package.sites.iter().filter_map(|site| {
                let via = vias.get(site.via_occurrence)?.clone();
                let stubs = tracks.get(site.track_range.clone()).map(<[TrackSegment]>::to_vec).unwrap_or_default();
                Some(SiteClaim { pad: site.pad.clone(), net: site.net.clone(), via, stubs, pair: false })
            });
            let pairs = package.pair_sites.iter().map(|site| SiteClaim {
                pad: site.pad.clone(),
                net: site.net.clone(),
                via: site.via.clone(),
                stubs: site.stubs.clone(),
                pair: true,
            });
            for claim in singles.chain(pairs).collect::<Vec<_>>() {
                let number = claims.claims.len();
                let land = poses.get(claim.pad.component.as_str()).and_then(|pose| {
                    let land =
                        board.footprints.get(&pose.footprint)?.pads.iter().find(|p| p.number == claim.pad.pad)?;
                    Some(transformed_local_point(pose, land.position))
                });
                if let Some(land) = land {
                    claims.by_land.insert(land, number);
                }
                claims.by_pad.insert(claim.pad.clone(), number);
                let at = claim.via.position;
                claims
                    .bins
                    .entry((at.x_nm.div_euclid(CLAIM_BIN_NM), at.y_nm.div_euclid(CLAIM_BIN_NM)))
                    .or_default()
                    .push(number);
                claims.claims.push(claim);
            }
        }
        claims
    }

    /// The claims of a lattice plan.
    #[cfg(test)]
    pub(crate) fn of_plan(board: &PhysicalBoard, plan: &LatticeResult) -> Self {
        SiteClaims::new(board, &plan.lattices, &plan.tracks, &plan.vias)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.claims.is_empty()
    }

    /// The same claims with those of `nets` released.
    pub(crate) fn released<'n>(&self, nets: impl IntoIterator<Item = &'n String>) -> Self {
        let mut claims = self.clone();
        claims.released.extend(nets.into_iter().cloned());
        claims
    }

    /// The site of the ball `pad`, if the lattice gave it one.
    pub(crate) fn site_of(&self, pad: &PadReference) -> Option<&SiteClaim> {
        self.by_pad.get(pad).map(|number| &self.claims[*number])
    }

    /// The site of the ball whose land lies at `land`, if it has one.
    pub(crate) fn site_of_land(&self, land: Point) -> Option<&SiteClaim> {
        self.by_land.get(&land).map(|number| &self.claims[*number])
    }

    /// The claims that still hold against `net`: another net's, not released.
    fn holding<'a>(&'a self, net: &'a str, low: Point, high: Point) -> impl Iterator<Item = &'a SiteClaim> + 'a {
        // A claim's via and stub lie within a dogbone of its via centre.
        let bin = |value: i64| value.div_euclid(CLAIM_BIN_NM);
        let (x0, x1) = (bin(low.x_nm - CLAIM_REACH_NM), bin(high.x_nm + CLAIM_REACH_NM));
        let (y0, y1) = (bin(low.y_nm - CLAIM_REACH_NM), bin(high.y_nm + CLAIM_REACH_NM));
        let mut found: Vec<usize> = Vec::new();
        for x in x0..=x1 {
            for y in y0..=y1 {
                found.extend(self.bins.get(&(x, y)).into_iter().flatten());
            }
        }
        found.sort_unstable();
        found.dedup();
        found
            .into_iter()
            .map(|number| &self.claims[number])
            .filter(move |claim| claim.net != net && !self.released.contains(&claim.net))
    }

    fn spans(&self, via: &Via, layer: CopperLayer) -> bool {
        let position = |layer: CopperLayer| self.layers.iter().position(|item| *item == layer);
        match (position(via.from_layer), position(via.to_layer), position(layer)) {
            (Some(a), Some(b), Some(at)) => (a.min(b)..=a.max(b)).contains(&at),
            _ => true,
        }
    }

    /// Whether a via of `net` at `at` may be placed. A via launched from the
    /// land at `land` of a ball with a site stands on that site only. Any
    /// other via keeps clearance (and hole clearance) from every site and
    /// stub held for another net.
    pub(crate) fn admits_via(&self, land: Option<Point>, net: &str, at: Point, size: i64, drill: i64) -> bool {
        if let Some(own) = land.and_then(|land| self.site_of_land(land)).filter(|own| own.net == net) {
            let (dx, dy) = (i128::from(own.via.position.x_nm - at.x_nm), i128::from(own.via.position.y_nm - at.y_nm));
            return dx * dx + dy * dy <= i128::from(SAME_SITE_NM) * i128::from(SAME_SITE_NM);
        }
        let (radius, hole) = (size.div_euclid(2), drill.div_euclid(2));
        self.holding(net, at, at).all(|claim| {
            let (other, other_hole) = (claim.via.size_nm.div_euclid(2), claim.via.drill_nm.div_euclid(2));
            let p = claim.via.position;
            capsules_clear(at, at, radius, p, p, other, self.clearance_nm)
                && capsules_clear(at, at, hole, p, p, other, self.hole_clearance_nm)
                && capsules_clear(at, at, radius, p, p, other_hole, self.hole_clearance_nm)
                && claim.stubs.iter().all(|stub| {
                    capsules_clear(at, at, radius, stub.start, stub.end, stub.width_nm.div_euclid(2), self.clearance_nm)
                        && capsules_clear(
                            at,
                            at,
                            hole,
                            stub.start,
                            stub.end,
                            stub.width_nm.div_euclid(2),
                            self.hole_clearance_nm,
                        )
                })
        })
    }

    /// Whether `track` keeps clearance from every site and stub held for
    /// another net on its layer (and the hole clearance from their drills).
    pub(crate) fn admits_track(&self, track: &TrackSegment) -> bool {
        let low = Point::new(track.start.x_nm.min(track.end.x_nm), track.start.y_nm.min(track.end.y_nm));
        let high = Point::new(track.start.x_nm.max(track.end.x_nm), track.start.y_nm.max(track.end.y_nm));
        let half = track.width_nm.div_euclid(2);
        self.holding(&track.net, low, high).all(|claim| {
            let p = claim.via.position;
            (!self.spans(&claim.via, track.layer)
                || capsules_clear(
                    track.start,
                    track.end,
                    half,
                    p,
                    p,
                    claim.via.size_nm.div_euclid(2),
                    self.clearance_nm,
                ))
                && capsules_clear(
                    track.start,
                    track.end,
                    half,
                    p,
                    p,
                    claim.via.drill_nm.div_euclid(2),
                    self.hole_clearance_nm,
                )
                && claim.stubs.iter().filter(|stub| stub.layer == track.layer).all(|stub| {
                    capsules_clear(
                        track.start,
                        track.end,
                        half,
                        stub.start,
                        stub.end,
                        stub.width_nm.div_euclid(2),
                        self.clearance_nm,
                    )
                })
        })
    }

    /// `admits_track` for every piece of `path`.
    pub(crate) fn admits_path(&self, path: &[TrackSegment]) -> bool {
        path.iter().all(|track| self.admits_track(track))
    }
}

thread_local! {
    static SITE_CLAIMS: std::cell::RefCell<Option<std::rc::Rc<SiteClaims>>> = const { std::cell::RefCell::new(None) };
}

/// While it lives, the fan-out allocators (ordinary escapes, the cross-layer
/// decoupling proposal, plane contacts) take ball sites from `claims`; when
/// dropped, what was in use before is restored. `None`: no lattice plan, and
/// every allocator chooses its own sites as before.
pub(crate) struct SiteClaimsInUse {
    previous: Option<std::rc::Rc<SiteClaims>>,
}

impl Drop for SiteClaimsInUse {
    fn drop(&mut self) {
        let previous = self.previous.take();
        SITE_CLAIMS.with(|cell| *cell.borrow_mut() = previous);
    }
}

pub(crate) fn use_site_claims(claims: Option<SiteClaims>) -> SiteClaimsInUse {
    let claims = claims.filter(|claims| !claims.is_empty()).map(std::rc::Rc::new);
    let previous = SITE_CLAIMS.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), claims));
    SiteClaimsInUse { previous }
}

/// The claims in use, if any.
pub(crate) fn site_claims() -> Option<std::rc::Rc<SiteClaims>> {
    SITE_CLAIMS.with(|cell| cell.borrow().clone())
}

#[derive(Default)]
pub(crate) struct RetainedSignalAccesses {
    pub accesses: IndexMap<PadReference, crate::pin_escape::RoutingAccess>,
    pub pending: Vec<String>,
}

/// Handoff the original, admitted inner-ball signal launches to area routing.
/// Ownership comes from the producer's exact ranges and prefix contribution;
/// proximity to a ball or a matching net name is never removal/port authority.
pub(crate) fn retained_signal_accesses(
    board: &PhysicalBoard,
    packages: &[PackageLattice],
    tracks: &[TrackSegment],
    vias: &[Via],
    prefix: &crate::fixed_prefix::AdmittedFixedPrefix,
) -> Result<RetainedSignalAccesses> {
    use crate::fixed_prefix::FixedPrefixRole;
    let mut result = RetainedSignalAccesses::default();
    let clearance = RoutingClearanceIndex::new(board)?;
    for package in packages {
        for site in &package.sites {
            if !package.coverage.iter().any(|c| c.pad == site.pad && c.mandatory_inner)
                || board.zones.iter().any(|zone| zone.net == site.net)
                || board.net_routing_rules.iter().any(|rule| rule.net == site.net && rule.kind != RouteKind::General)
            {
                continue;
            }
            let Some(via) = vias.get(site.via_occurrence) else {
                result.pending.push(format!("{}: missing producer via occurrence", site.pad));
                continue;
            };
            let Some(path) = tracks.get(site.track_range.clone()).filter(|path| !path.is_empty()) else {
                result.pending.push(format!("{}: missing producer path occurrences", site.pad));
                continue;
            };
            let owned = prefix.contributions().iter().any(|part| {
                part.role == FixedPrefixRole::ViaLattice
                    && part.vias.contains(via)
                    && path.iter().all(|track| part.tracks.contains(track))
            });
            if !owned
                || prefix.missing_copper_occurrences(board) != (0, 0)
                || board.vias.iter().filter(|item| *item == via).count() != 1
                || path.iter().any(|track| board.tracks.iter().filter(|item| *item == track).count() != 1)
            {
                result.pending.push(format!("{}: retained launch ownership or occurrences unresolved", site.pad));
                continue;
            }
            let Some(first) = board.stackup.copper_layers.iter().position(|layer| *layer == via.from_layer) else {
                continue;
            };
            let Some(last) = board.stackup.copper_layers.iter().position(|layer| *layer == via.to_layer) else {
                continue;
            };
            let span = &board.stackup.copper_layers[first.min(last)..=first.max(last)];
            let rule = board.net_routing_rules.iter().find(|rule| rule.net == site.net);
            let mut access =
                crate::pin_escape::RoutingAccess::new(site.position, path[0].layer, path[0].start, path.to_vec())?;
            access.via_layers = routing_layers(board, &site.net, rule)
                .into_iter()
                .filter(|layer| *layer != access.layer && span.contains(layer))
                .collect();
            if access.via_layers.is_empty()
                || crate::pin_escape::verified_routing_access(board, &site.pad, &site.net, &access, &clearance)?
                    .is_none()
            {
                result.pending.push(format!("{}: retained launch has no freshly verified continuation", site.pad));
                continue;
            }
            result.accesses.insert(site.pad.clone(), access);
        }
    }
    Ok(result)
}

// Assignment costs: the outward diagonal is free; another diagonal, a cell in
// the outer band (for a signal ball) or outside the array cost extra.
const OTHER_DIAGONAL: i64 = 2;
const BAND: i64 = 4;
const OUTSIDE: i64 = 1;

/// One ball that needs a via: its reference, net, array cell, land position
/// and whether it is a signal ball (kept out of the band).
#[derive(Clone)]
struct Ball {
    reference: PadReference,
    net: String,
    ix: i64,
    iy: i64,
    position: Point,
    signal: bool,
    coverage_index: usize,
    width_nm: i64,
    span: (CopperLayer, CopperLayer, Option<String>),
}

// Pair option costs (E14c): two diagonal neighbours, one site behind the
// other on the way out, a cell another ball can use and a cell that is
// another ball's only candidate.
const DIAGONAL_PAIR: i64 = 1;
const BEHIND: i64 = 2;
const CONTENDED: i64 = 1;
const SOLE: i64 = 8;
/// The most assignments tried for one package's pairs.
const PAIR_NODES: usize = 200_000;

/// A ball of a declared pair, until the pair is decided (E14c).
struct PairMember {
    reference: PadReference,
    net: String,
    /// The partner net.
    partner: String,
    ix: i64,
    iy: i64,
    ring: i64,
    on_surface: bool,
    coverage_index: usize,
    /// The ball it becomes in the candidate pass, or why it cannot take a via.
    ball: std::result::Result<Ball, String>,
}

/// The pairs among `members`: each member of a net that sorts before its
/// partner, with the nearest unmatched ball of the partner net that names it
/// back. The first of each pair is the earlier net, as in the pair plan.
fn pair_members(members: &[PairMember]) -> Vec<(usize, usize)> {
    let mut matched = vec![false; members.len()];
    let mut pairs = Vec::new();
    for (first, member) in members.iter().enumerate() {
        if member.net >= member.partner {
            continue;
        }
        let nearest = (0..members.len())
            .filter(|other| {
                !matched[*other] && members[*other].net == member.partner && members[*other].partner == member.net
            })
            .min_by_key(|other| {
                let (dx, dy) = (members[*other].ix - member.ix, members[*other].iy - member.iy);
                (dx * dx + dy * dy, *other)
            });
        if let Some(second) = nearest {
            matched[first] = true;
            matched[second] = true;
            pairs.push((first, second));
        }
    }
    pairs
}

/// Two neighbouring candidate cells for the two balls of a pair, both
/// checked exactly against the board and against each other.
struct PairOption {
    cells: [(i64, i64); 2],
    sites: [Point; 2],
    preferred: [bool; 2],
    cost: i64,
}

/// The pair sites of one package: most pairs given an option, then least
/// total cost, no cell used twice, within `PAIR_NODES` tried assignments.
/// `options` are sorted by cost.
fn assign_pairs(options: &[Vec<PairOption>]) -> Vec<Option<usize>> {
    let mut order: Vec<usize> = (0..options.len()).collect();
    order.sort_by_key(|pair| (options[*pair].len(), *pair));
    // The cheapest option of each later pair bounds what it can add.
    let mut rest = vec![0i64; order.len() + 1];
    for depth in (0..order.len()).rev() {
        rest[depth] = rest[depth + 1] + options[order[depth]].first().map_or(0, |option| option.cost);
    }
    struct Search<'a> {
        options: &'a [Vec<PairOption>],
        order: &'a [usize],
        rest: &'a [i64],
        used: IndexSet<(i64, i64)>,
        chosen: Vec<Option<usize>>,
        best: Vec<Option<usize>>,
        best_key: (usize, i64),
        nodes: usize,
    }
    impl Search<'_> {
        fn run(&mut self, depth: usize, skipped: usize, cost: i64) {
            if (skipped, cost + self.rest[depth]) >= self.best_key || self.nodes >= PAIR_NODES {
                return;
            }
            self.nodes += 1;
            if depth == self.order.len() {
                self.best_key = (skipped, cost);
                self.best = self.chosen.clone();
                return;
            }
            let pair = self.order[depth];
            for (number, option) in self.options[pair].iter().enumerate() {
                if option.cells.iter().any(|cell| self.used.contains(cell)) {
                    continue;
                }
                self.used.extend(option.cells);
                self.chosen[pair] = Some(number);
                self.run(depth + 1, skipped, cost + option.cost);
                for cell in &option.cells {
                    self.used.swap_remove(cell);
                }
            }
            self.chosen[pair] = None;
            self.run(depth + 1, skipped + 1, cost);
        }
    }
    let mut search = Search {
        options,
        order: &order,
        rest: &rest,
        used: IndexSet::new(),
        chosen: vec![None; options.len()],
        best: vec![None; options.len()],
        best_key: (usize::MAX, i64::MAX),
        nodes: 0,
    };
    search.run(0, 0, 0);
    search.best
}

/// The most single-ball flows the pair repair runs for one package.
const REPAIR_FLOWS: usize = 256;

/// A ball's legal candidate cells: (cell, site, cost, outward diagonal).
type Candidate = ((i64, i64), Point, i64, bool);

/// The min-cost assignment of the balls without a partner to the cells
/// `held` leaves free (one via per cell): per ball its cell, site and
/// whether it is the outward diagonal.
fn single_assignment(
    candidates: &[Vec<Candidate>],
    pair_of: &[Option<usize>],
    cells: &IndexMap<(i64, i64), usize>,
    held: &IndexSet<(i64, i64)>,
) -> Vec<Option<((i64, i64), Point, bool)>> {
    let balls = candidates.len();
    let mut flow = MinCostFlow::new(2 + balls + cells.len());
    let (source, sink) = (0, 1);
    let mut edges: Vec<Vec<(usize, (i64, i64), Point, bool)>> = Vec::new();
    for (number, options) in candidates.iter().enumerate() {
        flow.add(source, 2 + number, 1, 0);
        if pair_of[number].is_some() {
            edges.push(Vec::new());
            continue;
        }
        edges.push(
            options
                .iter()
                .filter(|(cell, ..)| !held.contains(cell))
                .map(|&(cell, site, cost, preferred)| {
                    (flow.add(2 + number, 2 + balls + cells[&cell], 1, cost), cell, site, preferred)
                })
                .collect(),
        );
    }
    for &number in cells.values() {
        flow.add(2 + balls + number, sink, 1, 0);
    }
    flow.run(source, sink);
    (0..balls)
        .map(|number| {
            edges[number]
                .iter()
                .find(|(edge, _, _, _)| flow.edge_flow(2 + number, *edge) != 0)
                .map(|&(_, cell, site, preferred)| (cell, site, preferred))
        })
        .collect()
}

/// `REF.PAD`.
fn pad_name(pad: &PadReference) -> String {
    format!("{}.{}", pad.component, pad.pad)
}

/// The via a ball's dogbone ends in at `site`.
fn site_via(ball: &Ball, site: Point, size: i64, drill: i64) -> Via {
    Via {
        net: ball.net.clone(),
        position: site,
        size_nm: size,
        drill_nm: drill,
        from_layer: ball.span.0,
        to_layer: ball.span.1,
        technology: ball.span.2.clone(),
        finish: "standard".to_owned(),
    }
}

/// Whether the vias and stubs of a pair's two members keep clear of each
/// other by the checks `can_via` and `can_track` make: each via against the
/// other's copper and drill (`via_clears_pads`), each stub against the other's
/// copper. Each member was checked against the board already.
fn members_clear(
    index: &RoutingClearanceIndex<'_>,
    first: &(Via, Vec<TrackSegment>),
    second: &(Via, Vec<TrackSegment>),
) -> Result<bool> {
    for ((via, stubs), (other, other_stubs)) in [(first, second), (second, first)] {
        let overlay = index.contact_overlay(other_stubs, Some(other))?;
        let hole = crate::routing_clearance::DrilledHole {
            net: other.net.clone(),
            position: other.position,
            radius_nm: other.drill_nm.div_euclid(2),
            locked: false,
            reusable: true,
            span: Some((other.from_layer, other.to_layer)),
            occurrence: String::new(),
        };
        if !index.via_clears_pads(via, &overlay, std::slice::from_ref(&hole))? {
            return Ok(false);
        }
        for stub in stubs {
            if !index.track_clears_overlay(stub, &overlay)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(crate) fn requested_width(board: &PhysicalBoard, rule: Option<&NetRoutingRule>) -> i64 {
    rule.and_then(|rule| rule.width_nm)
        .filter(|width| *width != 0)
        .unwrap_or(board.rules.default_track_width_nm)
        .max(board.rules.minimum_track_width_nm)
}

fn coupled(rule: Option<&NetRoutingRule>) -> bool {
    rule.is_some_and(|rule| rule.kind == RouteKind::Differential || rule.differential_partner.is_some())
}

fn via_count(board: &PhysicalBoard, net: &str) -> i64 {
    board.vias.iter().filter(|via| via.net == net).count() as i64
}

/// This verifies only explicit source copper. A pad binding or coordinate alone
/// is not evidence, and a duplicate barrel at one coordinate is ambiguous.
#[allow(clippy::too_many_arguments)]
fn source_launch(
    board: &PhysicalBoard,
    source_index: &RoutingClearanceIndex<'_>,
    pose: &Placement,
    land: &FootprintPad,
    net: &str,
    side: CopperLayer,
    rule: Option<&NetRoutingRule>,
    destinations: &[CopperLayer],
) -> Result<Option<BallSiteStatus>> {
    Ok(verified_via_launch(board, source_index, pose, land, net, side, rule, destinations)?.map(|launch| {
        BallSiteStatus::ExistingSourceLaunch {
            via_occurrence: launch.via_occurrence,
            track_occurrences: launch.track_occurrences,
        }
    }))
}

pub(crate) fn stub_pieces(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    net: &str,
    start: Point,
    end: Point,
    width: i64,
    layer: CopperLayer,
) -> Result<Option<Vec<TrackSegment>>> {
    let pieces = index.route_pieces(net, start, end, width, layer)?;
    for piece in &pieces {
        if piece.width_nm < board.rules.minimum_track_width_nm
            || !track_inside_board(board, piece.start, piece.end, piece.width_nm)?
            || !index.can_track(net, piece.start, piece.end, piece.width_nm, layer)?
        {
            return Ok(None);
        }
    }
    Ok(Some(pieces))
}

/// What `stub_pieces` refuses the stub for, piece by piece (diagnostics only).
fn stub_blockers(
    board: &PhysicalBoard,
    index: &RoutingClearanceIndex<'_>,
    net: &str,
    start: Point,
    end: Point,
    width: i64,
    layer: CopperLayer,
) -> Result<Vec<SiteBlocker>> {
    let mut found = Vec::new();
    for piece in index.route_pieces(net, start, end, width, layer)? {
        if piece.width_nm < board.rules.minimum_track_width_nm {
            found.push(SiteBlocker::MinimumWidth);
            continue;
        }
        if !track_inside_board(board, piece.start, piece.end, piece.width_nm)? {
            found.push(SiteBlocker::BoardEdge);
        }
        found.extend(index.track_site_blockers(&piece)?);
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// `plan_via_lattices(board, surface=..., surface_rings=2, band_rings=...)`:
/// one via site per ball that needs one, for every full ball grid. `surface`
/// (from `plan_array_escapes`) may select outer signal balls for surface
/// policy only. It cannot waive an inner ball's local dogbone requirement.
pub fn plan_via_lattices(
    board: &PhysicalBoard,
    surface: Option<&IndexSet<PadReference>>,
    surface_rings: i64,
    band_rings: i64,
) -> Result<LatticeResult> {
    plan_via_lattices_without(board, surface, surface_rings, band_rings, &IndexSet::new())
}

/// `plan_via_lattices` with the pads of the `deferred` components (known,
/// SMD only) left out of the obstacles: the sites the balls would take if
/// those parts were not there. Their pads stay in the board; nothing else
/// changes.
pub fn plan_via_lattices_without(
    board: &PhysicalBoard,
    surface: Option<&IndexSet<PadReference>>,
    surface_rings: i64,
    band_rings: i64,
    deferred: &IndexSet<String>,
) -> Result<LatticeResult> {
    let rules: IndexMap<&str, _> = board.net_routing_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let net_of: IndexMap<&PadReference, &str> =
        board.nets.iter().flat_map(|net| net.pads.iter().map(move |pad| (pad, net.name.as_str()))).collect();
    let supplies = crate::escape_plan::ball_grid_supply_nets(board)?;
    let owned = macro_owned_pads(board);
    let bins = crate::nm_from_mm(2);
    let source_index = RoutingClearanceIndex::with_bin_size(board, bins, deferred)?;
    let mut index = RoutingClearanceIndex::with_bin_size(board, bins, deferred)?;
    let (size, drill) = (board.rules.default_via_size_nm, board.rules.default_via_drill_nm);
    let mut via_counts: IndexMap<String, i64> = IndexMap::new();
    for via in &board.vias {
        *via_counts.entry(via.net.clone()).or_default() += 1;
    }
    let mut taken: IndexSet<Point> = board.vias.iter().map(|via| via.position).collect();
    // The vias of the pair sites: held in the index, not emitted as copper.
    let mut held: Vec<Via> = Vec::new();
    let (mut lattices, mut tracks, mut vias) = (Vec::new(), Vec::new(), Vec::new());
    let mut poses: Vec<_> = board.placements.iter().collect();
    poses.sort_by(|a, b| a.reference.cmp(&b.reference));
    // Where every ball of a net lies in its grid and whether it may stay on
    // the surface there, by component: a pair between two ball grids changes
    // layer inside a grid at both ends or at neither (E16).
    let mut grid_ends: IndexMap<&str, Vec<(&str, i64, bool, i64)>> = IndexMap::new();
    for pose in &poses {
        let Ok(Some(array)) = ball_grid(board, &pose.reference) else { continue };
        let (nx, ny) = (array.xs_nm.len() as i64, array.ys_nm.len() as i64);
        for land in board.footprints[&pose.footprint].pads.iter().filter(|land| array.balls.contains(&land.number)) {
            let reference = PadReference { component: pose.reference.clone(), pad: land.number.clone() };
            let (Some(&net), Some((ix, iy))) = (net_of.get(&reference), array.index(land.position)) else { continue };
            let (ix, iy) = (ix as i64, iy as i64);
            let ring = ix.min(iy).min(nx - 1 - ix).min(ny - 1 - iy);
            let on_surface = ring < surface_rings.max(0) && surface.is_none_or(|surface| surface.contains(&reference));
            grid_ends.entry(net).or_default().push((
                pose.reference.as_str(),
                ring,
                on_surface,
                array.pitch_nm - array.land_diameter_nm,
            ));
        }
    }
    // Whether the pair of `first` and `second` takes vias at another grid than `here`.
    let vias_elsewhere = |here: &str, first: &str, second: &str| -> bool {
        let ends = |net: &str| grid_ends.get(net).into_iter().flatten().filter(move |end| end.0 != here);
        ends(first).any(|a| {
            ends(second).filter(|b| b.0 == a.0).any(|b| {
                let between =
                    rules.get(first).is_some_and(|rule| crate::escape_plan::pair_between_pads(board, rule, a.3));
                !(a.2 && b.2 && ((a.1 == 0 && b.1 == 0) || between))
            })
        })
    };
    for pose in poses {
        // `ball_grid` raising ValueError means no array.
        let array = match ball_grid(board, &pose.reference) {
            Ok(Some(array)) => array,
            Ok(None) | Err(crate::unified_error::Error::Value(_)) => continue,
            Err(error) => return copper_pcb::not_implemented(&error.crash_line()),
        };
        let side = if pose.side == BoardSide::Front { CopperLayer::Front } else { CopperLayer::Back };
        let (nx, ny) = (array.xs_nm.len() as i64, array.ys_nm.len() as i64);
        let half = array.pitch_nm.div_euclid(2);
        let mut lands: Vec<_> =
            board.footprints[&pose.footprint].pads.iter().filter(|land| array.balls.contains(&land.number)).collect();
        lands.sort_by(|a, b| a.number.cmp(&b.number));
        let mut balls: Vec<Ball> = Vec::new();
        let mut members: Vec<PairMember> = Vec::new();
        let mut coverage = Vec::new();
        for land in lands {
            let reference = PadReference { component: pose.reference.clone(), pad: land.number.clone() };
            let Some(&net) = net_of.get(&reference) else { continue };
            let rule = rules.get(net).copied();
            let supply = supplies.contains(net);
            let allowed = routing_layers(board, net, rule);
            let declared = rule
                .filter(|rule| !rule.allowed_layers.is_empty())
                .map(|rule| rule.allowed_layers.as_slice())
                .unwrap_or(&board.stackup.copper_layers);
            // Physical contact destinations differ from track availability
            // under today's host planes. Requiring the future island now
            // would make accepted-site-driven island planning circular.
            let destinations = if supply { declared } else { &allowed };
            let pending_plane_layers = if supply {
                declared.iter().filter(|layer| **layer != side && !allowed.contains(layer)).copied().collect()
            } else {
                Vec::new()
            };
            let (ix, iy) = array.index(land.position).expect("a ball on its grid");
            let (ix, iy) = (ix as i64, iy as i64);
            let ring = ix.min(iy).min(nx - 1 - ix).min(ny - 1 - iy);
            let mandatory_inner = ring >= surface_rings.max(0);
            let on_surface = !mandatory_inner
                && match surface {
                    Some(surface) => surface.contains(&reference),
                    None => true,
                };
            let coverage_index = coverage.len();
            coverage.push(BallCoverage {
                pad: reference.clone(),
                net: net.to_owned(),
                ring,
                mandatory_inner,
                pending_plane_layers,
                status: BallSiteStatus::Pending("not planned".to_owned()),
                rejections: Vec::new(),
            });
            if board.nets.iter().filter(|net| net.pads.contains(&reference)).count() != 1 {
                coverage[coverage_index].status =
                    BallSiteStatus::Pending("ambiguous electrical pad binding".to_owned());
                continue;
            }
            if let Some(status) = source_launch(board, &source_index, pose, land, net, side, rule, destinations)? {
                coverage[coverage_index].status = status;
                continue;
            }
            // A ball of a declared pair is decided with its partner (E14c).
            let partner = rule
                .filter(|_| !supply && coupled(rule))
                .and_then(|rule| rule.differential_partner.clone())
                .filter(|partner| partner != net);
            if !supply && on_surface && partner.is_none() {
                coverage[coverage_index].status = BallSiteStatus::SurfacePolicy;
                continue;
            }
            let reason = if !declared.contains(&side) {
                Some("pad-face layer excluded by source rule")
            } else if coupled(rule) && partner.is_none() {
                Some("coupled launch qualification unsupported")
            } else if owned.contains(&reference) {
                Some("macro-owned pad has no verified rule-qualified source dogbone")
            } else if !declared.iter().any(|layer| *layer != side) {
                Some("no declared off-surface destination")
            } else if !allowed.contains(&side) || !destinations.iter().any(|layer| *layer != side) {
                Some("declared routing layer reserved by current plane")
            } else if rule.and_then(|rule| rule.max_vias).is_some_and(|maximum| via_count(board, net) >= maximum) {
                Some("via budget exhausted")
            } else if rule
                .is_some_and(|rule| rule.maximum_stub_length_nm.is_some() || rule.maximum_uncoupled_length_nm.is_some())
            {
                Some("local stub or uncoupled topology qualification unsupported")
            } else {
                None
            };
            let span = destinations
                .iter()
                .filter(|layer| **layer != side)
                .find_map(|layer| physical_via_span(board, side, *layer));
            let blocked = match (reason, &span) {
                (Some(reason), _) => Some(reason.to_owned()),
                (None, None) => Some("no legal via technology".to_owned()),
                (None, Some(_)) => None,
            };
            let ball = span.map(|span| Ball {
                reference: reference.clone(),
                net: net.to_owned(),
                ix,
                iy,
                position: land.position,
                signal: !supply,
                coverage_index,
                width_nm: requested_width(board, rule),
                span,
            });
            if let Some(partner) = partner {
                members.push(PairMember {
                    reference,
                    net: net.to_owned(),
                    partner,
                    ix,
                    iy,
                    ring,
                    on_surface,
                    coverage_index,
                    ball: match blocked {
                        Some(reason) => Err(reason),
                        None => Ok(ball.expect("a via span")),
                    },
                });
                continue;
            }
            if let Some(reason) = blocked {
                coverage[coverage_index].status = BallSiteStatus::Pending(reason);
                continue;
            }
            balls.push(ball.expect("a via span"));
        }
        // Pairs (E14c): both members take a via (split and re-pair) unless
        // both may stay on the surface and the pair leaves there coupled: two
        // balls of the outer ring, or a pair that passes between two pads.
        // A pair that takes vias at another ball grid takes them here too (E16).
        let pad_gap = array.pitch_nm - array.land_diameter_nm;
        let mut pairs: Vec<[usize; 2]> = Vec::new();
        let mut surface_fallback: IndexSet<usize> = IndexSet::new();
        for (first, second) in pair_members(&members) {
            let (a, b) = (&members[first], &members[second]);
            let surface = a.on_surface
                && b.on_surface
                && ((a.ring == 0 && b.ring == 0)
                    || rules
                        .get(a.net.as_str())
                        .is_some_and(|rule| crate::escape_plan::pair_between_pads(board, rule, pad_gap)));
            // The other end takes vias in its grid: so does this one, and the
            // pair changes layer nowhere between the two. Without a pair of
            // sites here it stays on the surface after all.
            let both_ends =
                surface && a.ball.is_ok() && b.ball.is_ok() && vias_elsewhere(&pose.reference, &a.net, &b.net);
            if both_ends {
                surface_fallback.extend([a.coverage_index, b.coverage_index]);
            }
            let surface = surface && !both_ends;
            if surface {
                for member in [a, b] {
                    coverage[member.coverage_index].status = BallSiteStatus::SurfacePolicy;
                }
                continue;
            }
            match (&a.ball, &b.ball) {
                (Ok(first_ball), Ok(second_ball)) => {
                    pairs.push([balls.len(), balls.len() + 1]);
                    balls.push(first_ball.clone());
                    balls.push(second_ball.clone());
                }
                _ => {
                    for (member, other) in [(a, b), (b, a)] {
                        let reason = match (&member.ball, &other.ball) {
                            (Err(reason), _) => reason.clone(),
                            (Ok(_), Err(reason)) => {
                                format!("coupled partner {} cannot take a via: {reason}", pad_name(&other.reference))
                            }
                            (Ok(_), Ok(_)) => unreachable!("one member is blocked"),
                        };
                        coverage[member.coverage_index].status = BallSiteStatus::Pending(reason);
                    }
                }
            }
        }
        for member in &members {
            if coverage[member.coverage_index].status == BallSiteStatus::Pending("not planned".to_owned())
                && !pairs.iter().flatten().any(|ball| balls[*ball].coverage_index == member.coverage_index)
            {
                coverage[member.coverage_index].status = match &member.ball {
                    _ if member.on_surface => BallSiteStatus::SurfacePolicy,
                    Err(reason) => BallSiteStatus::Pending(reason.clone()),
                    Ok(_) => BallSiteStatus::Pending("coupled partner has no plannable ball in this grid".to_owned()),
                };
            }
        }
        let pair_of: Vec<Option<usize>> =
            (0..balls.len()).map(|ball| pairs.iter().position(|pair| pair.contains(&ball))).collect();
        // Candidate cells per ball, each checked exactly (via and stub).
        let mut cells: IndexMap<(i64, i64), usize> = IndexMap::new();
        let mut candidates: Vec<Vec<((i64, i64), Point, i64, bool)>> = Vec::new();
        let mut candidate_reasons = Vec::new();
        // Per ball: its four candidate cells in order, and the refused ones (diagnostics).
        let mut candidate_cells: Vec<Vec<(i64, i64)>> = Vec::new();
        let mut refused: Vec<Vec<CellRejection>> = Vec::new();
        for ball in &balls {
            let sx = if 2 * ball.ix < nx - 1 { -1 } else { 1 };
            let sy = if 2 * ball.iy < ny - 1 { -1 } else { 1 };
            let start = transformed_local_point(pose, ball.position);
            let mut options = Vec::new();
            let mut missing_return = false;
            let mut order = Vec::new();
            let mut rejections = Vec::new();
            for (dx, dy) in [(sx, sy), (sx, -sy), (-sx, sy), (-sx, -sy)] {
                let cell = (ball.ix - i64::from(dx < 0), ball.iy - i64::from(dy < 0));
                order.push(cell);
                let outside = !((0..=nx - 2).contains(&cell.0) && (0..=ny - 2).contains(&cell.1));
                let site = transformed_local_point(
                    pose,
                    Point { x_nm: ball.position.x_nm + dx * half, y_nm: ball.position.y_nm + dy * half },
                );
                let mut refuse = |reason: CellRefusal, blockers: Vec<SiteBlocker>| {
                    rejections.push(CellRejection { cell, site, reason, blockers });
                };
                if outside && ball.signal {
                    // A signal ball that leaves the array does so on the surface.
                    refuse(CellRefusal::SignalOutsideArray, Vec::new());
                    continue;
                }
                let band = !outside && cell.0.min(cell.1).min(nx - 2 - cell.0).min(ny - 2 - cell.1) < band_rings;
                let via = Via {
                    net: ball.net.clone(),
                    position: site,
                    size_nm: size,
                    drill_nm: drill,
                    from_layer: ball.span.0,
                    to_layer: ball.span.1,
                    technology: ball.span.2.clone(),
                    finish: "standard".to_owned(),
                };
                if taken.contains(&site) {
                    let present = board.vias.iter().chain(&vias).chain(&held).filter(|item| item.position == site);
                    let mut holders: Vec<SiteBlocker> = present
                        .map(|item| SiteBlocker::Via { net: item.net.clone(), at: (site.x_nm, site.y_nm) })
                        .collect();
                    holders.sort();
                    holders.dedup();
                    refuse(CellRefusal::ViaPresent, holders);
                    continue;
                }
                if !via_inside_board(board, site, size)? {
                    refuse(CellRefusal::OutsideBoard, vec![SiteBlocker::BoardEdge]);
                    continue;
                }
                if !index.can_via(&ball.net, site, size, ball.span.0, ball.span.1, Some(drill), false, None)? {
                    refuse(CellRefusal::ViaBlocked, index.via_site_blockers(&via)?);
                    continue;
                }
                if stub_pieces(board, &index, &ball.net, start, site, ball.width_nm, side)?.is_none() {
                    refuse(
                        CellRefusal::StubBlocked,
                        stub_blockers(board, &index, &ball.net, start, site, ball.width_nm, side)?,
                    );
                    continue;
                }
                if !existing_returns_permit(board, rules.get(ball.net.as_str()).copied(), &via) {
                    missing_return = true;
                    refuse(CellRefusal::ReturnVia, Vec::new());
                    continue;
                }
                let preferred = (dx, dy) == (sx, sy);
                let cost = (if preferred { 0 } else { OTHER_DIAGONAL })
                    + (if band && ball.signal { BAND } else { 0 })
                    + (if outside { OUTSIDE } else { 0 });
                options.push((cell, site, cost, preferred));
                let next = cells.len();
                cells.entry(cell).or_insert(next);
            }
            candidate_reasons.push(if missing_return {
                "required existing return via unavailable"
            } else {
                "no legal site"
            });
            candidates.push(options);
            candidate_cells.push(order);
            refused.push(rejections);
        }
        // Pairs first (E14c). A pair needs two neighbouring cells at once,
        // which one unit of flow per ball cannot express, so the pairs of the
        // package take their cell pairs in one exact assignment (most pairs,
        // then least cost), and the other balls share the remaining cells by
        // the flow. A cell another ball can use costs a pair more, a cell that
        // is some ball's only candidate much more.
        let mut wanted: IndexMap<(i64, i64), i64> = IndexMap::new();
        for (number, options) in candidates.iter().enumerate() {
            if pair_of[number].is_none() {
                for &(cell, ..) in options {
                    *wanted.entry(cell).or_default() += if options.len() == 1 { SOLE } else { CONTENDED };
                }
            }
        }
        let mut pair_options: Vec<Vec<PairOption>> = Vec::new();
        for &[a, b] in &pairs {
            let (first, second) = (&balls[a], &balls[b]);
            // The pair's outward direction, in doubled ball steps from the grid centre.
            let outward = (first.ix + second.ix - (nx - 1), first.iy + second.iy - (ny - 1));
            let mut copper: IndexMap<(usize, (i64, i64)), Option<(Via, Vec<TrackSegment>)>> = IndexMap::new();
            let mut options = Vec::new();
            for &(cell_a, site_a, cost_a, preferred_a) in &candidates[a] {
                for &(cell_b, site_b, cost_b, preferred_b) in &candidates[b] {
                    let (dx, dy) = (cell_b.0 - cell_a.0, cell_b.1 - cell_a.1);
                    if (dx, dy) == (0, 0) || dx.abs() > 1 || dy.abs() > 1 {
                        continue;
                    }
                    for (member, cell, site) in [(a, cell_a, site_a), (b, cell_b, site_b)] {
                        if !copper.contains_key(&(member, cell)) {
                            let ball = &balls[member];
                            let start = transformed_local_point(pose, ball.position);
                            let stubs = stub_pieces(board, &index, &ball.net, start, site, ball.width_nm, side)?;
                            copper
                                .insert((member, cell), stubs.map(|stubs| (site_via(ball, site, size, drill), stubs)));
                        }
                    }
                    let (Some(Some(first_copper)), Some(Some(second_copper))) =
                        (copper.get(&(a, cell_a)), copper.get(&(b, cell_b)))
                    else {
                        continue;
                    };
                    if !members_clear(&index, first_copper, second_copper)? {
                        continue;
                    }
                    // Members side by side across the way out run the same
                    // length; one behind the other, or diagonal, less so.
                    let shape = if dx != 0 && dy != 0 {
                        DIAGONAL_PAIR
                    } else if match outward.0.abs().cmp(&outward.1.abs()) {
                        std::cmp::Ordering::Greater => dy == 0,
                        std::cmp::Ordering::Less => dx == 0,
                        std::cmp::Ordering::Equal => false,
                    } {
                        BEHIND
                    } else {
                        0
                    };
                    let contention =
                        wanted.get(&cell_a).copied().unwrap_or(0) + wanted.get(&cell_b).copied().unwrap_or(0);
                    options.push(PairOption {
                        cells: [cell_a, cell_b],
                        sites: [site_a, site_b],
                        preferred: [preferred_a, preferred_b],
                        cost: cost_a + cost_b + shape + contention,
                    });
                }
            }
            options.sort_by_key(|option| option.cost);
            pair_options.push(options);
        }
        let mut chosen = assign_pairs(&pair_options);
        // Repair: a pair that holds a cell an unsited single ball could use
        // moves to another of its options when that sites more single balls.
        let mut flows = 0;
        'repair: loop {
            let holding: IndexMap<(i64, i64), usize> = chosen
                .iter()
                .enumerate()
                .filter_map(|(pair, option)| option.map(|option| (pair, &pair_options[pair][option])))
                .flat_map(|(pair, option)| option.cells.map(|cell| (cell, pair)))
                .collect();
            let held: IndexSet<(i64, i64)> = holding.keys().copied().collect();
            let planned = single_assignment(&candidates, &pair_of, &cells, &held);
            let sited = planned.iter().flatten().count();
            let mut suspects: IndexSet<usize> = IndexSet::new();
            for (number, options) in candidates.iter().enumerate() {
                if pair_of[number].is_none() && planned[number].is_none() {
                    suspects.extend(options.iter().filter_map(|(cell, ..)| holding.get(cell).copied()));
                }
            }
            for pair in suspects {
                for (number, option) in pair_options[pair].iter().enumerate() {
                    if chosen[pair] == Some(number)
                        || option.cells.iter().any(|cell| holding.get(cell).is_some_and(|other| *other != pair))
                    {
                        continue;
                    }
                    flows += 1;
                    if flows > REPAIR_FLOWS {
                        break 'repair;
                    }
                    let mut trial = held.clone();
                    for cell in &pair_options[pair][chosen[pair].expect("a holding pair")].cells {
                        trial.swap_remove(cell);
                    }
                    trial.extend(option.cells);
                    if single_assignment(&candidates, &pair_of, &cells, &trial).iter().flatten().count() > sited {
                        chosen[pair] = Some(number);
                        continue 'repair;
                    }
                }
            }
            break;
        }
        // Accepted in pair order, each member checked exactly against the
        // copper accepted so far; an option that fails gives way to the next
        // on cells no accepted pair holds.
        let mut pair_cells: IndexMap<(i64, i64), PadReference> = IndexMap::new();
        let mut pair_sites = Vec::new();
        let mut pair_reasons: Vec<Option<&'static str>> = vec![None; pairs.len()];
        for (number, &[a, b]) in pairs.iter().enumerate() {
            let Some(first_choice) = chosen[number] else {
                pair_reasons[number] = Some("pair sites taken");
                continue;
            };
            let order =
                std::iter::once(first_choice).chain((0..pair_options[number].len()).filter(|o| *o != first_choice));
            let mut accepted = false;
            for option in order {
                let option = &pair_options[number][option];
                if option.cells.iter().any(|cell| pair_cells.contains_key(cell)) {
                    continue;
                }
                let mut copper = Vec::new();
                for (member, site) in [(a, option.sites[0]), (b, option.sites[1])] {
                    let ball = &balls[member];
                    let start = transformed_local_point(pose, ball.position);
                    let stubs = stub_pieces(board, &index, &ball.net, start, site, ball.width_nm, side)?;
                    match stubs {
                        Some(stubs)
                            if !taken.contains(&site)
                                && index.can_via(
                                    &ball.net,
                                    site,
                                    size,
                                    ball.span.0,
                                    ball.span.1,
                                    Some(drill),
                                    false,
                                    None,
                                )? =>
                        {
                            copper.push((site_via(ball, site, size, drill), stubs));
                        }
                        _ => break,
                    }
                }
                if copper.len() != 2 {
                    continue;
                }
                for (slot, (member, (via, stubs))) in [a, b].into_iter().zip(copper).enumerate() {
                    let (ball, partner) = (&balls[member], &balls[if member == a { b } else { a }]);
                    for stub in &stubs {
                        index.add_track(stub.clone(), false, None)?;
                    }
                    index.add_via(via.clone(), false, None)?;
                    taken.insert(via.position);
                    held.push(via.clone());
                    pair_cells.insert(option.cells[slot], ball.reference.clone());
                    pair_sites.push(PairSite {
                        pad: ball.reference.clone(),
                        net: ball.net.clone(),
                        partner: partner.reference.clone(),
                        position: via.position,
                        cell: option.cells[slot],
                        preferred: option.preferred[slot],
                        via,
                        stubs,
                    });
                    coverage[ball.coverage_index].status =
                        BallSiteStatus::PairSite { partner: partner.reference.clone() };
                }
                accepted = true;
                break;
            }
            if !accepted {
                pair_reasons[number] = Some("conflicts with another site");
            }
        }
        let held_cells: IndexSet<(i64, i64)> = pair_cells.keys().copied().collect();
        let assignment = single_assignment(&candidates, &pair_of, &cells, &held_cells);
        let mut sites = Vec::new();
        for (number, ball) in balls.iter().enumerate() {
            if pair_of[number].is_some() {
                continue;
            }
            let chosen = assignment[number];
            let Some((cell, site, preferred)) = chosen else {
                let reason = if candidates[number].is_empty() { candidate_reasons[number] } else { "sites taken" };
                coverage[ball.coverage_index].status = BallSiteStatus::Pending(reason.to_owned());
                continue;
            };
            let via = Via {
                net: ball.net.clone(),
                position: site,
                size_nm: size,
                drill_nm: drill,
                from_layer: ball.span.0,
                to_layer: ball.span.1,
                technology: ball.span.2.clone(),
                finish: "standard".to_owned(),
            };
            // Sites were checked against the board alone; check them against
            // the sites already accepted too (one via per cell is not a proof).
            let rule = rules.get(ball.net.as_str()).copied();
            if rule
                .and_then(|rule| rule.max_vias)
                .is_some_and(|maximum| via_counts.get(&ball.net).copied().unwrap_or(0) >= maximum)
            {
                coverage[ball.coverage_index].status = BallSiteStatus::Pending("via budget exhausted".to_owned());
                continue;
            }
            let stubs = stub_pieces(
                board,
                &index,
                &ball.net,
                transformed_local_point(pose, ball.position),
                site,
                ball.width_nm,
                side,
            )?;
            if taken.contains(&site)
                || !index.can_via(&ball.net, site, size, ball.span.0, ball.span.1, Some(drill), false, None)?
                || stubs.is_none()
            {
                coverage[ball.coverage_index].status =
                    BallSiteStatus::Pending("conflicts with another site".to_owned());
                continue;
            }
            let stubs = stubs.expect("checked pieces");
            if let Some(maximum) = rule.and_then(|rule| rule.max_length_nm) {
                let all: Vec<&TrackSegment> = board
                    .tracks
                    .iter()
                    .chain(tracks.iter())
                    .chain(stubs.iter())
                    .filter(|track| track.net == ball.net)
                    .collect();
                if crate::critical::track_length(&all) > maximum {
                    coverage[ball.coverage_index].status =
                        BallSiteStatus::Pending("local copper exceeds net length budget".to_owned());
                    continue;
                }
            }
            sites.push(LatticeSite {
                pad: ball.reference.clone(),
                net: ball.net.clone(),
                position: site,
                cell,
                preferred,
                track_range: tracks.len()..tracks.len() + stubs.len(),
                via_occurrence: vias.len(),
            });
            for stub in stubs {
                index.add_track(stub.clone(), false, None)?;
                tracks.push(stub);
            }
            index.add_via(via.clone(), false, None)?;
            taken.insert(site);
            vias.push(via);
            *via_counts.entry(ball.net.clone()).or_default() += 1;
            coverage[ball.coverage_index].status = BallSiteStatus::Allocated;
        }
        // Diagnostics: keep the refused cells of the balls left without a
        // site, and for a ball that lost every candidate in the assignment the
        // balls that hold those cells.
        let mut holders: IndexMap<(i64, i64), &PadReference> = assignment
            .iter()
            .zip(&balls)
            .filter_map(|(chosen, ball)| chosen.map(|(cell, _, _)| (cell, &ball.reference)))
            .collect();
        holders.extend(pair_cells.iter().map(|(cell, pad)| (*cell, pad)));
        // A pair left without sites: each member's refused cells, and each
        // legal cell as held by another ball or without a partner cell beside it.
        for (number, &[a, b]) in pairs.iter().enumerate() {
            let Some(failure) = pair_reasons[number] else { continue };
            for (member, other) in [(a, b), (b, a)] {
                let reason = if candidates[member].is_empty() {
                    candidate_reasons[member].to_owned()
                } else if candidates[other].is_empty() {
                    format!("coupled partner {} has no legal site", pad_name(&balls[other].reference))
                } else if pair_options[number].is_empty() {
                    "no legal pair of neighbouring sites".to_owned()
                } else {
                    failure.to_owned()
                };
                coverage[balls[member].coverage_index].status =
                    if surface_fallback.contains(&balls[member].coverage_index) {
                        BallSiteStatus::SurfacePolicy
                    } else {
                        BallSiteStatus::Pending(reason)
                    };
                let mut rejections = std::mem::take(&mut refused[member]);
                for &(cell, site, _, _) in &candidates[member] {
                    let (reason, blockers) = match holders.get(&cell) {
                        Some(pad) => (CellRefusal::SiteTaken, vec![SiteBlocker::Ball { pad: (*pad).clone() }]),
                        None => (CellRefusal::NoPartnerSite, Vec::new()),
                    };
                    rejections.push(CellRejection { cell, site, reason, blockers });
                }
                let order = &candidate_cells[member];
                rejections.sort_by_key(|rejection| order.iter().position(|cell| *cell == rejection.cell));
                coverage[balls[member].coverage_index].rejections = rejections;
            }
        }
        for (number, ball) in balls.iter().enumerate() {
            if pair_of[number].is_some() || !matches!(coverage[ball.coverage_index].status, BallSiteStatus::Pending(_))
            {
                continue;
            }
            let mut rejections = std::mem::take(&mut refused[number]);
            if assignment[number].is_none() {
                for &(cell, site, _, _) in &candidates[number] {
                    let blockers = holders
                        .get(&cell)
                        .map(|pad| vec![SiteBlocker::Ball { pad: (*pad).clone() }])
                        .unwrap_or_default();
                    rejections.push(CellRejection { cell, site, reason: CellRefusal::SiteTaken, blockers });
                }
            }
            let order = &candidate_cells[number];
            rejections.sort_by_key(|rejection| order.iter().position(|cell| *cell == rejection.cell));
            coverage[ball.coverage_index].rejections = rejections;
        }
        let blockers = site_blockers(board, &coverage);
        let unsited = coverage
            .iter()
            .filter_map(|ball| match &ball.status {
                BallSiteStatus::Pending(reason) => Some((ball.pad.clone(), reason.clone())),
                _ => None,
            })
            .collect();
        lattices.push(PackageLattice {
            component: pose.reference.clone(),
            pitch_nm: array.pitch_nm,
            sites,
            pair_sites,
            unsited,
            coverage,
            site_blockers: blockers,
        });
    }
    let mut result = board.clone();
    if !vias.is_empty() {
        result.tracks.extend(tracks.iter().cloned());
        result.vias.extend(vias.iter().cloned());
    }
    Ok(LatticeResult { board: result, lattices, tracks, vias })
}

#[cfg(test)]
#[path = "via_lattice_coverage_tests.rs"]
pub(crate) mod coverage_tests;

#[cfg(test)]
#[path = "via_lattice_pair_tests.rs"]
mod pair_tests;

#[cfg(test)]
#[path = "via_lattice_fanout_tests.rs"]
mod fanout_tests;
