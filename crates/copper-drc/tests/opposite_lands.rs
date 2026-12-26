//! Surface lands on the side opposite their part (`FootprintPad::opposite_side`): the back row of an edge connector.

use copper_drc::legality::footprint_holes_clear;
use copper_drc::{Policy, run_physical_drc};
use copper_lang::mechanical::stackup::StackupLayer;
use copper_pcb::board::{
    NetRoutingRule, PadReference, PhysicalBoard, PhysicalNet, Placement, RouteKind, Stackup, TrackSegment,
};
use copper_physical::board::BoardSide;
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

/// A at (5, 10) also has land 2 on the back, 3 mm below its land 1; net `GND` holds it.
fn straddling() -> PhysicalBoard {
    let mut board = board();
    let mut jack = pad_footprint();
    jack.name = "test/jack".to_owned();
    let back = FootprintPad {
        number: "2".to_owned(),
        position: Point::new(0, 3 * MM),
        opposite_side: true,
        has_solder_paste: false,
        ..jack.pads[0].clone()
    };
    jack.pads.push(back);
    board.placements[0].footprint = jack.name.clone();
    board.footprints.insert(jack.name.clone(), jack);
    board.nets.push(PhysicalNet { name: "GND".to_owned(), pads: vec![PadReference::new("A", "2")] });
    board.net_routing_rules.clear();
    board
}

fn crossing(layer: CopperLayer) -> TrackSegment {
    TrackSegment {
        net: "OTHER".to_owned(),
        start: Point::new(3 * MM, 13 * MM),
        end: Point::new(7 * MM, 13 * MM),
        width_nm: 200_000,
        layer,
    }
}

/// Clearance and short findings that name the back land.
fn land_findings(board: &PhysicalBoard) -> usize {
    let report = run_physical_drc(board, Policy::default()).unwrap();
    report
        .findings
        .iter()
        .filter(|f| format!("{f:?}").contains("A.2"))
        .filter(|f| format!("{f:?}").contains("OTHER"))
        .count()
}

#[test]
fn the_land_is_on_the_layer_opposite_the_part() {
    let board = straddling();
    let land = &board.footprints["test/jack"].pads[1];
    assert_eq!((land.land_layer(BoardSide::Front), land.land_layer(BoardSide::Back)), (B, F));
    assert!(!land.is_mounted_land());
}

#[test]
fn copper_of_another_net_conflicts_on_the_back_only() {
    let mut board = straddling();
    board.nets.push(PhysicalNet { name: "OTHER".to_owned(), pads: Vec::new() });
    board.tracks.push(crossing(F));
    assert_eq!(land_findings(&board), 0);
    board.tracks.pop();
    board.tracks.push(crossing(B));
    assert!(land_findings(&board) > 0);
}

#[test]
fn a_part_on_the_back_stays_off_the_land() {
    let board = straddling();
    let jack = board.placements[0].clone();
    let held = IndexMap::from([(jack.reference.clone(), jack)]);
    let mut other = board.placements[1].clone();
    other.side = BoardSide::Back;
    other.position = Point::new(5 * MM, 13 * MM);
    assert!(!footprint_holes_clear(&board, &other, &held).unwrap());
    other.position = Point::new(9 * MM, 13 * MM);
    assert!(footprint_holes_clear(&board, &other, &held).unwrap());
}

#[test]
fn the_kicad_board_has_the_land_and_its_mask_opening_on_the_back() {
    let manifest = copper_pcb::kicad_pcb::generate(&straddling()).unwrap();
    let text = &manifest.artifacts.iter().find(|a| a.name.ends_with(".kicad_pcb")).unwrap().content;
    assert_eq!(text.matches(r#"(layers "B.Cu" "B.Mask")"#).count(), 1);
}
