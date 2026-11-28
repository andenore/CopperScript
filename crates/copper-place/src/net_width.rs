//! Declared routing width in placement: a net routed wider than the board's
//! default track takes more routing room per millimetre, so placement pulls
//! it harder and gives its pads the room their track needs.
//!
//! A net's lane is the routing width it is declared with (its widest
//! `width` routing rule, at least the board minimum; the default track width
//! without one) plus its clearance (its rule's clearance, at least the board
//! minimum). Its factor is that lane over the default lane, the default track
//! width plus the minimum clearance (the track pitch the density model and the
//! coarse routing estimate use), and never below one: a 1 mm net at 0.09 mm
//! clearance on a 0.2 mm default track is 1.09 / 0.29 = 3.76 default tracks
//! wide. A net declared narrower than the default counts as an ordinary net.
//!
//! The factor is the one quantity everything below uses:
//!
//! - [`crate::metrics::planning_wirelength`] weights the net's span by it, so
//!   `fast_score`, refinement, escape spacing, row snapping and the candidate
//!   ranking see a wide net's length as the routing area it takes;
//! - the analytical pass multiplies the net's span gradient by it;
//! - density spreading moves a part by the strength over its
//!   [`NetWidths::part_factor`], the mean factor of its connected signal
//!   pads: the look-ahead and the pass's own position weighted one to the
//!   factor less one, so the series parts of a wide path stay near the line
//!   between its ends, and a part with ordinary connections moves as before.
//!
//! Supply-domain nets (`supply` declarations) are pulled by the power-domain
//! term instead ([`crate::power`]), which is normalised per consumer so a
//! large rail does not overwhelm the signals; a width factor on a rail's
//! bounding box would undo that, so their pull factor stays one. Plane nets
//! keep their quartered span. Both still ask for their real lane in the
//! density model ([`crate::density`]): each connected signal pad's routing
//! lane is its net's lane wide, whatever pulls the net.
//!
//! A board whose nets are all declared at or below the default width plans
//! exactly as before.

use indexmap::{IndexMap, IndexSet};

use copper_pcb::board::PhysicalBoard;

/// The routing lane and pull factor of every net, and each part's mean factor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetWidths {
    /// The default lane: default track width plus minimum clearance (nm).
    pub default_lane_nm: i64,
    /// Per board net (in board order), its routing lane (nm); the default
    /// lane for an ordinary net, never below it. Plane nets carry the
    /// default lane.
    pub lanes_nm: Vec<i64>,
    /// Per board net, the lane its pull is weighted by: its routing lane,
    /// the default lane for a supply-domain net.
    pub pull_lanes_nm: Vec<i64>,
    /// Per component with a connected signal pad pulled wider than the
    /// default, the mean pull factor over its connected signal pads (above one).
    pub parts: IndexMap<String, f64>,
}

impl NetWidths {
    pub fn new(board: &PhysicalBoard, plane_nets: &IndexSet<String>) -> Self {
        let rules = &board.rules;
        let default_lane = rules.default_track_width_nm + rules.minimum_clearance_nm;
        let supplies: IndexSet<&str> = board.power_domains.iter().map(|d| d.net.as_str()).collect();
        let (mut lanes, mut pulls) = (Vec::with_capacity(board.nets.len()), Vec::with_capacity(board.nets.len()));
        let mut pads: IndexMap<&str, (usize, i64)> = IndexMap::new();
        for net in &board.nets {
            let plane = plane_nets.contains(&net.name);
            let lane = if plane { default_lane } else { declared_lane(board, &net.name).max(default_lane) };
            let pull = if supplies.contains(net.name.as_str()) { default_lane } else { lane };
            lanes.push(lane);
            pulls.push(pull);
            if plane || net.pads.len() < 2 {
                continue;
            }
            for pad in &net.pads {
                let entry = pads.entry(pad.component.as_str()).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += pull;
            }
        }
        let parts = pads
            .into_iter()
            .filter(|(_, (count, total))| *total > *count as i64 * default_lane)
            .map(|(reference, (count, total))| {
                (reference.to_owned(), total as f64 / (count as f64 * default_lane as f64))
            })
            .collect();
        NetWidths { default_lane_nm: default_lane, lanes_nm: lanes, pull_lanes_nm: pulls, parts }
    }

    /// The net's pull factor: its pull lane over the default lane, at least one.
    pub fn factor(&self, net_index: usize) -> f64 {
        let lane = self.pull_lanes_nm[net_index];
        if lane <= self.default_lane_nm { 1.0 } else { lane as f64 / self.default_lane_nm as f64 }
    }

    /// `span` weighted by the net's pull factor, exactly `span` for an ordinary net.
    pub fn weighted_span(&self, net_index: usize, span: i64) -> i64 {
        let lane = self.pull_lanes_nm[net_index];
        if lane <= self.default_lane_nm {
            span
        } else {
            (i128::from(span) * i128::from(lane)).div_euclid(i128::from(self.default_lane_nm.max(1))) as i64
        }
    }

    /// The part's mean pull factor over its connected signal pads; one for a
    /// part whose connections are all ordinary.
    pub fn part_factor(&self, reference: &str) -> f64 {
        self.parts.get(reference).copied().unwrap_or(1.0)
    }
}

/// The lane a net's routing rules declare: its widest nonzero `width` (the
/// default track width without one), at least the minimum track width, plus
/// its largest nonzero clearance, at least the minimum clearance. A net
/// without either is exactly the default lane.
fn declared_lane(board: &PhysicalBoard, net: &str) -> i64 {
    let rules = &board.rules;
    let (mut width, mut clearance) = (None::<i64>, None::<i64>);
    for rule in board.net_routing_rules.iter().filter(|r| r.net == net) {
        if let Some(w) = rule.width_nm.filter(|w| *w != 0) {
            width = Some(width.map_or(w, |current| current.max(w)));
        }
        if let Some(c) = rule.clearance_nm.filter(|c| *c != 0) {
            clearance = Some(clearance.map_or(c, |current| current.max(c)));
        }
    }
    if width.is_none() && clearance.is_none() {
        return rules.default_track_width_nm + rules.minimum_clearance_nm;
    }
    let width = rules.minimum_track_width_nm.max(width.unwrap_or(rules.default_track_width_nm));
    width + rules.minimum_clearance_nm.max(clearance.unwrap_or(0))
}
