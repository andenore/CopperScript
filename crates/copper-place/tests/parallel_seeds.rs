//! Seeds run on worker threads: the candidates, the failed seed attempts and
//! the observed stages are those of running the seeds one after another.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use std::cell::RefCell;

use boards::*;
use copper_pcb::board::{ComponentPlacementRule, PhysicalBoard};
use copper_place::PlannerOptions;
use copper_place::planner::{
    generate_placement_candidates, generate_placement_candidates_with_progress, with_sequential_seeds,
};
use copper_units::Decimal;

/// A fixed eight-pin hub with six two-pad parts on its pins and a shared
/// return net, plus a fixed connector they also reach: enough freedom for
/// the seeds to differ.
fn fixture() -> (PhysicalBoard, PlannerOptions) {
    let two = footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8);
    let pads = (0..8).map(|i| pad(&format!("{}", i + 1), -1.75 + i as f64 * 0.5, 0.0, 0.3, 0.6)).collect();
    let hub = footprint("test/hub", pads, 5.0, 2.0);
    let mut placements = vec![placement("U1", &hub.name, 20.0, 15.0), placement("J1", &two.name, 5.0, 5.0)];
    let mut nets = vec![net("GND", &[("J1", "2")]), net("IN", &[("J1", "1"), ("U1", "8")])];
    for index in 1..=6 {
        let reference = format!("R{index}");
        placements.push(placement(&reference, &two.name, 20.0, 15.0));
        nets.push(net(&format!("N{index}"), &[("U1", &format!("{index}")), (&reference, "1")]));
        nets[0].pads.push(copper_pcb::board::PadReference::new(&reference, "2"));
    }
    let mut board = board("parallel-seeds", 40.0, 30.0, vec![two, hub], placements, nets);
    for (reference, x, y) in [("U1", 20.0, 15.0), ("J1", 5.0, 5.0)] {
        board.placement_rules.push(ComponentPlacementRule {
            fixed_position: Some(pt(x, y)),
            fixed_rotation_degrees: Some(Decimal::from_i64(0)),
            ..ComponentPlacementRule::new(reference)
        });
    }
    let options = PlannerOptions {
        seed_count: Some(3),
        candidate_count: 3,
        analytical_iterations: 40,
        decoupling_placement_trials: 0,
        ..PlannerOptions::default()
    };
    (board, options)
}

#[test]
fn parallel_seeds_give_the_sequential_candidates() {
    let (board, options) = fixture();
    let parallel = generate_placement_candidates(&board, &options).expect("candidates");
    let sequential = with_sequential_seeds(|| generate_placement_candidates(&board, &options).expect("candidates"));
    assert!(!parallel.is_empty());
    assert_eq!(parallel, sequential);
}

#[test]
fn parallel_seeds_report_every_stage_of_every_seed() {
    let (board, options) = fixture();
    let observe = |events: &RefCell<Vec<(String, i64, i64)>>| {
        let sink = RefCell::new(|stage: &str, seed: i64, seeds: i64| {
            events.borrow_mut().push((stage.to_owned(), seed, seeds))
        });
        generate_placement_candidates_with_progress(&board, &options, Some(&sink)).expect("candidates")
    };
    let parallel_events = RefCell::new(Vec::new());
    let parallel = observe(&parallel_events);
    let sequential_events = RefCell::new(Vec::new());
    let sequential = with_sequential_seeds(|| observe(&sequential_events));
    assert_eq!(parallel, sequential);
    let (mut parallel_events, sequential_events) = (parallel_events.into_inner(), sequential_events.into_inner());
    // Each seed's own stages keep their order; seeds interleave.
    for seed in 0..3 {
        let of = |events: &[(String, i64, i64)]| -> Vec<String> {
            events.iter().filter(|e| e.1 == seed && e.0 != "finished").map(|e| e.0.clone()).collect()
        };
        assert_eq!(of(&parallel_events), of(&sequential_events), "seed {seed}");
        assert_eq!(of(&sequential_events).first().map(String::as_str), Some("analytical"));
    }
    assert_eq!(parallel_events.pop(), Some(("finished".to_owned(), 3, 3)));
    assert_eq!(sequential_events.last(), Some(&("finished".to_owned(), 3, 3)));
}
