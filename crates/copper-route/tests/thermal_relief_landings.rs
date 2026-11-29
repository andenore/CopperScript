//! Thermal-relief landings of plane pads (`thermal_relief_cost`): the unified
//! router prices the band around a thermally connected zone pad, so other
//! nets leave room for its spokes to land on fill that reaches the pour.

mod support_routers;

use copper_pcb::board::{NetRoutingRule, PhysicalBoard};
use copper_physical::CopperLayer;
use copper_physical::footprint::{FootprintPad, PadKind, PadShape, Size};
use copper_route::plane_verify::verify_filled_planes;
use copper_route::routing_clearance::RoutingClearanceIndex;
use copper_route::unified_router::UnifiedRouterOptions;
use copper_route::unified_router::router::Router;
use copper_route::unified_router::thermal_reliefs::thermal_reliefs;
use indexmap::IndexSet;
use support_routers::routes::{errors, route};
use support_routers::*;

const B: CopperLayer = CopperLayer::Back;

fn through_hole(number: &str, size: f64, drill: f64) -> FootprintPad {
    FootprintPad {
        kind: PadKind::ThroughHole,
        shape: PadShape::Circle,
        drill: Some(Size { width_nm: mm(drill), height_nm: mm(drill) }),
        has_solder_paste: false,
        ..pad(number, 0.0, 0.0, size, size)
    }
}

/// A 1.7 mm square through-hole GND pad J1.1 at (10, 7) on a B.Cu GND pour,
/// and net A between two pads below it whose direct path a track keep-out
/// closes: A must go round J1.1's left, top and right sides. A second GND pad
/// keeps the pour from touching J1.1 alone.
fn boxed_pad_board() -> PhysicalBoard {
    let ground =
        FootprintPad { shape: PadShape::Roundrect, roundrect_ratio_ppm: 150_000, ..through_hole("1", 1.7, 1.0) };
    let mut board = board(
        "ThermalLanding",
        20.0,
        14.0,
        vec![
            footprint("test/ground", vec![ground], 2.0, 2.0),
            footprint("test/terminal", vec![through_hole("1", 1.0, 0.5)], 1.2, 1.2),
        ],
        vec![
            placement("J1", "test/ground", 10.0, 7.0),
            placement("G2", "test/terminal", 4.0, 4.0),
            placement("A1", "test/terminal", 8.75, 10.5),
            placement("A2", "test/terminal", 11.25, 10.5),
        ],
        vec![net("GND", &[("J1", "1"), ("G2", "1")]), net("A", &[("A1", "1"), ("A2", "1")])],
    );
    board.stackup = copper_pcb::board::Stackup::new(layers(2));
    board.rules = fine_rules();
    board.net_routing_rules = vec![NetRoutingRule { allowed_layers: vec![B], ..rule("A") }];
    board.zones = vec![zone("ground", "GND", &[B], rect(0.5, 0.5, 19.5, 13.5))];
    // Tracks only: the pour still fills under it, below J1.1.
    let mut keepout = copper_keepout("below", &[CopperLayer::Front, B], rect(9.4, 8.0, 10.6, 14.0));
    keepout.block_vias = false;
    keepout.block_zones = false;
    board.copper_keepouts = vec![keepout];
    board
}

fn options(cost: f64) -> UnifiedRouterOptions {
    UnifiedRouterOptions { pitch_nm: Some(mm(0.25)), thermal_relief_cost: cost, ..UnifiedRouterOptions::default() }
}

fn native_kinds(board: &PhysicalBoard) -> Vec<String> {
    let evidence = verify_filled_planes(board, std::path::Path::new("native"), 10, None).expect("native check");
    evidence.native_findings.iter().map(|finding| format!("{}: {}", finding.kind, finding.description)).collect()
}

#[test]
fn the_landing_band_covers_the_pad_ring_on_its_zone_layer_only() {
    let board = boxed_pad_board();
    let index = RoutingClearanceIndex::new(&board).expect("index");
    let nets: Vec<_> = board.nets.iter().collect();
    let router = Router::new(&board, &options(2.0), &nets, IndexSet::new(), None, index).expect("router");
    let reliefs = thermal_reliefs(&board, &router.lattice, router.rasters.margin);
    let pads: Vec<(&str, CopperLayer)> = reliefs.iter().map(|r| (r.component.as_str(), r.layer)).collect();
    assert_eq!(pads, [("J1", B), ("G2", B)], "both GND pads, on the B.Cu pour only");
    let at = |x: f64, y: f64| router.lattice.snap(1, pt(x, y)).expect("node");
    // Band: 0.3 gap + 0.25 width + 0.15 clearance + 0.03 margin + 0.1 half track
    // = 0.83 mm beyond the 0.85 mm half side: nodes 0.5 mm off the pad's
    // edge are priced, nodes 1 mm off are not.
    let (near, far) = (at(10.0, 7.0 - 0.85 - 0.5), at(10.0, 7.0 - 0.85 - 1.0));
    let j1 = &reliefs[0].nodes;
    assert!(j1.contains(&near) && !j1.contains(&far));
    assert!(router.occupancy.history[near as usize] >= 2.0);
    assert_eq!(router.occupancy.history[far as usize], 0.0);
    let front = router.lattice.snap(0, pt(10.0, 7.0 - 0.85 - 0.5)).expect("node");
    assert_eq!(router.occupancy.history[front as usize], 0.0, "no pour on F.Cu");
    assert!(router.thermal_landings["GND"].contains(&near), "free again for GND itself");
    let off =
        Router::new(&board, &options(0.0), &nets, IndexSet::new(), None, RoutingClearanceIndex::new(&board).unwrap())
            .expect("router");
    assert_eq!(off.occupancy.history[near as usize], 0.0);
    assert!(off.thermal_landings.is_empty());
}

#[test]
fn a_track_that_boxes_a_thermal_pad_in_moves_out_of_its_landing_ring() {
    let board = boxed_pad_board();
    // Without the cost, A hugs J1.1 on three sides at the track clearance and
    // only the spoke into the keep-out below reaches the pour.
    let hugging = route(&board, &options(0.0));
    assert!(hugging.result.nets.iter().all(|net| net.connected));
    assert!(errors(&hugging.drc).iter().all(|e| e.starts_with("DRC-OPEN-NET")), "{:?}", errors(&hugging.drc));
    let starved = native_kinds(&hugging.result.board);
    assert!(starved.iter().any(|kind| kind.starts_with("starved_thermal")), "{starved:?}");
    // With it, A keeps clear of the landing ring and every spoke lands.
    let kept = route(&board, &options(2.0));
    assert!(kept.result.nets.iter().all(|net| net.connected));
    assert!(errors(&kept.drc).iter().all(|e| e.starts_with("DRC-OPEN-NET")), "{:?}", errors(&kept.drc));
    let findings = native_kinds(&kept.result.board);
    assert!(!findings.iter().any(|kind| kind.starts_with("starved_thermal")), "{findings:?}");
    let length = |routed: &support_routers::routes::Routed| net_length(&routed.result.board.tracks, "A");
    // Nanometres: a detour of a few millimetres round the ring.
    assert!(length(&kept) < length(&hugging) + 4e6, "a bounded detour: {} vs {}", length(&kept), length(&hugging));
}
