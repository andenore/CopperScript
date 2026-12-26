//! `verify_routed_impedance`: the impedance of a net's final copper against the declared stack-up, with the
//! reference copper of the native zone fill.

use copper_drc::emi::return_path::{PlaneFill, PlaneFills, ReturnPathInput};
use copper_drc::signal_integrity::{RoutedImpedance, verify_routed_impedance};
use copper_json::Value;
use copper_lang::mechanical::stackup::StackupLayer;
use copper_pcb::board::{
    NetRoutingRule, PadReference, PhysicalBoard, PhysicalNet, Placement, RouteKind, Stackup, TrackSegment,
};
use copper_physical::footprint::{FootprintPad, PadKind, PadShape, PhysicalFootprint, Size};
use copper_physical::{BoardOutline, CopperLayer, Point};
use copper_units::Decimal;
use indexmap::IndexMap;

const MM: i64 = 1_000_000;
const Y: i64 = 10 * MM;
const F: CopperLayer = CopperLayer::Front;
const IN1: CopperLayer = CopperLayer::In1;
const IN2: CopperLayer = CopperLayer::In2;
const B: CopperLayer = CopperLayer::Back;

fn copper(layer: CopperLayer, thickness_nm: i64) -> StackupLayer {
    StackupLayer {
        id: layer.value().to_owned(),
        copper_layer: Some(layer),
        thickness_nm,
        material: None,
        relative_permittivity: None,
        loss_tangent: None,
        dielectric_type: None,
    }
}

fn dielectric(id: &str, thickness_nm: i64, er: &str) -> StackupLayer {
    StackupLayer {
        id: id.to_owned(),
        copper_layer: None,
        thickness_nm,
        material: Some("FR4".to_owned()),
        relative_permittivity: Some(Decimal::parse(er).unwrap()),
        loss_tangent: None,
        dielectric_type: None,
    }
}

/// JLC04161H as the Lightgun board declares it: 0.2104 mm / Er 4.4 outer prepregs, 1.065 mm / Er 4.6 core.
fn jlc04161h() -> Stackup {
    Stackup {
        copper_layers: vec![F, IN1, IN2, B],
        thickness_nm: 1_586_200,
        physical_layers: vec![
            copper(F, 35_000),
            dielectric("PP_TOP", 210_400, "4.4"),
            copper(IN1, 15_200),
            dielectric("CORE", 1_065_000, "4.6"),
            copper(IN2, 15_200),
            dielectric("PP_BOTTOM", 210_400, "4.4"),
            copper(B, 35_000),
        ],
        via_technologies: Vec::new(),
    }
}

fn pad_footprint() -> PhysicalFootprint {
    let pad = FootprintPad {
        number: "1".to_owned(),
        position: Point::new(0, 0),
        size: Size { width_nm: 500_000, height_nm: 500_000 },
        kind: PadKind::Smd,
        shape: PadShape::Roundrect,
        rotation_degrees: Decimal::zero(),
        drill: None,
        roundrect_ratio_ppm: 0,
        has_solder_mask: true,
        has_solder_paste: true,
        zone_connection: None,
        heatsink: false,
        remove_unused_layers: false,
        connector_contact: false,
        opposite_side: false,
    };
    PhysicalFootprint {
        name: "test/pad".to_owned(),
        pads: vec![pad],
        body_size: Size { width_nm: MM, height_nm: MM },
        source_library_id: None,
        graphics: Vec::new(),
        keepouts: Vec::new(),
        metadata: IndexMap::new(),
        courtyard: Vec::new(),
        height_nm: None,
        clearance_nm: None,
        exclude_from_bom: false,
        exclude_from_pos_files: false,
        internal_pad_groups: Vec::new(),
    }
}

fn rule() -> NetRoutingRule {
    NetRoutingRule {
        net: "RF".to_owned(),
        kind: RouteKind::Critical,
        priority: 0,
        width_nm: Some(350_000),
        clearance_nm: None,
        allowed_layers: vec![F],
        max_vias: None,
        max_length_nm: None,
        differential_partner: None,
        pair_gap_nm: None,
        max_skew_nm: None,
        topology: "point_to_point".to_owned(),
        target_impedance_ohms: Some(50),
        maximum_uncoupled_length_nm: None,
        maximum_stub_length_nm: None,
        tuning_amplitude_limit_nm: None,
        require_return_vias: false,
        reserve_corridor: false,
        return_via_net: Some("GND".to_owned()),
        maximum_return_via_distance_nm: None,
        impedance_evidence_digest: None,
        return_via_policy: copper_pcb::board::ReturnViaPolicy::Always,
        shared_reference_layer: None,
        target_single_ended_ohms: None,
        impedance_tolerance_percent: None,
        layer_group: None,
        breakout_length_nm: None,
        breakout_width_nm: None,
        breakout_gap_nm: None,
        breakout_clearance_nm: None,
        tuning_style: copper_pcb::board::TuningStyle::Bumps,
        tuning_spacing_nm: None,
        tuning_group: None,
        corner_style: copper_pcb::board::CornerStyle::Octilinear,
        corner_radius_nm: None,
        via_fence_pitch_nm: None,
        via_fence_gap_nm: None,
    }
}

fn track(layer: CopperLayer, from: i64, to: i64, width_nm: i64) -> TrackSegment {
    TrackSegment { net: "RF".to_owned(), start: Point::new(from, Y), end: Point::new(to, Y), width_nm, layer }
}

/// Net `RF` between pads at x = 5 mm and x = 25 mm along y = 10 mm, one 0.35 mm F.Cu track joining them.
fn board() -> PhysicalBoard {
    let zero = Decimal::zero();
    let at = |reference: &str, x: i64| Placement::new(reference, "test/pad", Point::new(x, Y), &zero).unwrap();
    let footprint = pad_footprint();
    PhysicalBoard {
        name: "Rf".to_owned(),
        outline: BoardOutline::rectangle(30 * MM, 20 * MM, None).unwrap(),
        footprints: IndexMap::from([(footprint.name.clone(), footprint)]),
        placements: vec![at("A", 5 * MM), at("B", 25 * MM)],
        nets: vec![PhysicalNet {
            name: "RF".to_owned(),
            pads: vec![PadReference::new("A", "1"), PadReference::new("B", "1")],
        }],
        stackup: jlc04161h(),
        rules: copper_physical::DesignRules::default(),
        tracks: vec![track(F, 5 * MM, 25 * MM, 350_000)],
        vias: Vec::new(),
        arcs: Vec::new(),
        metadata: IndexMap::new(),
        regions: Vec::new(),
        keepouts: Vec::new(),
        placement_rules: Vec::new(),
        relative_rules: Vec::new(),
        placement_groups: Vec::new(),
        power_domains: Vec::new(),
        net_routing_rules: vec![rule()],
        zones: Vec::new(),
        polygons: Vec::new(),
        copper_keepouts: Vec::new(),
        rigid_clusters: Vec::new(),
        hard_macros: Vec::new(),
        materialized_macros: Vec::new(),
        via_in_pad_rules: Vec::new(),
        mechanical_holes: Vec::new(),
        mechanical_slots: Vec::new(),
        datums: Vec::new(),
        boundary_edges: Vec::new(),
        attachments: Vec::new(),
        component_heights: Vec::new(),
        body_overhangs: Vec::new(),
        assembly_envelopes: Vec::new(),
        assembly_access: Vec::new(),
        match_groups: Vec::new(),
        component_hole_clearances: Vec::new(),
        component_pad_clearances: Vec::new(),
        decoupling_links: Vec::new(),
        silkscreen: Vec::new(),
        power_feeds: Vec::new(),
        mechanical_references: Vec::new(),
    }
}

fn rectangle(x0: i64, y0: i64, x1: i64, y1: i64) -> Vec<Point> {
    vec![Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)]
}

/// A solid fill of `net` over the whole 30 x 20 mm board on `layer`.
fn plane(net: &str, layer: CopperLayer) -> PlaneFill {
    PlaneFill::polygon(net, layer, &rectangle(0, 0, 30 * MM, 20 * MM), &[])
}

fn fills(items: Vec<PlaneFill>) -> PlaneFills {
    PlaneFills { fills: items }
}

fn verify(board: &PhysicalBoard, fills: &PlaneFills) -> RoutedImpedance {
    verify_routed_impedance(board, "RF", &ReturnPathInput::Fills(fills)).unwrap()
}

fn measurement<'a>(result: &'a RoutedImpedance, property: &str) -> Vec<&'a Value> {
    result.measurements.iter().filter(|m| m.get("property").and_then(Value::as_str) == Some(property)).collect()
}

fn number(value: &Value, key: &str) -> f64 {
    match value.get(key) {
        Some(Value::Str(text)) => text.parse().unwrap(),
        Some(Value::Int(number)) => number.to_string().parse().unwrap(),
        Some(Value::Float(number)) => *number,
        other => panic!("{key}: {other:?}"),
    }
}

#[test]
fn a_line_over_a_filled_plane_at_its_width_passes_with_its_measurements() {
    let result = verify(&board(), &fills(vec![plane("GND", IN1)]));
    assert_eq!(result.status, "pass", "{}", result.detail);
    // Hammerstad at 0.35 mm over 0.2104 mm, Er 4.4, 35 um copper: about 49.7 ohm, within 50 ohm +-10 %.
    let estimates = measurement(&result, "impedance");
    assert_eq!(estimates.len(), 1);
    let estimate = estimates[0];
    assert!((number(estimate, "estimate_ohms") - 49.7).abs() < 0.1, "{estimate:?}");
    assert_eq!(estimate.get("layer").and_then(Value::as_str), Some("F.Cu"));
    assert_eq!(estimate.get("structure").and_then(Value::as_str), Some("microstrip"));
    assert_eq!(number(estimate, "length_nm"), 20.0 * MM as f64);
    assert_eq!(estimate.get("tolerance_percent").and_then(Value::as_str), Some("10"));
    assert_eq!(estimate.get("tolerance_source").and_then(Value::as_str), Some("default"));
    let reference = measurement(&result, "impedance_reference")[0];
    assert_eq!(reference.get("reference_layers"), Some(&Value::Array(vec![Value::from("In1.Cu")])));
    assert_eq!(number(reference, "window_uncovered_length_nm"), 0.0);
    // The pass says what it is.
    assert!(result.detail.contains("49.7 ohm within 50 ohm"), "{}", result.detail);
    assert!(result.detail.contains("screening estimate, not sign-off or RF qualification"), "{}", result.detail);
}

#[test]
fn a_narrower_track_fails_with_its_estimate() {
    let mut board = board();
    board.tracks[0].width_nm = 200_000;
    let result = verify(&board, &fills(vec![plane("GND", IN1)]));
    assert_eq!(result.status, "fail", "{}", result.detail);
    let estimate = measurement(&result, "impedance")[0];
    let ohms = number(estimate, "estimate_ohms");
    assert!(ohms > 55.0, "{ohms}");
    assert_eq!(estimate.get("passed"), Some(&Value::Bool(false)));
    assert!(result.detail.contains("20 mm of RF at 0.2 mm width on F.Cu screens at"), "{}", result.detail);
}

#[test]
fn a_declared_tolerance_is_the_limit() {
    // 49.7 ohm is outside 50 ohm +-0.5 %.
    let mut board = board();
    board.net_routing_rules[0].impedance_tolerance_percent = Some(Decimal::parse("0.5").unwrap());
    let result = verify(&board, &fills(vec![plane("GND", IN1)]));
    assert_eq!(result.status, "fail", "{}", result.detail);
    let estimate = measurement(&result, "impedance")[0];
    assert_eq!(estimate.get("tolerance_source").and_then(Value::as_str), Some("declared"));
}

#[test]
fn the_same_width_on_an_inner_layer_is_a_stripline_and_fails() {
    // Routed on In2.Cu (between In1.Cu over the core and B.Cu over the prepreg) the 0.35 mm track is an offset
    // stripline far below 50 ohm.
    let mut board = board();
    board.tracks[0].layer = IN2;
    let result = verify(&board, &fills(vec![plane("GND", IN1), plane("GND", B)]));
    assert_eq!(result.status, "fail", "{}", result.detail);
    let estimate = measurement(&result, "impedance")[0];
    assert_eq!(estimate.get("structure").and_then(Value::as_str), Some("offset_stripline"));
    assert!(number(estimate, "estimate_ohms") < 45.0);
    let reference = measurement(&result, "impedance_reference")[0];
    assert_eq!(
        reference.get("reference_layers"),
        Some(&Value::Array(vec![Value::from("In1.Cu"), Value::from("B.Cu")]))
    );
}

#[test]
fn without_a_declared_stackup_it_is_blocked() {
    let mut board = board();
    board.stackup = Stackup::new(vec![F, IN1, IN2, B]);
    let result = verify(&board, &fills(vec![plane("GND", IN1)]));
    assert_eq!(result.status, "blocked");
    assert!(result.detail.contains("no declared stack-up"), "{}", result.detail);
}

#[test]
fn without_the_fill_of_the_final_board_it_is_blocked_even_at_the_right_width() {
    for input in [ReturnPathInput::NotRequested, ReturnPathInput::Unavailable("export failed".to_owned())] {
        let result = verify_routed_impedance(&board(), "RF", &input).unwrap();
        assert_eq!(result.status, "blocked", "{}", result.detail);
        assert!(
            result.detail.contains("reference copper under the routed copper is not verified"),
            "{}",
            result.detail
        );
    }
}

#[test]
fn reference_copper_missing_under_part_of_the_line_blocks_it() {
    // The In1.Cu plane stops at x = 15 mm: half the line has nothing beneath it. A plane of another net does not count
    // for a rule whose return net is GND.
    let half = PlaneFill::polygon("GND", IN1, &rectangle(0, 0, 15 * MM, 20 * MM), &[]);
    let result = verify(&board(), &fills(vec![half, plane("VDD", IN2)]));
    assert_eq!(result.status, "blocked", "{}", result.detail);
    let reference = measurement(&result, "impedance_reference")[0];
    let uncovered = number(reference, "conductor_uncovered_length_nm");
    assert!((uncovered - 10.0 * MM as f64).abs() < 1_000.0, "{uncovered}");
    assert!(result.detail.contains("with no reference copper under the conductor"), "{}", result.detail);
    // With no reference copper on the layer at all it is blocked too, never a pass.
    let result = verify(&board(), &fills(vec![plane("GND", IN2)]));
    assert_eq!(result.status, "blocked", "{}", result.detail);
}

#[test]
fn a_void_in_the_plane_near_the_line_blocks_it_and_says_where() {
    // A 0.4 mm square void 0.4 mm beside the conductor edge (inside 3 H = 0.63 mm of it).
    let edge = Y + 175_000;
    let void = rectangle(14 * MM, edge + 400_000, 14 * MM + 400_000, edge + 800_000);
    let plane = PlaneFill::polygon("GND", IN1, &rectangle(0, 0, 30 * MM, 20 * MM), &[void]);
    let result = verify(&board(), &fills(vec![plane]));
    assert_eq!(result.status, "blocked", "{}", result.detail);
    let reference = measurement(&result, "impedance_reference")[0];
    assert!((number(reference, "window_uncovered_length_nm") - 400_000.0).abs() < 1_000.0);
    assert!((number(reference, "nearest_window_gap_nm") - 400_000.0).abs() < 1_000.0);
    assert_eq!(number(reference, "conductor_uncovered_length_nm"), 0.0);
    assert!(result.detail.contains("does not reach 3 H (0.6312 mm) each side"), "{}", result.detail);
    // The same void 1 mm from the edge is outside the window.
    let void = rectangle(14 * MM, edge + MM, 14 * MM + 400_000, edge + 1_400_000);
    let plane = PlaneFill::polygon("GND", IN1, &rectangle(0, 0, 30 * MM, 20 * MM), &[void]);
    assert_eq!(verify(&board(), &fills(vec![plane])).status, "pass");
}

#[test]
fn coplanar_zone_copper_beside_the_line_blocks_it() {
    // A GND pour on F.Cu with a 0.3 mm gap to the conductor: grounded coplanar, which the closed form does not model.
    let edge = Y + 175_000;
    let pour = PlaneFill::polygon("GND", F, &rectangle(0, edge + 300_000, 30 * MM, 20 * MM), &[]);
    let result = verify(&board(), &fills(vec![plane("GND", IN1), pour]));
    assert_eq!(result.status, "blocked", "{}", result.detail);
    let reference = measurement(&result, "impedance_reference")[0];
    assert!((number(reference, "nearest_coplanar_gap_nm") - 300_000.0).abs() < 1_000.0);
    assert!(result.detail.contains("coplanar zone copper (GND)"), "{}", result.detail);
    // The pour 1 mm away is outside the window and the line passes.
    let pour = PlaneFill::polygon("GND", F, &rectangle(0, edge + MM, 30 * MM, 20 * MM), &[]);
    assert_eq!(verify(&board(), &fills(vec![plane("GND", IN1), pour])).status, "pass");
}

#[test]
fn a_breakout_neck_is_exempt_and_line_width_copper_beside_the_pad_is_not() {
    // A 0.18 mm neck leaves pad A for 0.8 mm, then the 0.35 mm line.
    let mut board = board();
    board.tracks = vec![track(F, 5 * MM, 5 * MM + 800_000, 180_000), track(F, 5 * MM + 800_000, 25 * MM, 350_000)];
    let fills = fills(vec![plane("GND", IN1)]);
    // Without a declared breakout the neck is a line too, and fails.
    let result = verify(&board, &fills);
    assert_eq!(result.status, "fail", "{}", result.detail);
    assert!(result.detail.contains("0.8 mm of RF at 0.18 mm width"), "{}", result.detail);
    // Declared, the neck within 1 mm of the pad is exempt.
    board.net_routing_rules[0].breakout_length_nm = Some(MM);
    board.net_routing_rules[0].breakout_width_nm = Some(180_000);
    let result = verify(&board, &fills);
    assert_eq!(result.status, "pass", "{}", result.detail);
    let exempt = measurement(&result, "impedance_exempt")[0];
    assert_eq!(number(exempt, "breakout_neck_length_nm"), 800_000.0);
    assert_eq!(number(exempt, "checked_length_nm"), 19_200_000.0);
    assert!(result.detail.contains("exempt: 0.8 mm breakout neck copper"), "{}", result.detail);
    // A neck that runs past the breakout length is not exempt.
    board.tracks = vec![track(F, 5 * MM, 7 * MM, 180_000), track(F, 7 * MM, 25 * MM, 350_000)];
    assert_eq!(verify(&board, &fills).status, "fail");
    // Line-width copper inside the breakout region is screened: a 0.6 mm short piece at the pad fails.
    board.tracks = vec![track(F, 5 * MM, 5 * MM + 500_000, 600_000), track(F, 5 * MM + 500_000, 25 * MM, 350_000)];
    let result = verify(&board, &fills);
    assert_eq!(result.status, "fail", "{}", result.detail);
}

#[test]
fn a_differential_target_stays_blocked() {
    let mut board = board();
    let rule = &mut board.net_routing_rules[0];
    rule.kind = RouteKind::Differential;
    rule.differential_partner = Some("RF_N".to_owned());
    rule.pair_gap_nm = Some(200_000);
    rule.target_impedance_ohms = Some(100);
    let result = verify(&board, &fills(vec![plane("GND", IN1)]));
    assert_eq!(result.status, "blocked");
    assert!(result.detail.contains("differential impedance target"), "{}", result.detail);
}

#[test]
fn a_dielectric_not_bounded_by_copper_is_not_a_plane_spacing() {
    // Two dielectric layers between F.Cu and In1.Cu: the closed form takes only the adjacent one as the height.
    let mut board = board();
    board.stackup.physical_layers.insert(2, dielectric("PP_TOP_2", 100_000, "4.4"));
    let result = verify(&board, &fills(vec![plane("GND", IN1)]));
    assert_eq!(result.status, "blocked", "{}", result.detail);
    assert!(result.detail.contains("is not bounded by a copper layer"), "{}", result.detail);
}
