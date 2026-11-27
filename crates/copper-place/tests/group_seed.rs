//! Group seed centres (placement structure plan S3, seed part): a group with
//! anchors starts on the board near them even when the outline's bounding-box
//! centre is off the board, groups sharing anchors start apart, and groups
//! without anchors keep the spiral centre.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::*;
use copper_pcb::board::{ComponentPlacementRule, PhysicalBoard, PlacementGroup};
use copper_physical::footprint::PhysicalFootprint;
use copper_physical::geometry::point_in_polygon;
use copper_physical::{BoardOutline, Point};
use copper_place::PlannerOptions;
use copper_place::scene::{Poses, Scene};
use copper_place::seed::initial_seed;
use copper_units::Decimal;

fn two_pad() -> PhysicalFootprint {
    footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8)
}

fn module(name: &str, references: &[String]) -> PlacementGroup {
    PlacementGroup::new(name, references, None, 100, "hierarchy").expect("group")
}

fn fixed(reference: &str, x: f64, y: f64) -> ComponentPlacementRule {
    ComponentPlacementRule {
        fixed_position: Some(pt(x, y)),
        fixed_rotation_degrees: Some(Decimal::from_i64(0)),
        ..ComponentPlacementRule::new(reference)
    }
}

fn poses(board: &PhysicalBoard) -> Poses {
    board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect()
}

/// `count` two-pad members `PREFIX1..` of a module, chained by nets, the
/// first joined to the fixed part `J` by `anchor_net`.
fn add_module(board: &mut PhysicalBoard, prefix: &str, count: usize, anchor_net: Option<&str>) {
    let footprint = two_pad().name;
    let references: Vec<String> = (1..=count).map(|i| format!("{prefix}/R{i}")).collect();
    for reference in &references {
        board.placements.push(placement(reference, &footprint, 1.0, 1.0));
    }
    for pair in references.windows(2) {
        board.nets.push(net(&format!("{}_{}", pair[0], pair[1]), &[(&pair[0], "2"), (&pair[1], "1")]));
    }
    if let Some(name) = anchor_net {
        board.nets.push(net(name, &[("J", "1"), (&references[0], "1")]));
    }
    board.placement_groups.push(module(&format!("module:{prefix}"), &references));
}

fn centroid(seeded: &Poses, prefix: &str) -> (f64, f64) {
    let members: Vec<&Point> =
        seeded.iter().filter(|(r, _)| r.starts_with(&format!("{prefix}/"))).map(|(_, p)| &p.position).collect();
    let count = members.len() as f64;
    (
        members.iter().map(|p| p.x_nm as f64).sum::<f64>() / count / 1e6,
        members.iter().map(|p| p.y_nm as f64).sum::<f64>() / count / 1e6,
    )
}

#[test]
fn an_anchored_group_starts_on_a_concave_board_near_its_anchor() {
    // An L-shaped board: its bounding-box centre (30, 30) is in the notch.
    let mut board = board("l-shape", 60.0, 60.0, vec![two_pad()], Vec::new(), Vec::new());
    let outline = vec![pt(0.0, 0.0), pt(60.0, 0.0), pt(60.0, 20.0), pt(20.0, 20.0), pt(20.0, 60.0), pt(0.0, 60.0)];
    board.outline = BoardOutline::new(outline.clone(), Vec::new(), None, None).expect("outline");
    board.placements.push(placement("J", &two_pad().name, 50.0, 10.0));
    board.placement_rules.push(fixed("J", 50.0, 10.0));
    add_module(&mut board, "A", 12, Some("A_IN"));
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    assert!(!point_in_polygon(pt(30.0, 30.0), &outline));
    for seed in 0..2 {
        let seeded = initial_seed(&scene, &poses(&board), &options, seed).expect("seed");
        for (reference, pose) in &seeded {
            assert!(point_in_polygon(pose.position, &outline), "{reference} seeded off the board in seed {seed}");
        }
        // The only anchor is J's pad at (49.5, 10): the module starts in the
        // lower arm, not at the bounding-box centre.
        let (x, y) = centroid(&seeded, "A");
        assert!(x > 30.0 && y < 20.0, "module centroid ({x:.1}, {y:.1}) in seed {seed}");
    }
}

#[test]
fn groups_sharing_an_anchor_start_apart() {
    let mut board = board("shared", 100.0, 60.0, vec![two_pad()], Vec::new(), Vec::new());
    board.placements.push(placement("J", &two_pad().name, 50.0, 30.0));
    board.placement_rules.push(fixed("J", 50.0, 30.0));
    add_module(&mut board, "A", 40, Some("A_IN"));
    add_module(&mut board, "B", 40, Some("B_IN"));
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let seeded = initial_seed(&scene, &poses(&board), &options, 0).expect("seed");
    let (a, b) = (centroid(&seeded, "A"), centroid(&seeded, "B"));
    let distance = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    // Each module has 40 x 1.28 mm2 of courtyard; at the 50 % seed fill its
    // disc has a radius of about 5.7 mm. They must not start on top of each
    // other (the spiral put them 10 mm apart only by accident of order).
    let radius = (40.0 * 1.6 * 0.8 / (std::f64::consts::PI * 0.5)).sqrt();
    assert!(distance > 1.5 * radius, "module centroids {distance:.2} mm apart, radius {radius:.2} mm");
    // Both stay near their shared anchor rather than at the board's corners.
    for (x, y) in [a, b] {
        let reach = ((x - 49.5).powi(2) + (y - 30.0).powi(2)).sqrt();
        assert!(reach < 3.0 * radius, "module centroid ({x:.1}, {y:.1}) is {reach:.1} mm from the anchor");
    }
}

#[test]
fn groups_without_anchors_keep_the_spiral_centre() {
    let mut board = board("free", 100.0, 60.0, vec![two_pad()], Vec::new(), Vec::new());
    add_module(&mut board, "A", 6, None);
    add_module(&mut board, "B", 6, None);
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let groups: Vec<&PlacementGroup> = board.placement_groups.iter().collect();
    let primary = groups.iter().flat_map(|g| g.references.iter().map(move |r| (r.as_str(), *g))).collect();
    let centres =
        copper_place::group_seed::group_centres(&scene, &groups, &primary, &Poses::new(), &poses(&board)).unwrap();
    assert_eq!(centres, vec![None, None]);
    // The spiral: the first group at the board centre (50, 30), the second
    // one group step (10 mm) along the spiral; members two grid steps apart.
    let seeded = initial_seed(&scene, &poses(&board), &options, 0).expect("seed");
    assert_eq!(seeded["A/R1"].position, pt(50.0, 30.0));
    assert_eq!(seeded["B/R1"].position, pt(60.0, 20.0));
}
