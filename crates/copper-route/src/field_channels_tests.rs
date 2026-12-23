//! Field channel assignment (escape plan E14e and E15) on synthetic grids.

use super::*;
use copper_pcb::board::{RouteKind, Stackup};
use copper_physical::DesignRules;
use copper_physical::footprint::PadShape;

use crate::test_support_planes::support_planes as scene;
use crate::via_lattice::plan_via_lattices;

const IN1: CopperLayer = CopperLayer::In1;

/// An `n` x `n` grid `U` of round `ball_mm` balls at `pitch_mm`, ball 1 at
/// (10, 10) mm (ball `y * n + x + 1` at column `x`, row `y`); net `N<k>`
/// joins ball `k` to pad `k` of a part `J` 15 mm below the grid. Four copper
/// layers, 0.1 mm copper and clearances, 0.45 / 0.2 mm vias.
fn grid(n: i64, pitch_mm: f64, ball_mm: f64, numbers: &[i64]) -> PhysicalBoard {
    let pitch = scene::nm(pitch_mm);
    let mut balls = Vec::new();
    for y in 0..n {
        for x in 0..n {
            let mut ball = scene::pad(
                &(y * n + x + 1).to_string(),
                Point::new(x * pitch, y * pitch),
                scene::size(ball_mm, ball_mm),
            );
            ball.shape = PadShape::Circle;
            balls.push(ball);
        }
    }
    let far = (0..n * n)
        .map(|k| scene::pad(&(k + 1).to_string(), Point::new(k * 300_000, 0), scene::size(0.2, 0.2)))
        .collect();
    let mut board = scene::board("field", 80.0, 60.0);
    scene::add_footprint(&mut board, scene::footprint("bga", balls, scene::size(12.0, 12.0)));
    scene::add_footprint(&mut board, scene::footprint("far", far, scene::size(40.0, 1.0)));
    let below = 10.0 + pitch_mm * n as f64 + 15.0;
    board.placements =
        vec![scene::place("U", "bga", scene::mm(10.0, 10.0)), scene::place("J", "far", scene::mm(5.0, below))];
    board.nets =
        numbers.iter().map(|k| scene::net(&format!("N{k}"), &[("U", &k.to_string()), ("J", &k.to_string())])).collect();
    board.stackup = Stackup::new(vec![CopperLayer::Front, IN1, CopperLayer::In2, CopperLayer::Back]);
    board.rules = DesignRules {
        minimum_clearance_nm: 100_000,
        minimum_hole_clearance_nm: 100_000,
        minimum_track_width_nm: 100_000,
        default_track_width_nm: 100_000,
        default_via_size_nm: 450_000,
        default_via_drill_nm: 200_000,
        ..DesignRules::default()
    };
    board
}

fn ball(n: i64, x: i64, y: i64) -> i64 {
    y * n + x + 1
}

/// Every net of `board` limited to the mounted layer and In1.
fn one_inner_layer(board: &mut PhysicalBoard) {
    let nets: Vec<String> = board.nets.iter().map(|net| net.name.clone()).collect();
    for net in nets {
        match board.net_routing_rules.iter_mut().find(|rule| rule.net == net) {
            Some(rule) => rule.allowed_layers = vec![CopperLayer::Front, IN1],
            None => board
                .net_routing_rules
                .push(NetRoutingRule { allowed_layers: vec![CopperLayer::Front, IN1], ..scene::rule(&net) }),
        }
    }
}

/// Declares `N<a>` and `N<b>` a pair (0.1 mm gap) whose far end is a part `K`
/// 15 mm to the right of the grid.
fn pair_to_the_right(board: &mut PhysicalBoard, n: i64, pitch_mm: f64, (a, b): (i64, i64)) {
    if !board.footprints.contains_key("right") {
        let pads =
            (1..=8).map(|k| scene::pad(&k.to_string(), Point::new(0, k * 500_000), scene::size(0.3, 0.3))).collect();
        scene::add_footprint(board, scene::footprint("right", pads, scene::size(1.0, 5.0)));
        let x = 10.0 + pitch_mm * n as f64 + 15.0;
        board.placements.push(scene::place("K", "right", scene::mm(x, 10.0)));
    }
    let used = board.nets.iter().flat_map(|net| &net.pads).filter(|pad| pad.component == "K").count();
    for (offset, number) in [a, b].into_iter().enumerate() {
        let name = format!("N{number}");
        let pad = (used + offset + 1).to_string();
        let net = board.nets.iter_mut().find(|net| net.name == name).expect("a ball net");
        net.pads = vec![scene::pad_ref("U", &number.to_string()), scene::pad_ref("K", &pad)];
    }
    for (net, partner) in [(a, b), (b, a)] {
        let name = format!("N{net}");
        let layers =
            board.net_routing_rules.iter().find(|rule| rule.net == name).map(|rule| rule.allowed_layers.clone());
        board.net_routing_rules.retain(|rule| rule.net != name);
        board.net_routing_rules.push(NetRoutingRule {
            kind: RouteKind::Differential,
            differential_partner: Some(format!("N{partner}")),
            pair_gap_nm: Some(100_000),
            allowed_layers: layers.unwrap_or_default(),
            ..scene::rule(&name)
        });
    }
}

fn plan(board: &PhysicalBoard) -> (LatticeResult, ChannelPlan) {
    let lattice = plan_via_lattices(board, None, 2, 1).expect("lattice");
    let channels = plan_field_channels(&lattice).expect("channel plan");
    (lattice, channels)
}

fn unit(plan: &ChannelPlan, pad: i64) -> &ChannelUnit {
    plan.packages[0]
        .units
        .iter()
        .find(|unit| unit.pads.iter().any(|item| item.pad == pad.to_string()))
        .unwrap_or_else(|| panic!("no unit for ball {pad}"))
}

/// Whether a path moves across ball rows somewhere (a vertical gap).
fn crosses_rows(unit: &ChannelUnit, pitch: i64) -> bool {
    unit.channels.iter().any(|(_, at, _)| (at.y_nm - 10_000_000).rem_euclid(pitch) != 0)
}

#[test]
fn a_deep_pair_bends_to_neighbouring_gaps_on_the_side_of_its_far_end() {
    let n = 10;
    let mut board = grid(n, 0.8, 0.45, &(1..=n * n).collect::<Vec<_>>());
    one_inner_layer(&mut board);
    let pair = (ball(n, 4, 4), ball(n, 5, 4));
    pair_to_the_right(&mut board, n, 0.8, pair);
    // Tracks on In1 are kept off the ball lines straight right of the pair.
    let mut wall = scene::keepout(
        "wall",
        &[IN1],
        scene::rect(10.0 + 0.8 * 6.6, 10.0 + 0.8 * 2.6, 10.0 + 0.8 * 7.4, 10.0 + 0.8 * 6.4),
    );
    wall.block_vias = false;
    wall.block_zones = false;
    board.copper_keepouts.push(wall);
    let (lattice, channels) = plan(&board);
    assert!(lattice.lattices[0].pair_sites.len() == 2, "{:?}", lattice.lattices[0].unsited);
    let found = unit(&channels, pair.0);
    assert!(found.has_path(), "{:?} {:?}", found.reason, found.full);
    assert_eq!((found.layer, found.side, found.facing), (Some(IN1), Some("+x"), Some("+x")));
    let path = found.pair.as_ref().expect("a pair path");
    assert!(!path.coupled);
    // Each member starts at its own via and the two leave by neighbouring gaps.
    let sites = &lattice.lattices[0].pair_sites;
    let via = |net: &str| sites.iter().find(|site| site.net == net).expect("a site").position;
    assert_eq!(path.first[0], via(&found.nets[0]));
    assert_eq!(path.second[0], via(&found.nets[1]));
    let exits: Vec<i64> = found
        .channels
        .iter()
        .filter(|(_, at, _)| at.x_nm == 10_000_000 + 9 * 800_000 + 400_000)
        .map(|(_, at, _)| at.y_nm)
        .collect();
    assert_eq!(exits.len(), 2, "{:?}", found.channels);
    assert_eq!((exits[0] - exits[1]).abs(), 800_000);
    // The wall forces a bend; the members share no gap.
    assert!(crosses_rows(found, 800_000), "{:?}", found.channels);
    let mut gaps: Vec<Point> = found.channels.iter().map(|(_, at, _)| *at).collect();
    let all = gaps.len();
    gaps.sort();
    gaps.dedup();
    assert_eq!(gaps.len(), all, "a gap is used twice");
    // The members meet at the coupled tail heading right.
    assert_eq!(path.heading, 0);
}

#[test]
fn two_pairs_one_behind_the_other_on_the_same_ball_lines_both_get_out() {
    let n = 10;
    let mut board = grid(n, 0.8, 0.45, &(1..=n * n).collect::<Vec<_>>());
    one_inner_layer(&mut board);
    let near = (ball(n, 3, 4), ball(n, 3, 5));
    let far = (ball(n, 6, 4), ball(n, 6, 5));
    pair_to_the_right(&mut board, n, 0.8, near);
    pair_to_the_right(&mut board, n, 0.8, far);
    let (_, channels) = plan(&board);
    for pair in [near, far] {
        let found = unit(&channels, pair.0);
        assert!(found.has_path(), "{:?}: {:?} {:?}", found.pads, found.reason, found.full);
        assert_eq!((found.layer, found.side), (Some(IN1), Some("+x")));
    }
    // On the one layer they share, the pair behind leaves its ball lines.
    let behind = unit(&channels, near.0);
    assert!(crosses_rows(behind, 800_000), "{:?}", behind.channels);
    let mine: IndexSet<Point> = behind.channels.iter().map(|(_, at, _)| *at).collect();
    assert!(unit(&channels, far.0).channels.iter().all(|(_, at, _)| !mine.contains(at)));
}

/// The tracks a gap carries by the E13 arithmetic, from the vias standing on
/// its two cell centres (an empty centre gives its room back to half a spacing).
fn gap_tracks(board: &PhysicalBoard, at: Point, layer: CopperLayer, pitch: i64, width: i64, spacing: i64) -> i64 {
    let half = pitch / 2;
    let horizontal = (at.x_nm - 10_000_000).rem_euclid(pitch) == half;
    let cells = if horizontal {
        [Point::new(at.x_nm, at.y_nm - half), Point::new(at.x_nm, at.y_nm + half)]
    } else {
        [Point::new(at.x_nm - half, at.y_nm), Point::new(at.x_nm + half, at.y_nm)]
    };
    let reach = |cell: Point| {
        board
            .vias
            .iter()
            .filter(|via| via.position == cell && spans(board, via, layer))
            .map(|via| {
                ((via.size_nm + 1) / 2 + spacing).max((via.drill_nm + 1) / 2 + board.rules.minimum_hole_clearance_nm)
            })
            .max()
            .unwrap_or(spacing / 2)
    };
    let free = pitch - reach(cells[0]) - reach(cells[1]);
    if free < width { 0 } else { (free + spacing) / (width + spacing) }
}

/// The board with the pair sites' vias, as the plan checks against.
fn with_pair_vias(lattice: &LatticeResult) -> PhysicalBoard {
    let mut board = lattice.board.clone();
    for package in &lattice.lattices {
        board.vias.extend(package.pair_sites.iter().map(|site| site.via.clone()));
    }
    board
}

#[test]
fn no_channel_carries_more_than_its_width_allows() {
    let n = 10;
    let mut board = grid(n, 0.8, 0.45, &(1..=n * n).collect::<Vec<_>>());
    one_inner_layer(&mut board);
    pair_to_the_right(&mut board, n, 0.8, (ball(n, 4, 4), ball(n, 5, 4)));
    pair_to_the_right(&mut board, n, 0.8, (ball(n, 3, 6), ball(n, 3, 7)));
    let (lattice, channels) = plan(&board);
    let package = &channels.packages[0];
    assert!(package.with_path() > 20, "{} of {}", package.with_path(), package.units.len());
    let checked = with_pair_vias(&lattice);
    let mut load: IndexMap<(CopperLayer, Point), i64> = IndexMap::new();
    let mut pair_gaps: IndexMap<(CopperLayer, Point), usize> = IndexMap::new();
    for (number, unit) in package.units.iter().enumerate() {
        for (layer, at, tracks) in &unit.channels {
            *load.entry((*layer, *at)).or_default() += tracks;
            if unit.is_pair() {
                pair_gaps.insert((*layer, *at), number);
            }
        }
    }
    assert!(!load.is_empty());
    for ((layer, at), used) in &load {
        let allowed = gap_tracks(&checked, *at, *layer, 800_000, 100_000, 100_000);
        assert!(*used <= allowed, "{} at {at:?}: {used} tracks, room for {allowed}", layer.value());
    }
    // A gap a pair member uses carries that pair alone.
    for (key, owner) in &pair_gaps {
        let others: i64 = package
            .units
            .iter()
            .enumerate()
            .filter(|(number, _)| number != owner)
            .flat_map(|(_, unit)| unit.channels.iter())
            .filter(|(layer, at, _)| (*layer, *at) == *key)
            .map(|(_, _, tracks)| tracks)
            .sum();
        assert_eq!(others, 0, "{key:?}");
    }
}

#[test]
fn every_emitted_piece_passes_the_exact_check() {
    let n = 10;
    let mut board = grid(n, 0.8, 0.45, &(1..=n * n).collect::<Vec<_>>());
    pair_to_the_right(&mut board, n, 0.8, (ball(n, 4, 4), ball(n, 5, 4)));
    pair_to_the_right(&mut board, n, 0.8, (ball(n, 4, 2), ball(n, 4, 3)));
    pair_to_the_right(&mut board, n, 0.8, (ball(n, 2, 6), ball(n, 3, 6)));
    let (lattice, channels) = plan(&board);
    let package = &channels.packages[0];
    let pairs: Vec<&ChannelUnit> = package.units.iter().filter(|unit| unit.is_pair() && unit.has_path()).collect();
    assert_eq!(
        pairs.len(),
        3,
        "{:?}",
        package.units.iter().filter(|u| u.is_pair()).map(|u| &u.reason).collect::<Vec<_>>()
    );
    let base = with_pair_vias(&lattice);
    let copper = |unit: &ChannelUnit, index: &RoutingClearanceIndex<'_>| -> (Vec<TrackSegment>, Vec<TrackSegment>) {
        let path = unit.pair.as_ref().expect("a pair path");
        let width = board.rules.default_track_width_nm;
        (
            tracks(&unit.nets[0], &path.first, width, path.layer, Some(&index.breakout)),
            tracks(&unit.nets[1], &path.second, width, path.layer, Some(&index.breakout)),
        )
    };
    let plain = RoutingClearanceIndex::new(&base).expect("index");
    for pair in &pairs {
        // Against the board and every other pair's copper, and member against member.
        let mut others = base.clone();
        for other in pairs.iter().filter(|other| other.pads != pair.pads) {
            let (a, b) = copper(other, &plain);
            others.tracks.extend(a);
            others.tracks.extend(b);
        }
        let index = RoutingClearanceIndex::new(&others).expect("index");
        let (a, b) = copper(pair, &index);
        assert_eq!(illegal_reason(&others, &index, &a, &b, 100_000).expect("check"), None, "{:?}", pair.pads);
    }
    let mut all = base.clone();
    for pair in &pairs {
        let (a, b) = copper(pair, &plain);
        all.tracks.extend(a);
        all.tracks.extend(b);
    }
    let index = RoutingClearanceIndex::new(&all).expect("index");
    let singles: Vec<&ChannelUnit> = package.units.iter().filter(|unit| !unit.is_pair() && unit.has_path()).collect();
    assert!(!singles.is_empty());
    for single in singles {
        let layer = single.layer.expect("a layer");
        let pieces = tracks(&single.nets[0], &single.path, 100_000, layer, Some(&index.breakout));
        assert_eq!(illegal_reason(&all, &index, &pieces, &[], 100_000).expect("check"), None, "{:?}", single.pads);
    }
}

#[test]
fn a_ball_enclosed_by_full_channels_is_reported_with_the_channels_that_are_full() {
    // Wide foreign vias on the twelve cell centres around the 3 x 3 ball
    // positions (3..5, 3..5) close every gap out of them except one between
    // two ordinary vias, which carries one track. Two balls inside need it.
    let n = 9;
    let (a, b) = (ball(n, 3, 3), ball(n, 4, 4));
    let mut board = grid(n, 0.8, 0.45, &[a, b]);
    one_inner_layer(&mut board);
    let cell = |cx: i64, cy: i64| scene::mm(10.4 + 0.8 * cx as f64, 10.4 + 0.8 * cy as f64);
    let ring = [(2, 2), (3, 2), (4, 2), (5, 2), (2, 3), (2, 4), (2, 5), (3, 5), (4, 5), (5, 5)];
    for (cx, cy) in ring {
        board.vias.push(scene::via("W", cell(cx, cy), 600_000, 300_000));
    }
    for (cx, cy) in [(5, 3), (5, 4)] {
        board.vias.push(scene::via("W", cell(cx, cy), 450_000, 200_000));
    }
    let (lattice, channels) = plan(&board);
    assert_eq!(lattice.lattices[0].sites.len(), 2, "{:?}", lattice.lattices[0].unsited);
    let package = &channels.packages[0];
    let (out, enclosed): (Vec<&ChannelUnit>, Vec<&ChannelUnit>) =
        package.units.iter().partition(|unit| unit.has_path());
    assert_eq!((out.len(), enclosed.len()), (1, 1), "{:?}", package.units);
    let opening = scene::mm(10.0 + 0.8 * 5.5, 10.0 + 0.8 * 4.0);
    assert!(out[0].channels.iter().any(|(_, at, _)| *at == opening), "{:?}", out[0].channels);
    let lost = enclosed[0];
    assert_eq!(lost.reason.as_deref(), Some("every way out is full or closed"));
    // The opening is named, held by the ball that took it.
    let full: Vec<&FullChannel> = lost.full.iter().filter(|channel| channel.closed.is_none()).collect();
    assert_eq!(full.len(), 1, "{:?}", lost.full);
    assert_eq!((full[0].layer, full[0].at, full[0].tracks), (IN1, opening, 1));
    assert_eq!(full[0].held_by, vec![pad_name(&out[0].pads[0])]);
    // The closed gaps say why: no room between the wide vias.
    assert!(lost.full.iter().any(|channel| channel.closed.as_deref().is_some_and(|why| why.contains("via W"))));
    assert!(lost.full.iter().all(|channel| channel.layer == IN1));
}

#[test]
fn a_pair_that_fits_a_channel_at_a_coarser_pitch_goes_coupled() {
    // A 1.0 mm grid with 0.30 / 0.15 mm vias: 0.45 mm free between two vias,
    // where the necked pair (0.10 mm tracks, 0.10 mm gap) needs 0.30 mm.
    let n = 8;
    let mut board = grid(n, 1.0, 0.45, &(1..=n * n).collect::<Vec<_>>());
    board.rules.default_via_size_nm = 300_000;
    board.rules.default_via_drill_nm = 150_000;
    board.rules.minimum_clearance_nm = 90_000;
    board.rules.minimum_hole_clearance_nm = 200_000;
    board.rules.minimum_track_width_nm = 90_000;
    one_inner_layer(&mut board);
    let pair = (ball(n, 3, 3), ball(n, 4, 3));
    pair_to_the_right(&mut board, n, 1.0, pair);
    for rule in board.net_routing_rules.iter_mut().filter(|rule| rule.kind == RouteKind::Differential) {
        rule.width_nm = Some(140_000);
        rule.breakout_width_nm = Some(100_000);
        rule.breakout_gap_nm = Some(100_000);
        rule.breakout_length_nm = Some(20_000_000);
    }
    let (_, channels) = plan(&board);
    let found = unit(&channels, pair.0);
    assert!(found.has_path(), "{:?}", found.reason);
    let path = found.pair.as_ref().expect("a pair path");
    assert!(path.coupled, "{:?}", found.channels);
    assert_eq!(found.side, Some("+x"));
    // One gap per step, carrying both members.
    assert!(found.channels.iter().all(|(_, _, tracks)| *tracks == 2));
    // At 0.8 mm with 0.45 mm vias it does not fit: split.
    let mut fine = grid(10, 0.8, 0.45, &(1..=100).collect::<Vec<_>>());
    one_inner_layer(&mut fine);
    pair_to_the_right(&mut fine, 10, 0.8, (ball(10, 4, 4), ball(10, 5, 4)));
    let (_, split) = plan(&fine);
    assert!(unit(&split, ball(10, 4, 4)).pair.as_ref().is_some_and(|path| !path.coupled));
}

#[test]
fn without_a_ball_grid_there_is_no_plan() {
    let mut board = scene::board("plain", 20.0, 20.0);
    scene::add_footprint(
        &mut board,
        scene::footprint("pad", vec![scene::pad("1", Point::new(0, 0), scene::size(0.6, 0.6))], scene::size(1.0, 1.0)),
    );
    board.placements = vec![scene::place("A", "pad", scene::mm(5.0, 5.0))];
    let (lattice, channels) = plan(&board);
    assert!(lattice.lattices.is_empty());
    assert!(channels.packages.is_empty());
    assert_eq!(channels.report(), object(vec![("packages", Value::Array(Vec::new()))]));
}

#[test]
fn the_report_names_layers_exits_and_units_without_a_path() {
    let n = 9;
    let (a, b) = (ball(n, 3, 3), ball(n, 4, 4));
    let mut board = grid(n, 0.8, 0.45, &[a, b]);
    one_inner_layer(&mut board);
    let cell = |cx: i64, cy: i64| scene::mm(10.4 + 0.8 * cx as f64, 10.4 + 0.8 * cy as f64);
    for (cx, cy) in [(2, 2), (3, 2), (4, 2), (5, 2), (2, 3), (2, 4), (2, 5), (3, 5), (4, 5), (5, 5)] {
        board.vias.push(scene::via("W", cell(cx, cy), 600_000, 300_000));
    }
    for (cx, cy) in [(5, 3), (5, 4)] {
        board.vias.push(scene::via("W", cell(cx, cy), 450_000, 200_000));
    }
    let (_, channels) = plan(&board);
    let report = channels.report();
    let package = &report.get("packages").and_then(Value::as_array).expect("packages")[0];
    assert_eq!(package.get("units"), Some(&Value::from(2i64)));
    assert_eq!(package.get("with_path"), Some(&Value::from(1i64)));
    let layers = package.get("layers").and_then(Value::as_array).expect("layers");
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].get("layer").and_then(Value::as_str), Some("In1.Cu"));
    let exits = layers[0].get("exits").and_then(Value::as_array).expect("exits");
    let used = exits.iter().filter(|exit| exit.get("used") == Some(&Value::from(1i64))).count();
    assert_eq!(used, 1);
    let without = package.get("without_path").and_then(Value::as_array).expect("units without a path");
    assert_eq!(without.len(), 1);
    assert!(without[0].get("full_channels").and_then(Value::as_array).is_some_and(|items| !items.is_empty()));
}

/// A dense 10 x 10 field with one deep pair whose far end is to the right,
/// planned: the board as the pair router sees it (the lattice's copper) and
/// the lattice and channel plans.
fn planned_pair() -> (PhysicalBoard, LatticeResult, ChannelPlan, (i64, i64)) {
    let n = 10;
    let mut board = grid(n, 0.8, 0.45, &(1..=n * n).collect::<Vec<_>>());
    let pair = (ball(n, 4, 4), ball(n, 5, 4));
    pair_to_the_right(&mut board, n, 0.8, pair);
    let (lattice, channels) = plan(&board);
    (lattice.board.clone(), lattice, channels, pair)
}

fn land(n: i64, number: i64) -> Point {
    let (x, y) = ((number - 1) % n, (number - 1) / n);
    scene::mm(10.0 + 0.8 * x as f64, 10.0 + 0.8 * y as f64)
}

fn front_to(
    board: &PhysicalBoard,
    pair: (i64, i64),
    layer: CopperLayer,
    trace: &mut crate::pair_vias::TransitionTrace,
) -> Vec<crate::pair_vias::Transition> {
    let rule = |number: i64| {
        board.net_routing_rules.iter().find(|rule| rule.net == format!("N{number}")).expect("a pair rule").clone()
    };
    crate::pair_vias::transitions(
        board,
        &rule(pair.0),
        &rule(pair.1),
        (land(10, pair.0), land(10, pair.1)),
        "U",
        "U",
        CopperLayer::Front,
        layer,
        false,
        None,
        None,
        trace,
        &mut crate::pair_search::PairSearchStats::default(),
    )
    .expect("transitions")
}

#[test]
fn the_pair_routers_inner_port_for_a_lattice_sited_pair_is_the_planned_path() {
    use crate::pair_vias::field_plan::{LatticePairs, field_pair_plans, use_lattice_pairs};
    let (board, lattice, channels, pair) = planned_pair();
    let found = unit(&channels, pair.0).clone();
    let path = found.pair.clone().expect("a planned path");
    let _in_use = use_lattice_pairs(Some(LatticePairs::new(&lattice.lattices).with_paths(&channels)));
    let plans = field_pair_plans(&board).expect("pair plan");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].path.as_ref(), Some(&path));
    let mut trace = crate::pair_vias::TransitionTrace::default();
    let offered = front_to(&board, pair, path.layer, &mut trace);
    assert!(!offered.is_empty(), "{:?}", trace.counts);
    for transition in &offered {
        assert_eq!(
            (transition.port.center, transition.port.heading, transition.port.sign),
            (path.center, path.heading, path.sign)
        );
        let inner: Vec<Point> =
            transition.port.first.iter().filter(|piece| piece.layer == path.layer).map(|piece| piece.end).collect();
        assert_eq!(inner.last(), path.first.last());
        assert_eq!(transition.vias.iter().map(|via| via.position).collect::<Vec<_>>(), [path.first[0], path.second[0]]);
    }
    assert!(trace.counts.get("field_path_planned").is_some_and(|count| *count > 0), "{:?}", trace.counts);
    // Another layer offers nothing.
    let other = if path.layer == IN1 { CopperLayer::In2 } else { IN1 };
    let mut elsewhere = crate::pair_vias::TransitionTrace::default();
    assert!(front_to(&board, pair, other, &mut elsewhere).is_empty());
    assert_eq!(elsewhere.counts.get("field_path_other_layer"), Some(&1));
    // While another pair is searched, this pair's path is held.
    let holds = crate::pair_vias::pending_pair_holds(&board, &[], "OTHER").expect("holds");
    let path_holds: Vec<_> = holds.iter().filter(|hold| hold.id.starts_with("pair-field-path-")).collect();
    assert!(!path_holds.is_empty());
    assert!(path_holds.iter().all(|hold| hold.id.ends_with(&format!(":{}", found.nets[0]))));
    assert!(path_holds.iter().any(|hold| hold.layers == [path.layer] && hold.block_tracks));
    assert!(crate::pair_vias::pending_pair_holds(&board, &[], &found.nets[0]).expect("holds").is_empty());
}

#[test]
fn an_illegal_planned_path_falls_back_to_the_straight_lanes_and_is_counted() {
    use crate::pair_vias::field_plan::{LatticePairs, use_lattice_pairs};
    let (mut board, lattice, channels, pair) = planned_pair();
    let path = unit(&channels, pair.0).pair.clone().expect("a planned path");
    // A foreign track across the planned path's last piece in the field.
    let end = path.first[path.first.len() - 3];
    board.tracks.push(scene::track(
        "X",
        Point::new(end.x_nm, end.y_nm - 300_000),
        Point::new(end.x_nm, end.y_nm + 300_000),
        100_000,
        path.layer,
    ));
    let _in_use = use_lattice_pairs(Some(LatticePairs::new(&lattice.lattices).with_paths(&channels)));
    let mut trace = crate::pair_vias::TransitionTrace::default();
    let offered = front_to(&board, pair, path.layer, &mut trace);
    assert_eq!(trace.counts.get("field_path_fallback_to_lanes"), Some(&1), "{:?}", trace.counts);
    assert!(trace.counts.get("field_lane_collars").is_some(), "{:?}", trace.counts);
    // None of what is offered instead is the blocked planned path.
    for transition in &offered {
        let inner: Vec<Point> =
            transition.port.first.iter().filter(|piece| piece.layer == path.layer).map(|piece| piece.end).collect();
        assert_ne!(inner, path.first[1..].to_vec());
    }
}

#[test]
fn without_planned_paths_the_pair_plan_is_unchanged() {
    use crate::pair_vias::field_plan::{LatticePairs, field_pair_plans, use_lattice_pairs};
    let (board, lattice, _, pair) = planned_pair();
    let own = field_pair_plans(&board).expect("pair plan");
    assert!(own.iter().all(|plan| plan.path.is_none() && !plan.fixed));
    {
        // The lattice's sites alone (E14c): fixed sites, no path, as before.
        let _in_use = use_lattice_pairs(Some(LatticePairs::new(&lattice.lattices)));
        let plans = field_pair_plans(&board).expect("pair plan");
        assert!(plans.iter().all(|plan| plan.fixed && plan.path.is_none()));
        let mut trace = crate::pair_vias::TransitionTrace::default();
        front_to(&board, pair, IN1, &mut trace);
        assert!(trace.counts.keys().all(|key| !key.starts_with("field_path_")), "{:?}", trace.counts);
        assert!(
            crate::pair_vias::pair_field_halos(&board, false)
                .expect("halos")
                .iter()
                .all(|halo| !halo.id.starts_with("pair-field-path-"))
        );
    }
    let again = field_pair_plans(&board).expect("pair plan");
    assert_eq!(again.len(), own.len());
    assert!(again.iter().zip(own.iter()).all(|(a, b)| a.sites == b.sites && a.path.is_none() && b.path.is_none()));
}

/// `grid` with a second grid `V` 6 mm to the right of `U`, and the pair
/// `N<a>`/`N<b>` joining ball `a` of `U` to ball `va` of `V` and `b` to `vb`.
fn two_grids(n: i64, (a, b): (i64, i64), (va, vb): (i64, i64)) -> PhysicalBoard {
    let mut board = grid(n, 0.8, 0.45, &[a, b]);
    one_inner_layer(&mut board);
    board.placements.push(scene::place("V", "bga", scene::mm(10.0 + 0.8 * n as f64 + 6.0, 10.0)));
    for (number, other) in [(a, va), (b, vb)] {
        let name = format!("N{number}");
        let net = board.nets.iter_mut().find(|net| net.name == name).expect("a ball net");
        net.pads = vec![scene::pad_ref("U", &number.to_string()), scene::pad_ref("V", &other.to_string())];
    }
    for (net, partner) in [(a, b), (b, a)] {
        let name = format!("N{net}");
        board.net_routing_rules.retain(|rule| rule.net != name);
        board.net_routing_rules.push(NetRoutingRule {
            kind: RouteKind::Differential,
            differential_partner: Some(format!("N{partner}")),
            pair_gap_nm: Some(100_000),
            allowed_layers: vec![CopperLayer::Front, IN1],
            ..scene::rule(&name)
        });
    }
    board
}

#[test]
fn the_two_ends_of_a_pair_between_two_grids_take_opposite_lane_orders() {
    let n = 10;
    let pair = (ball(n, 6, 4), ball(n, 7, 4));
    // The far balls in either order: one of the two needs an end to give way.
    for far in [(ball(n, 2, 4), ball(n, 3, 4)), (ball(n, 3, 4), ball(n, 2, 4))] {
        let board = two_grids(n, pair, far);
        let (_, channels) = plan(&board);
        let paths: Vec<&PairPath> =
            channels.packages.iter().flat_map(|package| &package.units).filter_map(|unit| unit.pair.as_ref()).collect();
        assert_eq!(paths.len(), 2, "both ends planned for {far:?}");
        assert_eq!(paths[0].layer, paths[1].layer);
        // The pair router joins two ports only when their orders are opposite.
        assert_eq!(paths[0].sign, -paths[1].sign, "lane orders for {far:?}");
        let agreeing: Vec<Option<bool>> =
            channels.packages.iter().flat_map(|package| &package.units).map(|unit| unit.lane_order_agrees).collect();
        assert!(!agreeing.contains(&Some(false)), "{agreeing:?}");
    }
}

/// `grid` with a second grid `V` 6 mm to the right of `U` and one pair per
/// entry of `pairs`: balls `(a, b)` of `U` joined to balls `(va, vb)` of `V`.
fn facing_grids(n: i64, pairs: &[((i64, i64), (i64, i64))]) -> PhysicalBoard {
    let numbers: Vec<i64> = pairs.iter().flat_map(|((a, b), _)| [*a, *b]).collect();
    let mut board = grid(n, 0.8, 0.45, &numbers);
    one_inner_layer(&mut board);
    board.placements.push(scene::place("V", "bga", scene::mm(10.0 + 0.8 * n as f64 + 6.0, 10.0)));
    for ((a, b), (va, vb)) in pairs {
        for (number, other) in [(a, va), (b, vb)] {
            let name = format!("N{number}");
            let net = board.nets.iter_mut().find(|net| net.name == name).expect("a ball net");
            net.pads = vec![scene::pad_ref("U", &number.to_string()), scene::pad_ref("V", &other.to_string())];
        }
        for (net, partner) in [(a, b), (b, a)] {
            let name = format!("N{net}");
            board.net_routing_rules.retain(|rule| rule.net != name);
            board.net_routing_rules.push(NetRoutingRule {
                kind: RouteKind::Differential,
                differential_partner: Some(format!("N{partner}")),
                pair_gap_nm: Some(100_000),
                allowed_layers: vec![CopperLayer::Front, IN1],
                ..scene::rule(&name)
            });
        }
    }
    board
}

/// The pair unit of `component` with ball `pad`.
fn end<'p>(plan: &'p ChannelPlan, component: &str, pad: i64) -> &'p ChannelUnit {
    plan.packages
        .iter()
        .filter(|package| package.component == component)
        .flat_map(|package| &package.units)
        .find(|unit| unit.pads.iter().any(|item| item.pad == pad.to_string()))
        .unwrap_or_else(|| panic!("no unit for {component}.{pad}"))
}

/// Where a planned pair leaves along a boundary that runs in y.
fn exit_y(unit: &ChannelUnit) -> i64 {
    unit.pair.as_ref().unwrap_or_else(|| panic!("{:?}: {:?}", unit.pads, unit.reason)).center.y_nm
}

#[test]
fn the_second_of_two_facing_grids_leaves_where_the_first_does() {
    let n = 10;
    // Three rows apart at the two ends.
    let (near, far) = ((ball(n, 6, 4), ball(n, 7, 4)), (ball(n, 2, 7), ball(n, 3, 7)));
    let board = facing_grids(n, &[(near, far)]);
    let (_, channels) = plan(&board);
    let (first, second) = (end(&channels, "U", near.0), end(&channels, "V", far.0));
    assert_eq!((first.side, second.side), (Some("+x"), Some("-x")));
    assert_eq!(first.layer, second.layer);
    // The first aims at the far balls only weakly and leaves beside its own.
    assert!((exit_y(first) - (10_000_000 + 4 * 800_000)).abs() <= 800_000, "{}", exit_y(first));
    // The second bends in its field to the first's exit.
    assert!((exit_y(first) - exit_y(second)).abs() <= 400_000, "{} against {}", exit_y(first), exit_y(second));
    assert!(crosses_rows(second, 800_000), "{:?}", second.channels);
    let joint = second.joint.as_ref().expect("planned from the other end");
    assert_eq!((joint.with.as_str(), joint.basis, joint.in_order), ("U", "planned exit", Some(true)));
    assert_eq!(joint.offset_nm.map(i64::abs), Some((exit_y(first) - exit_y(second)).abs()));
    assert_eq!(first.joint.as_ref().map(|joint| joint.basis), Some("balls"));
    assert!(channels.packages.iter().all(|package| package.joint_refused.is_none()));
    assert_eq!(first.pair.as_ref().map(|path| path.sign), second.pair.as_ref().map(|path| -path.sign));
}

#[test]
fn two_pairs_between_facing_grids_leave_both_in_the_same_order() {
    let n = 10;
    // The pair that lies above at U lies below at V.
    let one = ((ball(n, 6, 2), ball(n, 7, 2)), (ball(n, 2, 6), ball(n, 3, 6)));
    let two = ((ball(n, 6, 6), ball(n, 7, 6)), (ball(n, 2, 2), ball(n, 3, 2)));
    let board = facing_grids(n, &[one, two]);
    let (_, channels) = plan(&board);
    let at = |component: &str, pair: &((i64, i64), (i64, i64))| {
        let unit = end(&channels, component, if component == "U" { pair.0.0 } else { pair.1.0 });
        assert_eq!(unit.side, Some(if component == "U" { "+x" } else { "-x" }), "{:?}", unit.pads);
        assert_eq!(unit.joint.as_ref().and_then(|joint| joint.in_order), Some(true), "{:?}", unit.pads);
        exit_y(unit)
    };
    let (first, second) = (at("U", &one) - at("U", &two), at("V", &one) - at("V", &two));
    assert!(first != 0 && second != 0);
    assert_eq!(first.signum(), second.signum(), "order at U {first}, at V {second}");
    // Each pair leaves the two grids within a pitch of the same place.
    for pair in [&one, &two] {
        assert!((at("U", pair) - at("V", pair)).abs() <= 800_000, "{} against {}", at("U", pair), at("V", pair));
    }
    let report = channels.report();
    for package in report.get("packages").and_then(Value::as_array).expect("packages") {
        let joint = package.get("joint").expect("the joint summary");
        assert_eq!((joint.get("pairs"), joint.get("in_order")), (Some(&Value::from(2i64)), Some(&Value::from(2i64))));
        assert_eq!(joint.get("refused"), Some(&Value::Null));
    }
}

#[test]
fn a_pair_leaves_in_the_lane_order_its_other_end_needs_before_it_keeps_the_order_of_the_targets() {
    let n = 10;
    // Side by side in a row at both ends; and one above the other, the far balls exchanged.
    let one = ((ball(n, 6, 3), ball(n, 7, 3)), (ball(n, 2, 3), ball(n, 3, 3)));
    let two = ((ball(n, 6, 5), ball(n, 6, 6)), (ball(n, 2, 6), ball(n, 2, 5)));
    let (_, channels) = plan(&facing_grids(n, &[one, two]));
    // Two ports of the same lane order cannot be joined, however well they line up.
    for pair in [&one, &two] {
        let sign = |component: &str, pad: i64| end(&channels, component, pad).pair.as_ref().map(|path| path.sign);
        let (near, far) = (sign("U", pair.0.0), sign("V", pair.1.0));
        assert!(near.is_some() && far.is_some(), "{near:?} {far:?}");
        assert_eq!(near, far.map(|sign| -sign), "lane orders of {pair:?}");
    }
    let agrees = channels.packages.iter().flat_map(|package| &package.units).map(|unit| unit.lane_order_agrees);
    assert!(!agrees.collect::<Vec<_>>().contains(&Some(false)));
}

#[test]
fn a_pair_that_takes_vias_at_one_grid_takes_them_at_the_other() {
    let n = 10;
    // Two balls of V's outer column could stay on the surface; at U the pair lies inside.
    let (near, far) = ((ball(n, 6, 4), ball(n, 7, 4)), (ball(n, 0, 7), ball(n, 0, 8)));
    let board = facing_grids(n, &[(near, far)]);
    let (lattice, channels) = plan(&board);
    let sited = |component: &str| {
        lattice.lattices.iter().find(|package| package.component == component).map(|package| package.pair_sites.len())
    };
    // The pair changes layer inside both grids, not between them.
    assert_eq!((sited("U"), sited("V")), (Some(2), Some(2)));
    let package = channels.packages.iter().find(|package| package.component == "V").expect("V's plan");
    assert_eq!((package.pairs(), package.surface_pairs.len()), (1, 0), "{:?}", package.surface_pairs);
    // So both ends have a planned exit, and the second is planned from the first's.
    let (inner, outer) = (end(&channels, "U", near.0), end(&channels, "V", far.0));
    assert_eq!((inner.side, outer.side), (Some("+x"), Some("-x")));
    assert_eq!(inner.layer, outer.layer);
    let planned = |unit: &ChannelUnit| unit.joint.as_ref().is_some_and(|joint| joint.basis == "planned exit");
    assert_eq!(usize::from(planned(inner)) + usize::from(planned(outer)), 1);
    assert!((exit_y(inner) - exit_y(outer)).abs() <= 800_000, "{} against {}", exit_y(inner), exit_y(outer));
}

#[test]
fn a_joint_plan_that_drops_a_path_the_package_has_on_its_own_is_named() {
    let unit = |pad: &str, path: bool| ChannelUnit {
        pads: vec![scene::pad_ref("U", pad)],
        nets: vec![format!("N{pad}")],
        ring: 2,
        layer: path.then_some(IN1),
        side: None,
        facing: None,
        path: Vec::new(),
        pair: None,
        lane_order_agrees: None,
        joint: None,
        reason: (!path).then(|| "every way out is full or closed".to_owned()),
        full: Vec::new(),
        channels: Vec::new(),
    };
    let package = |units: Vec<ChannelUnit>| PackageChannels {
        component: "U".to_owned(),
        pitch_nm: 800_000,
        skipped: None,
        layers: Vec::new(),
        units,
        repairs: 0,
        surface_pairs: Vec::new(),
        joint_released: Vec::new(),
        joint_refused: None,
    };
    let names = |units: Vec<&ChannelUnit>| units.into_iter().map(ChannelUnit::name).collect::<Vec<_>>();
    let own = package(vec![unit("1", true), unit("2", true), unit("3", false)]);
    // One more path elsewhere does not make up for a lost one.
    let joint = package(vec![unit("1", true), unit("2", false), unit("3", true)]);
    assert_eq!(names(joint.dropped_from(&own)), ["U.2"]);
    let better = package(vec![unit("1", true), unit("2", true), unit("3", true)]);
    assert!(better.dropped_from(&own).is_empty());
    assert!(own.dropped_from(&own).is_empty());
}

#[test]
fn pairs_that_cross_between_the_grids_are_moved_to_another_of_their_layers() {
    let n = 8;
    // With every pair on the layer U, planned first, prefers, two of them cross.
    let pairs = [((46, 45), (26, 27)), ((29, 21), (44, 43)), ((13, 12), (12, 13))];
    let mut board = facing_grids(n, &pairs);
    for rule in &mut board.net_routing_rules {
        rule.allowed_layers = vec![CopperLayer::Front, IN1, CopperLayer::In2];
    }
    let (_, channels) = plan(&board);
    let faults = plan_faults(&channels.packages);
    assert!(
        faults.open.is_empty() && faults.tangled.is_empty(),
        "open {:?}, tangled {:?}",
        faults.open,
        faults.tangled
    );
    let mut layers = IndexSet::new();
    for (near, far) in &pairs {
        let (first, second) = (end(&channels, "U", near.0), end(&channels, "V", far.0));
        assert!(first.layer.is_some() && first.layer == second.layer, "{:?} {:?}", first.layer, second.layer);
        layers.insert(first.layer);
    }
    assert_eq!(layers.len(), 2);
}

#[test]
fn faults_name_the_pairs_that_cross_turn_away_or_cannot_be_joined() {
    let n = 10;
    let one = ((ball(n, 6, 2), ball(n, 7, 2)), (ball(n, 2, 2), ball(n, 3, 2)));
    let two = ((ball(n, 6, 6), ball(n, 7, 6)), (ball(n, 2, 6), ball(n, 3, 6)));
    let (_, channels) = plan(&facing_grids(n, &[one, two]));
    assert_eq!(plan_faults(&channels.packages).score(), 0);
    let units = |packages: &[PackageChannels]| {
        let at = packages.iter().position(|package| package.component == "V").expect("V's plan");
        let of =
            |pad: i64| packages[at].units.iter().position(|unit| unit.pads.iter().any(|p| p.pad == pad.to_string()));
        (at, of(one.1.0).expect("a unit"), of(two.1.0).expect("a unit"))
    };
    let (at, first, second) = units(&channels.packages);
    // The two exits exchanged at V.
    let mut crossed = channels.packages.clone();
    let center = |unit: &ChannelUnit| unit.pair.as_ref().expect("a path").center;
    let (a, b) = (center(&crossed[at].units[first]), center(&crossed[at].units[second]));
    crossed[at].units[first].pair.as_mut().expect("a path").center = b;
    crossed[at].units[second].pair.as_mut().expect("a path").center = a;
    let faults = plan_faults(&crossed);
    assert_eq!((faults.open.len(), faults.tangled.len(), faults.nets().len()), (0, 1, 2));
    // By another side than the one that faces U.
    let mut turned = channels.packages.clone();
    turned[at].units[first].side = Some("+y");
    let faults = plan_faults(&turned);
    assert_eq!((faults.open.len(), faults.tangled.len(), faults.nets().len()), (0, 1, 1));
    // Ends of the same lane order, and no path at one end: neither can be joined.
    let mut open = channels.packages.clone();
    let path = open[at].units[first].pair.as_mut().expect("a path");
    path.sign = -path.sign;
    open[at].units[second].pair = None;
    let faults = plan_faults(&open);
    assert_eq!((faults.open.len(), faults.tangled.len(), faults.score()), (2, 0, 8));
}

/// A plan's path is a detour when it is led round the field, not when it only sidesteps on its way out.
#[test]
fn a_path_led_round_the_field_counts_as_a_detour() {
    let mm = |x: i64, y: i64| Point::new(x * 1_000_000, y * 1_000_000);
    let path = |first: Vec<Point>| PairPath {
        layer: CopperLayer::parse("In2.Cu").expect("a layer"),
        second: first.clone(),
        center: *first.last().expect("an end"),
        first,
        heading: 0,
        sign: 1,
        coupled: false,
    };
    let round = path(vec![mm(85, 51), mm(80, 51), mm(80, 44), mm(92, 44)]);
    assert!(detours(&round, 1_000_000));
    let sidestep = path(vec![mm(85, 51), mm(85, 44), mm(92, 44)]);
    assert!(!detours(&sidestep, 1_000_000));
    let short = path(vec![mm(90, 50), mm(90, 51), mm(91, 51), mm(91, 50)]);
    assert!(!detours(&short, 1_000_000), "a few channels are no detour");
}
