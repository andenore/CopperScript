//! Sites before decoupling parts (escape plan E14b): a back-side capacitor
//! under a ball grid takes a pose that leaves the balls' via sites legal.

use super::*;
use crate::test_support_planes::support_planes as scene;
use copper_physical::DesignRules;

/// A 6 x 6 ball grid `U` (0.35 mm balls at `pitch` mm, centred at (20, 20)
/// mm) on four layers with 0.30/0.15 mm vias, a 0.09 mm clearance and a
/// 0.15 mm hole clearance. Ball R2C2 is the supply `P`, R2C3 the return `G`,
/// the balls `others` a third (power) net `Q`; a two-pad back-side capacitor
/// `C` (`pad` mm square pads, `spacing` mm apart) bypasses P to G from `at` mm.
/// A capacitor pad needs no clearance from a site of its own net, so the
/// sites it can refuse are those of the other two nets.
fn grid_board(pitch: f64, pad: f64, spacing: f64, at: (f64, f64), others: &[&str]) -> (PhysicalBoard, DecouplingLink) {
    let mut board = scene::board("grid", 40.0, 40.0);
    board.stackup = scene::four_layers();
    let mut grid = scene::ball_array(6, pitch);
    grid.name = "grid".to_owned();
    scene::add_footprint(&mut board, grid);
    scene::add_footprint(
        &mut board,
        scene::footprint(
            "cap",
            vec![
                scene::pad("1", scene::mm(-spacing / 2.0, 0.0), scene::size(pad, pad)),
                scene::pad("2", scene::mm(spacing / 2.0, 0.0), scene::size(pad, pad)),
            ],
            scene::size(spacing + pad, pad),
        ),
    );
    let mut cap = scene::place("C", "cap", scene::mm(at.0, at.1));
    cap.side = BoardSide::Back;
    board.placements = vec![scene::place("U", "grid", scene::mm(20.0, 20.0)), cap];
    board.nets = vec![scene::net("P", &[("U", "R2C2"), ("C", "1")]), scene::net("G", &[("U", "R2C3"), ("C", "2")])];
    if !others.is_empty() {
        let members: Vec<(&str, &str)> = others.iter().map(|ball| ("U", *ball)).collect();
        board.nets.push(scene::net("Q", &members));
        board.net_routing_rules.push(copper_pcb::board::NetRoutingRule { kind: RouteKind::Power, ..scene::rule("Q") });
    }
    let link = DecouplingLink {
        capacitor: scene::pad_ref("C", "1"),
        target: scene::pad_ref("U", "R2C2"),
        return_pad: scene::pad_ref("C", "2"),
        net: "P".to_owned(),
        return_net: "G".to_owned(),
    };
    board.decoupling_links = vec![link.clone()];
    // The capacitor belongs under the array (a same-side pose has the
    // shorter feed and would win otherwise).
    board.placement_rules = vec![copper_pcb::board::ComponentPlacementRule {
        side: Some(BoardSide::Back),
        ..copper_pcb::board::ComponentPlacementRule::new("C")
    }];
    board.rules = DesignRules {
        minimum_clearance_nm: 90_000,
        minimum_hole_clearance_nm: 150_000,
        minimum_track_width_nm: 100_000,
        default_track_width_nm: 100_000,
        default_via_size_nm: 300_000,
        default_via_drill_nm: 150_000,
        ..DesignRules::default()
    };
    (board, link)
}

fn poses(board: &PhysicalBoard) -> Poses {
    board.placements.iter().map(|pose| (pose.reference.clone(), pose.clone())).collect()
}

fn at_poses(board: &PhysicalBoard, poses: &Poses) -> PhysicalBoard {
    let mut posed = board.clone();
    posed.placements = board.placements.iter().map(|pose| poses[&pose.reference].clone()).collect();
    posed
}

/// Balls the lattice sites at `poses`, with `deferred` parts left out.
fn sited(board: &PhysicalBoard, poses: &Poses, deferred: &[&str]) -> usize {
    let deferred: IndexSet<String> = deferred.iter().map(|reference| (*reference).to_owned()).collect();
    let band = crate::escape_plan::EscapePlanOptions::default().lattice_band_rings;
    let (_, plan) =
        crate::flow::plan_board_lattices_without(&at_poses(board, poses), None, band, &deferred).expect("lattice");
    plan.lattices.iter().map(|package| package.sites.len()).sum()
}

/// Needed sites `pose` of `C` refuses, against the capacitor-free plan.
fn refusals(board: &PhysicalBoard, pose: &Placement) -> usize {
    let deferred: IndexSet<String> = ["C".to_owned()].into_iter().collect();
    let needed = needed_sites(board, &deferred).expect("needed sites");
    let index = RoutingClearanceIndex::new(board).expect("index");
    needed.refused(&index, &PadNets::new(board), pose).expect("refusals")
}

fn improve(board: &PhysicalBoard) -> (Poses, i64) {
    let options = PlannerOptions { component_clearance_nm: 100_000, ..PlannerOptions::default() };
    improve_decoupling_placement(board, &poses(board), &options, None).expect("decoupling placement")
}

#[test]
fn the_nearest_feed_pose_that_refuses_a_ball_its_site_gives_way_to_a_clear_one() {
    // On the back the footprint is mirrored: pad 1 (P) lies at (19.2, 19.5)
    // mm, 0.3 mm from the target ball R2C2 inside its outward half-cone (no
    // nearer candidate is in it), pad 2 (G) at (18.2, 19.5) mm. Each pad sits
    // 0.5 mm from the via row y = 19 and 20 mm, 0.2 mm from its cell centres
    // at the pad edge, less than the 0.24 mm a foreign via needs. Ball R2C1
    // (Q) has cells (18, 19), (18, 20) and (19, 20) refused and (19, 19)
    // held by P: it has no site while the capacitor is there.
    let (board, _) = grid_board(1.0, 0.6, 1.0, (18.7, 19.5), &["R2C1"]);
    let free = sited(&board, &poses(&board), &["C"]);
    assert_eq!(free, 3, "every supply ball has a site without the capacitor");
    assert_eq!(sited(&board, &poses(&board), &[]), 2, "R2C1 loses every cell to the pads");
    assert!(refusals(&board, &board.placements[1]) > 0);
    let (adopted, moved) = improve(&board);
    assert_eq!(moved, 1, "the current pose refuses a needed site, so it is not kept");
    assert_eq!(adopted["C"].side, BoardSide::Back);
    assert_eq!(refusals(&board, &adopted["C"]), 0, "{:?}", adopted["C"]);
    // The end check: no decoupling pad costs a ball its site.
    assert_eq!(sited(&board, &adopted, &[]), free);
}

#[test]
fn a_capacitor_straddling_a_ball_moves_clear_of_the_sites_and_coverage_becomes_complete() {
    // The capacitor is centred on ball R3C3 (net Q) at (20.5, 20.5) mm with
    // its pads on the via columns x = 20 and 21 mm: each pad lies between two
    // cell centres and refuses both, so the ball loses all four of its cells.
    let (board, _) = grid_board(1.0, 0.6, 1.0, (20.5, 20.5), &["R3C3"]);
    let free = sited(&board, &poses(&board), &["C"]);
    assert_eq!(free, 3, "every supply ball has a site without the capacitor");
    assert_eq!(sited(&board, &poses(&board), &[]), 2, "the straddling pads take every cell of R3C3");
    assert!(refusals(&board, &board.placements[1]) > 0);
    let (adopted, moved) = improve(&board);
    assert_eq!(moved, 1);
    assert_eq!(adopted["C"].side, BoardSide::Back, "the capacitor stays under the array");
    assert_eq!(refusals(&board, &adopted["C"]), 0, "{:?}", adopted["C"]);
    // The end check: no decoupling pad costs a ball its site.
    assert_eq!(sited(&board, &adopted, &[]), free);
}

#[test]
fn needed_site_refusals_match_the_exact_via_check() {
    let (board, _) = grid_board(1.0, 0.6, 1.0, (20.5, 20.5), &["R3C3", "R1C1", "R4C2", "R2C4"]);
    let deferred: IndexSet<String> = ["C".to_owned()].into_iter().collect();
    let band = crate::escape_plan::EscapePlanOptions::default().lattice_band_rings;
    let (_, plan) = crate::flow::plan_board_lattices_without(&board, None, band, &deferred).expect("lattice");
    assert_eq!(plan.vias.len(), 6);
    let needed = NeededSites::new(&plan);
    let mut refusing = 0;
    for (x, y, rotation) in [
        (20.5, 20.5, 0),
        (20.5, 20.5, 90),
        (19.5, 19.5, 0),
        (20.0, 19.5, 0),
        (19.0, 19.0, 0),
        (19.0, 20.0, 90),
        (18.5, 18.5, 45),
        (21.0, 21.5, 90),
    ] {
        let mut cap = board.placements[1].clone();
        cap.position = scene::mm(x, y);
        cap.rotation_degrees = copper_units::Decimal::from_i64(rotation);
        let mut trial = board.clone();
        trial.placements[1] = cap.clone();
        let index = RoutingClearanceIndex::new(&trial).expect("index");
        let exact = plan
            .vias
            .iter()
            .filter(|via| {
                !index
                    .can_via(
                        &via.net,
                        via.position,
                        via.size_nm,
                        via.from_layer,
                        via.to_layer,
                        Some(via.drill_nm),
                        false,
                        None,
                    )
                    .expect("via check")
            })
            .count();
        let counted = needed.refused(&index, &PadNets::new(&trial), &cap).expect("refusals");
        assert_eq!(counted, exact, "pose ({x}, {y}) at {rotation} degrees");
        refusing += usize::from(counted != 0);
    }
    assert!(refusing >= 3, "the sample must exercise refusals, not only clear poses");
}

/// Every ball but R2C2 (P) and R2C3 (G) on the power net Q.
fn dense_supplies() -> Vec<String> {
    (0..6)
        .flat_map(|row| (0..6).map(move |col| (row, col)))
        .filter(|cell| *cell != (2, 2) && *cell != (2, 3))
        .map(|(row, col)| format!("R{row}C{col}"))
        .collect()
}

/// Back-side placement keep-outs around the square `low` to `high` mm.
fn confine(board: &mut PhysicalBoard, low: f64, high: f64) {
    let rest = 40.0 - high;
    let band = high - low;
    for (n, (x, y, width, height)) in
        [(0.0, 0.0, 40.0, low), (0.0, high, 40.0, rest), (0.0, low, low, band), (high, low, rest, band)]
            .into_iter()
            .enumerate()
    {
        let outline =
            copper_physical::BoardOutline::rectangle(scene::nm(width), scene::nm(height), Some(scene::mm(x, y)))
                .unwrap();
        board.keepouts.push(
            copper_physical::PlacementKeepout::new(&format!("outside {n}"), outline, Some(BoardSide::Back), None)
                .unwrap(),
        );
    }
}

#[test]
fn on_a_dense_field_only_ball_positions_clear_and_the_capacitor_takes_them() {
    // 1.0 mm pitch, 0.64 mm pads (an 0402 land): a pad on a ball position is
    // 0.255 mm from the four cell centres around it, 0.04 mm off that point
    // it is 0.228 mm from two of them, less than a foreign via needs. The
    // lattice needs every cell of the lower right quadrant (cells at 21, 22
    // and 23 mm, balls at 20.5, 21.5, 22.5 mm), where keep-outs hold the
    // capacitor; the feed candidates on rays from the target ball miss the
    // ball positions there, the lattice-aligned ones do not.
    let names = dense_supplies();
    let others: Vec<&str> = names.iter().map(String::as_str).collect();
    // Pads at (21.5, 22) and (22.5, 22) mm, each between two cells of the
    // row y = 22 mm: the three sites (21, 22), (22, 22), (23, 22) refused.
    let (mut board, _) = grid_board(1.0, 0.64, 1.0, (22.0, 22.0), &others);
    confine(&mut board, 20.6, 23.4);
    assert_eq!(refusals(&board, &board.placements[1]), 3);
    let before = sited(&board, &poses(&board), &[]);
    let (adopted, moved) = improve(&board);
    assert_eq!(moved, 1);
    assert_eq!(refusals(&board, &adopted["C"]), 0, "{:?}", adopted["C"]);
    assert!(sited(&board, &adopted, &[]) >= before);
}

#[test]
fn where_no_pose_clears_the_sites_the_fewest_refusals_win() {
    // 0.8 mm pitch: a 0.6 mm pad on a ball position comes within the
    // clearance of all four cell centres around it, one between two cells of
    // both, one on a cell centre of that cell only. Every other ball is on
    // the power net Q, so the lattice needs every cell of a quadrant (it
    // leaves only the central cross free); back-side placement keep-outs
    // hold the capacitor inside the lower right quadrant, x and y from 20.3
    // to 22.5 mm (cells at 20.8, 21.6 and 22.4 mm, balls at 20.4, 21.2, 22.0).
    let names = dense_supplies();
    let others: Vec<&str> = names.iter().map(String::as_str).collect();
    // Both pads between two cells: four sites refused.
    let (mut board, _) = grid_board(0.8, 0.6, 0.8, (21.2, 21.2), &others);
    confine(&mut board, 20.3, 22.5);
    let start = refusals(&board, &board.placements[1]);
    assert_eq!(start, 4);
    let before = sited(&board, &poses(&board), &[]);
    let (adopted, moved) = improve(&board);
    assert_eq!(moved, 1);
    // Both pads on cell centres: the fewest any pose in the quadrant refuses.
    assert_eq!(refusals(&board, &adopted["C"]), 2, "{:?}", adopted["C"]);
    assert!(sited(&board, &adopted, &[]) >= before);
}

#[test]
fn a_board_without_ball_grids_has_no_needed_sites() {
    let (board, _) = crate::test_support_planes::support_planes::decoupling::crosslayer(false, true);
    let deferred: IndexSet<String> = ["C".to_owned()].into_iter().collect();
    assert!(needed_sites(&board, &deferred).expect("needed sites").is_empty());
}

/// Pair sites the lattice gives at `poses`, with `deferred` parts left out.
fn pair_sited(board: &PhysicalBoard, poses: &Poses, deferred: &[&str]) -> usize {
    let deferred: IndexSet<String> = deferred.iter().map(|reference| (*reference).to_owned()).collect();
    let band = crate::escape_plan::EscapePlanOptions::default().lattice_band_rings;
    let (_, plan) =
        crate::flow::plan_board_lattices_without(&at_poses(board, poses), None, band, &deferred).expect("lattice");
    plan.lattices.iter().map(|package| package.pair_sites.len()).sum()
}

#[test]
fn a_capacitor_on_a_pair_site_moves_clear_and_the_pair_keeps_its_two_sites() {
    // Balls R3C2 and R3C3 are the differential pair D_P / D_N (E14c). The
    // capacitor is centred on R3C3 at (20.5, 20.5) mm with its pads on the
    // via columns x = 20 and 21 mm: every cell of R3C3 is refused, so the
    // pair has no two neighbouring sites while it is there.
    let (mut board, _) = grid_board(1.0, 0.6, 1.0, (20.5, 20.5), &[]);
    board.nets.push(scene::net("D_P", &[("U", "R3C2")]));
    board.nets.push(scene::net("D_N", &[("U", "R3C3")]));
    for (net, partner) in [("D_P", "D_N"), ("D_N", "D_P")] {
        board.net_routing_rules.push(copper_pcb::board::NetRoutingRule {
            kind: RouteKind::Differential,
            differential_partner: Some(partner.to_owned()),
            pair_gap_nm: Some(100_000),
            ..scene::rule(net)
        });
    }
    assert_eq!(pair_sited(&board, &poses(&board), &["C"]), 2, "the pair has two sites without the capacitor");
    assert_eq!(pair_sited(&board, &poses(&board), &[]), 0, "the straddling pads take every cell of R3C3");
    assert!(refusals(&board, &board.placements[1]) > 0, "the needed sites hold the pair's sites");
    let (adopted, moved) = improve(&board);
    assert_eq!(moved, 1);
    assert_eq!(refusals(&board, &adopted["C"]), 0, "{:?}", adopted["C"]);
    // The end check: the pair keeps both sites with the capacitor posed.
    assert_eq!(pair_sited(&board, &adopted, &[]), 2);
}
