//! Declared routing width in placement: a net declared wider than the
//! default track counts its span by its width factor in the planning
//! wirelength, pulls by it in the analytical pass, asks for its real lane in
//! the density model and holds its parts during spreading; a board without
//! wide nets plans exactly as before.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::*;
use copper_pcb::board::{
    ComponentPlacementRule, NetRoutingRule, PadReference, PhysicalBoard, PhysicalPowerDomain, PlacementGroup,
};
use copper_physical::footprint::PhysicalFootprint;
use copper_place::PlannerOptions;
use copper_place::density::{Coordinates, Spreader, without_density_spreading};
use copper_place::escape::EscapeSpacingModel;
use copper_place::metrics::{hpwl, planning_wirelength};
use copper_place::net_width::NetWidths;
use copper_place::scene::{Poses, Scene};
use copper_place::seed::{analytical_place, initial_seed};
use copper_units::Decimal;
use indexmap::IndexSet;

fn two_pad() -> PhysicalFootprint {
    footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8)
}

fn fixed(reference: &str, x: f64, y: f64) -> ComponentPlacementRule {
    ComponentPlacementRule {
        fixed_position: Some(pt(x, y)),
        fixed_rotation_degrees: Some(Decimal::from_i64(0)),
        ..ComponentPlacementRule::new(reference)
    }
}

fn wide(net: &str, width: f64) -> NetRoutingRule {
    NetRoutingRule { width_nm: Some(mm(width)), ..rule(net) }
}

fn poses(board: &PhysicalBoard) -> Poses {
    board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect()
}

fn coordinates(poses: &Poses) -> Coordinates {
    poses.iter().map(|(r, p)| (r.clone(), [p.position.x_nm as f64 / 1e6, p.position.y_nm as f64 / 1e6])).collect()
}

fn analytical(board: &PhysicalBoard, seed: i64) -> Poses {
    let options = PlannerOptions::default();
    let scene = Scene::new(board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let seeded = initial_seed(&scene, &poses(board), &options, seed).unwrap();
    analytical_place(&scene, &seeded, &options, &spacing).unwrap()
}

/// A series path: fixed source `JS` (40, 10) -> `R1` -> `R2` -> fixed load
/// `JL` (40, 50) on nets `P0`, `P1`, `P2`, and each resistor with its own
/// ordinary net to the fixed side connector `JX` at (10, 30). With ordinary
/// nets the side connector pulls the resistors off the line between source
/// and load.
fn series_board() -> PhysicalBoard {
    let mut board = board("series", 60.0, 60.0, vec![two_pad()], Vec::new(), Vec::new());
    for (reference, x, y) in [("JS", 40.0, 10.0), ("JL", 40.0, 50.0), ("JX", 10.0, 30.0)] {
        board.placements.push(placement(reference, &two_pad().name, x, y));
        board.placement_rules.push(fixed(reference, x, y));
    }
    for reference in ["R1", "R2"] {
        board.placements.push(placement(reference, &two_pad().name, 30.0, 30.0));
    }
    board.nets.push(net("P0", &[("JS", "1"), ("R1", "1")]));
    board.nets.push(net("P1", &[("R1", "2"), ("R2", "1")]));
    board.nets.push(net("P2", &[("R2", "2"), ("JL", "1")]));
    board.nets.push(net("S1", &[("R1", "1"), ("JX", "1")]));
    board.nets.push(net("S2", &[("R2", "2"), ("JX", "2")]));
    board
}

fn widened(mut board: PhysicalBoard, width: f64) -> PhysicalBoard {
    board.net_routing_rules = ["P0", "P1", "P2"].iter().map(|n| wide(n, width)).collect();
    board
}

#[test]
fn the_factor_is_the_declared_lane_over_the_default_lane() {
    let mut board = series_board();
    let rules = board.rules.clone();
    let default_lane = rules.default_track_width_nm + rules.minimum_clearance_nm;
    board.net_routing_rules = vec![
        wide("P0", 1.0),
        // A clearance alone widens the lane too.
        NetRoutingRule { clearance_nm: Some(rules.minimum_clearance_nm * 3), ..rule("P1") },
        // Declared narrower than the default: an ordinary net.
        wide("P2", 0.05),
    ];
    let widths = NetWidths::new(&board, &IndexSet::new());
    assert_eq!(widths.default_lane_nm, default_lane);
    let lane = mm(1.0) + rules.minimum_clearance_nm;
    assert_eq!(widths.lanes_nm[0], lane);
    assert!((widths.factor(0) - lane as f64 / default_lane as f64).abs() < 1e-12);
    assert_eq!(widths.lanes_nm[1], rules.default_track_width_nm + 3 * rules.minimum_clearance_nm);
    assert_eq!(widths.lanes_nm[2], default_lane);
    assert_eq!(widths.factor(2), 1.0);
    assert_eq!(widths.factor(3), 1.0);
    assert_eq!(widths.weighted_span(3, 12_345), 12_345);
    assert_eq!(widths.weighted_span(0, default_lane), lane);
    // A part's factor is the mean over its connected signal pads: R1 has P0,
    // P1 and S1, JX only ordinary nets.
    let expected = (lane + widths.lanes_nm[1] + default_lane) as f64 / (3 * default_lane) as f64;
    assert!((widths.part_factor("R1") - expected).abs() < 1e-12);
    assert_eq!(widths.part_factor("JX"), 1.0);
    // A plane net keeps the default lane whatever its rule.
    let planes: IndexSet<String> = ["P0".to_owned()].into_iter().collect();
    let widths = NetWidths::new(&board, &planes);
    assert_eq!(widths.lanes_nm[0], default_lane);
    assert_eq!(widths.factor(0), 1.0);
    // A supply-domain net asks for its real lane but pulls as an ordinary
    // net: the power-domain term pulls it.
    board.power_domains.push(PhysicalPowerDomain {
        net: "P0".to_owned(),
        members: vec![PadReference::new("JS", "1"), PadReference::new("R1", "1")],
        sources: vec![PadReference::new("JS", "1")],
        source_ports: Vec::new(),
    });
    let widths = NetWidths::new(&board, &IndexSet::new());
    assert_eq!(widths.lanes_nm[0], lane);
    assert_eq!(widths.factor(0), 1.0);
    assert_eq!(widths.weighted_span(0, 12_345), 12_345);
    // No rules: every net is ordinary and no part has a factor.
    let widths = NetWidths::new(&series_board(), &IndexSet::new());
    assert!(widths.lanes_nm.iter().all(|lane| *lane == default_lane) && widths.parts.is_empty());
}

#[test]
fn planning_wirelength_weights_a_wide_span_by_its_factor() {
    let plain = series_board();
    let board = widened(series_board(), 1.0);
    let placed = poses(&plain);
    let options = PlannerOptions::default();
    let (plain_scene, scene) = (Scene::new(&plain, options.policy()), Scene::new(&board, options.policy()));
    // Half-perimeter wirelength is a measurement and does not change.
    assert_eq!(hpwl(&plain_scene, &placed).unwrap(), hpwl(&scene, &placed).unwrap());
    let widths = scene.net_widths();
    let span = |a: (f64, f64), b: (f64, f64)| mm((a.0 - b.0).abs() + (a.1 - b.1).abs());
    // Pad centres: two-pad pads at -0.5 / +0.5 mm of the origin.
    let p0 = span((39.5, 10.0), (29.5, 30.0));
    let p1 = span((30.5, 30.0), (29.5, 30.0));
    let p2 = span((30.5, 30.0), (39.5, 50.0));
    let ordinary = planning_wirelength(&plain_scene, &placed).unwrap();
    let weighted = planning_wirelength(&scene, &placed).unwrap();
    let expected =
        ordinary - p0 - p1 - p2 + widths.weighted_span(0, p0) + widths.weighted_span(1, p1) + widths.weighted_span(2, p2);
    assert_eq!(weighted, expected);
    // 1.2 / 0.45: a 1 mm net at the 0.2 mm default clearance is 2.67
    // default 0.25 mm tracks wide.
    assert!(weighted > ordinary + p0 + p2);
}

/// The resistors' mean distance from the line x = 40 mm between source and load.
fn off_line(placed: &Poses) -> f64 {
    ["R1", "R2"].iter().map(|r| (placed[*r].position.x_nm as f64 / 1e6 - 40.0).abs()).sum::<f64>() / 2.0
}

#[test]
fn a_wide_series_path_stays_between_its_ends() {
    let ordinary = analytical(&series_board(), 0);
    let wide = analytical(&widened(series_board(), 1.0), 0);
    assert!(off_line(&wide) + 5.0 < off_line(&ordinary), "{} mm off the line, ordinary {}", off_line(&wide), off_line(&ordinary));
    // A width at or below the default plans exactly as without a rule.
    assert_eq!(analytical(&widened(series_board(), 0.1), 0), ordinary);
}

fn header(count: usize) -> PhysicalFootprint {
    let pads =
        (0..count).map(|i| pad(&(i + 1).to_string(), 0.0, i as f64 - (count as f64 - 1.0) / 2.0, 0.6, 0.6)).collect();
    footprint(&format!("test/header-{count}"), pads, 1.6, count as f64 + 0.4)
}

/// The density test's crowded board: two modules of 30 chained two-pad
/// parts, each part also on its own pad of a fixed header, headers 40 mm
/// apart on a 120 x 40 mm board. `wide` declares module A's chain nets so.
fn crowded_board(wide_chain: Option<f64>) -> PhysicalBoard {
    let count = 30;
    let mut board = board("crowded", 120.0, 40.0, vec![two_pad(), header(count)], Vec::new(), Vec::new());
    for (connector, x) in [("JA", 40.0), ("JB", 80.0)] {
        board.placements.push(placement(connector, &header(count).name, x, 20.0));
        board.placement_rules.push(fixed(connector, x, 20.0));
    }
    for (prefix, connector) in [("A", "JA"), ("B", "JB")] {
        let references: Vec<String> = (1..=count).map(|i| format!("{prefix}/R{i}")).collect();
        for reference in &references {
            board.placements.push(placement(reference, &two_pad().name, 1.0, 1.0));
        }
        for pair in references.windows(2) {
            let name = format!("{}_{}", pair[0], pair[1]);
            board.nets.push(net(&name, &[(&pair[0], "2"), (&pair[1], "1")]));
            if let (Some(width), "A") = (wide_chain, prefix) {
                board.net_routing_rules.push(wide(&name, width));
            }
        }
        for (index, reference) in references.iter().enumerate() {
            let number = (index + 1).to_string();
            board.nets.push(net(&format!("{prefix}_IO{index}"), &[(connector, number.as_str()), (reference, "1")]));
        }
        board
            .placement_groups
            .push(PlacementGroup::new(&format!("module:{prefix}"), &references, None, 0, "hierarchy").unwrap());
    }
    board
}

fn inflation(board: &PhysicalBoard) -> i64 {
    let placed = without_density_spreading(|| analytical(board, 0));
    let options = PlannerOptions::default();
    let scene = Scene::new(board, options.policy());
    let fixed: IndexSet<String> = scene.fixed_placements(&placed, &options.fixed_references).into_keys().collect();
    Spreader::new(&scene, &placed, &fixed, &coordinates(&placed), &options).inflation_ppm()
}

#[test]
fn wide_pads_ask_for_their_lane_in_the_density_model() {
    let (ordinary, wide) = (inflation(&crowded_board(None)), inflation(&crowded_board(Some(1.0))));
    assert!(wide > ordinary + 100_000, "inflation {wide} ppm with a wide chain, {ordinary} ppm without");
    // At or below the default width the demand is unchanged.
    assert_eq!(inflation(&crowded_board(Some(0.1))), ordinary);
}

/// Mean distance of module A's members from where the unspread pass left them.
fn spread_distance(board: &PhysicalBoard) -> f64 {
    let plain = without_density_spreading(|| analytical(board, 0));
    let spread = analytical(board, 0);
    let members: Vec<&String> = spread.keys().filter(|r| r.starts_with("A/")).collect();
    members
        .iter()
        .map(|r| {
            let (p, q) = (spread[*r].position, plain[*r].position);
            ((p.x_nm - q.x_nm) as f64).hypot((p.y_nm - q.y_nm) as f64) / 1e6
        })
        .sum::<f64>()
        / members.len() as f64
}

#[test]
fn spreading_moves_the_parts_of_a_wide_path_less() {
    let ordinary = spread_distance(&crowded_board(None));
    let wide = spread_distance(&crowded_board(Some(1.0)));
    assert!(ordinary > 1.0, "the ordinary module moved {ordinary} mm");
    // The chain parts' factor is about two, but the wide lanes also raise the
    // demand, so the spread targets lie further out: well under the ordinary
    // distance, not half of it.
    assert!(wide < ordinary * 2.0 / 3.0, "the wide module moved {wide} mm, the ordinary one {ordinary} mm");
}
