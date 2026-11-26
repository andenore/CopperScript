//! Structure metrics (placement structure plan S0): group fill, intrusions,
//! row defects, orientation mix and replica deviation on small synthetic
//! boards. These are measurements only and never rank candidates.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::*;
use copper_pcb::board::{
    PhysicalBoard, Placement, PlacementGroup, PlacementTarget, RelativePlacementKind, RelativePlacementRule,
};
use copper_physical::BoardSide;
use copper_physical::footprint::PhysicalFootprint;
use copper_place::PlannerOptions;
use copper_place::escape::EscapeSpacingModel;
use copper_place::metrics::{dominates, placement_metrics};
use copper_place::scene::{Poses, Scene};
use copper_place::structure::{StructureMetrics, structure_metrics};
use copper_units::Decimal;

fn two_pad() -> PhysicalFootprint {
    footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8)
}

fn three_pad() -> PhysicalFootprint {
    footprint(
        "test/three-pad",
        vec![pad("1", -0.5, 0.0, 0.4, 0.4), pad("2", 0.5, 0.0, 0.4, 0.4), pad("3", 0.0, 0.5, 0.4, 0.4)],
        1.6,
        0.8,
    )
}

fn group(name: &str, references: &[&str], source: &str) -> PlacementGroup {
    let references: Vec<String> = references.iter().map(|r| (*r).to_owned()).collect();
    PlacementGroup::new(name, &references, None, 100, source).expect("group")
}

fn back(placement: Placement) -> Placement {
    Placement { side: BoardSide::Back, ..placement }
}

fn poses(board: &PhysicalBoard) -> Poses {
    board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect()
}

fn measure(board: &PhysicalBoard) -> StructureMetrics {
    let scene = Scene::new(board, PlannerOptions::default().policy());
    structure_metrics(&scene, &poses(board))
}

/// One-pad parts (1 mm square body, no courtyard) at the given points.
fn squares(points: &[(&str, f64, f64)]) -> PhysicalBoard {
    let fp = one_pad();
    let placements = points.iter().map(|(r, x, y)| placement(r, &fp.name, *x, *y)).collect();
    board("structure", 60.0, 40.0, vec![fp], placements, Vec::new())
}

#[test]
fn a_board_without_groups_has_empty_structure_metrics() {
    let board = squares(&[("A", 10.0, 10.0), ("B", 11.5, 10.0), ("C", 30.0, 30.0)]);
    let structure = measure(&board);
    assert_eq!(structure, StructureMetrics::default());
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let metrics = placement_metrics(&scene, &poses(&board), &options, &spacing).unwrap();
    assert_eq!(metrics.structure, StructureMetrics::default());
}

#[test]
fn group_fill_is_member_courtyard_area_over_the_bounding_box() {
    let mut board = squares(&[("A", 10.0, 10.0), ("B", 12.0, 10.0), ("C", 30.0, 30.0), ("D", 30.0, 31.0)]);
    board.placement_groups.push(group("pair", &["A", "B"], "constraint"));
    board.placement_groups.push(group("stack", &["C", "D"], "constraint"));
    // A lone placed member is no shape to measure.
    board.placement_groups.push(group("lonely", &["A", "MISSING"], "constraint"));
    let structure = measure(&board);
    assert_eq!(structure.groups.len(), 2);
    let pair = &structure.groups[0];
    assert_eq!(pair.bounds_nm, (mm(9.5), mm(9.5), mm(12.5), mm(10.5)));
    assert_eq!((pair.member_area_um2, pair.bounds_area_um2), (2_000_000, 3_000_000));
    assert_eq!(pair.fill_ppm, 666_666);
    // Touching squares fill their box exactly.
    assert_eq!(structure.groups[1].fill_ppm, 1_000_000);
    // Weighted by box area: (2 + 2) / (3 + 2).
    assert_eq!(structure.group_fill_ppm, 800_000);
}

#[test]
fn intruders_are_same_side_non_members_inside_the_group_box() {
    let mut board = squares(&[("A", 10.0, 10.0), ("B", 13.0, 10.0), ("C", 11.5, 10.0), ("F", 30.0, 30.0)]);
    let fp = board.placements[0].footprint.clone();
    board.placements.push(back(placement("D", &fp, 11.5, 10.0)));
    // Half inside the box: 0.5 mm x 1 mm of overlap.
    board.placements.push(placement("E", &fp, 13.5, 10.0));
    board.placement_groups.push(group("module:m/inner", &["A", "B"], "hierarchy"));
    board.placement_groups.push(group("module:m", &["A", "B", "C"], "hierarchy"));
    let structure = measure(&board);
    let inner = &structure.groups[0];
    let names: Vec<&str> = inner.intruders.iter().map(|i| i.reference.as_str()).collect();
    // C is in the parent but not in the subgroup; D is on the other side; F is far away.
    assert_eq!(names, ["C", "E"]);
    assert_eq!(inner.intruders[0].overlap_area_um2, 1_000_000);
    assert_eq!(inner.intruders[1].overlap_area_um2, 500_000);
    assert_eq!(inner.intrusion_area_um2, 1_500_000);
    // In the parent, C is a member and is no intruder; E still overlaps.
    let parent = &structure.groups[1];
    let names: Vec<&str> = parent.intruders.iter().map(|i| i.reference.as_str()).collect();
    assert_eq!(names, ["E"]);
    assert_eq!(structure.group_intrusion_count, 3);
    assert_eq!(structure.group_intrusion_area_um2, 2_000_000);
}

#[test]
fn a_back_side_group_member_is_checked_against_back_side_parts() {
    let mut board = squares(&[("A", 10.0, 10.0), ("C", 30.0, 30.0)]);
    let fp = board.placements[0].footprint.clone();
    board.placements.push(back(placement("B", &fp, 30.0, 31.0)));
    board.placements.push(back(placement("X", &fp, 10.0, 10.0)));
    board.placement_groups.push(group("split", &["A", "B"], "constraint"));
    let structure = measure(&board);
    let names: Vec<&str> = structure.groups[0].intruders.iter().map(|i| i.reference.as_str()).collect();
    // C is inside the both-side outline but not inside the front member's own box;
    // X sits under A on the back but outside the back member's box.
    assert!(names.is_empty(), "{names:?}");
}

fn row_board() -> PhysicalBoard {
    let (two, three) = (two_pad(), three_pad());
    let placements = vec![
        rotated("R1", &two.name, 10.0, 10.0, 0),
        rotated("R2", &two.name, 12.0, 10.0, 180),
        rotated("R3", &two.name, 14.0, 10.3, 90),
        // Too far (more than three 1.6 mm pitches) from every other resistor.
        rotated("R4", &two.name, 40.0, 10.0, 0),
        // Bound to a pin by a pin-relative rule.
        rotated("R5", &two.name, 16.0, 10.0, 90),
        rotated("U1", &three.name, 11.0, 20.0, 0),
        rotated("U2", &three.name, 10.0, 22.5, 180),
        rotated("U3", &three.name, 10.4, 25.0, 180),
    ];
    let mut board = board("rows", 60.0, 40.0, vec![two, three], placements, Vec::new());
    board.placement_groups.push(group("module:m", &["R1", "R2", "R3", "R4", "R5", "U1", "U2", "U3"], "hierarchy"));
    board.relative_rules.push(RelativePlacementRule {
        kind: RelativePlacementKind::MaxDistance,
        targets: vec![
            PlacementTarget { reference: "R5".to_owned(), pad: Some("1".to_owned()) },
            PlacementTarget { reference: "U1".to_owned(), pad: Some("1".to_owned()) },
        ],
        distance_nm: Some(mm(2.0)),
        axis: None,
        tolerance_nm: 0,
        weight: 1,
    });
    board
}

#[test]
fn row_defect_is_the_span_across_the_row_axis_of_identical_neighbours() {
    let structure = measure(&row_board());
    let rows = &structure.groups[0].rows;
    assert_eq!(rows.len(), 2);
    let (resistors, packages) = (&rows[0], &rows[1]);
    // R4 is too far from the rest; R5 is pin-bound.
    assert_eq!(resistors.members, ["R1", "R2", "R3"]);
    assert_eq!(resistors.axis, "x");
    assert_eq!(resistors.defect_nm, mm(0.3));
    // U1 is pin-bound, so only U2 and U3 form a set, along y.
    assert_eq!(packages.members, ["U2", "U3"]);
    assert_eq!(packages.axis, "y");
    assert_eq!(packages.defect_nm, mm(0.4));
    assert_eq!(structure.row_set_count, 2);
    assert_eq!(structure.row_defect_nm, mm(0.3) + mm(0.4));
}

#[test]
fn orientation_mix_counts_rotations_off_the_majority_with_two_pad_symmetry() {
    let mut board = row_board();
    // Without the pin rule U1 joins U2 and U3; three pads have no 180 degree symmetry.
    board.relative_rules.clear();
    let structure = measure(&board);
    let rows = &structure.groups[0].rows;
    assert_eq!(rows.len(), 2);
    let (resistors, packages) = (&rows[0], &rows[1]);
    assert_eq!(resistors.members, ["R1", "R2", "R3", "R5"]);
    // R1 at 0 and R2 at 180 agree; R3 and R5 at 90 agree; the tie goes to 0.
    assert_eq!(resistors.rotation_degrees, Decimal::from_i64(0));
    assert_eq!(resistors.orientation_mix, 2);
    assert_eq!(packages.members, ["U1", "U2", "U3"]);
    assert_eq!(packages.axis, "y");
    assert_eq!(packages.defect_nm, mm(1.0));
    assert_eq!(packages.rotation_degrees, Decimal::from_i64(180));
    assert_eq!(packages.orientation_mix, 1);
    assert_eq!(structure.orientation_mix, 3);
    assert_eq!(structure.row_defect_nm, mm(0.3) + mm(1.0));
}

#[test]
fn a_row_set_shared_by_a_module_and_its_parent_counts_once() {
    let mut board = row_board();
    board.placement_groups.push(group("module:m/r", &["R1", "R2", "R3"], "hierarchy"));
    let structure = measure(&board);
    assert_eq!(structure.groups[1].rows.len(), 1);
    assert_eq!(structure.row_set_count, 2);
    assert_eq!(structure.row_defect_nm, mm(0.3) + mm(0.4));
}

fn replica_board(nudge: f64) -> PhysicalBoard {
    let (two, three) = (two_pad(), three_pad());
    // Instance b is instance a turned a quarter (x, y) -> (-y, x) and moved by (20, 20).
    let placements = vec![
        placement("a/R1", &two.name, 0.0 + 5.0, 0.0 + 5.0),
        placement("a/R2", &two.name, 2.0 + 5.0, 0.0 + 5.0),
        placement("a/U1", &three.name, 0.0 + 5.0, 1.0 + 5.0),
        placement("b/R1", &two.name, 20.0 + nudge, 20.0),
        placement("b/R2", &two.name, 20.0, 22.0),
        placement("b/U1", &three.name, 19.0, 20.0),
        // Same suffixes, different footprint for U1: another module.
        placement("c/R1", &two.name, 40.0, 5.0),
        placement("c/R2", &two.name, 42.0, 5.0),
        placement("c/U1", &two.name, 40.0, 6.0),
    ];
    let mut board = board("replicas", 60.0, 40.0, vec![two, three], placements, Vec::new());
    for path in ["a", "b", "c"] {
        let members: Vec<String> = ["R1", "R2", "U1"].iter().map(|r| format!("{path}/{r}")).collect();
        let members: Vec<&str> = members.iter().map(String::as_str).collect();
        board.placement_groups.push(group(&format!("module:{path}"), &members, "hierarchy"));
    }
    // Interface and constraint groups are never replicas.
    board.placement_groups.push(group("interface:x", &["a/R1", "b/R1"], "interface"));
    board
}

#[test]
fn an_exact_rotated_copy_has_zero_replica_deviation() {
    let structure = measure(&replica_board(0.0));
    assert_eq!(structure.replicas.len(), 1);
    let replica = &structure.replicas[0];
    assert_eq!((replica.group.as_str(), replica.prototype.as_str()), ("module:b", "module:a"));
    assert_eq!(replica.member_count, 3);
    assert_eq!(replica.rotation_degrees, 270);
    assert_eq!(replica.deviation_nm, 0);
    assert_eq!((structure.replica_count, structure.replica_deviation_nm), (1, 0));
}

#[test]
fn replica_deviation_is_the_rms_after_the_best_rigid_fit() {
    let structure = measure(&replica_board(0.3));
    // One member off by 0.3 mm: residuals 0.2, -0.1, -0.1 mm after the best
    // translation, so the RMS is sqrt(0.06 / 3) mm.
    assert_eq!(structure.replicas[0].rotation_degrees, 270);
    assert_eq!(structure.replica_deviation_nm, 141_421);
}

#[test]
fn structure_metrics_never_enter_candidate_ranking() {
    let mut board = squares(&[("A", 10.0, 10.0), ("B", 13.0, 10.0), ("C", 11.5, 10.0)]);
    board.placement_groups.push(group("pair", &["A", "B"], "constraint"));
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let measured = placement_metrics(&scene, &poses(&board), &options, &spacing).unwrap();
    assert_eq!(measured.structure.group_intrusion_count, 1);
    let mut blank = measured.clone();
    blank.structure = StructureMetrics::default();
    // The quality vector is the same ten entries with or without structure.
    assert_eq!(measured.quality_vector().len(), 10);
    assert_eq!(measured.quality_vector(), blank.quality_vector());
    assert!(!dominates(&measured, &blank) && !dominates(&blank, &measured));
}

#[test]
fn the_layout_report_carries_structure_totals_and_group_detail() {
    let mut board = squares(&[("A", 10.0, 10.0), ("B", 12.0, 10.0)]);
    board.placement_groups.push(group("pair", &["A", "B"], "constraint"));
    let options = PlannerOptions {
        candidate_count: 1,
        seed_count: Some(1),
        analytical_iterations: 0,
        refinement_passes: 0,
        escape_spacing_passes: 0,
        decoupling_placement_trials: 0,
        ..PlannerOptions::default()
    }
    .validated()
    .expect("options");
    let plan = copper_place::plan_placement(&board, &options).expect("plan");
    let document = plan.report.document();
    let metrics = document.get("metrics").expect("metrics");
    for key in ["group_fill_ppm", "group_intrusion_count", "row_defect_nm", "orientation_mix", "replica_deviation_nm"] {
        assert!(metrics.get(key).is_some(), "{key}");
    }
    let groups = document.get("structure").and_then(|s| s.get("groups")).and_then(|g| g.as_array()).expect("groups");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].get("name").and_then(|n| n.as_str()), Some("pair"));
    assert!(groups[0].get("bounds_nm").is_some() && groups[0].get("intruders").is_some());
}
