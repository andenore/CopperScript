//! Inferred repeat structure (placement structure plan S1b) on small flat
//! synthetic boards: identical channels are found from connectivity alone,
//! shared nets and hubs do not merge them, a channel with one different part
//! is no replica, detection does not depend on board order, and repeat
//! classes are row candidates (with fixed members left in place) while boards
//! with neither groups nor repeats plan exactly as before.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::*;
use copper_pcb::board::{PhysicalBoard, Placement};
use copper_physical::footprint::PhysicalFootprint;
use copper_place::PlannerOptions;
use copper_place::escape::EscapeSpacingModel;
use copper_place::planner::generate_placement_candidates;
use copper_place::repeats::{RepeatStructure, infer_repeats};
use copper_place::rows::snap_rows;
use copper_place::scene::{Poses, Scene};
use copper_place::structure::{REPEAT_ROWS_IN_PLACEMENT, structure_metrics, without_row_structure};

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

fn valued(reference: &str, footprint: &str, x: f64, y: f64, value: &str) -> Placement {
    Placement { value: value.to_owned(), ..placement(reference, footprint, x, y) }
}

/// `count` output channels, each a connector J<k> (pin 1 on VBUS), a FET Q<k>
/// (drain on the connector's pin 2, source on GND), a gate resistor RG<k>
/// (100 ohm, driven by hub U1 pin k) and a gate pull-down RPD<k> (100 kohm to
/// GND). `pull_down(k)` is the pull-down value of channel k.
fn channels(count: usize, pull_down: impl Fn(usize) -> &'static str) -> PhysicalBoard {
    let (two, conn, fet, hub) = (two_pad(), connector(), fet(), hub(count.max(3)));
    let mut placements = vec![placement("U1", &hub.name, 30.0, 35.0)];
    let mut nets = vec![net("VBUS", &[]), net("GND", &[])];
    for k in 1..=count {
        // Channels 3 mm apart: the parts' minimum row pitch (1.6 mm body plus
        // the 0.5 mm gap, on the 1 mm grid), so a snapped row keeps its pitch.
        let x = 5.0 + 3.0 * k as f64;
        placements.push(placement(&format!("J{k}"), &conn.name, x, 5.0));
        placements.push(placement(&format!("Q{k}"), &fet.name, x, 12.0));
        placements.push(valued(&format!("RG{k}"), &two.name, x, 18.0, "100"));
        placements.push(valued(&format!("RPD{k}"), &two.name, x, 21.0, pull_down(k)));
        let (j, q, rg, rpd) = (format!("J{k}"), format!("Q{k}"), format!("RG{k}"), format!("RPD{k}"));
        nets[0].pads.push(copper_pcb::board::PadReference::new(&j, "1"));
        nets[1].pads.push(copper_pcb::board::PadReference::new(&q, "S"));
        nets[1].pads.push(copper_pcb::board::PadReference::new(&rpd, "2"));
        let pin = format!("{k}");
        nets.push(net(&format!("OUT{k}"), &[(j.as_str(), "2"), (q.as_str(), "D")]));
        nets.push(net(&format!("G{k}"), &[(q.as_str(), "G"), (rg.as_str(), "1"), (rpd.as_str(), "1")]));
        nets.push(net(&format!("DRV{k}"), &[(rg.as_str(), "2"), ("U1", pin.as_str())]));
    }
    board("repeats", 60.0, 40.0, vec![two, conn, fet, hub], placements, nets)
}

fn members(structure: &RepeatStructure) -> Vec<Vec<&str>> {
    structure.classes.iter().map(|c| c.members.iter().map(String::as_str).collect()).collect()
}

#[test]
fn a_flat_board_with_identical_channels_has_one_replica_set() {
    let board = channels(4, |_| "100k");
    let repeats = infer_repeats(&board);
    assert_eq!(
        members(&repeats),
        [
            vec!["J1", "J2", "J3", "J4"],
            vec!["Q1", "Q2", "Q3", "Q4"],
            vec!["RG1", "RG2", "RG3", "RG4"],
            vec!["RPD1", "RPD2", "RPD3", "RPD4"],
        ]
    );
    // U1 drives every gate resistor through its own pin: a hub, in no class
    // and in no channel.
    assert_eq!(repeats.hubs, ["U1"]);
    assert_eq!(repeats.shared_net_count, 2);
    let channels: Vec<Vec<&str>> =
        repeats.channels.iter().map(|c| c.members.iter().map(String::as_str).collect()).collect();
    assert_eq!(
        channels,
        [
            ["J1", "Q1", "RG1", "RPD1"],
            ["J2", "Q2", "RG2", "RPD2"],
            ["J3", "Q3", "RG3", "RPD3"],
            ["J4", "Q4", "RG4", "RPD4"],
        ]
    );
    assert!(repeats.channels.iter().all(|c| c.classes == [0, 1, 2, 3] && c.replica_set == Some(0)));
    assert_eq!(repeats.replica_sets, [vec![0, 1, 2, 3]]);
    // Reported with the placement's row sets: the four FETs are one aligned row.
    let scene = Scene::new(&board, PlannerOptions::default().policy());
    let poses: Poses = board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect();
    let metrics = structure_metrics(&scene, &poses).repeats;
    assert_eq!((metrics.class_count, metrics.member_count, metrics.channel_count), (4, 16, 4));
    assert_eq!(metrics.replica_set_count, 1);
    let rows: Vec<Vec<&str>> =
        metrics.classes[1].rows.iter().map(|r| r.set.members.iter().map(String::as_str).collect()).collect();
    assert_eq!(rows, [["Q1", "Q2", "Q3", "Q4"]]);
    assert_eq!(metrics.classes[1].rows[0].set.defect_nm, 0);
    assert!(metrics.channels.iter().all(|c| c.bounds_nm.is_some()));
}

#[test]
fn shared_nets_do_not_merge_channels() {
    // GND (every source and pull-down) and VBUS (every connector) touch all
    // channels; as private nets they would join everything into one channel.
    let repeats = infer_repeats(&channels(5, |_| "100k"));
    assert_eq!(repeats.shared_net_count, 2);
    assert_eq!(repeats.channels.len(), 5);
    for (k, channel) in repeats.channels.iter().enumerate() {
        assert!(channel.members.iter().all(|m| m.ends_with(&format!("{}", k + 1))), "{:?}", channel.members);
    }
    // Two channels share no net but the shared ones: fewer than MIN_REPEAT
    // copies make no class at all.
    assert!(infer_repeats(&channels(2, |_| "100k")).is_empty());
}

#[test]
fn a_channel_with_one_different_part_is_no_replica() {
    let repeats = infer_repeats(&channels(4, |k| if k == 2 { "47k" } else { "100k" }));
    // Channel 2's pull-down differs, and refinement carries that to every
    // part of channel 2; the other three channels still repeat.
    for class in &repeats.classes {
        assert_eq!(class.members.len(), 3, "{:?}", class.members);
        assert!(class.members.iter().all(|m| !m.ends_with('2')), "{:?}", class.members);
    }
    assert_eq!(repeats.replica_sets.len(), 1);
    let replicas: Vec<&str> =
        repeats.replica_sets[0].iter().map(|c| repeats.channels[*c].members[0].as_str()).collect();
    assert_eq!(replicas, ["J1", "J3", "J4"]);
}

#[test]
fn detection_is_deterministic_and_independent_of_board_order() {
    let board = channels(4, |_| "100k");
    let first = infer_repeats(&board);
    assert_eq!(first, infer_repeats(&board));
    let mut shuffled = board.clone();
    shuffled.placements.reverse();
    shuffled.placements.rotate_left(3);
    shuffled.nets.reverse();
    for net in &mut shuffled.nets {
        net.pads.reverse();
    }
    assert_eq!(first, infer_repeats(&shuffled));
}

fn ragged_fets(fixed: Option<&str>) -> (PhysicalBoard, PlannerOptions) {
    let mut board = channels(4, |_| "100k");
    // The FETs drift off their row; nothing groups them.
    for (reference, dy) in [("Q2", 0.4), ("Q3", -0.3)] {
        let pose = board.placements.iter_mut().find(|p| p.reference == reference).unwrap();
        pose.position.y_nm += mm(dy);
    }
    let mut options = PlannerOptions::default();
    if let Some(reference) = fixed {
        options.fixed_references.insert(reference.to_owned());
    }
    (board, options)
}

#[test]
fn repeat_classes_are_row_candidates_without_any_group() {
    let (board, options) = ragged_fets(None);
    assert!(board.placement_groups.is_empty());
    let scene = Scene::new(&board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let source: Poses = board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect();
    let before = structure_metrics(&scene, &source).repeats;
    assert_eq!(before.row_defect_nm, mm(0.7));
    let snapped = snap_rows(&scene, &source, &options, &spacing).unwrap();
    if !REPEAT_ROWS_IN_PLACEMENT {
        assert_eq!(snapped.placements, source);
        return;
    }
    assert!(snapped.snapped_sets >= 1);
    let ys: Vec<i64> = ["Q1", "Q2", "Q3", "Q4"].iter().map(|r| snapped.placements[*r].position.y_nm).collect();
    assert!(ys.iter().all(|y| *y == ys[0]), "{ys:?}");
    assert_eq!(structure_metrics(&scene, &snapped.placements).repeats.row_defect_nm, 0);
}

#[test]
fn fixed_repeat_members_stay_put() {
    let (board, options) = ragged_fets(Some("Q2"));
    let scene = Scene::new(&board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let source: Poses = board.placements.iter().map(|p| (p.reference.clone(), p.clone())).collect();
    let snapped = snap_rows(&scene, &source, &options, &spacing).unwrap();
    assert_eq!(snapped.placements["Q2"], source["Q2"]);
}

#[test]
fn boards_without_groups_or_repeats_plan_exactly_as_before() {
    let options = PlannerOptions {
        candidate_count: 2,
        seed_count: Some(2),
        decoupling_placement_trials: 0,
        ..PlannerOptions::default()
    }
    .validated()
    .expect("options");
    // Two channels: identical parts, but fewer than MIN_REPEAT copies.
    let board = channels(2, |_| "100k");
    let scene = Scene::new(&board, options.policy());
    assert!(scene.repeats().is_empty());
    assert!(scene.row_candidates().is_empty());
    let with = generate_placement_candidates(&board, &options).expect("candidates");
    let without = without_row_structure(|| generate_placement_candidates(&board, &options).expect("candidates"));
    assert!(!with.is_empty());
    assert_eq!(with, without);
}
