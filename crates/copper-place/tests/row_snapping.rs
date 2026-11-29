//! Row snapping (placement structure plan S1) on small synthetic boards:
//! a ragged row becomes an aligned, equal-pitch row with one rotation; a
//! blocked or penalised snap is rolled back exactly; pin-relative, fixed and
//! rigid members stay put; and boards without row candidates plan exactly as
//! they did before the pass existed.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use std::time::Instant;

use boards::*;
use copper_pcb::board::{
    PhysicalBoard, Placement, PlacementGroup, PlacementTarget, RelativePlacementKind, RelativePlacementRule,
    RigidPlacementCluster, RigidPlacementMember,
};
use copper_physical::footprint::{PhysicalFootprint, footprint_geometry_digest};
use copper_place::PlannerOptions;
use copper_place::escape::EscapeSpacingModel;
use copper_place::metrics::fast_score;
use copper_place::planner::{Candidate, generate_placement_candidates};
use copper_place::rows::snap_rows;
use copper_place::scene::{Poses, Scene};
use copper_place::structure::{row_defect_nm, structure_metrics, without_row_structure};
use copper_units::Decimal;

fn two_pad() -> PhysicalFootprint {
    footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8)
}

fn group(name: &str, references: &[&str]) -> PlacementGroup {
    let references: Vec<String> = references.iter().map(|r| (*r).to_owned()).collect();
    PlacementGroup::new(name, &references, None, 100, "constraint").expect("group")
}

fn poses(board: &PhysicalBoard) -> Poses {
    board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect()
}

fn origin_rule(kind: RelativePlacementKind, a: &str, b: &str, distance: f64) -> RelativePlacementRule {
    RelativePlacementRule {
        kind,
        targets: vec![
            PlacementTarget { reference: a.to_owned(), pad: None },
            PlacementTarget { reference: b.to_owned(), pad: None },
        ],
        distance_nm: Some(mm(distance)),
        axis: None,
        tolerance_nm: 0,
        weight: 1,
    }
}

/// Three identical resistors in a ragged row along x at the row pitch
/// (3 mm), plus `extra` parts.
fn ragged_board(extra: Vec<Placement>) -> PhysicalBoard {
    let two = two_pad();
    let mut placements = vec![
        rotated("R1", &two.name, 10.0, 10.0, 0),
        rotated("R2", &two.name, 13.0, 10.3, 180),
        rotated("R3", &two.name, 16.0, 10.0, 90),
    ];
    placements.extend(extra);
    let mut board = board("rows", 60.0, 40.0, vec![two], placements, Vec::new());
    board.placement_groups.push(group("module:m", &["R1", "R2", "R3"]));
    board
}

fn snap(board: &PhysicalBoard, options: &PlannerOptions) -> (Poses, i64) {
    let scene = Scene::new(board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let snapped = snap_rows(&scene, &poses(board), options, &spacing).expect("snap");
    (snapped.placements, snapped.snapped_sets)
}

#[test]
fn a_ragged_row_becomes_an_aligned_equal_pitch_row_with_one_rotation() {
    let board = ragged_board(Vec::new());
    let options = PlannerOptions::default();
    let (after, snapped) = snap(&board, &options);
    assert_eq!(snapped, 1);
    // Two pads: R1 at 0 and R2 at 180 already agree, so only R3 turns (to 0).
    let rotations: Vec<i64> = ["R1", "R2", "R3"].iter().map(|r| after[*r].rotation_degrees.to_i64().unwrap()).collect();
    assert_eq!(rotations, [0, 180, 0]);
    // Row coordinate: the median y (10.0) on the 1 mm grid. Pitch: the 1.6 mm
    // courtyard plus the 0.5 mm gap, rounded up to the grid (3 mm). The
    // centroid stays at x = 13.
    let positions: Vec<(i64, i64)> =
        ["R1", "R2", "R3"].iter().map(|r| (after[*r].position.x_nm, after[*r].position.y_nm)).collect();
    assert_eq!(positions, [(mm(10.0), mm(10.0)), (mm(13.0), mm(10.0)), (mm(16.0), mm(10.0))]);
    let scene = Scene::new(&board, options.policy());
    assert!(scene.checker.placement_solution_is_legal(&after).unwrap());
    let structure = structure_metrics(&scene, &after);
    assert_eq!((structure.row_set_count, structure.row_defect_nm, structure.orientation_mix), (1, 0, 0));
    // An aligned row with one orientation is not snapped again.
    let mut again = board.clone();
    again.placements = after.values().cloned().collect();
    assert_eq!(snap(&again, &options).1, 0);
}

#[test]
fn a_set_blocked_on_both_axes_is_left_exactly_as_it_was() {
    let two = two_pad();
    // O sits 0.55 mm below R2: too close once R2 drops to the x row at y = 10,
    // and in the way of R1's slot (13, 8) in the y row.
    let board = ragged_board(vec![placement("O", &two.name, 13.0, 8.95)]);
    let options = PlannerOptions::default();
    let before = poses(&board);
    let scene = Scene::new(&board, options.policy());
    assert!(scene.checker.placement_solution_is_legal(&before).unwrap());
    let (after, snapped) = snap(&board, &options);
    assert_eq!(snapped, 0);
    assert_eq!(after, before);
}

#[test]
fn a_snap_that_worsens_the_constraint_penalty_is_rejected() {
    let two = two_pad();
    let mut board = ragged_board(vec![placement("X", &two.name, 13.0, 7.6)]);
    let options = PlannerOptions::default();
    // Without the rule the row snaps along x (R2 drops from y = 10.3 to 10).
    assert_eq!(snap(&board, &options).1, 1);
    // R2 must stay 2.7 mm from X, which the x row breaks; the y row would put R1 on X.
    board.relative_rules.push(origin_rule(RelativePlacementKind::MinDistance, "R2", "X", 2.7));
    let before = poses(&board);
    let (after, snapped) = snap(&board, &options);
    assert_eq!(snapped, 0);
    assert_eq!(after, before);
}

#[test]
fn pin_relative_fixed_and_rigid_members_are_not_moved() {
    let two = two_pad();
    let digest = footprint_geometry_digest(&two);
    // One row set R1, R5, R6, R3, R4 (R2 is left out of rows): the movable
    // members on the left, the locked ones on the right.
    let placements = vec![
        rotated("R1", &two.name, 4.0, 10.0, 0),
        rotated("R2", &two.name, 24.0, 10.4, 0),
        rotated("R3", &two.name, 16.5, 9.7, 0),
        rotated("R4", &two.name, 20.5, 10.2, 0),
        rotated("R5", &two.name, 8.0, 10.3, 0),
        rotated("R6", &two.name, 12.0, 9.8, 0),
        rotated("U1", &two.name, 30.0, 20.0, 0),
    ];
    let mut board = board("rows", 60.0, 40.0, vec![two.clone()], placements, Vec::new());
    board.placement_groups.push(group("module:m", &["R1", "R2", "R3", "R4", "R5", "R6"]));
    // R2 is bound to a pin; R3 is session-fixed; R4 is a one-member rigid cluster.
    board.relative_rules.push(RelativePlacementRule {
        kind: RelativePlacementKind::MaxDistance,
        targets: vec![
            PlacementTarget { reference: "R2".to_owned(), pad: Some("1".to_owned()) },
            PlacementTarget { reference: "U1".to_owned(), pad: Some("1".to_owned()) },
        ],
        distance_nm: Some(mm(40.0)),
        axis: None,
        tolerance_nm: 0,
        weight: 1,
    });
    board.rigid_clusters.push(
        RigidPlacementCluster {
            name: "r4".to_owned(),
            anchor_reference: "R4".to_owned(),
            anchor_pad: None,
            members: vec![
                RigidPlacementMember::new("R4", &two.name, &digest, pt(0.0, 0.0), &Decimal::from_i64(0)).unwrap(),
            ],
            source: "row snapping test".to_owned(),
            allowed_rotations: vec![Decimal::from_i64(0)],
            keepouts: Vec::new(),
            internal_clearance_nm: None,
            edge_openings: Vec::new(),
        }
        .normalized()
        .unwrap(),
    );
    let mut options = PlannerOptions::default();
    options.fixed_references.insert("R3".to_owned());
    let before = poses(&board);
    let (after, snapped) = snap(&board, &options);
    assert_eq!(snapped, 1);
    for reference in ["R2", "R3", "R4", "U1"] {
        assert_eq!(after[reference], before[reference], "{reference}");
    }
    // The movable members R1, R5 and R6 share one row coordinate on the grid
    // at a 3 mm pitch about their centroid (x = 8).
    let positions: Vec<(i64, i64)> =
        ["R1", "R5", "R6"].iter().map(|r| (after[*r].position.x_nm, after[*r].position.y_nm)).collect();
    assert_eq!(positions, [(mm(5.0), mm(10.0)), (mm(8.0), mm(10.0)), (mm(11.0), mm(10.0))]);
}

fn planner_options() -> PlannerOptions {
    PlannerOptions {
        candidate_count: 2,
        seed_count: Some(2),
        decoupling_placement_trials: 0,
        ..PlannerOptions::default()
    }
    .validated()
    .expect("options")
}

fn connected_board(groups: bool, identical: bool) -> PhysicalBoard {
    let two = two_pad();
    let other = footprint("test/other", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 2.0, 1.2);
    let second = if identical { two.name.clone() } else { other.name.clone() };
    let placements = vec![
        rotated("R1", &two.name, 10.0, 10.0, 0),
        rotated("R2", &second, 14.0, 12.0, 90),
        rotated("R3", &two.name, 30.0, 20.0, 0),
        rotated("R4", &second, 34.0, 22.0, 0),
    ];
    let nets = vec![
        net("A", &[("R1", "2"), ("R2", "1")]),
        net("B", &[("R2", "2"), ("R3", "1")]),
        net("C", &[("R3", "2"), ("R4", "1")]),
    ];
    let mut board = board("plan", 50.0, 40.0, vec![two, other], placements, nets);
    if groups {
        board.placement_groups.push(group("module:a", &["R1", "R2"]));
        board.placement_groups.push(group("module:b", &["R3", "R4"]));
    }
    board
}

fn plan(board: &PhysicalBoard, options: &PlannerOptions) -> Vec<Candidate> {
    generate_placement_candidates(board, options).expect("candidates")
}

#[test]
fn boards_without_row_candidates_plan_exactly_as_without_the_pass() {
    let options = planner_options();
    // No groups at all, and groups whose members all differ in footprint.
    for board in [connected_board(false, true), connected_board(true, false)] {
        let scene = Scene::new(&board, options.policy());
        assert!(scene.row_candidates().is_empty());
        let with = plan(&board, &options);
        let without = without_row_structure(|| plan(&board, &options));
        assert!(!with.is_empty());
        assert_eq!(with, without);
    }
}

#[test]
fn planning_a_board_with_rows_is_deterministic() {
    let options = planner_options();
    let board = connected_board(true, true);
    assert!(!Scene::new(&board, options.policy()).row_candidates().is_empty());
    let first = plan(&board, &options);
    assert_eq!(first, plan(&board, &options));
}

#[test]
fn the_fast_score_row_term_is_the_row_defect_and_vanishes_when_disabled() {
    let board = ragged_board(Vec::new());
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let placements = poses(&board);
    let defect = row_defect_nm(&scene, &placements);
    assert_eq!(defect, mm(0.3));
    assert_eq!(defect, structure_metrics(&scene, &placements).row_defect_nm);
    let with = fast_score(&scene, &placements, &spacing, options.power_domain_weight).unwrap();
    let without =
        without_row_structure(|| fast_score(&scene, &placements, &spacing, options.power_domain_weight).unwrap());
    assert_eq!(with[..3], without[..3]);
    assert_eq!(with[3] - without[3], defect);
}

/// Cost of the `fast_score` row term on a grouped board (60 parts, ten
/// groups of six identical resistors): `cargo test --release -p copper-place
/// --test row_snapping -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure_the_fast_score_row_term() {
    let two = two_pad();
    let mut placements = Vec::new();
    let mut nets = Vec::new();
    let mut board_groups = Vec::new();
    for g in 0..10 {
        let mut members = Vec::new();
        for i in 0..6 {
            let reference = format!("R{g}_{i}");
            let (x, y) = (5.0 + i as f64 * 2.5, 5.0 + g as f64 * 3.5 + (i % 2) as f64 * 0.3);
            placements.push(rotated(&reference, &two.name, x, y, 0));
            members.push(reference);
        }
        for pair in members.windows(2) {
            nets.push(net(&format!("N{}", pair[0]), &[(pair[0].as_str(), "2"), (pair[1].as_str(), "1")]));
        }
        board_groups.push(members);
    }
    let mut board = board("cost", 60.0, 50.0, vec![two], placements, nets);
    for (index, members) in board_groups.iter().enumerate() {
        let members: Vec<&str> = members.iter().map(String::as_str).collect();
        board.placement_groups.push(group(&format!("module:g{index}"), &members));
    }
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let placements = poses(&board);
    let calls = 20_000;
    let time = |f: &dyn Fn()| {
        let start = Instant::now();
        for _ in 0..calls {
            f();
        }
        start.elapsed().as_secs_f64() * 1e6 / calls as f64
    };
    let score = time(&|| {
        fast_score(&scene, &placements, &spacing, options.power_domain_weight).unwrap();
    });
    let bare = without_row_structure(|| {
        time(&|| {
            fast_score(&scene, &placements, &spacing, options.power_domain_weight).unwrap();
        })
    });
    let term = time(&|| {
        row_defect_nm(&scene, &placements);
    });
    println!("fast_score with row term {score:.2} us, without {bare:.2} us, row term alone {term:.2} us");
}

/// Cost of the row term on a flat BysseControl-sized board (no groups): 32
/// channels of a connector, a FET, a flyback diode and three resistors, four
/// octal drivers and a controller, about 200 parts; every channel part is in
/// an inferred repeat class. `cargo test --release -p copper-place --test
/// row_snapping -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure_the_fast_score_row_term_on_a_flat_channel_board() {
    let two = two_pad();
    let fet = footprint(
        "test/fet",
        vec![pad("D", 0.0, -0.6, 0.5, 0.4), pad("G", -0.5, 0.6, 0.5, 0.4), pad("S", 0.5, 0.6, 0.5, 0.4)],
        1.6,
        1.6,
    );
    let pins = |name: &str, count: usize| {
        let pads = (0..count).map(|i| pad(&format!("{}", i + 1), -4.0 + i as f64 * 0.4, 0.0, 0.25, 0.6)).collect();
        footprint(name, pads, 9.0, 3.0)
    };
    let (driver, mcu) = (pins("test/driver", 20), pins("test/mcu", 64));
    let value = |p: Placement, v: &str| Placement { value: v.to_owned(), ..p };
    let mut placements = vec![placement("U_MCU", &mcu.name, 100.0, 70.0)];
    let mut nets = vec![copper_pcb::board::PhysicalNet { name: "GND".to_owned(), pads: Vec::new() }];
    for bank in 0..4 {
        let u = format!("U_DRV{bank}");
        placements.push(placement(&u, &driver.name, 20.0 + bank as f64 * 36.0, 45.0));
        let rail = format!("V24_{bank}");
        let mut rail_pads = Vec::new();
        for i in 0..8 {
            let k = bank * 8 + i;
            let x = 5.0 + k as f64 * 4.5;
            let (j, q, d) = (format!("J{k}"), format!("Q{k}"), format!("D{k}"));
            let (rg, rgpd, ripd) = (format!("RG{k}"), format!("RGPD{k}"), format!("RIPD{k}"));
            placements.push(value(placement(&j, &two.name, x, 5.0), "conn"));
            placements.push(placement(&q, &fet.name, x, 15.0 + (k % 3) as f64 * 0.2));
            placements.push(value(placement(&d, &two.name, x, 10.0), "diode"));
            placements.push(value(placement(&rg, &two.name, x - 1.2, 22.0), "100"));
            placements.push(value(placement(&rgpd, &two.name, x + 1.2, 22.0), "100k"));
            placements.push(value(placement(&ripd, &two.name, x, 28.0 + (k % 2) as f64 * 0.3), "100k"));
            rail_pads.push((j.clone(), "1"));
            rail_pads.push((d.clone(), "2"));
            let (pin, mcu_pin) = (format!("{}", i + 1), format!("{}", k + 1));
            nets.push(net(&format!("SOL{k}"), &[(j.as_str(), "2"), (d.as_str(), "1"), (q.as_str(), "D")]));
            nets.push(net(&format!("GATE{k}"), &[(q.as_str(), "G"), (rg.as_str(), "2"), (rgpd.as_str(), "1")]));
            nets.push(net(&format!("DRV{k}"), &[(u.as_str(), pin.as_str()), (rg.as_str(), "1")]));
            let input = format!("{}", i + 11);
            nets.push(net(
                &format!("PWM{k}"),
                &[(u.as_str(), input.as_str()), ("U_MCU", mcu_pin.as_str()), (ripd.as_str(), "1")],
            ));
            for (reference, pad) in [(q.as_str(), "S"), (rgpd.as_str(), "2"), (ripd.as_str(), "2")] {
                nets[0].pads.push(copper_pcb::board::PadReference::new(reference, pad));
            }
        }
        let rail_pads: Vec<(&str, &str)> = rail_pads.iter().map(|(r, p)| (r.as_str(), *p)).collect();
        nets.push(net(&rail, &rail_pads));
    }
    let board = board("flat-cost", 160.0, 90.0, vec![two, fet, driver, mcu], placements, nets);
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let detect = Instant::now();
    let repeats = copper_place::repeats::infer_repeats(&board);
    let detection_ms = detect.elapsed().as_secs_f64() * 1e3;
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let placements = poses(&board);
    let calls = 2_000;
    let time = |f: &dyn Fn()| {
        let start = Instant::now();
        for _ in 0..calls {
            f();
        }
        start.elapsed().as_secs_f64() * 1e6 / calls as f64
    };
    let score = time(&|| {
        fast_score(&scene, &placements, &spacing, options.power_domain_weight).unwrap();
    });
    let bare = without_row_structure(|| {
        time(&|| {
            fast_score(&scene, &placements, &spacing, options.power_domain_weight).unwrap();
        })
    });
    let term = time(&|| {
        row_defect_nm(&scene, &placements);
    });
    let metrics = structure_metrics(&scene, &placements).repeats;
    println!(
        "{} parts, {} repeat classes ({} members), {} channels, {} repeat row sets; detection {detection_ms:.1} ms",
        board.placements.len(),
        repeats.classes.len(),
        repeats.member_count(),
        repeats.channels.len(),
        metrics.row_set_count
    );
    println!("fast_score with row term {score:.2} us, without {bare:.2} us, row term alone {term:.2} us");
}

#[test]
fn the_rows_ablation_option_plans_as_without_row_structure() {
    use copper_place::options::PlacementAblation;
    // A group of four identical resistors between two fixed headers, the
    // right one's pins stepping 3 mm sideways per pin, so wirelength alone
    // leaves them ragged: the row term and row snapping take part. The
    // ablation equals the test hook and changes the plan; nothing switched
    // off is the default.
    let two = two_pad();
    let column = |name: &str, step: f64| {
        let pads = (0..4)
            .map(|i| pad(&(i + 1).to_string(), i as f64 * step - 1.5 * step, i as f64 * 3.0 - 4.5, 0.6, 0.6))
            .collect();
        footprint(name, pads, 1.6 + 3.0 * step, 10.6)
    };
    let (left, right) = (column("test/left", 0.0), column("test/right", 3.0));
    let mut placements = vec![rotated("JA", &left.name, 6.0, 15.0, 0), rotated("JB", &right.name, 34.0, 15.0, 0)];
    let mut nets = Vec::new();
    for i in 0..4 {
        let (reference, pin) = (format!("R{}", i + 1), (i + 1).to_string());
        placements.push(rotated(&reference, &two.name, 20.0, 8.0 + i as f64 * 4.0, 0));
        nets.push(net(&format!("L{i}"), &[("JA", pin.as_str()), (reference.as_str(), "1")]));
        nets.push(net(&format!("R{i}"), &[("JB", pin.as_str()), (reference.as_str(), "2")]));
    }
    let mut board = board("rows", 46.0, 30.0, vec![two, left, right], placements, nets);
    for (reference, x, y) in [("JA", 6.0, 15.0), ("JB", 34.0, 15.0)] {
        board.placement_rules.push(copper_pcb::board::ComponentPlacementRule {
            fixed_position: Some(pt(x, y)),
            fixed_rotation_degrees: Some(Decimal::from_i64(0)),
            ..copper_pcb::board::ComponentPlacementRule::new(reference)
        });
    }
    board.placement_groups.push(group("module:rows", &["R1", "R2", "R3", "R4"]));
    let options = planner_options();
    assert!(!Scene::new(&board, options.policy()).row_candidates().is_empty());
    let default = plan(&board, &options);
    let ablated_options = PlannerOptions {
        ablation: PlacementAblation { rows: true, ..PlacementAblation::default() },
        ..options.clone()
    };
    let ablated = plan(&board, &ablated_options);
    assert_eq!(ablated, without_row_structure(|| plan(&board, &options)));
    // With rows the four form one aligned column; without, they stay ragged.
    assert_eq!(default[0].metrics.structure.row_defect_nm, 0);
    assert!(ablated[0].metrics.structure.row_defect_nm > 0);
    assert_ne!(ablated, default);
    let none = PlannerOptions { ablation: PlacementAblation::default(), ..options.clone() };
    assert_eq!(plan(&board, &none), default);
}
