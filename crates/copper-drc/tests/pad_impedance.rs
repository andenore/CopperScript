//! `pad_discontinuities`: lands far wider than their controlled line, over the plane that is really under them.

use copper_drc::signal_integrity::{pad_discontinuities, si_check};
use copper_lang::mechanical::stackup::StackupLayer;
use copper_pcb::board::{
    CopperZone, NetRoutingRule, PadReference, PhysicalBoard, PhysicalNet, Placement, RouteKind, Stackup, TrackSegment,
};
use copper_physical::board::CopperKeepout;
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
fn ground(layer: CopperLayer) -> CopperZone {
    CopperZone {
        id: layer.value().to_owned(),
        net: "GND".to_owned(),
        layers: vec![layer],
        outer: rectangle(0, 0, 30 * MM, 20 * MM),
        holes: Vec::new(),
        priority: 0,
        clearance_nm: None,
        minimum_width_nm: 200_000,
        pad_connection: copper_pcb::board::ZoneConnection::Solid,
        thermal_gap_nm: 300_000,
        thermal_spoke_width_nm: 300_000,
        island_policy: copper_pcb::board::IslandPolicy::RemoveAll,
        minimum_island_area_nm2: None,
        reserve_routing: false,
        allow_same_net_hard_macro_overlap: false,
        stitch_pitch_nm: None,
    }
}

/// The board with a 1.5 x 4.25 mm land at A, a line-sized land at B and ground on In1 and In2.
fn launch() -> PhysicalBoard {
    let mut board = board();
    let mut wide = pad_footprint();
    wide.name = "test/land".to_owned();
    wide.pads[0].size = Size { width_nm: 1_500_000, height_nm: 4_250_000 };
    let mut small = pad_footprint();
    small.pads[0].size = Size { width_nm: 350_000, height_nm: 350_000 };
    board.placements[0].footprint = wide.name.clone();
    board.footprints = IndexMap::from([(wide.name.clone(), wide), (small.name.clone(), small)]);
    board.zones = vec![ground(IN1), ground(IN2)];
    board
}

fn cutout(block_zones: bool) -> CopperKeepout {
    CopperKeepout {
        id: "launch".to_owned(),
        layers: vec![IN1],
        vertices: rectangle(4 * MM, 7 * MM, 6 * MM, 13 * MM),
        block_tracks: true,
        block_vias: true,
        block_pads: false,
        block_zones,
        block_footprints: false,
    }
}

#[test]
fn a_wide_land_over_a_near_plane_is_a_warning_and_a_line_sized_one_is_not() {
    let board = launch();
    let found = pad_discontinuities(&board);
    assert_eq!(found.len(), 1);
    let land = &found[0];
    assert_eq!((land.pads.as_slice(), land.reference, land.height_nm), (&["A.1".to_owned()][..], IN1, 210_400));
    // Plate capacitance of 1.5 x 4.25 mm over 0.21 mm at er 4.4 is 1.18 pF; fringing adds, the line's own share goes.
    assert!((1.0e-12..1.4e-12).contains(&land.excess_farads), "{}", land.excess_farads);
    assert!((17.0..21.0).contains(&land.pad_ohms), "{}", land.pad_ohms);
    assert!(land.warns());
    let report = si_check(&board).unwrap();
    assert!(report.lines.iter().any(|line| line.starts_with("WARNING SI-PAD-IMPEDANCE: PAD RF A.1")));
}

#[test]
fn clearing_the_plane_moves_the_reference_deeper() {
    let mut board = launch();
    board.copper_keepouts = vec![cutout(true)];
    // Over In2, 1.29 mm down, the land is above 50 ohm: nothing left to report.
    assert!(pad_discontinuities(&board).is_empty());
    board.copper_keepouts = vec![cutout(false)];
    assert_eq!(pad_discontinuities(&board)[0].reference, IN1, "a keepout that lets zones through clears nothing");
}

#[test]
fn nets_without_an_impedance_target_are_left_alone() {
    let mut board = launch();
    board.net_routing_rules[0].target_impedance_ohms = None;
    assert!(pad_discontinuities(&board).is_empty());
}
