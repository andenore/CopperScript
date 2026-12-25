//! `tests/test_pair_obstacle_tuning_fallback.py`: clearance-aware tuning of
//! an exact pair whose legacy bumps would collide with held copper.

use copper_pcb::board::{NetMatchGroup, NetRoutingRule, PadReference, PhysicalBoard, TrackSegment};
use copper_physical::CopperKeepout;
use copper_physical::CopperLayer::Front as FRONT;
use copper_physical::Point;
use indexmap::IndexMap;

use crate::critical::{
    CriticalNetResult, CriticalRoutingResult, CriticalRoutingStatus, reject_bumps_in_holds, rejection_gate,
    retry_rejected_tuning, route_pair_exact, validate_candidate, without_tuning,
};
use crate::pair_search::PairSearchCandidate;
use crate::routing::GlobalNetRoute;
use crate::routing_clearance::RoutingClearanceIndex;
use crate::test_support_critical::*;

struct Scene {
    board: PhysicalBoard,
    lanes: (Vec<TrackSegment>, Vec<TrackSegment>),
    routes: IndexMap<String, GlobalNetRoute>,
    /// Space held for the planned escapes of pairs not routed yet.
    pending: Vec<CopperKeepout>,
}

/// `scene(renamed, blocked)`: the pair-via board on F.Cu only with J2 at
/// (25, 12), a held GND rail just above the pair (and, when blocked, one
/// just below), and an exact candidate whose B lane jogs 0.5 mm down.
fn scene(renamed: bool, blocked: bool) -> Scene {
    let mut board = super::pair_vias::board_fixture(false);
    let ground = track("GND", at(5_500_000, 10_700_000), at(24_500_000, 10_700_000), 800_000, FRONT);
    board.tracks = vec![ground.clone()];
    if blocked {
        board.tracks.push(TrackSegment { start: at(5_500_000, 12_210_000), end: at(24_500_000, 12_210_000), ..ground });
    }
    board.copper_keepouts.clear();
    board.placements[1].position = mm(25, 12);
    board.net_routing_rules = board
        .net_routing_rules
        .iter()
        .cloned()
        .map(|r| NetRoutingRule {
            allowed_layers: vec![FRONT],
            max_vias: Some(0),
            max_skew_nm: Some(100_000),
            tuning_amplitude_limit_nm: Some(MM),
            ..r
        })
        .collect();
    let path = |net: &str, points: &[Point]| -> Vec<TrackSegment> {
        points.windows(2).map(|w| track(net, w[0], w[1], 250_000, FRONT)).collect()
    };
    let mut first = path("A", &[at(5 * MM, 11_500_000), at(25 * MM, 11_500_000)]);
    let mut second = path(
        "B",
        &[
            at(5 * MM, 12_500_000),
            at(8 * MM, 12_500_000),
            at(8_500_000, 13 * MM),
            at(21_500_000, 13 * MM),
            at(22 * MM, 12_500_000),
            at(25 * MM, 12_500_000),
        ],
    );
    if renamed {
        let names: IndexMap<&str, &str> = [("A", "MINUS"), ("B", "PLUS"), ("GND", "RETURN")].into();
        let refs: IndexMap<&str, &str> = [("J1", "START"), ("J2", "END")].into();
        for pose in &mut board.placements {
            pose.reference = refs[pose.reference.as_str()].to_owned();
        }
        for net in &mut board.nets {
            net.name = names[net.name.as_str()].to_owned();
            net.pads = net.pads.iter().map(|p| PadReference::new(refs[p.component.as_str()], &p.pad)).collect();
        }
        for t in board.tracks.iter_mut().chain(first.iter_mut()).chain(second.iter_mut()) {
            t.net = names[t.net.as_str()].to_owned();
        }
        for rule in &mut board.net_routing_rules {
            rule.net = names[rule.net.as_str()].to_owned();
            rule.differential_partner = rule.differential_partner.as_deref().map(|p| names[p].to_owned());
        }
    }
    let mut bare = board.clone();
    bare.tracks.clear();
    // Python cleared the coarse guides and let the group owner prepare the
    // terminals; the exact owner here takes the real terminal accesses.
    let coarse = global_route(&bare, crate::routing::GlobalRouterOptions::default().tile_size_nm);
    Scene { board, lanes: (first, second), routes: guides_by_net(&coarse), pending: Vec::new() }
}

/// The exact candidate through the pair owner against the held copper:
/// `route_pair_group` with the candidate injected as the only search result.
/// Rejected geometric bumps take the owner's retry (`retry = false` stops
/// before it).
fn run(scene: &Scene, retry: bool) -> (CriticalNetResult, PhysicalBoard) {
    let board = &scene.board;
    let rules = &board.net_routing_rules;
    let untuned = [without_tuning(&rules[0]), without_tuning(&rules[1])];
    let complete = PairSearchCandidate {
        first: scene.lanes.0.clone(),
        second: scene.lanes.1.clone(),
        expanded_states: 0,
        search_index: 0,
        spine: Vec::new(),
        start_port: None,
        end_port: None,
        via_pairs: Vec::new(),
        return_vias: Vec::new(),
    };
    let mut held = board.clone();
    held.copper_keepouts.extend(scene.pending.iter().cloned());
    let holds = RoutingClearanceIndex::new(&held).expect("index");
    let path = complete.clone();
    let mut admit = |proposal: &PairSearchCandidate, tuning: bool| {
        let exact = (proposal.first.clone(), proposal.second.clone());
        let pair = if tuning { [&rules[0], &rules[1]] } else { [&untuned[0], &untuned[1]] };
        let (proposed, tracks, vias) =
            route_pair_exact(board, pair[0], pair[1], &scene.routes, &exact, (&[], &[]), &board.tracks)?;
        let outcome = validate_candidate(board, proposed, tracks, vias, &board.tracks, &board.vias, None)?;
        if tuning { reject_bumps_in_holds(&holds, &path, outcome) } else { Ok(outcome) }
    };
    let (mut result, mut tracks, mut vias) = admit(&complete, true).expect("pair");
    if retry
        && !result.connected
        && result.tuned_length_nm > 0
        && let Some(revised) =
            retry_rejected_tuning(&held, &rules[0], &rules[1], &complete, &mut admit).expect("retried")
    {
        (result, tracks, vias) = revised;
    }
    let mut routed = board.clone();
    routed.tracks.extend(tracks);
    routed.vias.extend(vias);
    (result, routed)
}

#[test]
fn clearance_aware_fallback_recovers_legacy_bump_collision() {
    for renamed in [false, true] {
        let scene = scene(renamed, false);
        let (failed, routed) = run(&scene, false);
        assert!(!failed.connected);
        assert!(routed.tracks == scene.board.tracks && routed.vias == scene.board.vias);
        let (result, routed) = run(&scene, true);
        assert!(result.connected, "{renamed}: {:?}", result.diagnostics);
        assert!(result.skew_nm <= 100_000 && result.tuned_length_nm > 0, "{result:?}");
        assert_eq!(routed.tracks[..scene.board.tracks.len()], scene.board.tracks[..]);
        assert!(scene.board.nets.iter().filter(|n| !n.pads.is_empty()).all(|n| net_connected(&routed, &n.name)));
        assert_eq!(super::pair_vias::hard_errors(&routed), Vec::<String>::new());
    }
}

#[test]
fn no_clear_tuning_room_keeps_all_generated_copper_disposable() {
    let scene = scene(false, true);
    let (result, routed) = run(&scene, true);
    assert!(!result.connected, "{result:?}");
    assert!(routed.tracks == scene.board.tracks && routed.vias == scene.board.vias);
}

/// The scene without rails, and with a keepout just above lane A (whose
/// copper spans y 11.375 to 11.625 mm) and, when `both`, just below it.
fn walled(both: bool) -> Scene {
    let mut scene = scene(false, false);
    scene.board.tracks.clear();
    let wall = |id: &str, y0: i64, y1: i64| front_wall(id, 5_500_000, y0, 24_500_000, y1);
    scene.board.copper_keepouts = vec![wall("above", 10_700_000, 11_374_000)];
    if both {
        scene.board.copper_keepouts.push(wall("below", 11_626_000, 11_800_000));
    }
    scene
}

/// Bumps that enter a keepout, not another net's copper, are retried too.
#[test]
fn bumps_in_a_keepout_are_retried_elsewhere() {
    let scene = walled(false);
    let (failed, _) = run(&scene, false);
    assert_eq!(rejection_gate(&failed.diagnostics).0, "DRC-COPPER-KEEPOUT", "{failed:?}");
    let (result, routed) = run(&scene, true);
    assert!(result.connected && result.skew_nm <= 100_000 && result.tuned_length_nm > 0, "{result:?}");
    assert_eq!(super::pair_vias::hard_errors(&routed), Vec::<String>::new());
}

/// Bumps that are legal now but close the planned escape of a pair not
/// routed yet move elsewhere, or are left out when there is no other room.
#[test]
fn bumps_leave_the_planned_escapes_of_later_pairs_free() {
    for both in [false, true] {
        let mut scene = walled(both);
        let (first, _) = run(&scene, false);
        assert!(!first.connected);
        scene.pending = std::mem::take(&mut scene.board.copper_keepouts);
        let (failed, _) = run(&scene, false);
        assert_eq!(rejection_gate(&failed.diagnostics).0, "pending_escape", "{failed:?}");
        let (result, routed) = run(&scene, true);
        assert!(result.connected && (result.skew_nm > 100_000) == both, "{both}: {result:?}");
        let mut held = routed.clone();
        held.copper_keepouts = scene.pending.clone();
        assert_eq!(super::pair_vias::hard_errors(&held), Vec::<String>::new());
    }
}

/// With no room for bumps the legal path stays, reported over its limit.
#[test]
fn a_legal_path_without_tuning_room_is_kept_over_its_skew_limit() {
    let scene = walled(true);
    assert!(!run(&scene, false).0.connected);
    let (result, routed) = run(&scene, true);
    assert!(result.connected && result.skew_nm > 100_000 && result.tuned_length_nm == 0, "{result:?}");
    assert!(result.warnings.iter().any(|warning| warning.starts_with("pair skew ")), "{:?}", result.warnings);
    assert_eq!(super::pair_vias::hard_errors(&routed), Vec::<String>::new());
}

/// The scene's pair as the critical stage leaves it, then the matching after
/// routing against the held copper: what was left, and both stage results.
fn run_late(scene: &Scene) -> (CriticalNetResult, CriticalRoutingResult, crate::detailed::DetailedRoutingResult) {
    run_late_beside(scene, &[])
}

/// `run_late` with `ordinary` copper routed after the pair.
fn run_late_beside(
    scene: &Scene,
    ordinary: &[TrackSegment],
) -> (CriticalNetResult, CriticalRoutingResult, crate::detailed::DetailedRoutingResult) {
    let (left, mut routed) = {
        let _late = crate::pair_tuning::use_late_tuning(true);
        run(scene, false)
    };
    routed.tracks.extend(ordinary.iter().cloned());
    let metrics = crate::detailed::DetailedRoutingMetrics {
        routed_net_count: 0,
        unrouted_net_count: 0,
        conflict_resource_count: 0,
        total_conflict_overflow: 0,
        track_count: 0,
        via_count: 0,
        total_length_nm: 0,
        passes: 1,
    };
    let mut critical = CriticalRoutingResult {
        status: CriticalRoutingStatus::Warning,
        board: routed.clone(),
        nets: vec![left.clone()],
        locked_tracks: routed.tracks.clone(),
        locked_vias: Vec::new(),
        global_routing_fingerprint: String::new(),
        routing_fingerprint: String::new(),
        reserved_track_count: 0,
        reserved_via_count: 0,
        bundles: Vec::new(),
        match_tuning: Vec::new(),
        plane_reservation_track_count: 0,
        plane_reservation_via_count: 0,
    };
    let mut detailed = crate::detailed::DetailedRoutingResult {
        status: crate::detailed::DetailedRoutingStatus::Success,
        locked_track_count: routed.tracks.len() as i64,
        locked_via_count: 0,
        board: routed,
        nets: Vec::new(),
        metrics,
        global_routing_fingerprint: String::new(),
        routing_fingerprint: String::new(),
        congestion: None,
    };
    crate::late_matching::match_after_routing(&mut critical, None, &mut detailed, None, &mut None).expect("matched");
    (left, critical, detailed)
}

/// The critical stage leaves the pair unbumped and does not count its skew
/// against it; after routing, the short member is matched clear of the held
/// rail, the other member and every stage's locked copper following it.
#[test]
fn pairs_are_matched_after_all_routing() {
    let mut scene = scene(false, false);
    scene.board.match_groups =
        vec![NetMatchGroup { id: "pair".to_owned(), nets: vec!["A".to_owned(), "B".to_owned()], max_skew_nm: 100_000 }];
    let (left, critical, detailed) = run_late(&scene);
    assert!(left.connected && left.warnings.is_empty() && left.tuned_length_nm == 0, "{left:?}");
    assert!(left.skew_nm > 100_000 && left.assumptions.iter().any(|a| a.starts_with("pair skew is left")), "{left:?}");
    let result = &critical.nets[0];
    assert!(result.skew_nm <= 100_000 && result.tuned_length_nm > 0 && result.warnings.is_empty(), "{result:?}");
    assert!(!result.assumptions.iter().any(|a| a.starts_with("pair skew is left")), "{result:?}");
    let long: Vec<_> = detailed.board.tracks.iter().filter(|t| t.net == "B").cloned().collect();
    assert_eq!(long, scene.lanes.1);
    assert_eq!(super::pair_vias::hard_errors(&detailed.board), Vec::<String>::new());
    assert_eq!(critical.board.tracks, detailed.board.tracks);
    assert_eq!(critical.locked_tracks, detailed.board.tracks);
    assert_eq!(detailed.locked_track_count, detailed.board.tracks.len() as i64);
    assert_eq!(critical.match_tuning[0].get("status").and_then(copper_json::Value::as_str), Some("within_limit"));
}

/// The matching after routing leaves nets with arched corners alone, so a
/// pair with one such member gets its bumps while it is routed.
#[test]
fn a_pair_with_one_arched_member_is_not_left_to_the_late_matching() {
    for member in [0, 1] {
        let mut scene = scene(false, false);
        scene.board.net_routing_rules[member].corner_style = copper_pcb::board::CornerStyle::Arc;
        assert_eq!(crate::arc_corners::corner_policies(&scene.board).len(), 1);
        let _late = crate::pair_tuning::use_late_tuning(true);
        let (result, routed) = run(&scene, true);
        assert!(result.connected && result.tuned_length_nm > 0 && result.skew_nm <= 100_000, "{member}: {result:?}");
        assert!(!result.assumptions.iter().any(|a| a.starts_with("pair skew is left")), "{member}: {result:?}");
        assert_eq!(super::pair_vias::hard_errors(&routed), Vec::<String>::new());
    }
}

/// Without room after routing the path stays as it was, reported over its limit.
#[test]
fn a_pair_without_room_after_routing_keeps_its_path() {
    let scene = walled(true);
    let (left, critical, detailed) = run_late(&scene);
    assert!(left.connected && left.warnings.is_empty());
    let result = &critical.nets[0];
    assert!(result.connected && result.skew_nm == left.skew_nm && result.tuned_length_nm == 0, "{result:?}");
    assert_eq!(result.warnings.iter().filter(|w| w.starts_with("pair skew ")).count(), 1, "{result:?}");
    assert_eq!(detailed.board.tracks, [scene.lanes.0, scene.lanes.1].concat());
}

/// An error the finished board already has elsewhere does not stop the
/// matching, though the bumps renumber the tracks its message names.
#[test]
fn errors_of_other_copper_do_not_stop_the_matching() {
    let scene = scene(false, false);
    let thin = track("GND", at(6 * MM, 5 * MM), at(8 * MM, 5 * MM), 10_000, FRONT);
    let (_, critical, detailed) = run_late_beside(&scene, &[thin]);
    let errors = super::pair_vias::hard_errors(&detailed.board);
    assert!(errors.iter().any(|error| error.contains("TRACK-WIDTH") || error.contains("width")), "{errors:?}");
    assert!(critical.nets[0].skew_nm <= 100_000 && critical.nets[0].warnings.is_empty(), "{:?}", critical.nets[0]);
}
