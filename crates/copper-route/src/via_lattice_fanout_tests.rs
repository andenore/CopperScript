//! One fan-out (escape plan E14d): inside a ball grid with a lattice plan the
//! greedy ball-grid fan-out, the ordinary fan-out and the plane contacts take
//! a ball's via site from the lattice, and no other net takes a site it holds.

use super::*;
use crate::bga_fanout::{plan_bga_fanouts, plan_bga_fanouts_with};
use crate::plane::{PlaneStitchOptions, stitch_zone_pads};
use crate::test_support_planes::support_planes as scene;

/// The 6 x 6, 0.8 mm grid `U` at (10, 10) mm with 0.45 mm balls (ball n at
/// column (n - 1) % 6 and row (n - 1) / 6; the cell (cx, cy) centre lies at
/// (10.4 + 0.8 cx, 10.4 + 0.8 cy) mm), only the nets `N<n>` of `numbers` and
/// GND on the balls of `ground` (with a B.Cu GND zone).
fn grid(numbers: &[i64], ground: &[i64]) -> PhysicalBoard {
    let mut board = scene::ball_grid(6, 0.45, ground);
    board.nets.retain(|net| net.name == "GND" || numbers.iter().any(|number| net.name == format!("N{number}")));
    board
}

fn cell(cx: i64, cy: i64) -> Point {
    scene::mm(10.4 + 0.8 * cx as f64, 10.4 + 0.8 * cy as f64)
}

/// Keep-outs of vias only that close the cells `(cx, cy)`.
fn closed(cells: &[(i64, i64)]) -> Vec<copper_physical::CopperKeepout> {
    cells
        .iter()
        .map(|&(cx, cy)| {
            let at = cell(cx, cy);
            let (x, y) = (at.x_nm as f64 / 1e6, at.y_nm as f64 / 1e6);
            let mut region = scene::keepout(
                &format!("k{cx}{cy}"),
                &[CopperLayer::Front, CopperLayer::Back],
                scene::rect(x - 0.1, y - 0.1, x + 0.1, y + 0.1),
            );
            region.block_tracks = false;
            region
        })
        .collect()
}

fn plan(board: &PhysicalBoard) -> LatticeResult {
    plan_via_lattices(board, None, 2, 1).expect("bounded local allocation")
}

fn site(plan: &LatticeResult, pad: &str) -> Point {
    let package = &plan.lattices[0];
    package
        .sites
        .iter()
        .map(|site| (&site.pad, site.position))
        .chain(package.pair_sites.iter().map(|site| (&site.pad, site.position)))
        .find(|(ball, _)| ball.pad == pad)
        .map(|(_, position)| position)
        .unwrap_or_else(|| panic!("ball {pad} has a site"))
}

fn vias_of<'a>(vias: &'a [Via], net: &'a str) -> impl Iterator<Item = Point> + 'a {
    vias.iter().filter(move |via| via.net == net).map(|via| via.position)
}

#[test]
fn a_sited_ball_fans_out_to_its_lattice_site_and_the_greedy_order_takes_no_other_balls_cell() {
    // GND ball 8 can use only cell (1, 1), the outward diagonal of the
    // signal ball 15. The lattice gives (1, 1) to ball 8 and ball 15 another
    // cell; the greedy fan-out (inner balls first) takes (1, 1) for ball 15.
    let mut board = grid(&[15], &[8]);
    board.copper_keepouts = closed(&[(0, 0), (1, 0), (0, 1)]);
    let planned = plan(&board);
    assert_eq!(site(&planned, "8"), cell(1, 1));
    let own = site(&planned, "15");
    assert_ne!(own, cell(1, 1));
    let greedy = plan_bga_fanouts(&board, 2, None, None).expect("fanout");
    assert_eq!(vias_of(&greedy.vias, "N15").collect::<Vec<_>>(), [cell(1, 1)]);
    let claims = SiteClaims::of_plan(&board, &planned);
    let fanned = plan_bga_fanouts_with(&board, 2, None, None, Some(&claims)).expect("fanout");
    assert_eq!(vias_of(&fanned.vias, "N15").collect::<Vec<_>>(), [own]);
    assert_eq!(vias_of(&fanned.vias, "GND").collect::<Vec<_>>(), [cell(1, 1)]);
    assert!(fanned.blocked.is_empty(), "{:?}", fanned.blocked);
    // The dogbones are the lattice's own.
    let mut expected: Vec<TrackSegment> = planned.tracks.clone();
    let mut got = fanned.tracks.clone();
    expected.sort_by_key(|track| (track.net.clone(), track.start, track.end));
    got.sort_by_key(|track| (track.net.clone(), track.start, track.end));
    assert_eq!(got, expected);
}

#[test]
fn a_sited_ball_fans_out_to_its_site_even_where_a_cell_it_prefers_is_free() {
    // The lattice was planned while a keep-out closed cell (1, 1), the
    // outward diagonal of ball 15, so it gave the ball another cell. With the
    // keep-out gone the greedy order prefers (1, 1); the ball still takes
    // its lattice site.
    let mut planned_on = grid(&[15], &[]);
    planned_on.copper_keepouts = closed(&[(1, 1)]);
    let planned = plan(&planned_on);
    let own = site(&planned, "15");
    assert_ne!(own, cell(1, 1));
    let board = grid(&[15], &[]);
    let greedy = plan_bga_fanouts(&board, 2, None, None).expect("fanout");
    assert_eq!(vias_of(&greedy.vias, "N15").collect::<Vec<_>>(), [cell(1, 1)]);
    let claims = SiteClaims::of_plan(&board, &planned);
    assert!(claims.admits_via(None, "N15", cell(1, 1), 450_000, 200_000), "no ball holds (1, 1)");
    let fanned = plan_bga_fanouts_with(&board, 2, None, None, Some(&claims)).expect("fanout");
    assert_eq!(vias_of(&fanned.vias, "N15").collect::<Vec<_>>(), [own]);
}

/// Balls 15 and 16 are a pair; keep-outs leave ball 22 only the two cells the
/// pair holds, (2, 2) and (3, 2) (the E14c case).
fn pair_board() -> PhysicalBoard {
    let mut board = grid(&[15, 16, 22], &[]);
    for (net, partner) in [("N15", "N16"), ("N16", "N15")] {
        board.net_routing_rules.push(NetRoutingRule {
            kind: RouteKind::Differential,
            differential_partner: Some(partner.to_owned()),
            pair_gap_nm: Some(100_000),
            ..scene::rule(net)
        });
    }
    board.copper_keepouts = closed(&[(1, 1), (2, 1), (1, 2), (3, 1), (2, 3), (3, 3)]);
    board
}

#[test]
fn the_greedy_fanout_does_not_take_a_pair_site_until_the_pair_is_routed_or_given_up() {
    let board = pair_board();
    let planned = plan(&board);
    let pair: Vec<Point> = planned.lattices[0].pair_sites.iter().map(|site| site.position).collect();
    assert_eq!(pair, [cell(2, 2), cell(3, 2)]);
    let greedy = plan_bga_fanouts(&board, 2, None, None).expect("fanout");
    assert!(vias_of(&greedy.vias, "N22").any(|at| pair.contains(&at)), "{:?}", greedy.vias);
    let claims = SiteClaims::of_plan(&board, &planned);
    let fanned = plan_bga_fanouts_with(&board, 2, None, None, Some(&claims)).expect("fanout");
    assert!(fanned.vias.iter().all(|via| !pair.contains(&via.position)), "{:?}", fanned.vias);
    assert!(fanned.vias.iter().all(|via| via.net != "N15" && via.net != "N16"), "the pair router's balls");
    for via in &fanned.vias {
        assert!(claims.admits_via(None, &via.net, via.position, via.size_nm, via.drill_nm), "{via:?}");
    }
    // Routed or given up, the pair holds its sites no longer.
    let finished = claims.released(&["N15".to_owned(), "N16".to_owned()]);
    let after = plan_bga_fanouts_with(&board, 2, None, None, Some(&finished)).expect("fanout");
    assert_eq!(after.vias, greedy.vias);
}

#[test]
fn the_greedy_fanout_does_not_take_a_site_the_lattice_gave_a_critical_ball() {
    // Ball 21 is a clock (the critical router makes its escape) and ball 22
    // an ordinary net; keep-outs leave both only cell (2, 2). The lattice
    // gives it to ball 21 (planned here without ball 22's net, as one
    // assignment of the contested cell).
    let mut board = grid(&[21, 22], &[]);
    board.net_routing_rules.push(NetRoutingRule { kind: RouteKind::Clock, ..scene::rule("N21") });
    board.copper_keepouts = closed(&[(1, 2), (1, 3), (2, 3), (3, 2), (3, 3)]);
    let mut alone = board.clone();
    alone.nets.retain(|net| net.name == "N21");
    let planned = plan(&alone);
    assert_eq!(site(&planned, "21"), cell(2, 2));
    let greedy = plan_bga_fanouts(&board, 2, None, None).expect("fanout");
    assert_eq!(vias_of(&greedy.vias, "N22").collect::<Vec<_>>(), [cell(2, 2)]);
    let claims = SiteClaims::of_plan(&board, &planned);
    let fanned = plan_bga_fanouts_with(&board, 2, None, None, Some(&claims)).expect("fanout");
    assert!(vias_of(&fanned.vias, "N22").all(|at| at != cell(2, 2)), "{:?}", fanned.vias);
    let finished = claims.released(&["N21".to_owned()]);
    let after = plan_bga_fanouts_with(&board, 2, None, None, Some(&finished)).expect("fanout");
    assert_eq!(after.vias, greedy.vias);
}

/// GND balls 15 and 22 on a B.Cu GND zone and the power ball 14 (net N14).
/// Ball 14 can use only cell (1, 2), the cell the plane contact search
/// prefers for GND ball 15 (of its two legal cells, (1, 2) and (2, 1));
/// every cell of GND ball 22 is closed, so the lattice leaves it unsited.
fn plane_board() -> PhysicalBoard {
    let mut board = grid(&[14], &[15, 22]);
    board.net_routing_rules.push(NetRoutingRule { kind: RouteKind::Power, ..scene::rule("N14") });
    board.copper_keepouts = closed(&[(0, 1), (1, 1), (0, 2), (2, 2), (3, 2), (2, 3), (3, 3)]);
    board
}

fn stitch_options() -> PlaneStitchOptions {
    // The GND zone is on B.Cu, an outer layer of this two-layer board.
    PlaneStitchOptions {
        maximum_contact_radius_nm: scene::nm(5.0),
        include_surface_zones: true,
        ..PlaneStitchOptions::default()
    }
}

#[test]
fn a_supply_balls_plane_contact_is_its_lattice_via_and_no_contact_takes_another_balls_site() {
    let board = plane_board();
    let planned = plan(&board);
    assert_eq!(site(&planned, "14"), cell(1, 2));
    let own = site(&planned, "15");
    assert_eq!(own, cell(2, 1));
    assert!(planned.lattices[0].unsited.iter().any(|(pad, _)| pad.pad == "22"));
    let free = stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch");
    let free_vias = &free.board.vias[board.vias.len()..];
    assert!(vias_of(free_vias, "GND").any(|at| at == cell(1, 2)), "{free_vias:?}");
    let claims = SiteClaims::of_plan(&board, &planned);
    let stitched = {
        let _claims = use_site_claims(Some(claims.clone()));
        stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch")
    };
    let added = &stitched.board.vias[board.vias.len()..];
    assert!(vias_of(added, "GND").any(|at| at == own), "ball 15's contact is its lattice via: {added:?}");
    assert!(added.iter().all(|via| via.position != cell(1, 2)), "{added:?}");
    for via in added {
        assert!(claims.admits_via(None, &via.net, via.position, via.size_nm, via.drill_nm), "{via:?}");
    }
    for track in &stitched.board.tracks[board.tracks.len()..] {
        assert!(claims.admits_track(track), "{track:?}");
    }
    assert!(stitched.stitched_pads.contains(&scene::pad_ref("U", "15")));
    // With the lattice copper on the board the contact is that via: no new one.
    let joined = {
        let _claims = use_site_claims(Some(claims.clone()));
        stitch_zone_pads(&planned.board, Some(&stitch_options())).expect("stitch")
    };
    let added = &joined.board.vias[planned.board.vias.len()..];
    assert!(vias_of(added, "GND").all(|at| at != own && at != cell(1, 2)), "{added:?}");
    assert!(joined.stitched_pads.contains(&scene::pad_ref("U", "15")));
}

#[test]
fn an_unsited_balls_contact_search_keeps_off_a_site_held_for_another_net() {
    // GND ball 20 has only cell (1, 2) left, the site of power ball 14 (the
    // lattice planned without ball 20 here, as one assignment of the
    // contested cell). The contact search would put ball 20's via there.
    let mut board = grid(&[14], &[20]);
    board.net_routing_rules.push(NetRoutingRule { kind: RouteKind::Power, ..scene::rule("N14") });
    board.copper_keepouts = closed(&[(0, 1), (1, 1), (0, 2), (0, 3), (1, 3)]);
    let mut alone = board.clone();
    alone.nets.retain(|net| net.name == "N14");
    let planned = plan(&alone);
    assert_eq!(site(&planned, "14"), cell(1, 2));
    let free = stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch");
    assert!(vias_of(&free.board.vias, "GND").any(|at| at == cell(1, 2)), "{:?}", free.board.vias);
    let claims = SiteClaims::of_plan(&board, &planned);
    let _claims = use_site_claims(Some(claims.clone()));
    let stitched = stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch");
    for via in &stitched.board.vias {
        assert!(claims.admits_via(None, &via.net, via.position, via.size_nm, via.drill_nm), "{via:?}");
    }
    for track in &stitched.board.tracks {
        assert!(claims.admits_track(track), "{track:?}");
    }
}

#[test]
fn a_sited_balls_contact_is_its_own_site_even_where_another_free_cell_ranks_first() {
    // The lattice gives GND ball 15 its outward diagonal (1, 1); the plane
    // contact search, by its own ranking, prefers cell (2, 2), which no ball
    // holds. With the lattice's sites in use the contact is (1, 1).
    let board = grid(&[], &[15]);
    let planned = plan(&board);
    let own = site(&planned, "15");
    assert_eq!(own, cell(1, 1));
    let free = stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch");
    assert_eq!(vias_of(&free.board.vias, "GND").collect::<Vec<_>>(), [cell(2, 2)]);
    let claims = SiteClaims::of_plan(&board, &planned);
    assert!(claims.admits_via(None, "GND", cell(2, 2), 450_000, 200_000), "no ball holds (2, 2)");
    let _claims = use_site_claims(Some(claims));
    let stitched = stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch");
    assert_eq!(vias_of(&stitched.board.vias, "GND").collect::<Vec<_>>(), [own]);
}

#[test]
fn without_a_lattice_plan_every_allocator_chooses_as_before() {
    let board = plane_board();
    let fanout = plan_bga_fanouts(&board, 2, None, None).expect("fanout");
    let stitch = stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch");
    let escapes = crate::fanout::route_fanout(&board, None, None).expect("escapes");
    // A board without a lattice plan has no claims; nothing is in use.
    let _none = use_site_claims(Some(SiteClaims::default()));
    assert!(site_claims().is_none());
    let again = plan_bga_fanouts_with(&board, 2, None, None, site_claims().as_deref()).expect("fanout");
    assert_eq!((again.tracks, again.vias), (fanout.tracks, fanout.vias));
    assert!(stitch_zone_pads(&board, Some(&stitch_options())).expect("stitch").board == stitch.board);
    assert!(crate::fanout::route_fanout(&board, None, None).expect("escapes").board == escapes.board);
}

#[test]
fn claims_are_in_use_only_while_their_scope_lives() {
    let board = plane_board();
    let claims = SiteClaims::of_plan(&board, &plan(&board));
    assert!(!claims.is_empty());
    assert!(site_claims().is_none());
    {
        let _outer = use_site_claims(Some(claims.clone()));
        let released = claims.released(&["N14".to_owned()]);
        {
            let _inner = use_site_claims(Some(released));
            let inner = site_claims().expect("in use");
            assert!(inner.admits_via(None, "GND", cell(1, 2), 450_000, 200_000));
        }
        let outer = site_claims().expect("in use");
        assert!(!outer.admits_via(None, "GND", cell(1, 2), 450_000, 200_000));
        // Ball 14 launches only to its own site; a same-net via elsewhere is refused.
        let land = scene::mm(10.8, 11.6);
        assert!(outer.admits_via(Some(land), "N14", cell(1, 2), 450_000, 200_000));
        assert!(!outer.admits_via(Some(land), "N14", cell(0, 1), 450_000, 200_000));
    }
    assert!(site_claims().is_none());
}
