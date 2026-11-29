//! Channel replication (placement structure plan S6) on small flat synthetic
//! boards: every channel of a replica set is placed as a copy of one compact,
//! legal prototype through the slot correspondence (turned with a 180-degree
//! anchor), a blocked channel falls back alone, a fixed non-anchor member is
//! respected, the result is deterministic, and a board where nothing
//! qualifies plans exactly as without replication.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::*;
use copper_pcb::board::{ComponentPlacementRule, PadReference, PhysicalBoard, Placement};
use copper_physical::Point;
use copper_physical::footprint::PhysicalFootprint;
use copper_place::PlannerOptions;
use copper_place::planner::{Candidate, generate_placement_candidates, select_placement_candidate};
use copper_place::replication::without_channel_replication;
use copper_place::scene::{Poses, Scene};
use copper_units::Decimal;

fn two_pad() -> PhysicalFootprint {
    footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8)
}

fn connector() -> PhysicalFootprint {
    footprint("test/conn", vec![pad("1", -0.7, 0.0, 0.6, 0.8), pad("2", 0.7, 0.0, 0.6, 0.8)], 2.4, 1.2)
}

fn fet() -> PhysicalFootprint {
    footprint(
        "test/fet",
        vec![pad("D", 0.0, -0.6, 0.5, 0.4), pad("G", -0.5, 0.6, 0.5, 0.4), pad("S", 0.5, 0.6, 0.5, 0.4)],
        1.6,
        1.6,
    )
}

fn hub(pins: usize) -> PhysicalFootprint {
    let pads = (0..pins).map(|i| pad(&format!("{}", i + 1), -3.0 + i as f64 * 0.5, 0.0, 0.3, 0.6)).collect();
    footprint("test/hub", pads, 8.0, 2.0)
}

fn fixed(reference: &str, x: f64, y: f64, degrees: i64) -> ComponentPlacementRule {
    ComponentPlacementRule {
        fixed_position: Some(pt(x, y)),
        fixed_rotation_degrees: Some(Decimal::from_i64(degrees)),
        ..ComponentPlacementRule::new(reference)
    }
}

/// `count` output channels: connector J<k> (pin 1 on VBUS), FET Q<k> (drain
/// on the connector's pin 2, source on GND), gate resistor RG<k> (driven by
/// hub U1 pin k) and gate pull-down RPD<k> (to GND). Connectors are fixed
/// 4 mm apart along the top edge; with `bottom`, every second one sits on
/// the bottom edge turned by 180 degrees. Movable parts start scattered.
fn channels(count: usize, bottom: bool) -> PhysicalBoard {
    let (two, conn, fet, hub) = (two_pad(), connector(), fet(), hub(count.max(3)));
    let mut placements = vec![placement("U1", &hub.name, 30.0, 20.0)];
    let mut nets = vec![net("VBUS", &[]), net("GND", &[])];
    let mut rules = Vec::new();
    for k in 1..=count {
        let x = 6.0 + 4.0 * ((k - 1) / if bottom { 2 } else { 1 }) as f64;
        let low = bottom && k % 2 == 0;
        let (y, degrees) = if low { (35.0, 180) } else { (5.0, 0) };
        let (j, q, rg, rpd) = (format!("J{k}"), format!("Q{k}"), format!("RG{k}"), format!("RPD{k}"));
        placements.push(rotated(&j, &conn.name, x, y, degrees));
        rules.push(fixed(&j, x, y, degrees));
        // Scattered starting poses: the planner, not the source, arranges them.
        let scatter = (k as f64 * 7.3) % 40.0 + 8.0;
        placements.push(placement(&q, &fet.name, scatter, 15.0 + (k % 3) as f64 * 4.0));
        placements.push(Placement { value: "100".into(), ..placement(&rg, &two.name, 50.0 - scatter / 2.0, 25.0) });
        placements.push(Placement { value: "100k".into(), ..placement(&rpd, &two.name, scatter, 28.0) });
        nets[0].pads.push(PadReference::new(&j, "1"));
        nets[1].pads.push(PadReference::new(&q, "S"));
        nets[1].pads.push(PadReference::new(&rpd, "2"));
        let pin = format!("{k}");
        nets.push(net(&format!("OUT{k}"), &[(j.as_str(), "2"), (q.as_str(), "D")]));
        nets.push(net(&format!("G{k}"), &[(q.as_str(), "G"), (rg.as_str(), "1"), (rpd.as_str(), "1")]));
        nets.push(net(&format!("DRV{k}"), &[(rg.as_str(), "2"), ("U1", pin.as_str())]));
    }
    let mut board = board("replication", 60.0, 40.0, vec![two, conn, fet, hub], placements, nets);
    board.placement_rules = rules;
    board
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

fn plan(board: &PhysicalBoard, options: &PlannerOptions) -> Candidate {
    let candidates = generate_placement_candidates(board, options).expect("candidates");
    select_placement_candidate(&candidates).expect("selected").clone()
}

fn poses(candidate: &Candidate) -> Poses {
    candidate.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect()
}

/// A member's pose in its connector's frame: the offset turned back by the
/// connector's rotation (0 or 180 degrees here) and the relative rotation.
fn relative(poses: &Poses, member: &str, anchor: &str) -> (Point, i64) {
    let (m, a) = (&poses[member], &poses[anchor]);
    let turn = a.rotation_degrees.to_i64().unwrap();
    let (dx, dy) = (m.position.x_nm - a.position.x_nm, m.position.y_nm - a.position.y_nm);
    let offset = if turn == 180 { Point::new(-dx, -dy) } else { Point::new(dx, dy) };
    (offset, (m.rotation_degrees.to_i64().unwrap() - turn).rem_euclid(360))
}

fn channel_shape(poses: &Poses, k: usize) -> Vec<(Point, i64)> {
    let anchor = format!("J{k}");
    ["Q", "RG", "RPD"].iter().map(|prefix| relative(poses, &format!("{prefix}{k}"), &anchor)).collect()
}

fn box_area_mm2(scene: &Scene, poses: &Poses, members: &[String]) -> f64 {
    let mut b = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    for member in members {
        let polygon = scene.polygon(&poses[member]);
        for p in polygon {
            b = (b.0.min(p.x_nm), b.1.min(p.y_nm), b.2.max(p.x_nm), b.3.max(p.y_nm));
        }
    }
    (b.2 - b.0) as f64 * (b.3 - b.1) as f64 / 1e12
}

fn members(k: usize) -> Vec<String> {
    ["J", "Q", "RG", "RPD"].iter().map(|p| format!("{p}{k}")).collect()
}

#[test]
fn every_channel_is_a_compact_legal_copy_of_one_prototype() {
    let board = channels(5, false);
    let options = options();
    let candidate = plan(&board, &options);
    let poses = poses(&candidate);
    let scene = Scene::new(&board, options.policy());
    assert!(scene.checker.placement_solution_is_legal(&poses).unwrap());
    let report = &candidate.metrics.structure.repeats.replication;
    assert_eq!(report.sets.len(), 1, "{report:?}");
    assert_eq!((report.sets[0].applied, report.sets[0].fallen_back, report.sets[0].anchored), (5, 0, 5));
    assert!(report.sets[0].variant.is_some());
    assert_eq!(report.unreplicated, None);
    let prototype = channel_shape(&poses, 1);
    for k in 2..=5 {
        assert_eq!(channel_shape(&poses, k), prototype, "channel {k}");
    }
    assert_eq!(candidate.metrics.structure.repeats.replica_deviation_nm, 0);
    assert_eq!(candidate.metrics.structure.repeats.replica_count, 4);
    // Compact: the four parts (about 7.5 mm2 of courtyard) fit in a column of
    // the 4 mm connector pitch, well under 40 mm2 per channel.
    for k in 1..=5 {
        let area = box_area_mm2(&scene, &poses, &members(k));
        assert!(area < 40.0, "channel {k}: {area} mm2");
    }
}

#[test]
fn a_rotated_anchor_turns_the_prototype_with_it() {
    let board = channels(6, true);
    let options = options();
    let candidate = plan(&board, &options);
    let poses = poses(&candidate);
    let report = &candidate.metrics.structure.repeats.replication;
    assert_eq!((report.sets[0].applied, report.sets[0].fallen_back), (6, 0), "{report:?}");
    let prototype = channel_shape(&poses, 1);
    for k in 2..=6 {
        assert_eq!(channel_shape(&poses, k), prototype, "channel {k}");
    }
    // The bottom copies grow upwards, the top ones downwards.
    assert!(poses["Q1"].position.y_nm > poses["J1"].position.y_nm);
    assert!(poses["Q2"].position.y_nm < poses["J2"].position.y_nm);
    assert_eq!(candidate.metrics.structure.repeats.replica_deviation_nm, 0);
}

#[test]
fn a_blocked_channel_falls_back_without_disturbing_the_others() {
    // J3 turned by 45 degrees: a copy would need 45-degree members, which no
    // member allows, so channel 3 alone goes back to ordinary placement.
    let mut board = channels(5, false);
    let rule = board.placement_rules.iter_mut().find(|r| r.reference == "J3").unwrap();
    rule.fixed_rotation_degrees = Some(Decimal::from_i64(45));
    board.placements.iter_mut().find(|p| p.reference == "J3").unwrap().rotation_degrees = Decimal::from_i64(45);
    let options = options();
    let candidate = plan(&board, &options);
    let poses = poses(&candidate);
    let report = &candidate.metrics.structure.repeats.replication;
    assert_eq!((report.sets[0].applied, report.sets[0].fallen_back), (4, 1), "{report:?}");
    let shape = channel_shape(&poses, 1);
    for k in [2, 4, 5] {
        assert_eq!(channel_shape(&poses, k), shape, "channel {k}");
    }
    let scene = Scene::new(&board, options.policy());
    assert!(scene.checker.placement_solution_is_legal(&poses).unwrap());
}

#[test]
fn a_fixed_obstacle_never_moves_and_copies_stay_identical() {
    let options = options();
    // A fixed foreign part exactly where channel 3's FET would go unblocked.
    let free = poses(&plan(&channels(5, false), &options));
    let mut board = channels(5, false);
    let blocker = footprint("test/blocker", vec![pad("1", 0.0, 0.0, 0.6, 0.6)], 1.0, 1.0);
    board.footprints.insert(blocker.name.clone(), blocker);
    let spot = free["Q3"].position;
    board.placements.push(Placement { position: spot, ..placement("B1", "test/blocker", 0.0, 0.0) });
    board.placement_rules.push(fixed("B1", spot.x_nm as f64 / 1e6, spot.y_nm as f64 / 1e6, 0));
    let candidate = plan(&board, &options);
    let poses = poses(&candidate);
    let report = &candidate.metrics.structure.repeats.replication;
    let set = &report.sets[0];
    assert_eq!(set.applied + set.fallen_back, 5, "{report:?}");
    assert_eq!(poses["B1"].position, spot);
    // Either another variant fits every channel, or channel 3 alone falls
    // back; the applied channels are copies of one shape either way.
    let shapes: Vec<_> = (1..=5).map(|k| channel_shape(&poses, k)).collect();
    let majority =
        shapes.iter().filter(|s| **s == shapes[0]).count().max(shapes.iter().filter(|s| **s == shapes[1]).count());
    assert!(majority as i64 >= set.applied, "{report:?}");
    let scene = Scene::new(&board, options.policy());
    assert!(scene.checker.placement_solution_is_legal(&poses).unwrap());
}

#[test]
fn a_fixed_non_anchor_member_is_respected() {
    let mut board = channels(5, false);
    // Q2 is fixed far from its connector: channel 2 cannot be a copy.
    board.placement_rules.push(fixed("Q2", 40.0, 30.0, 90));
    let options = options();
    let candidate = plan(&board, &options);
    let poses = poses(&candidate);
    assert_eq!(poses["Q2"].position, pt(40.0, 30.0));
    assert_eq!(poses["Q2"].rotation_degrees, Decimal::from_i64(90));
    let report = &candidate.metrics.structure.repeats.replication;
    assert_eq!((report.sets[0].applied, report.sets[0].fallen_back), (4, 1), "{report:?}");
    let prototype = channel_shape(&poses, 1);
    for k in [3, 4, 5] {
        assert_eq!(channel_shape(&poses, k), prototype, "channel {k}");
    }
}

#[test]
fn every_anchored_channel_with_another_fixed_member_still_plans() {
    // Every channel has its connector and its FET fixed, so no channel is
    // left to build the prototype at without a fixed member in it. The
    // candidates for the FET slot must not be checked against the FET itself.
    let mut board = channels(3, false);
    for k in 1..=3 {
        let x = 6.0 + 4.0 * (k - 1) as f64;
        board.placement_rules.push(fixed(&format!("Q{k}"), x + 0.5 * k as f64, 12.0 + k as f64, 0));
        let pose = board.placements.iter_mut().find(|p| p.reference == format!("Q{k}")).unwrap();
        pose.position = pt(x + 0.5 * k as f64, 12.0 + k as f64);
    }
    let options = options();
    let candidate = plan(&board, &options);
    let scene = Scene::new(&board, options.policy());
    let poses = poses(&candidate);
    assert!(scene.checker.placement_solution_is_legal(&poses).unwrap());
    for k in 1..=3 {
        let x = 6.0 + 4.0 * (k - 1) as f64;
        assert_eq!(poses[&format!("Q{k}")].position, pt(x + 0.5 * k as f64, 12.0 + k as f64));
    }
}

#[test]
fn a_channel_wired_differently_between_its_slots_is_no_copy_site() {
    // The slot correspondence is inferred. With the gate resistor and the
    // pull-down of channel 2 in each other's slots, slot for slot it is a
    // different circuit from the others and must not take their arrangement.
    let board = channels(4, false);
    let options = options();
    let scene = Scene::new(&board, options.policy());
    let slots = |k: usize| vec![format!("J{k}"), format!("Q{k}"), format!("RG{k}"), format!("RPD{k}")];
    let mut listed: Vec<Vec<String>> = (1..=4).map(slots).collect();
    assert_eq!(copper_place::replication::wiring_consistent_channels(&scene, &listed, 0), vec![0, 1, 2, 3]);
    listed[1].swap(2, 3);
    assert_eq!(copper_place::replication::wiring_consistent_channels(&scene, &listed, 0), vec![0, 2, 3]);
}

#[test]
fn replication_is_deterministic() {
    let board = channels(6, true);
    let options = PlannerOptions { seed_count: Some(2), candidate_count: 2, ..options() };
    let first = generate_placement_candidates(&board, &options).expect("candidates");
    let second = generate_placement_candidates(&board, &options).expect("candidates");
    assert_eq!(first, second);
    let mut shuffled = board.clone();
    shuffled.nets.reverse();
    let third = generate_placement_candidates(&shuffled, &options).expect("candidates");
    let positions = |c: &[Candidate]| -> Vec<Vec<(String, Point)>> {
        c.iter().map(|c| c.placements.iter().map(|p| (p.reference.clone(), p.position)).collect()).collect()
    };
    assert_eq!(positions(&first), positions(&third));
}

#[test]
fn nothing_qualifies_plans_exactly_as_before() {
    let options = PlannerOptions { seed_count: Some(2), candidate_count: 2, ..options() };
    // Two channels: fewer than MIN_REPLICAS copies, so no replica set at all.
    let two = channels(2, false);
    // Every member of every channel fixed: nothing for replication to place.
    let mut all_fixed = channels(4, false);
    let held: Vec<(String, Point, i64)> = all_fixed
        .placements
        .iter()
        .filter(|p| p.reference != "U1" && !p.reference.starts_with('J'))
        .enumerate()
        .map(|(i, p)| (p.reference.clone(), pt(4.0 + (i % 12) as f64 * 4.5, 12.0 + (i / 12) as f64 * 5.0), 0))
        .collect();
    for (reference, position, degrees) in held {
        all_fixed.placement_rules.push(ComponentPlacementRule {
            fixed_position: Some(position),
            fixed_rotation_degrees: Some(Decimal::from_i64(degrees)),
            ..ComponentPlacementRule::new(&reference)
        });
    }
    // A ring: anchors at six different angles, only two of them a right angle
    // apart. Replication leaves such a set alone instead of copying a few.
    let mut ring = channels(6, false);
    for k in 1..=6usize {
        let (x, degrees) = (6.0 + 6.0 * (k - 1) as f64, 30 * (k as i64 - 1));
        let j = format!("J{k}");
        let rule = ring.placement_rules.iter_mut().find(|r| r.reference == j).unwrap();
        rule.fixed_position = Some(pt(x, 5.0));
        rule.fixed_rotation_degrees = Some(Decimal::from_i64(degrees));
        let pose = ring.placements.iter_mut().find(|p| p.reference == j).unwrap();
        pose.position = pt(x, 5.0);
        pose.rotation_degrees = Decimal::from_i64(degrees);
    }
    let ring_report = generate_placement_candidates(&ring, &options).expect("ring candidates")[0]
        .metrics
        .structure
        .repeats
        .replication
        .clone();
    assert_eq!(ring_report.applied(), 0, "{ring_report:?}");
    assert!(ring_report.sets[0].variant.is_none());
    let ring_with = generate_placement_candidates(&ring, &options).expect("candidates");
    let ring_without =
        without_channel_replication(|| generate_placement_candidates(&ring, &options).expect("candidates"));
    let placements = |c: &[Candidate]| -> Vec<Vec<Placement>> { c.iter().map(|c| c.placements.clone()).collect() };
    assert_eq!(placements(&ring_with), placements(&ring_without));
    for board in [two, all_fixed] {
        let with = generate_placement_candidates(&board, &options).expect("candidates");
        let without =
            without_channel_replication(|| generate_placement_candidates(&board, &options).expect("candidates"));
        assert!(!with.is_empty());
        assert_eq!(with, without);
        assert!(with.iter().all(|c| c.metrics.structure.repeats.replication.sets.is_empty()));
    }
}

#[test]
fn free_channels_are_placed_as_units_near_their_seeds() {
    // No member fixed: each channel is anchored at its seed centroid and
    // placed whole; every copy has the same shape relative to its anchor.
    let mut board = channels(4, false);
    board.placement_rules.clear();
    let options = options();
    let candidate = plan(&board, &options);
    let poses = poses(&candidate);
    let report = &candidate.metrics.structure.repeats.replication;
    assert_eq!(report.sets.len(), 1, "{report:?}");
    assert_eq!((report.sets[0].anchored, report.sets[0].applied, report.sets[0].fallen_back), (0, 4, 0), "{report:?}");
    // The anchor is the largest member (the connector); free copies share its rotation.
    let rotation = &poses["J1"].rotation_degrees;
    assert!((2..=4).all(|k| poses[&format!("J{k}")].rotation_degrees == *rotation));
    let shape = channel_shape(&poses, 1);
    for k in 2..=4 {
        assert_eq!(channel_shape(&poses, k), shape, "channel {k}");
    }
    assert_eq!(candidate.metrics.structure.repeats.replica_deviation_nm, 0);
    let scene = Scene::new(&board, options.policy());
    assert!(scene.checker.placement_solution_is_legal(&poses).unwrap());
}

#[test]
fn the_replication_ablation_option_plans_as_without_replication() {
    use copper_place::options::PlacementAblation;
    // A board where replication is active: the ablation must change the plan,
    // equal the test hook, and nothing switched off must equal the default.
    let board = channels(6, false);
    let default = generate_placement_candidates(&board, &options()).expect("candidates");
    assert!(default[0].metrics.structure.repeats.replication.applied() > 0);
    let ablated_options = PlannerOptions {
        ablation: PlacementAblation { replication: true, ..PlacementAblation::default() },
        ..options()
    };
    let ablated = generate_placement_candidates(&board, &ablated_options).expect("candidates");
    assert_eq!(ablated, without_channel_replication(|| generate_placement_candidates(&board, &options()).unwrap()));
    assert_ne!(ablated, default);
    assert_eq!(ablated[0].metrics.structure.repeats.replication.applied(), 0);
    let none = PlannerOptions { ablation: PlacementAblation::parse("none").unwrap(), ..options() };
    assert_eq!(none, options());
    assert_eq!(generate_placement_candidates(&board, &none).expect("candidates"), default);
    // All three switched off is not the default either.
    let all = PlannerOptions { ablation: PlacementAblation::parse("all").unwrap(), ..options() };
    assert_ne!(generate_placement_candidates(&board, &all).expect("candidates"), default);
}
