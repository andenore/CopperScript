//! A wide net leaving the end of a narrow bar pad through a short breakout
//! neck (TI RPW0010A style: two 0.3 x 2.4 mm bars at 0.5 mm pitch between
//! corner pads, `width = 1mm; breakout_width = 0.3mm`).

mod support_routers;

use copper_pcb::board::{NetRoutingRule, PhysicalBoard};
use copper_physical::CopperLayer;
use copper_physical::footprint::FootprintPad;
use copper_route::unified_router::UnifiedRouterOptions;
use support_routers::routes::{errors, route};
use support_routers::*;

const F: CopperLayer = CopperLayer::Front;

fn rounded(number: &str, x: f64, y: f64, w: f64, h: f64, ratio_ppm: i64) -> FootprintPad {
    FootprintPad { roundrect_ratio_ppm: ratio_ppm, ..pad(number, x, y, w, h) }
}

/// The bars at (9.75, 10) and (10.25, 10), 2.4 mm long along y; netless
/// corner pads beside both ends of both bars. A leaves its bar downwards to
/// a pad at (9.75, 16), B upwards to one at (10.25, 4).
fn bar_board(neck_mm: f64) -> PhysicalBoard {
    let pads = vec![
        rounded("5", -0.25, 0.0, 0.3, 2.4, 166_667),
        rounded("6", 0.25, 0.0, 0.3, 2.4, 166_667),
        rounded("1", -0.725, -0.875, 0.25, 0.65, 200_000),
        rounded("4", -0.725, 0.875, 0.25, 0.65, 200_000),
        rounded("7", 0.725, 0.875, 0.25, 0.65, 200_000),
        rounded("10", 0.725, -0.875, 0.25, 0.65, 200_000),
    ];
    let mut board = board(
        "BarNecks",
        20.0,
        20.0,
        vec![footprint("test/bars", pads, 2.0, 2.4), one_pad()],
        vec![
            placement("U", "test/bars", 10.0, 10.0),
            placement("TA", "test/one-pad", 9.75, 16.0),
            placement("TB", "test/one-pad", 10.25, 4.0),
        ],
        vec![net("A", &[("U", "5"), ("TA", "1")]), net("B", &[("U", "6"), ("TB", "1")])],
    );
    board.rules = fine_rules();
    board.rules.minimum_clearance_nm = mm(0.1);
    board.rules.minimum_track_width_nm = mm(0.1);
    let wide = |net: &str, clearance: f64| NetRoutingRule {
        width_nm: Some(mm(1.0)),
        clearance_nm: Some(mm(clearance)),
        breakout_width_nm: Some(mm(0.3)),
        breakout_length_nm: Some(mm(neck_mm)),
        allowed_layers: vec![F],
        ..rule(net)
    };
    board.net_routing_rules = vec![wide("A", 0.101), wide("B", 0.1)];
    board
}

fn options() -> UnifiedRouterOptions {
    UnifiedRouterOptions { pitch_nm: Some(mm(0.25)), ..UnifiedRouterOptions::default() }
}

fn connected(board: &PhysicalBoard) -> Vec<(String, bool, Vec<String>)> {
    let routed = route(board, &options());
    assert!(
        errors(&routed.drc).iter().all(|e| e.starts_with("DRC-OPEN-NET") || e.starts_with("DRC-ROUTE")),
        "{:?}",
        errors(&routed.drc)
    );
    routed.result.nets.iter().map(|n| (n.net.clone(), n.connected, n.diagnostics.clone())).collect()
}

#[test]
fn a_long_neck_leaves_both_bars() {
    let nets = connected(&bar_board(1.0));
    assert!(nets.iter().all(|(_, ok, _)| *ok), "{nets:?}");
}

#[test]
fn a_neck_just_long_enough_by_exact_geometry_leaves_both_bars() {
    // A 1 mm track centred on a bar clears the rounded corners beside its end
    // once it starts about 0.464 mm past the end (0.101 mm clearance): the
    // 0.5 mm neck is enough, though no lattice node is both inside the neck
    // region and free for the full width.
    let nets = connected(&bar_board(0.5));
    assert!(nets.iter().all(|(_, ok, _)| *ok), "{nets:?}");
}

#[test]
fn a_neck_too_short_by_exact_geometry_names_the_pad_and_the_length_it_needs() {
    let nets = connected(&bar_board(0.4));
    let (_, ok, diagnostics) = nets.iter().find(|(name, _, _)| name == "A").expect("A");
    assert!(!ok);
    let sealed =
        diagnostics.iter().find(|d| d.contains("breakout_neck_sealed")).unwrap_or_else(|| panic!("{diagnostics:?}"));
    for needle in [
        "pad=U.5",
        "layer=F.Cu",
        "width=1 mm",
        "breakout_width=0.3 mm",
        "breakout_length=0.4 mm",
        "only with breakout_length >= 0.47 mm",
        "remaining_pads=[U.5]",
    ] {
        assert!(sealed.contains(needle), "{needle}: {sealed}");
    }
}
