//! Density spreading in the analytical pass: the free area counts the
//! outline, edge clearance, keepouts (with their height limits) and fixed
//! parts; a board whose parts would pack within the target utilisation is
//! left exactly as the pass leaves it; a crowded board spreads into free
//! area, its modules staying whole and the result the same every run; the
//! share of the displacement grows continuously with inflation and crowding.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::*;
use copper_pcb::board::{ComponentHeight, ComponentPlacementRule, PhysicalBoard, PlacementGroup};
use copper_physical::footprint::PhysicalFootprint;
use copper_physical::{BoardOutline, BoardSide, PlacementKeepout};
use copper_place::PlannerOptions;
use copper_place::density::{
    CROWDING_FULL_PPM, Coordinates, DensityGrid, INFLATION_FULL_PPM, INFLATION_START_PPM, Spreader,
    spread_strength_ppm, without_density_spreading,
};
use copper_place::escape::EscapeSpacingModel;
use copper_place::scene::{Poses, Scene};
use copper_place::seed::{analytical_place, initial_seed};
use copper_units::Decimal;
use indexmap::IndexSet;

fn two_pad() -> PhysicalFootprint {
    footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8)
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

fn coordinates(poses: &Poses) -> Coordinates {
    poses.iter().map(|(r, p)| (r.clone(), [p.position.x_nm as f64 / 1e6, p.position.y_nm as f64 / 1e6])).collect()
}

fn rectangle(x: f64, y: f64, w: f64, h: f64) -> BoardOutline {
    BoardOutline::new(vec![pt(x, y), pt(x + w, y), pt(x + w, y + h), pt(x, y + h)], Vec::new(), None, None)
        .expect("rectangle")
}

fn header(count: usize) -> PhysicalFootprint {
    let pads =
        (0..count).map(|i| pad(&(i + 1).to_string(), 0.0, i as f64 - (count as f64 - 1.0) / 2.0, 0.6, 0.6)).collect();
    footprint(&format!("test/header-{count}"), pads, 1.6, count as f64 + 0.4)
}

/// `count` two-pad members `PREFIX/R1..` of a module, chained by nets and
/// each joined to its own pad of the fixed header `connector`, so the
/// analytical pass pulls them all onto the header.
fn add_module(board: &mut PhysicalBoard, prefix: &str, count: usize, connector: &str) {
    let footprint = two_pad().name;
    let references: Vec<String> = (1..=count).map(|i| format!("{prefix}/R{i}")).collect();
    for reference in &references {
        board.placements.push(placement(reference, &footprint, 1.0, 1.0));
    }
    for pair in references.windows(2) {
        board.nets.push(net(&format!("{}_{}", pair[0], pair[1]), &[(&pair[0], "2"), (&pair[1], "1")]));
    }
    for (index, reference) in references.iter().enumerate() {
        let number = (index + 1).to_string();
        board.nets.push(net(&format!("{prefix}_IO{index}"), &[(connector, number.as_str()), (reference, "1")]));
    }
    board
        .placement_groups
        .push(PlacementGroup::new(&format!("module:{prefix}"), &references, None, 0, "hierarchy").unwrap());
}

/// Two modules of `count` parts on headers 40 mm apart on a 120 x 40 mm board.
fn crowded_board_of(count: usize) -> PhysicalBoard {
    let mut board = board("crowded", 120.0, 40.0, vec![two_pad(), header(count)], Vec::new(), Vec::new());
    for (connector, x) in [("JA", 40.0), ("JB", 80.0)] {
        board.placements.push(placement(connector, &header(count).name, x, 20.0));
        board.placement_rules.push(fixed(connector, x, 20.0));
    }
    add_module(&mut board, "A", count, "JA");
    add_module(&mut board, "B", count, "JB");
    board
}

fn crowded_board() -> PhysicalBoard {
    crowded_board_of(30)
}

fn sparse_board() -> PhysicalBoard {
    let mut board = board("sparse", 120.0, 80.0, vec![two_pad(), header(30)], Vec::new(), Vec::new());
    board.placements.push(placement("JA", &header(30).name, 60.0, 40.0));
    board.placement_rules.push(fixed("JA", 60.0, 40.0));
    add_module(&mut board, "A", 4, "JA");
    board
}

fn analytical(board: &PhysicalBoard, seed: i64) -> Poses {
    let options = PlannerOptions::default();
    let scene = Scene::new(board, options.policy());
    let spacing = EscapeSpacingModel::new(&scene, options.escape_margin_nm, options.escape_transit_lanes).unwrap();
    let seeded = initial_seed(&scene, &poses(board), &options, seed).unwrap();
    analytical_place(&scene, &seeded, &options, &spacing).unwrap()
}

fn spreader_at<T>(board: &PhysicalBoard, placed: &Poses, f: impl FnOnce(&Spreader, &Coordinates) -> T) -> T {
    let options = PlannerOptions::default();
    let scene = Scene::new(board, options.policy());
    let fixed: IndexSet<String> = scene.fixed_placements(placed, &options.fixed_references).into_keys().collect();
    let coordinates = coordinates(placed);
    f(&Spreader::new(&scene, placed, &fixed, &coordinates, &options), &coordinates)
}

fn crowding(board: &PhysicalBoard, placed: &Poses) -> i64 {
    spreader_at(board, placed, |spreader, coordinates| spreader.crowding_ppm(coordinates))
}

#[test]
fn free_area_takes_out_the_edge_keepouts_and_fixed_parts() {
    let mut board = board("free", 40.0, 30.0, vec![two_pad()], Vec::new(), Vec::new());
    board.placements.push(placement("R1", &two_pad().name, 20.0, 15.0));
    let options = PlannerOptions::default();
    let measure = |board: &PhysicalBoard, fixed: &Poses| {
        let scene = Scene::new(board, options.policy());
        let all = poses(board);
        let movable: Vec<&String> = all.keys().filter(|r| !fixed.contains_key(*r)).collect();
        let grid = DensityGrid::new(&scene, fixed, &movable, &all, &options);
        grid.free_area(BoardSide::Front)
    };
    // The outline less the 2 mm edge clearance: 36 x 26 mm.
    let open = measure(&board, &Poses::new());
    assert!((open - 936.0).abs() < 1.0, "free area {open}");
    // A 10 x 10 mm keepout on the front takes its area; one on the back does not.
    board
        .keepouts
        .push(PlacementKeepout::new("K", rectangle(5.0, 5.0, 10.0, 10.0), Some(BoardSide::Front), None).unwrap());
    board
        .keepouts
        .push(PlacementKeepout::new("KB", rectangle(25.0, 5.0, 10.0, 10.0), Some(BoardSide::Back), None).unwrap());
    let kept = measure(&board, &Poses::new());
    assert!((kept - 836.0).abs() < 1.0, "free area {kept}");
    // A height-limited keepout is free for the parts known to fit under it.
    board.keepouts[0].maximum_component_height_nm = Some(1_000_000);
    let unknown = measure(&board, &Poses::new());
    assert!((unknown - 836.0).abs() < 1.0, "free area {unknown} with an unknown part height");
    board.component_heights.push(ComponentHeight {
        id: "H".to_owned(),
        reference: "R1".to_owned(),
        height_nm: 600_000,
    });
    let fitting = measure(&board, &Poses::new());
    assert!((fitting - 936.0).abs() < 1.0, "free area {fitting} with a fitting part");
    // A fixed part's courtyard (1.6 x 0.8 mm body) is not free.
    board.keepouts.clear();
    let mut held = Poses::new();
    held.insert("R1".to_owned(), board.placements[0].clone());
    let occupied = measure(&board, &held);
    assert!((open - occupied - 1.28).abs() < 1.0, "fixed courtyard took {}", open - occupied);
}

#[test]
fn a_board_whose_parts_pack_within_the_target_is_not_spread() {
    let board = sparse_board();
    for seed in 0..2 {
        let placed = analytical(&board, seed);
        assert_eq!(crowding(&board, &placed), 0, "seed {seed}");
        let (strength, _) = spreader_at(&board, &placed, |spreader, at| spreader.strength_ppm(at));
        assert_eq!(strength, 0, "seed {seed}");
        let plain = without_density_spreading(|| analytical(&board, seed));
        assert_eq!(placed, plain, "seed {seed}");
    }
}

#[test]
fn crowded_modules_spread_into_free_area_and_stay_whole() {
    let board = crowded_board();
    let plain = without_density_spreading(|| analytical(&board, 0));
    let spread = analytical(&board, 0);
    assert_ne!(spread, plain);
    // Deterministic.
    assert_eq!(spread, analytical(&board, 0));
    // Every member was pulled onto its header; spreading takes the parts
    // out of the pile into the free area, and the board is no longer
    // crowded.
    let reach = |placed: &Poses, prefix: &str, connector: f64| {
        let members: Vec<&copper_pcb::board::Placement> =
            placed.values().filter(|p| p.reference.starts_with(prefix)).collect();
        members.iter().map(|p| (p.position.x_nm as f64 / 1e6 - connector).abs()).sum::<f64>() / members.len() as f64
    };
    assert!(reach(&spread, "A/", 40.0) > reach(&plain, "A/", 40.0) + 1.0);
    assert!(reach(&spread, "B/", 80.0) > reach(&plain, "B/", 80.0) + 1.0);
    let (before, after) = (crowding(&board, &plain), crowding(&board, &spread));
    assert!(after < before / 2, "crowding {before} ppm before, {after} ppm after");
    // Each module stays on its header's side of the board's middle.
    let strays = |placed: &Poses| {
        placed
            .values()
            .filter(|p| {
                let x = p.position.x_nm as f64 / 1e6;
                (p.reference.starts_with("A/") && x > 60.0) || (p.reference.starts_with("B/") && x < 60.0)
            })
            .count()
    };
    assert!(strays(&spread) <= strays(&plain), "{} strays after spreading, {} before", strays(&spread), strays(&plain));
}

#[test]
fn parts_that_ask_for_little_routing_room_are_not_spread() {
    // The crowded board's modules again, but every part a 6 x 4 mm two-pad
    // body: the same piles, with routing demand barely above the courtyards.
    let mut board = crowded_board();
    let large = footprint("test/two-pad", vec![pad("1", -2.0, 0.0, 1.5, 3.0), pad("2", 2.0, 0.0, 1.5, 3.0)], 6.0, 4.0);
    board.footprints.insert(large.name.clone(), large);
    let options = PlannerOptions::default();
    let scene = Scene::new(&board, options.policy());
    let placed = analytical(&board, 0);
    let fixed: IndexSet<String> = scene.fixed_placements(&placed, &options.fixed_references).into_keys().collect();
    let coordinates = coordinates(&placed);
    let spreader = Spreader::new(&scene, &placed, &fixed, &coordinates, &options);
    assert!(spreader.inflation_ppm() <= INFLATION_START_PPM, "{}", spreader.inflation_ppm());
    assert_eq!(spreader.strength_ppm(&coordinates), (0, None));
    assert_eq!(placed, without_density_spreading(|| analytical(&board, 0)));
}

#[test]
fn spread_seeds_on_worker_threads_give_the_sequential_candidates() {
    use copper_place::planner::{generate_placement_candidates_with_progress, with_sequential_seeds};
    let board = crowded_board_of(24);
    let options = PlannerOptions {
        seed_count: Some(2),
        candidate_count: 1,
        decoupling_placement_trials: 0,
        ..PlannerOptions::default()
    };
    let plan = || {
        let events = std::cell::RefCell::new(Vec::new());
        let sink = std::cell::RefCell::new(|stage: &str, seed: i64, _: i64| {
            events.borrow_mut().push((stage.to_owned(), seed))
        });
        let candidates =
            generate_placement_candidates_with_progress(&board, &options, Some(&sink)).expect("candidates");
        let mut spread: Vec<i64> = events
            .borrow()
            .iter()
            .filter(|(stage, _)| stage.starts_with("density_spread:"))
            .map(|(_, seed)| *seed)
            .collect();
        // Seeds on worker threads report as they go; compare which seeds spread.
        spread.sort();
        (candidates, spread)
    };
    let (parallel, spread) = plan();
    let (sequential, sequential_spread) = with_sequential_seeds(plan);
    assert_eq!(parallel, sequential);
    assert_eq!(spread, sequential_spread);
    assert!(!spread.is_empty(), "no seed was spread");
    // The test hook reaches the seed workers.
    let (plain, none) = without_density_spreading(plan);
    assert!(none.is_empty());
    assert_eq!(plain, without_density_spreading(|| with_sequential_seeds(plan)).0);
    assert_ne!(plain, parallel);
}

#[test]
fn the_share_of_the_displacement_ramps_without_a_step() {
    // Inflation up to TARGET / PACKING utilisation, or no crowding: nothing moves.
    assert_eq!(INFLATION_START_PPM, 1_400_000);
    assert_eq!(spread_strength_ppm(INFLATION_START_PPM, 10 * CROWDING_FULL_PPM), 0);
    assert_eq!(spread_strength_ppm(10 * INFLATION_FULL_PPM, 0), 0);
    // Full from both full values on.
    assert_eq!(spread_strength_ppm(INFLATION_FULL_PPM, CROWDING_FULL_PPM), 1_000_000);
    assert_eq!(spread_strength_ppm(2 * INFLATION_FULL_PPM, 3 * CROWDING_FULL_PPM), 1_000_000);
    // Linear in between, the product of the two ramps.
    let half_inflation = (INFLATION_START_PPM + INFLATION_FULL_PPM) / 2;
    assert_eq!(spread_strength_ppm(half_inflation, CROWDING_FULL_PPM), 500_000);
    assert_eq!(spread_strength_ppm(INFLATION_FULL_PPM, CROWDING_FULL_PPM / 4), 250_000);
    assert_eq!(spread_strength_ppm(half_inflation, CROWDING_FULL_PPM / 2), 250_000);
    // No step anywhere: a small change of either input changes the share
    // by at most its proportion of the ramp.
    let mut previous = 0;
    for crowding in (0..=2 * CROWDING_FULL_PPM).step_by(1_000) {
        let share = spread_strength_ppm(INFLATION_FULL_PPM, crowding);
        assert!(share >= previous && share - previous <= 10_000, "{crowding}: {previous} -> {share}");
        previous = share;
    }
    let mut previous = 0;
    for inflation in (1_300_000..=1_700_000).step_by(1_000) {
        let share = spread_strength_ppm(inflation, CROWDING_FULL_PPM);
        assert!(share >= previous && share - previous <= 10_000, "{inflation}: {previous} -> {share}");
        previous = share;
    }
}

#[test]
fn the_displacement_shrinks_with_the_strength() {
    // The crowded board's modules with two-pad parts of growing body: the
    // routing lanes stay and the courtyards grow, so the inflation falls
    // (7.2 at 1.6 mm, 1.99 at 4 mm, about 1.44 at 6 mm, 1.31 at 7.2 mm) and
    // the crowding with it. A seed moves when its strength is above 0, and
    // the further the stronger: the mean distance from the unspread pass
    // falls with the strength, to none at strength 0.
    let mut rows: Vec<(f64, i64, i64, f64)> = Vec::new();
    for width in [1.6, 4.0, 6.0, 7.2] {
        let mut board = crowded_board();
        let part = footprint(
            "test/two-pad",
            vec![pad("1", 0.35 - width / 2.0, 0.0, 0.5, 0.6), pad("2", width / 2.0 - 0.35, 0.0, 0.5, 0.6)],
            width,
            width / 2.0,
        );
        board.footprints.insert(part.name.clone(), part);
        let plain = without_density_spreading(|| analytical(&board, 0));
        let (inflation, (strength, _)) =
            spreader_at(&board, &plain, |spreader, at| (spreader.inflation_ppm(), spreader.strength_ppm(at)));
        let spread = analytical(&board, 0);
        let moved = spread
            .iter()
            .map(|(r, p)| {
                let q = &plain[r].position;
                ((p.position.x_nm - q.x_nm) as f64).hypot((p.position.y_nm - q.y_nm) as f64) / 1e6
            })
            .sum::<f64>()
            / spread.len() as f64;
        rows.push((width, inflation, strength, moved));
    }
    let [full, partial, ramp, none] = rows[..] else { unreachable!() };
    assert_eq!(full.2, 1_000_000, "{rows:?}");
    assert!(0 < partial.2 && partial.2 < 1_000_000, "{rows:?}");
    assert!(
        INFLATION_START_PPM < ramp.1 && ramp.1 < INFLATION_FULL_PPM && 0 < ramp.2 && ramp.2 < partial.2,
        "{rows:?}"
    );
    assert!(none.1 <= INFLATION_START_PPM && none.2 == 0 && none.3 == 0.0, "{rows:?}");
    assert!(full.3 > partial.3 && partial.3 > ramp.3 && ramp.3 > 0.0, "{rows:?}");
}

#[test]
fn the_spreading_ablation_option_plans_as_without_spreading() {
    use copper_place::options::PlacementAblation;
    use copper_place::planner::generate_placement_candidates;
    // The crowded board spreads (see above): the ablation must change the
    // plan and equal the test hook; nothing switched off is the default.
    let board = crowded_board_of(24);
    let options = PlannerOptions {
        seed_count: Some(2),
        candidate_count: 1,
        decoupling_placement_trials: 0,
        ..PlannerOptions::default()
    };
    let default = generate_placement_candidates(&board, &options).expect("candidates");
    let ablated_options = PlannerOptions {
        ablation: PlacementAblation { spreading: true, ..PlacementAblation::default() },
        ..options.clone()
    };
    let ablated = generate_placement_candidates(&board, &ablated_options).expect("candidates");
    assert_eq!(ablated, without_density_spreading(|| generate_placement_candidates(&board, &options).unwrap()));
    assert_ne!(ablated, default);
    let none = PlannerOptions { ablation: PlacementAblation::default(), ..options.clone() };
    assert_eq!(generate_placement_candidates(&board, &none).expect("candidates"), default);
}
