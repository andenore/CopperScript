//! A pair whose lands lie inside a fine-pitch ball grid changes layer on
//! per-ball dogbones: side-by-side vias do not fit between the balls.

use copper_pcb::board::{NetRoutingRule, Stackup};
use copper_physical::CopperLayer::{Back as BACK, Front as FRONT, In1, In2, In3, In4};
use copper_physical::Point;
use copper_physical::footprint::{PadShape, Size};

use super::pair_outer_transitions::{Fixture, legal_on};
use crate::pair_search::PairSearchStats;
use crate::pair_vias::{Transition, TransitionTrace, transitions};
use crate::test_support_critical::*;

const PITCH: i64 = 800_000;

/// The land of column `x`, row `y` (zero-based) of the 12 x 12 array at (10, 10) mm.
fn ball(x: i64, y: i64) -> Point {
    at(10 * MM + (2 * x - 11) * PITCH / 2, 10 * MM + (2 * y - 11) * PITCH / 2)
}

/// A 12 x 12, 0.8 mm array of 0.3556 mm lands with one pair on the lands
/// `first` and `second`, and a two-pad part 20 mm away.
fn fixture(first: (i64, i64), second: (i64, i64)) -> Fixture {
    let mut pads = Vec::new();
    for y in 0..12 {
        for x in 0..12 {
            let local = at((2 * x - 11) * PITCH / 2, (2 * y - 11) * PITCH / 2);
            let mut pad = smd_pad(&format!("{x}_{y}"), local, 355_600);
            pad.shape = PadShape::Circle;
            pads.push(pad);
        }
    }
    let array = footprint("array", pads, Size { width_nm: 10 * MM, height_nm: 10 * MM });
    let header = footprint(
        "pair",
        vec![smd_pad("1", mm(0, 0), 400_000), smd_pad("2", mm(0, 1), 400_000)],
        Size { width_nm: 2 * MM, height_nm: 2 * MM },
    );
    let name = |(x, y): (i64, i64)| format!("{x}_{y}");
    let nets = vec![net("P", &[("U", &name(first)), ("J", "1")]), net("N", &[("U", &name(second)), ("J", "2")])];
    let mut board = board(
        "field",
        40,
        20,
        vec![array, header],
        vec![pose("U", "array", mm(10, 10)), pose("J", "pair", mm(32, 10))],
        nets,
    );
    board.rules.minimum_track_width_nm = 90_000;
    board.rules.minimum_clearance_nm = 90_000;
    board.rules.default_via_size_nm = 450_000;
    board.rules.default_via_drill_nm = 200_000;
    board.rules.minimum_hole_clearance_nm = 200_000;
    board.stackup = Stackup::new(vec![FRONT, In1, In2, In3, In4, BACK]);
    let member = |net: &str, partner: &str| NetRoutingRule {
        allowed_layers: vec![FRONT, In2, BACK],
        max_vias: Some(2),
        ..differential_rule(net, partner, 140_000, 200_000)
    };
    let rules = (member("P", "N"), member("N", "P"));
    board.net_routing_rules = vec![rules.0.clone(), rules.1.clone()];
    // Other nets' surface copper closes the field around the pair, as it does
    // on a populated array: a 0.1 mm F.Cu wall on the cell-centre lines two and
    // a half pitches out.
    let line = |i: i64| 10 * MM + (i - 6) * PITCH + PITCH / 2;
    let wall = |id: &str, x0: i64, y0: i64, x1: i64, y1: i64| keepout(id, &[FRONT], rectangle(x0, y0, x1, y1));
    let (low, high) = (line(2) - 50_000, line(7) + 50_000);
    board.copper_keepouts = vec![
        wall("left", low, low, low + 100_000, high),
        wall("right", high - 100_000, low, high, high),
        wall("below", low, low, high, low + 100_000),
        wall("above", low, high - 100_000, high, high),
    ];
    Fixture { board, rules, reference: "U" }
}

fn front_to_inner(f: &Fixture, a: Point, b: Point) -> Vec<Transition> {
    transitions(
        &f.board,
        &f.rules.0,
        &f.rules.1,
        (a, b),
        f.reference,
        f.reference,
        FRONT,
        In2,
        false,
        None,
        None,
        &mut TransitionTrace::default(),
        &mut PairSearchStats::default(),
    )
    .expect("transitions")
}

/// Every signal via stands on a cell centre beside its own land.
fn on_own_cells(transition: &Transition, a: Point, b: Point) -> bool {
    transition.vias.len() == 2
        && transition.vias.iter().zip([a, b]).all(|(via, land)| {
            (via.position.x_nm - land.x_nm).abs() == PITCH / 2 && (via.position.y_nm - land.y_nm).abs() == PITCH / 2
        })
}

#[test]
fn diagonal_inner_lands_take_per_ball_dogbones() {
    let f = fixture((4, 5), (5, 6));
    let (a, b) = (ball(4, 5), ball(5, 6));
    let found = front_to_inner(&f, a, b);
    assert!(!found.is_empty());
    for transition in &found {
        assert!(on_own_cells(transition, a, b), "{:?}", transition.vias);
        assert!(transition.port.first[0].start == a && transition.port.second[0].start == b);
        assert!(legal_on(&f.board, transition));
    }
    assert!(f.board.tracks.is_empty() && f.board.vias.is_empty());
    assert_eq!(found, front_to_inner(&f, a, b));
}

#[test]
fn adjacent_inner_lands_take_per_ball_dogbones() {
    let f = fixture((5, 5), (5, 6));
    let (a, b) = (ball(5, 5), ball(5, 6));
    let found = front_to_inner(&f, a, b);
    assert!(!found.is_empty());
    assert!(found.iter().all(|transition| on_own_cells(transition, a, b) && legal_on(&f.board, transition)));
}

#[test]
fn a_pair_routes_from_inside_the_field() {
    use crate::critical::{route_pair_exact, validate_candidate};
    use crate::pair_search::SearchBounds;
    let f = fixture((4, 5), (5, 6));
    let board = &f.board;
    let mut rules = board.net_routing_rules.clone();
    rules.sort_by(|a, b| a.net.cmp(&b.net));
    // The coarse router has no access to lands this deep; the exact search
    // starts from the source terminals, as the critical stage does.
    let mut routes = guides_by_net(&global_route(board, crate::routing::GlobalRouterOptions::default().tile_size_nm));
    for name in ["P", "N"] {
        let guide = crate::pair_terminals::source_terminal_guide(board, name, routes.get(name)).expect("guide");
        routes.insert(name.to_owned(), guide.expect("source terminals"));
    }
    let bounds =
        SearchBounds { maximum_searches: 8, maximum_states: 6000, pitch_nm: 500_000, maximum_total_states: None };
    let mut stats = PairSearchStats::default();
    let found =
        pair_candidates(board, &routes, (&rules[0].net, &rules[1].net), true, bounds, &mut stats, 1).expect("search");
    let candidate = found.first().unwrap_or_else(|| {
        panic!(
            "a candidate: pairs {} incompatible {} searches {} states {} blocked {} launch {:?} terminal {:?}",
            stats.port_pairs,
            stats.incompatible_port_pairs,
            stats.searches,
            stats.expanded_states,
            stats.blocked_launches,
            stats.launch_rejections,
            stats.terminal_port_rejections
        )
    });
    let exact = (candidate.first.clone(), candidate.second.clone());
    let (proposed, tracks, vias) = route_pair_exact(
        board,
        &rules[0],
        &rules[1],
        &routes,
        &exact,
        (&candidate.via_pairs, &candidate.return_vias),
        &board.tracks,
    )
    .expect("pair");
    let (accepted, tracks, vias) =
        validate_candidate(board, proposed, tracks, vias, &[], &[], None).expect("validated");
    assert!(accepted.connected, "{accepted:?}");
    let mut routed = board.clone();
    routed.tracks = tracks;
    routed.vias = vias;
    assert_eq!(super::pair_vias::hard_errors(&routed), Vec::<String>::new());
}

#[test]
fn dogbone_sites_of_a_field_pair_are_held_for_it() {
    let f = fixture((4, 5), (5, 6));
    let (a, b) = (ball(4, 5), ball(5, 6));
    let found = front_to_inner(&f, a, b);
    let all = crate::pair_vias::pair_field_halos(&f.board, true).unwrap();
    // The pair's lane out of the field: two ball lines and the taper, on the inner layer and the others.
    let lanes: Vec<_> = all.iter().filter(|halo| halo.id.starts_with("pair-field-lane-")).collect();
    assert_eq!(lanes.len(), 6);
    for (index, lane) in lanes.iter().enumerate() {
        assert!(lane.block_vias && !lane.block_pads);
        assert_eq!(lane.block_tracks, index % 2 == 0);
        assert_eq!(lane.layers.len() == 1, index % 2 == 0);
        assert!(!lane.layers.contains(&FRONT) || index % 2 == 1);
    }
    let halos: Vec<_> = all.into_iter().filter(|halo| halo.id.starts_with("pair-field-halo-")).collect();
    assert_eq!(halos.len(), 4);
    let half = f.board.rules.default_via_size_nm / 2 + f.board.rules.minimum_clearance_nm;
    let centre = |halo: &copper_physical::CopperKeepout| {
        let (xs, ys): (Vec<i64>, Vec<i64>) = halo.vertices.iter().map(|v| (v.x_nm, v.y_nm)).unzip();
        assert!(xs.iter().max().unwrap() - xs.iter().min().unwrap() == 2 * half);
        assert!(ys.iter().max().unwrap() - ys.iter().min().unwrap() == 2 * half);
        Point::new(xs.iter().min().unwrap() + half, ys.iter().min().unwrap() + half)
    };
    let mut held: Vec<Point> = halos.iter().map(centre).collect();
    held.sort();
    held.dedup();
    assert_eq!(held.len(), 2);
    // The held sites are the via sites of a transition the pair router finds.
    assert!(found.iter().any(|transition| {
        let mut sites: Vec<Point> = transition.vias.iter().map(|via| via.position).collect();
        sites.sort();
        sites == held
    }));
    for (index, halo) in halos.iter().enumerate() {
        assert!(halo.block_tracks && halo.block_vias);
        // The mounted surface keeps its lands; a capacitor pad may not sit on the other layers.
        assert_eq!(halo.block_pads, index % 2 == 1);
        assert_eq!(halo.layers.contains(&FRONT), index % 2 == 0);
    }
    assert!(crate::pair_vias::pair_field_halos(&f.board, false).unwrap().iter().all(|halo| !halo.block_pads));
}

/// Between the vias of a populated field there is room for one track, so the
/// members leave it alone in neighbouring channels and couple beyond it.
#[test]
fn members_leave_the_field_in_neighbouring_channels() {
    let f = fixture((4, 5), (5, 6));
    let (a, b) = (ball(4, 5), ball(5, 6));
    let found = front_to_inner(&f, a, b);
    let edge = 10 * MM + 11 * PITCH / 2;
    let lanes: Vec<&Transition> =
        found.iter().filter(|t| t.port.heading == 0 && t.port.center.x_nm > edge + PITCH).collect();
    assert!(!lanes.is_empty());
    for transition in lanes {
        assert!(on_own_cells(transition, a, b));
        assert!(legal_on(&f.board, transition));
        // Inside the field every inner-layer piece of a member lies on a ball
        // line or is the jog from its via, one pitch from the other member.
        let inner = |lane: &[copper_pcb::board::TrackSegment]| -> Vec<i64> {
            lane.iter()
                .filter(|t| t.layer == In2 && t.start.y_nm == t.end.y_nm && t.end.x_nm <= edge + PITCH)
                .map(|t| t.start.y_nm)
                .collect()
        };
        let (first, second) = (inner(&transition.port.first), inner(&transition.port.second));
        assert!(!first.is_empty() && !second.is_empty());
        assert!(first.iter().all(|y| second.iter().all(|other| (y - other).abs() == PITCH)));
        assert!(first.iter().chain(&second).all(|y| (y - 10 * MM).rem_euclid(PITCH) == PITCH / 2));
    }
}

/// The pairs of one array are given their via sites and lanes together: no
/// two share a via site, and their held lanes on the inner layer stay apart.
#[test]
fn pairs_of_one_array_are_planned_together() {
    let mut f = fixture((4, 5), (5, 6));
    f.board.nets.push(net("Q", &[("U", "2_5")]));
    f.board.nets.push(net("R", &[("U", "3_6")]));
    for (name, partner) in [("Q", "R"), ("R", "Q")] {
        f.board.net_routing_rules.push(NetRoutingRule {
            allowed_layers: vec![FRONT, In2, BACK],
            max_vias: Some(2),
            ..differential_rule(name, partner, 140_000, 200_000)
        });
    }
    let plans = crate::pair_vias::field_plan::field_pair_plans(&f.board).unwrap();
    assert_eq!(plans.iter().map(|plan| plan.net.as_str()).collect::<Vec<_>>(), ["N", "Q"]);
    assert!(plans.iter().all(|plan| plan.lane.as_ref().is_some_and(|lane| lane.layer == In2)));
    let mut sites: Vec<Point> = plans.iter().flat_map(|plan| [plan.sites.0, plan.sites.1]).collect();
    sites.sort();
    sites.dedup();
    assert_eq!(sites.len(), 4);
    let held = |owner: &str| -> Vec<(Point, Point)> {
        crate::pair_vias::pair_field_halos(&f.board, false)
            .unwrap()
            .into_iter()
            .filter(|halo| halo.id.starts_with("pair-field-lane-") && halo.id.ends_with(owner) && halo.block_tracks)
            .map(|halo| {
                let (xs, ys): (Vec<i64>, Vec<i64>) = halo.vertices.iter().map(|v| (v.x_nm, v.y_nm)).unzip();
                (
                    Point::new(*xs.iter().min().unwrap(), *ys.iter().min().unwrap()),
                    Point::new(*xs.iter().max().unwrap(), *ys.iter().max().unwrap()),
                )
            })
            .collect()
    };
    let (first, second) = (held(":N"), held(":Q"));
    assert!(!first.is_empty() && !second.is_empty());
    for a in &first {
        for b in &second {
            assert!(
                a.1.x_nm <= b.0.x_nm || b.1.x_nm <= a.0.x_nm || a.1.y_nm <= b.0.y_nm || b.1.y_nm <= a.0.y_nm,
                "{a:?} {b:?}"
            );
        }
    }
    // The pair router offers the planned transition first.
    let found = front_to_inner(&f, ball(4, 5), ball(5, 6));
    let plan = plans.iter().find(|plan| plan.net == "N").unwrap();
    let first_sites: Vec<Point> = found[0].vias.iter().map(|via| via.position).collect();
    assert_eq!(first_sites, [plan.sites.1, plan.sites.0]);
    // While the first pair is searched, the sites and the lane of the second are held.
    let holds = crate::pair_vias::pending_pair_holds(&f.board, &[], "N").unwrap();
    assert!(!holds.is_empty() && holds.iter().all(|hold| hold.id.ends_with(":Q")));
}

/// Whether a coupled pair passes between two vias, and so needs no lane of
/// its own, follows the via keep-out: with a 0.30/0.15 mm via the 0.2 mm hole
/// clearance leaves 0.25 mm at this pitch, not the 0.32 mm the pad leaves.
#[test]
fn a_pair_wider_than_the_drill_clearance_leaves_gets_a_lane() {
    let narrow = |hole_clearance: i64| {
        let mut f = fixture((4, 5), (5, 6));
        f.board.rules.default_via_size_nm = 300_000;
        f.board.rules.default_via_drill_nm = 150_000;
        f.board.rules.minimum_hole_clearance_nm = hole_clearance;
        f.board.net_routing_rules = [("P", "N"), ("N", "P")]
            .into_iter()
            .map(|(net, partner)| NetRoutingRule {
                allowed_layers: vec![FRONT, In2, BACK],
                max_vias: Some(2),
                ..differential_rule(net, partner, 90_000, 100_000)
            })
            .collect();
        let plans = crate::pair_vias::field_plan::field_pair_plans(&f.board).unwrap();
        assert_eq!(plans.len(), 1);
        plans[0].lane.is_some()
    };
    // 0.28 mm of pair copper: more than 0.25 mm, so it is planned a lane.
    assert!(narrow(200_000));
    // With a 0.1 mm hole clearance the pad sets the keep-out and 0.32 mm is free.
    assert!(!narrow(100_000));
}
