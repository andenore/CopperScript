//! Plane-net terminal access and routed-length budgets in placement: a part
//! bridging two regional pours lands on their common boundary with each pad
//! in its own pour, board-wide planes add nothing, and a net with a
//! `max_length` budget is placed within it.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::*;
use copper_pcb::board::{ComponentPlacementRule, PhysicalBoard};
use copper_physical::CopperLayer;
use copper_physical::footprint::PhysicalFootprint;
use copper_place::PlannerOptions;
use copper_place::length_budget::{LengthBudgets, length_budget_excess_nm};
use copper_place::planner::{Candidate, generate_placement_candidates, select_placement_candidate};
use copper_place::scene::{Poses, Scene};
use copper_place::zone_reach::{ZoneTargets, zone_reach_nm};
use copper_units::Decimal;

/// A 2410-like fuse: two pads 5 mm apart.
fn fuse() -> PhysicalFootprint {
    footprint("test/fuse", vec![pad("1", -2.5, 0.0, 1.5, 2.0), pad("2", 2.5, 0.0, 1.5, 2.0)], 7.0, 2.6)
}

fn connector() -> PhysicalFootprint {
    footprint("test/conn", vec![pad("1", -0.7, 0.0, 0.6, 0.8), pad("2", 0.7, 0.0, 0.6, 0.8)], 2.4, 1.2)
}

fn fixed(reference: &str, x: f64, y: f64) -> ComponentPlacementRule {
    ComponentPlacementRule {
        fixed_position: Some(pt(x, y)),
        fixed_rotation_degrees: Some(Decimal::from_i64(0)),
        ..ComponentPlacementRule::new(reference)
    }
}

fn options() -> PlannerOptions {
    PlannerOptions {
        candidate_count: 1,
        seed_count: Some(1),
        decoupling_placement_trials: 0,
        ..PlannerOptions::default()
    }
    .validated()
    .expect("options")
}

fn plan(board: &PhysicalBoard) -> Candidate {
    let candidates = generate_placement_candidates(board, &options()).expect("candidates");
    select_placement_candidate(&candidates).expect("selected").clone()
}

fn poses(candidate: &Candidate) -> Poses {
    candidate.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect()
}

/// A 60 x 40 mm board: a supply pour `VS` over the lower half (y 20..40) and
/// a bank pour `VB` over the top right quarter (x 30..60, y 0..20), both on
/// F.Cu. Three fixed bank connectors sit in the bank pour, one fixed supply
/// connector in the supply pour; the fuse `F1` (pad 1 on `VS`, pad 2 on
/// `VB`) starts at the top left, outside both.
fn bank_board() -> PhysicalBoard {
    let (fuse, conn) = (fuse(), connector());
    let mut placements = vec![placement("F1", &fuse.name, 8.0, 8.0), placement("JS", &conn.name, 10.0, 35.0)];
    let mut rules = vec![fixed("JS", 10.0, 35.0)];
    let mut bank = vec![("F1", "2")];
    let mut nets = Vec::new();
    for (k, x) in [(1, 36.0), (2, 45.0), (3, 54.0)] {
        let reference: &'static str = Box::leak(format!("J{k}").into_boxed_str());
        placements.push(placement(reference, &conn.name, x, 5.0));
        rules.push(fixed(reference, x, 5.0));
        bank.push((reference, "1"));
        nets.push(net(&format!("OUT{k}"), &[(reference, "2")]));
    }
    nets.push(net("VS", &[("F1", "1"), ("JS", "1")]));
    nets.push(net("VB", &bank));
    nets.push(net("RET", &[("JS", "2")]));
    let mut board = board("terminal_access", 60.0, 40.0, vec![fuse, conn], placements, nets);
    board.placement_rules = rules;
    board.zones = vec![
        zone("supply", "VS", &[CopperLayer::Front], rect(0.5, 20.0, 59.5, 39.5)),
        zone("bank", "VB", &[CopperLayer::Front], rect(30.0, 0.5, 59.5, 20.0)),
    ];
    board
}

#[test]
fn a_part_bridging_two_regional_pours_lands_on_their_common_boundary() {
    let board = bank_board();
    let scene = Scene::new(&board, options().policy());
    let targets = ZoneTargets::new(&board);
    assert_eq!(targets.nets.keys().collect::<Vec<_>>(), ["VS", "VB"]);
    let start: Poses = board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect();
    assert!(zone_reach_nm(&scene, &start).unwrap() > 0, "the fuse starts outside both pours");

    let candidate = plan(&board);
    let placed = poses(&candidate);
    assert_eq!(zone_reach_nm(&scene, &placed).unwrap(), 0, "every pad reaches its pour: {:?}", placed["F1"]);
    assert_eq!(candidate.metrics.zone_reach_nm, 0);
    let fuse = &placed["F1"];
    assert!(fuse.position.x_nm >= mm(30.0), "the fuse sits under the bank pour: {fuse:?}");
    assert!((fuse.position.y_nm - mm(20.0)).abs() <= mm(3.0), "the fuse straddles the boundary: {fuse:?}");
    // Deterministic.
    assert_eq!(plan(&board).placements, candidate.placements);
}

#[test]
fn board_wide_planes_and_macro_zones_are_not_targets() {
    let mut board = bank_board();
    board.zones = vec![
        zone("plane", "VS", &[CopperLayer::Front], rect(0.5, 0.5, 59.5, 39.5)),
        zone("bank", "VB", &[CopperLayer::Front], rect(30.0, 0.5, 59.5, 20.0)),
        // A regional zone of a net that also has a board-wide one is covered by it.
        zone("supply-island", "VS", &[CopperLayer::Back], rect(0.5, 20.0, 10.0, 39.5)),
    ];
    let targets = ZoneTargets::new(&board);
    assert_eq!(targets.nets.keys().collect::<Vec<_>>(), ["VB"]);
    board.zones.truncate(1);
    assert!(ZoneTargets::new(&board).is_empty());
    let scene = Scene::new(&board, options().policy());
    let start: Poses = board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect();
    assert_eq!(zone_reach_nm(&scene, &start).unwrap(), 0);
}

/// A switch node `SW` joining a fixed driver `U1` to a movable part `L1`
/// that starts 40 mm away, with a 6 mm length budget. `L1` also has two
/// connections the other way (`FAR1`, `FAR2` to a fixed `JF`), so wirelength
/// alone pulls it away from the driver.
fn budget_board(maximum: Option<f64>) -> PhysicalBoard {
    let three = footprint(
        "test/three",
        vec![pad("1", -1.0, 0.0, 0.8, 1.0), pad("2", 1.0, -0.6, 0.8, 0.8), pad("3", 1.0, 0.6, 0.8, 0.8)],
        3.2,
        2.4,
    );
    let conn = connector();
    let placements = vec![
        placement("U1", &conn.name, 10.0, 20.0),
        placement("L1", &three.name, 50.0, 20.0),
        placement("JF", &conn.name, 55.0, 20.0),
    ];
    let nets = vec![
        net("SW", &[("U1", "1"), ("L1", "1")]),
        net("FAR1", &[("L1", "2"), ("JF", "1")]),
        net("FAR2", &[("L1", "3"), ("JF", "2")]),
    ];
    let mut board = board("length_budget", 60.0, 40.0, vec![three, conn], placements, nets);
    board.placement_rules = vec![fixed("U1", 10.0, 20.0), fixed("JF", 55.0, 20.0)];
    if let Some(maximum) = maximum {
        board.net_routing_rules =
            vec![copper_pcb::board::NetRoutingRule { max_length_nm: Some(mm(maximum)), ..rule("SW") }];
    }
    board
}

#[test]
fn a_length_budget_pulls_its_net_within_reach() {
    let board = budget_board(Some(6.0));
    assert_eq!(LengthBudgets::new(&board).nets, vec![(0, mm(6.0))]);
    let scene = Scene::new(&board, options().policy());
    let candidate = plan(&board);
    let placed = poses(&candidate);
    assert_eq!(length_budget_excess_nm(&scene, &placed).unwrap(), 0, "SW within budget: {:?}", placed["L1"]);
    assert_eq!(candidate.metrics.length_budget_excess_nm, 0);
    // Without the budget nothing holds the inductor near the driver.
    let free = plan(&budget_board(None));
    assert_eq!(free.metrics.length_budget_excess_nm, 0);
    assert!(
        length_budget_excess_nm(&scene, &poses(&free)).unwrap() > 0,
        "unbudgeted placement: {:?}",
        poses(&free)["L1"]
    );
}
