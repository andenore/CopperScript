//! Thermal-relief landings of plane pads (`thermal_relief_cost`).
//!
//! A pad joined to its net's zone by thermal spokes needs fill around its
//! relief gap: each spoke must land on copper at least the zone's minimum
//! width wide, and the native check (`starved_thermal`) wants two spokes on
//! fill that reaches more than the pad. Tracks of other nets that hug such a
//! pad on the zone layer leave no room for that ring of fill, or cut it into
//! pockets that only the pad touches. The router therefore prices the band
//! around each thermally connected pad, on each layer its zone fills, where a
//! track of the default width would eat into the landing ring (the relief gap
//! plus the zone's minimum width, kept at the zone clearance). It is a soft
//! cost on the shared history, like the ball-field cost: a net still crosses
//! the band where it has to, and the pad's own net does not pay it. Route
//! smoothing keeps the same rings: it never straightens a track into a ring
//! its route kept out of.

use indexmap::IndexMap;

use copper_pcb::board::{CopperZone, PhysicalBoard};
use copper_pcb::transform::{placed_pad_shape, transformed_local_point};
use copper_physical::footprint::{PadKind, ZoneConnection};
use copper_physical::geometry::{RoundedConvexShape, shapes_clear};
use copper_physical::{CopperLayer, Point};

use super::geometry::{polygon_inside, spine_distance};
use super::lattice::RouterLattice;
use crate::routing_lattice::Lattice;

/// The landing ring of one thermally connected pad on one zone layer: other
/// copper closer than `reach_nm` to the pad's copper leaves its spokes too
/// little fill.
#[derive(Clone, Debug, PartialEq)]
pub struct LandingRing {
    pub net: String,
    pub component: String,
    pub pad: String,
    pub layer: CopperLayer,
    pub shape: RoundedConvexShape,
    /// Relief gap + zone minimum width + zone clearance.
    pub reach_nm: i64,
}

impl LandingRing {
    /// Whether a track of another net cuts into the ring.
    pub fn cut_by(&self, net: &str, layer: CopperLayer, start: Point, end: Point, width_nm: i64) -> bool {
        if net == self.net || layer != self.layer {
            return false;
        }
        let track = RoundedConvexShape::new(vec![start, end], width_nm.div_euclid(2)).expect("track shape");
        !shapes_clear(&track, &self.shape, self.reach_nm)
    }
}

/// The landing band of one pad on one layer as lattice nodes.
#[derive(Clone, Debug, PartialEq)]
pub struct ThermalRelief {
    pub net: String,
    pub component: String,
    pub pad: String,
    pub layer: CopperLayer,
    /// Lattice nodes on `layer` whose default-width track would cut into the
    /// landing ring, sorted.
    pub nodes: Vec<i64>,
}

/// Whether a zone's fill joins a pad by thermal spokes (KiCad's connection
/// rules: a pad override first, then the zone's; through-hole thermal means
/// thermal for plated through-holes and solid for the others).
pub fn thermal_connection(zone: &CopperZone, kind: PadKind, pad_connection: Option<ZoneConnection>) -> bool {
    match pad_connection.unwrap_or(zone.pad_connection) {
        ZoneConnection::Thermal => true,
        ZoneConnection::ThtThermal => kind == PadKind::ThroughHole,
        ZoneConnection::Solid | ZoneConnection::None => false,
    }
}

fn inside_zone(zone: &CopperZone, point: Point) -> bool {
    let (x, y) = (point.x_nm as f64, point.y_nm as f64);
    polygon_inside(&zone.outer, x, y) && !zone.holes.iter().any(|hole| polygon_inside(hole, x, y))
}

/// The landing ring of every thermally connected pad of a zone's net on each
/// layer of the zone, in zone (by id), pad and layer order.
pub fn landing_rings(board: &PhysicalBoard) -> Vec<LandingRing> {
    let mut result = Vec::new();
    let placements: IndexMap<&str, &copper_pcb::board::Placement> =
        board.placements.iter().map(|p| (p.reference.as_str(), p)).collect();
    let mut zones: Vec<&CopperZone> = board.zones.iter().collect();
    zones.sort_by(|a, b| a.id.cmp(&b.id));
    for zone in zones {
        // Spokes narrower than the zone's minimum width are never drawn, so
        // such a pad has no landing to keep.
        if zone.thermal_spoke_width_nm < zone.minimum_width_nm {
            continue;
        }
        let Some(net) = board.nets.iter().find(|net| net.name == zone.net) else { continue };
        let clearance = zone.clearance_nm.unwrap_or(0).max(board.rules.minimum_clearance_nm);
        let reach_nm = zone.thermal_gap_nm + zone.minimum_width_nm + clearance;
        for reference in &net.pads {
            let Some(placement) = placements.get(reference.component.as_str()) else { continue };
            let side = if placement.side.value() == "front" { CopperLayer::Front } else { CopperLayer::Back };
            for land in &board.footprints[&placement.footprint].pads {
                if land.number != reference.pad || !land.kind.is_electrical() {
                    continue;
                }
                if !thermal_connection(zone, land.kind, land.zone_connection)
                    || land.size.width_nm.min(land.size.height_nm) < zone.minimum_width_nm
                {
                    continue;
                }
                let position = transformed_local_point(placement, land.position);
                if !inside_zone(zone, position) {
                    continue;
                }
                let shape = placed_pad_shape(position, land, placement);
                for &layer in &zone.layers {
                    if land.kind == PadKind::Smd && layer != side {
                        continue;
                    }
                    result.push(LandingRing {
                        net: zone.net.clone(),
                        component: reference.component.clone(),
                        pad: reference.pad.clone(),
                        layer,
                        shape: shape.clone(),
                        reach_nm,
                    });
                }
            }
        }
    }
    result
}

/// The landing band of every ring as lattice nodes: nodes where a track of
/// the board's default width cuts into the ring. `margin_nm` widens the band
/// like the legality rasters' margin, so a track on the band's first free node
/// still leaves the full minimum width of fill.
pub fn thermal_reliefs(board: &PhysicalBoard, lattice: &RouterLattice, margin_nm: i64) -> Vec<ThermalRelief> {
    let half_track = board.rules.default_track_width_nm as f64 / 2.0;
    let mut result = Vec::new();
    for ring in landing_rings(board) {
        let Some(index) = lattice.layers.iter().position(|l| *l == ring.layer) else { continue };
        let shape = &ring.shape;
        let reach = (shape.radius_nm + ring.reach_nm + margin_nm) as f64 + half_track;
        let xs = shape.spine.iter().map(|p| p.x_nm as f64);
        let ys = shape.spine.iter().map(|p| p.y_nm as f64);
        let (x0, x1) = xs.fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)));
        let (y0, y1) = ys.fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
        let mut nodes: Vec<i64> = lattice
            .nodes_in(index as i64, x0 - reach, y0 - reach, x1 + reach, y1 + reach)
            .into_iter()
            .filter(|&node| {
                let p = lattice.point(node);
                spine_distance(&shape.spine, p.x_nm as f64, p.y_nm as f64) < reach
            })
            .collect();
        nodes.sort_unstable();
        nodes.dedup();
        if !nodes.is_empty() {
            result.push(ThermalRelief {
                net: ring.net,
                component: ring.component,
                pad: ring.pad,
                layer: ring.layer,
                nodes,
            });
        }
    }
    result
}
