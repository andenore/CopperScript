//! Pairs in the lattice's assignment (escape plan E14c): the two balls of a
//! differential pair take neighbouring via sites in the same plan as every
//! other ball, and the pair plan reads its sites from it.

use super::*;
use crate::pair_vias::field_plan::{LatticePairs, field_pair_plans, use_lattice_pairs};
use crate::test_support_planes::support_planes as scene;

/// The 6 x 6, 0.8 mm grid `U` at (10, 10) mm with 0.45 mm balls (the cell
/// (cx, cy) centre lies at (10.4 + 0.8 cx, 10.4 + 0.8 cy) mm), the balls
/// `numbers` on nets `N<n>`, and the pairs `(n, m)` declared differential.
fn pair_board(ball_mm: f64, numbers: &[i64], pairs: &[(i64, i64)]) -> PhysicalBoard {
    let mut board = scene::ball_grid(6, ball_mm, &[]);
    board.nets.retain(|net| numbers.iter().any(|number| net.name == format!("N{number}")));
    for &(first, second) in pairs {
        for (net, partner) in [(first, second), (second, first)] {
            board.net_routing_rules.push(NetRoutingRule {
                kind: RouteKind::Differential,
                differential_partner: Some(format!("N{partner}")),
                pair_gap_nm: Some(100_000),
                ..scene::rule(&format!("N{net}"))
            });
        }
    }
    board
}

fn plan(board: &PhysicalBoard) -> LatticeResult {
    plan_via_lattices(board, None, 2, 1).expect("bounded local allocation")
}

fn ball<'a>(result: &'a LatticeResult, pad: &str) -> &'a BallCoverage {
    result.lattices[0].coverage.iter().find(|item| item.pad.pad == pad).expect("connected ball census entry")
}

fn pair_site<'a>(result: &'a LatticeResult, pad: &str) -> &'a PairSite {
    result.lattices[0].pair_sites.iter().find(|site| site.pad.pad == pad).expect("a pair site")
}

/// A square keep-out of vias only, 0.2 mm wide, around `(x, y)` mm.
fn via_keepout(id: &str, x: f64, y: f64) -> copper_physical::CopperKeepout {
    let mut region =
        scene::keepout(id, &[CopperLayer::Front, CopperLayer::Back], scene::rect(x - 0.1, y - 0.1, x + 0.1, y + 0.1));
    region.block_tracks = false;
    region
}

/// The keep-outs that close the cells `(cx, cy)`.
fn closed(cells: &[(i64, i64)]) -> Vec<copper_physical::CopperKeepout> {
    cells
        .iter()
        .map(|&(cx, cy)| via_keepout(&format!("k{cx}{cy}"), 10.4 + 0.8 * cx as f64, 10.4 + 0.8 * cy as f64))
        .collect()
}

#[test]
fn a_pair_takes_two_neighbouring_sites_that_no_other_ball_takes() {
    // Balls 15 and 16 (row 2, columns 2 and 3) are a pair; 21 and 22 below
    // them are single nets competing for the same four central cells.
    let board = pair_board(0.45, &[15, 16, 21, 22], &[(15, 16)]);
    let result = plan(&board);
    let package = &result.lattices[0];
    for (pad, partner) in [("15", "16"), ("16", "15")] {
        assert_eq!(ball(&result, pad).status, BallSiteStatus::PairSite { partner: scene::pad_ref("U", partner) });
        assert!(ball(&result, pad).rejections.is_empty());
    }
    assert_eq!(package.pair_sites.len(), 2);
    let (first, second) = (pair_site(&result, "15"), pair_site(&result, "16"));
    assert_ne!(first.cell, second.cell);
    assert!((first.cell.0 - second.cell.0).abs() <= 1 && (first.cell.1 - second.cell.1).abs() <= 1);
    // Each site is a cell centre beside its own ball, with its checked dogbone.
    for site in [first, second] {
        assert_eq!(site.via.position, site.position);
        assert_eq!(site.position, scene::mm(10.4 + 0.8 * site.cell.0 as f64, 10.4 + 0.8 * site.cell.1 as f64));
        assert!(!site.stubs.is_empty() && site.stubs.iter().all(|stub| stub.net == site.net));
    }
    // The pair router makes the pair's copper: none is emitted for it.
    assert!(result.tracks.iter().chain(&result.board.tracks).all(|track| track.net != "N15" && track.net != "N16"));
    assert!(result.vias.iter().all(|via| via.net != "N15" && via.net != "N16"));
    // The single balls have sites of their own on other cells.
    assert_eq!(package.sites.len(), 2);
    for site in &package.sites {
        assert_eq!(ball(&result, &site.pad.pad).status, BallSiteStatus::Allocated);
        assert!(site.cell != first.cell && site.cell != second.cell, "{site:?} on a pair cell");
    }
    assert!(package.unsited.is_empty(), "{:?}", package.unsited);
    let before = scene::drc_codes(&board);
    let after = scene::drc_codes(&result.board);
    assert!(after.is_subset(&before), "new geometry findings: {:?}", after.difference(&before).collect::<Vec<_>>());
}

#[test]
fn a_single_ball_does_not_take_a_pair_cell_and_names_the_pair_ball_that_holds_it() {
    // Only (2, 2) is left to ball 15 and (2, 2) or (3, 2) to ball 16, so the
    // pair holds (2, 2) and (3, 2). Ball 22 has only those two cells left.
    let mut board = pair_board(0.45, &[15, 16, 22], &[(15, 16)]);
    board.copper_keepouts = closed(&[(1, 1), (2, 1), (1, 2), (3, 1), (2, 3), (3, 3)]);
    let result = plan(&board);
    let cells: Vec<(i64, i64)> = result.lattices[0].pair_sites.iter().map(|site| site.cell).collect();
    assert_eq!(cells, [(2, 2), (3, 2)]);
    assert_eq!(ball(&result, "22").status, BallSiteStatus::Pending("sites taken".to_owned()));
    let taken: Vec<_> =
        ball(&result, "22").rejections.iter().filter(|rejection| rejection.reason == CellRefusal::SiteTaken).collect();
    assert_eq!(taken.len(), 2);
    for rejection in taken {
        let holder = if rejection.cell == (2, 2) { "15" } else { "16" };
        assert_eq!(rejection.blockers, [SiteBlocker::Ball { pad: scene::pad_ref("U", holder) }]);
    }
    assert!(result.vias.iter().all(|via| via.net != "N22"));
}

#[test]
fn a_pair_whose_ball_has_no_legal_site_is_reported_with_located_reasons() {
    let mut board = pair_board(0.45, &[15, 16], &[(15, 16)]);
    board.copper_keepouts = closed(&[(1, 1), (2, 1), (1, 2), (2, 2)]);
    let result = plan(&board);
    let package = &result.lattices[0];
    assert!(package.pair_sites.is_empty());
    assert_eq!(ball(&result, "15").status, BallSiteStatus::Pending("no legal site".to_owned()));
    let refused = &ball(&result, "15").rejections;
    assert_eq!(refused.len(), 4);
    assert!(refused.iter().all(|rejection| {
        rejection.reason == CellRefusal::ViaBlocked
            && matches!(rejection.blockers.as_slice(), [SiteBlocker::Keepout { .. }])
    }));
    assert_eq!(
        ball(&result, "16").status,
        BallSiteStatus::Pending("coupled partner U.15 has no legal site".to_owned())
    );
    // Ball 16 names the two cells the keep-outs close and its two legal cells.
    let reasons: Vec<CellRefusal> = ball(&result, "16").rejections.iter().map(|rejection| rejection.reason).collect();
    assert_eq!(reasons.iter().filter(|reason| **reason == CellRefusal::ViaBlocked).count(), 2);
    assert_eq!(reasons.iter().filter(|reason| **reason == CellRefusal::NoPartnerSite).count(), 2);
    assert!(package.unsited.iter().all(|(_, reason)| reason != "coupled launch qualification unsupported"));
    assert_eq!(package.site_blockers.len(), 4, "{:?}", package.site_blockers);
    assert!(package.site_blockers.iter().all(|row| row.kind == "keepout"));
}

#[test]
fn a_surface_pair_splits_unless_it_passes_between_two_pads() {
    // Balls 9 and 10 lie in ring 1. Between 0.45 mm balls 0.35 mm is free,
    // less than the pair's 0.3 mm of copper and two 0.1 mm clearances; between
    // 0.2 mm balls 0.6 mm is free. Balls 2 and 3 lie on the outer ring.
    let wide = plan(&pair_board(0.45, &[2, 3, 9, 10], &[(2, 3), (9, 10)]));
    for pad in ["9", "10"] {
        assert!(matches!(ball(&wide, pad).status, BallSiteStatus::PairSite { .. }), "{:?}", ball(&wide, pad));
    }
    let narrow = plan(&pair_board(0.2, &[2, 3, 9, 10], &[(2, 3), (9, 10)]));
    for pad in ["9", "10"] {
        assert_eq!(ball(&narrow, pad).status, BallSiteStatus::SurfacePolicy);
    }
    for result in [&wide, &narrow] {
        for pad in ["2", "3"] {
            assert_eq!(ball(result, pad).status, BallSiteStatus::SurfacePolicy);
        }
    }
}

#[test]
fn the_pair_plan_reads_its_sites_from_the_lattice_and_only_while_it_is_in_use() {
    let board = pair_board(0.45, &[15, 16, 21, 22], &[(15, 16)]);
    let own = field_pair_plans(&board).expect("pair plan");
    assert_eq!(own.len(), 1);
    let result = plan(&board);
    let lattice = (pair_site(&result, "15").position, pair_site(&result, "16").position);
    {
        let _in_use = use_lattice_pairs(Some(LatticePairs::new(&result.lattices)));
        let plans = field_pair_plans(&board).expect("pair plan");
        assert_eq!(plans.len(), 1);
        assert_eq!((plans[0].net.as_str(), plans[0].sites), ("N15", lattice));
        assert!(plans[0].lane.is_none(), "no reserved lane");
        // The halos hold exactly the lattice's pair sites, and no lattice via
        // of another ball stands on one.
        let halos = crate::pair_vias::pair_field_halos(&board, false).expect("halos");
        let mut held: Vec<Point> = halos
            .iter()
            .map(|halo| {
                let xs = halo.vertices.iter().map(|vertex| vertex.x_nm);
                let ys = halo.vertices.iter().map(|vertex| vertex.y_nm);
                let (x0, x1) = (xs.clone().min().unwrap(), xs.max().unwrap());
                let (y0, y1) = (ys.clone().min().unwrap(), ys.max().unwrap());
                Point::new((x0 + x1) / 2, (y0 + y1) / 2)
            })
            .collect();
        held.sort();
        held.dedup();
        let mut expected = vec![lattice.0, lattice.1];
        expected.sort();
        assert_eq!(held, expected);
        assert!(result.vias.iter().all(|via| !held.contains(&via.position)));
        let planned = crate::pair_vias::field_plan::plan_for(&board, "U", (plans[0].lands.1, plans[0].lands.0))
            .expect("plan lookup");
        assert_eq!(planned.map(|(sites, _, fixed, _)| (sites, fixed)), Some(((lattice.1, lattice.0), true)));
    }
    // Without the lattice the plan is the pair plan's own again.
    let again = field_pair_plans(&board).expect("pair plan");
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].sites, own[0].sites);
    assert_eq!(again[0].lane.is_some(), own[0].lane.is_some());
}

#[test]
fn a_pair_the_lattice_left_unsited_has_no_plan_at_a_lattice_package() {
    let mut board = pair_board(0.45, &[15, 16], &[(15, 16)]);
    board.copper_keepouts = closed(&[(1, 1), (2, 1), (1, 2), (2, 2)]);
    let result = plan(&board);
    let _in_use = use_lattice_pairs(Some(LatticePairs::new(&result.lattices)));
    assert!(field_pair_plans(&board).expect("pair plan").is_empty());
    assert!(crate::pair_vias::pair_field_halos(&board, true).expect("halos").is_empty());
}

#[test]
fn the_needed_sites_include_the_pair_sites() {
    let board = pair_board(0.45, &[15, 16, 21, 22], &[(15, 16)]);
    let result = plan(&board);
    let needed = NeededSites::new(&result);
    assert_eq!(needed.sites.len(), 4);
    let pair_vias: Vec<Point> = result.lattices[0].pair_sites.iter().map(|site| site.position).collect();
    assert!(pair_vias.iter().all(|site| needed.sites.iter().any(|(via, _, _)| via.position == *site)));
}

#[test]
fn a_pair_the_lattice_leaves_on_the_surface_keeps_its_own_plan_off_the_lattice_sites() {
    // Between 0.2 mm balls the pair on balls 9 and 10 (ring 1) passes as a
    // pair, so the lattice leaves it on the surface. Its own plan puts ball
    // 9's via on cell (2, 1); keep-outs on the other cells of ball 15 below
    // give that cell to ball 15. The pair plan then chooses again, on no
    // site the lattice holds.
    let mut board = pair_board(0.2, &[9, 10, 15], &[(9, 10)]);
    let own = field_pair_plans(&board).expect("pair plan");
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].sites.1, scene::mm(12.0, 11.2), "ball 9's own site is cell (2, 1)");
    board.copper_keepouts = closed(&[(1, 1), (1, 2), (2, 2)]);
    let result = plan(&board);
    assert_eq!(ball(&result, "9").status, BallSiteStatus::SurfacePolicy);
    let held: Vec<Point> = result.lattices[0].sites.iter().map(|site| site.position).collect();
    assert_eq!(held, [scene::mm(12.0, 11.2)]);
    let _in_use = use_lattice_pairs(Some(LatticePairs::new(&result.lattices)));
    let plans = field_pair_plans(&board).expect("pair plan");
    assert_eq!(plans.len(), 1);
    assert!(!held.contains(&plans[0].sites.0) && !held.contains(&plans[0].sites.1), "{:?}", plans[0].sites);
}

#[test]
fn the_pair_router_offers_a_lattice_sited_pair_its_lattice_sites_and_no_other() {
    let board = pair_board(0.45, &[15, 16, 21, 22], &[(15, 16)]);
    let result = plan(&board);
    let lattice = (pair_site(&result, "15").position, pair_site(&result, "16").position);
    let _in_use = use_lattice_pairs(Some(LatticePairs::new(&result.lattices)));
    let plans = field_pair_plans(&board).expect("pair plan");
    assert!(plans[0].fixed);
    let rule = |net: &str| board.net_routing_rules.iter().find(|rule| rule.net == net).expect("a pair rule");
    let (first, second) = (rule("N15"), rule("N16"));
    let index = RoutingClearanceIndex::new(&board).expect("index");
    let ends = |only: bool| -> Vec<(Point, Point)> {
        crate::pair_vias::field_dogbone_ports(
            &board,
            &index,
            first,
            second,
            plans[0].lands,
            "U",
            "U",
            CopperLayer::Front,
            Some(lattice),
            only,
        )
        .expect("ports")
        .iter()
        .map(|port| (port.first.last().expect("copper").end, port.second.last().expect("copper").end))
        .collect()
    };
    // Unbound, the router's own site pairs follow the planned one.
    let open = ends(false);
    assert_eq!(open.first(), Some(&lattice));
    assert!(open.len() > 1, "{open:?}");
    // Bound to the lattice: its sites and no other.
    assert_eq!(ends(true), vec![lattice]);
}
