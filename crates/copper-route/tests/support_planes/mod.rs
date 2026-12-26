//! Small synthetic boards for the plane, stitching, fanout, via and tuning
//! behaviour tests ported from the former Python suite (`tests/test_*.py`
//! at d39067a). Each builder mirrors the Python dataclass defaults.

#![allow(dead_code)]

pub mod breakout;
pub mod decoupling;
pub mod fanout;
pub mod groups;
pub mod lanes;
pub mod pairs;
pub mod paths;

use std::collections::BTreeSet;

use copper_pcb::board::{CopperZone, IslandPolicy, PadReference, PhysicalBoard, PhysicalNet, Placement, Stackup};
use copper_pcb::board::{TrackSegment, Via, ZoneConnection};
use copper_physical::footprint::{FootprintPad, PadKind, PadShape, PhysicalFootprint, Size};
use copper_physical::{BoardOutline, CopperKeepout, CopperLayer, DesignRules, Point};
use copper_units::Decimal;
use indexmap::IndexMap;

pub const MM: i64 = 1_000_000;

/// `nm_from_mm` of a decimal millimetre value, rounded to the nanometre.
pub fn nm(mm: f64) -> i64 {
    (mm * MM as f64).round() as i64
}

/// `Point.mm(x, y)`.
pub fn mm(x: f64, y: f64) -> Point {
    Point::new(nm(x), nm(y))
}

/// `Size.mm(width, height)`.
pub fn size(width: f64, height: f64) -> Size {
    Size { width_nm: nm(width), height_nm: nm(height) }
}

/// `FootprintPad(number, position, size)`: an SMD roundrect pad.
pub fn pad(number: &str, at: Point, dimensions: Size) -> FootprintPad {
    FootprintPad {
        number: number.to_owned(),
        position: at,
        size: dimensions,
        kind: PadKind::Smd,
        shape: PadShape::Roundrect,
        rotation_degrees: Decimal::from_i64(0),
        drill: None,
        roundrect_ratio_ppm: 250_000,
        has_solder_mask: true,
        has_solder_paste: true,
        zone_connection: None,
        heatsink: false,
        remove_unused_layers: false,
        connector_contact: false,
        opposite_side: false,
    }
}

/// `PhysicalFootprint(name, pads, body_size)`.
pub fn footprint(name: &str, pads: Vec<FootprintPad>, body: Size) -> PhysicalFootprint {
    PhysicalFootprint {
        name: name.to_owned(),
        pads,
        body_size: body,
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

/// `Placement(reference, footprint, position)` at rotation 0 on the front.
pub fn place(reference: &str, footprint: &str, at: Point) -> Placement {
    Placement::new(reference, footprint, at, &Decimal::from_i64(0)).expect("placement")
}

/// `Placement(...)` with a rotation in whole degrees.
pub fn place_rotated(reference: &str, footprint: &str, at: Point, degrees: i64) -> Placement {
    Placement::new(reference, footprint, at, &Decimal::from_i64(degrees)).expect("placement")
}

pub fn pad_ref(component: &str, pad: &str) -> PadReference {
    PadReference::new(component, pad)
}

pub fn pads(items: &[(&str, &str)]) -> BTreeSet<PadReference> {
    items.iter().map(|(component, pad)| pad_ref(component, pad)).collect()
}

/// `PhysicalNet(name, pads)`.
pub fn net(name: &str, members: &[(&str, &str)]) -> PhysicalNet {
    PhysicalNet { name: name.to_owned(), pads: members.iter().map(|(c, p)| pad_ref(c, p)).collect() }
}

/// The axis-aligned ring from `(x0, y0)` to `(x1, y1)` in millimetres.
pub fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    vec![mm(x0, y0), mm(x1, y0), mm(x1, y1), mm(x0, y1)]
}

/// `CopperZone(id, net, layers, outline)` with the Python defaults.
pub fn zone(id: &str, net: &str, layers: &[CopperLayer], outer: Vec<Point>) -> CopperZone {
    CopperZone {
        id: id.to_owned(),
        net: net.to_owned(),
        layers: layers.to_vec(),
        outer,
        holes: Vec::new(),
        priority: 0,
        clearance_nm: None,
        minimum_width_nm: 250_000,
        pad_connection: ZoneConnection::Thermal,
        thermal_gap_nm: 300_000,
        thermal_spoke_width_nm: 300_000,
        island_policy: IslandPolicy::RemoveBelowArea,
        minimum_island_area_nm2: Some(10_000_000_000_000),
        reserve_routing: false,
        allow_same_net_hard_macro_overlap: false,
        stitch_pitch_nm: None,
    }
}

/// `CopperKeepout(id, layers, outline)`: blocks everything by default.
pub fn keepout(id: &str, layers: &[CopperLayer], vertices: Vec<Point>) -> CopperKeepout {
    CopperKeepout {
        id: id.to_owned(),
        layers: layers.to_vec(),
        vertices,
        block_tracks: true,
        block_vias: true,
        block_pads: false,
        block_zones: true,
        block_footprints: false,
    }
}

/// A through via (`Via(net, position, size, drill, F.Cu, B.Cu)`).
pub fn via(net: &str, at: Point, size_nm: i64, drill_nm: i64) -> Via {
    Via {
        net: net.to_owned(),
        position: at,
        size_nm,
        drill_nm,
        from_layer: CopperLayer::Front,
        to_layer: CopperLayer::Back,
        technology: None,
        finish: "standard".to_owned(),
    }
}

pub fn track(net: &str, start: Point, end: Point, width_nm: i64, layer: CopperLayer) -> TrackSegment {
    TrackSegment { net: net.to_owned(), start, end, width_nm, layer }
}

pub fn four_layers() -> Stackup {
    Stackup::new(vec![CopperLayer::Front, CopperLayer::In1, CopperLayer::In2, CopperLayer::Back])
}

/// An empty `PhysicalBoard(name, BoardOutline.rectangle(width, height))`
/// with a two-layer stackup and default rules.
pub fn board(name: &str, width_mm: f64, height_mm: f64) -> PhysicalBoard {
    PhysicalBoard {
        name: name.to_owned(),
        outline: BoardOutline::rectangle(nm(width_mm), nm(height_mm), None).expect("outline"),
        footprints: IndexMap::new(),
        placements: Vec::new(),
        nets: Vec::new(),
        stackup: Stackup::new(vec![CopperLayer::Front, CopperLayer::Back]),
        rules: DesignRules::default(),
        tracks: Vec::new(),
        vias: Vec::new(),
        arcs: Vec::new(),
        metadata: IndexMap::new(),
        regions: Vec::new(),
        keepouts: Vec::new(),
        placement_rules: Vec::new(),
        relative_rules: Vec::new(),
        placement_groups: Vec::new(),
        power_domains: Vec::new(),
        net_routing_rules: Vec::new(),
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

/// Adds (or replaces) a footprint definition.
pub fn add_footprint(board: &mut PhysicalBoard, definition: PhysicalFootprint) {
    board.footprints.insert(definition.name.clone(), definition);
}

/// The finding codes of `run_physical_drc(board)`.
pub fn drc_codes(board: &PhysicalBoard) -> BTreeSet<String> {
    copper_drc::run_physical_drc(board, copper_drc::Policy::default())
        .expect("drc")
        .findings
        .into_iter()
        .map(|finding| finding.code)
        .collect()
}

/// Asserts none of `codes` is reported by DRC.
pub fn assert_drc_clear(board: &PhysicalBoard, codes: &[&str]) {
    let found = drc_codes(board);
    let hit: Vec<&&str> = codes.iter().filter(|code| found.contains(**code)).collect();
    assert!(hit.is_empty(), "unexpected DRC findings {hit:?} (all: {found:?})");
}

/// `point in (track.start, track.end)` for some track.
pub fn touches(tracks: &[TrackSegment], point: Point) -> bool {
    tracks.iter().any(|track| track.start == point || track.end == point)
}

pub fn is_diagonal(track: &TrackSegment) -> bool {
    let dx = (track.end.x_nm - track.start.x_nm).abs();
    let dy = (track.end.y_nm - track.start.y_nm).abs();
    dx == dy && dx != 0
}

pub fn is_octilinear(track: &TrackSegment) -> bool {
    track.start.x_nm == track.end.x_nm || track.start.y_nm == track.end.y_nm || is_diagonal(track)
}

/// `NetRoutingRule(net)` with the Python defaults.
pub fn rule(net: &str) -> copper_pcb::board::NetRoutingRule {
    use copper_pcb::board::{ReturnViaPolicy, RouteKind, TuningStyle};
    copper_pcb::board::NetRoutingRule {
        net: net.to_owned(),
        kind: RouteKind::General,
        priority: 0,
        width_nm: None,
        clearance_nm: None,
        allowed_layers: Vec::new(),
        max_vias: None,
        max_length_nm: None,
        differential_partner: None,
        pair_gap_nm: None,
        max_skew_nm: None,
        topology: "point_to_point".to_owned(),
        target_impedance_ohms: None,
        maximum_uncoupled_length_nm: None,
        maximum_stub_length_nm: None,
        tuning_amplitude_limit_nm: None,
        require_return_vias: false,
        reserve_corridor: false,
        return_via_net: None,
        maximum_return_via_distance_nm: None,
        impedance_evidence_digest: None,
        return_via_policy: ReturnViaPolicy::Always,
        shared_reference_layer: None,
        target_single_ended_ohms: None,
        impedance_tolerance_percent: None,
        layer_group: None,
        breakout_length_nm: None,
        breakout_width_nm: None,
        breakout_gap_nm: None,
        breakout_clearance_nm: None,
        tuning_style: TuningStyle::Bumps,
        tuning_spacing_nm: None,
        tuning_group: None,
        corner_style: copper_pcb::board::CornerStyle::Octilinear,
        corner_radius_nm: None,
        via_fence_pitch_nm: None,
        via_fence_gap_nm: None,
    }
}

/// `document[key]` of a JSON object.
pub fn field<'a>(document: &'a copper_json::Value, key: &str) -> &'a copper_json::Value {
    document.as_object().and_then(|object| object.get(key)).unwrap_or_else(|| panic!("missing {key}"))
}

/// An integer JSON value, `None` for `null`.
pub fn int(value: &copper_json::Value) -> Option<i64> {
    match value {
        copper_json::Value::Int(number) => Some(i64::try_from(number).expect("i64")),
        copper_json::Value::Null => None,
        other => panic!("integer expected, got {other:?}"),
    }
}

pub fn text(value: &copper_json::Value) -> &str {
    value.as_str().expect("string")
}

/// Hard DRC errors besides the expected partial-routing state (`_hard`).
pub fn hard_findings(board: &PhysicalBoard) -> BTreeSet<String> {
    copper_drc::run_physical_drc(board, copper_drc::Policy::default())
        .expect("drc")
        .findings
        .into_iter()
        .filter(|finding| {
            finding.severity == copper_drc::Severity::Error
                && finding.code != "DRC-ROUTE-INCOMPLETE"
                && finding.code != "DRC-OPEN-NET"
        })
        .map(|finding| finding.code)
        .collect()
}

/// `route_global(board)` with the default options.
pub fn global(board: &PhysicalBoard) -> copper_route::GlobalRoutingResult {
    copper_route::route_global(board, &copper_route::GlobalRouterOptions::default(), None, None, None).expect("global")
}

/// The summed length of `net`'s tracks (`_track_length`).
pub fn net_length(tracks: &[TrackSegment], net: &str) -> i64 {
    let mine: Vec<&TrackSegment> = tracks.iter().filter(|track| track.net == net).collect();
    copper_route::critical::track_length(&mine)
}

/// A stand-in `kicad-cli` (KiCad 10.0.6) whose `pcb drc` writes `report`
/// to its `--output` and exits with `status`, as the Python tests' fake
/// runner did. Created under `directory`, which must be private to the test.
#[cfg(unix)]
pub fn fake_kicad_cli(directory: &std::path::Path, report: &str, status: i32) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(directory).expect("fake kicad directory");
    let report_path = directory.join("report.json");
    std::fs::write(&report_path, report).expect("fake report");
    let script = directory.join("kicad-cli");
    let body = format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 10.0.6; exit 0; fi\n\
         if [ \"$1\" = pcb ] && [ \"$2\" = drc ]; then\n\
         while [ $# -gt 0 ]; do if [ \"$1\" = --output ]; then cp '{}' \"$2\"; fi; shift; done\n\
         [ {status} -ne 0 ] && echo failed >&2\nexit {status}\nfi\necho unexpected \"$@\" >&2\nexit 9\n",
        report_path.display()
    );
    std::fs::write(&script, body).expect("fake kicad-cli");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("executable");
    script
}

/// A fresh, empty directory for one test under Cargo's test scratch area.
pub fn scratch(name: &str) -> std::path::PathBuf {
    // Unit tests (which include this module by path) have no CARGO_TARGET_TMPDIR.
    let root = option_env!("CARGO_TARGET_TMPDIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    let directory = root.join("support_planes").join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("scratch directory");
    directory
}

/// `compile_source(source)` (written to `name` in a fresh scratch directory).
/// Each invocation has its own namespace, including across test processes.
pub fn load_source(
    name: &str,
    source: &str,
) -> Result<copper_lang::compiler::Design, copper_lang::compiler::LoadError> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_SOURCE: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_SOURCE.fetch_add(1, Ordering::Relaxed);
    let directory = scratch(&format!("source-{}-{sequence}", std::process::id()));
    let path = directory.join(name);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("source directory");
    std::fs::write(&path, source).expect("source");
    copper_lang::compiler::load_design(&path, false, false)
}

/// `prototype_physicalize(compile_source(source), PrototypePhysicalOptions(...))`
/// on the default 100 x 80 mm prototype board with proxy footprints.
pub fn physicalize_source(name: &str, source: &str, layers: i64, profile: &str) -> Result<PhysicalBoard, String> {
    use copper_pcb::physicalize::{Footprints, PhysicalOptions, physicalize};
    let design = load_source(name, source).map_err(|error| error.to_string())?;
    let options = PhysicalOptions::new(100.0, 80.0, layers, profile).map_err(|error| error.to_string())?;
    physicalize(&design, Footprints::Proxy, &options, false, false).map_err(|error| error.to_string())
}

/// `_ball_array` of `tests/test_fine_regions.py`: a full `n` x `n` grid of
/// 0.35 mm circular SMD balls centred on the origin.
pub fn ball_array(n: i64, pitch_mm: f64) -> PhysicalFootprint {
    let step = nm(pitch_mm);
    let half = (n - 1) * step / 2;
    let mut pads = Vec::new();
    for row in 0..n {
        for col in 0..n {
            let mut ball =
                pad(&format!("R{row}C{col}"), Point::new(col * step - half, row * step - half), size(0.35, 0.35));
            ball.shape = PadShape::Circle;
            pads.push(ball);
        }
    }
    let width = MM + 2 * half;
    footprint(&format!("test/bga{}_{pitch_mm}", n * n), pads, Size { width_nm: width, height_nm: width })
}

/// `_board` of `tests/test_fine_regions.py`: parts `(reference, footprint,
/// x mm, y mm)` without nets on an `F.Cu`, inner..., `B.Cu` stackup.
pub fn fine_board(
    parts: Vec<(&str, PhysicalFootprint, f64, f64)>,
    width: f64,
    height: f64,
    layers: usize,
) -> PhysicalBoard {
    let mut board = board("FineRegions", width, height);
    for (reference, definition, x, y) in parts {
        board.placements.push(place(reference, &definition.name, mm(x, y)));
        add_footprint(&mut board, definition);
    }
    let mut copper = vec![CopperLayer::Front];
    copper.extend((1..layers - 1).map(|i| CopperLayer::parse(&format!("In{i}.Cu")).expect("inner layer")));
    copper.push(CopperLayer::Back);
    board.stackup = Stackup::new(copper);
    board
}

/// A `MatchTuningResult` rebuilt from its `match_tuning` document (absent
/// `units`, `group`, `lanes` and `tuning_groups` read as empty).
pub fn tuning_result(document: &copper_json::Value) -> copper_route::critical_tuning::MatchTuningResult {
    use copper_route::critical_tuning::{MatchTuningMember, MatchTuningResult, MatchTuningUnit, TuningGroupOutcome};
    let object = document.as_object().expect("match tuning document");
    let texts = |value: Option<&copper_json::Value>| -> Vec<String> {
        value
            .map_or_else(Vec::new, |value| value.as_array().unwrap().iter().map(|item| text(item).to_owned()).collect())
    };
    let items = |key: &str| object.get(key).map_or_else(Vec::new, |value| value.as_array().unwrap().to_vec());
    MatchTuningResult {
        id: text(field(document, "id")).to_owned(),
        max_skew_nm: int(field(document, "max_skew_nm")).unwrap(),
        status: text(field(document, "status")).to_owned(),
        skew_before_nm: int(field(document, "skew_before_nm")),
        skew_after_nm: int(field(document, "skew_after_nm")),
        members: items("members")
            .iter()
            .map(|member| MatchTuningMember {
                net: text(field(member, "net")).to_owned(),
                length_before_nm: int(field(member, "length_before_nm")).unwrap(),
                length_after_nm: int(field(member, "length_after_nm")).unwrap(),
            })
            .collect(),
        bumps: int(field(document, "bumps")).unwrap(),
        reason: text(field(document, "reason")).to_owned(),
        units: items("units")
            .iter()
            .map(|unit| {
                let unit_object = unit.as_object().unwrap();
                MatchTuningUnit {
                    nets: texts(unit_object.get("nets")),
                    stage: text(field(unit, "stage")).to_owned(),
                    style: text(field(unit, "style")).to_owned(),
                    added_length_nm: int(field(unit, "added_length_nm")).unwrap(),
                    bumps: int(field(unit, "bumps")).unwrap(),
                    legs: int(field(unit, "legs")).unwrap(),
                    amplitudes_nm: field(unit, "amplitudes_nm")
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|a| int(a).unwrap())
                        .collect(),
                    group: unit_object.get("group").map_or_else(String::new, |group| text(group).to_owned()),
                    lanes: texts(unit_object.get("lanes")),
                }
            })
            .collect(),
        tuning_groups: items("tuning_groups")
            .iter()
            .map(|group| TuningGroupOutcome {
                name: text(field(group, "name")).to_owned(),
                nets: texts(group.as_object().unwrap().get("nets")),
                status: text(field(group, "status")).to_owned(),
                reason: text(field(group, "reason")).to_owned(),
            })
            .collect(),
    }
}

/// `fixture` of `tests/test_interstitial_fanout.py`: a 3 x 3 array of
/// 0.4 mm round lands at a 0.75 mm pitch, one single-pad net per land
/// (`N1`..`N9`), with 0.45/0.2 mm default vias. The centre land U.5 is at
/// (5, 5) mm.
pub fn interstitial_board() -> PhysicalBoard {
    let mut board = board("interstitial", 12.0, 12.0);
    let mut pads = Vec::new();
    for y in 0..3 {
        for x in 0..3 {
            let mut land =
                pad(&(y * 3 + x + 1).to_string(), mm((x - 1) as f64 * 0.75, (y - 1) as f64 * 0.75), size(0.4, 0.4));
            land.shape = PadShape::Circle;
            pads.push(land);
        }
    }
    board.nets = pads.iter().map(|land| net(&format!("N{}", land.number), &[("U", &land.number)])).collect();
    add_footprint(&mut board, footprint("array", pads, size(3.0, 3.0)));
    board.placements = vec![place("U", "array", mm(5.0, 5.0))];
    board.rules = DesignRules {
        minimum_clearance_nm: 100_000,
        minimum_hole_clearance_nm: 200_000,
        minimum_track_width_nm: 100_000,
        default_track_width_nm: 150_000,
        default_via_size_nm: 450_000,
        default_via_drill_nm: 200_000,
        ..DesignRules::default()
    };
    board
}

/// `_plane_board` of `tests/test_plane_stitch.py`: two one-pad GND
/// terminals J1 and J2 over an In1.Cu GND plane on a four-layer board.
pub fn plane_board() -> PhysicalBoard {
    let mut board = board("PlaneStitch", 20.0, 12.0);
    add_footprint(
        &mut board,
        footprint("test/one-pad", vec![pad("1", Point::new(0, 0), size(0.6, 0.6))], size(1.0, 1.0)),
    );
    board.placements = vec![place("J1", "test/one-pad", mm(3.0, 6.0)), place("J2", "test/one-pad", mm(17.0, 6.0))];
    board.nets = vec![net("GND", &[("J1", "1"), ("J2", "1")])];
    board.stackup = four_layers();
    board.zones = vec![zone("ground-plane", "GND", &[CopperLayer::In1], rect(1.0, 1.0, 19.0, 11.0))];
    board
}

/// `bypass_board` of `tests/test_routing_quality.py`: chip U at (8, 8) and
/// capacitor C at (15, 15) with a source decoupling link (C.1 feeds U.1 on
/// P, C.2 returns on G).
pub fn bypass_board() -> PhysicalBoard {
    let mut board = board("bypass", 25.0, 25.0);
    add_footprint(
        &mut board,
        footprint(
            "chip",
            vec![pad("1", mm(1.0, 0.0), size(0.4, 0.6)), pad("2", mm(-1.0, 0.0), size(0.4, 0.6))],
            size(2.0, 2.0),
        ),
    );
    add_footprint(
        &mut board,
        footprint(
            "cap",
            vec![pad("1", mm(-0.5, 0.0), size(0.5, 0.5)), pad("2", mm(0.5, 0.0), size(0.5, 0.5))],
            size(1.5, 0.8),
        ),
    );
    board.placements = vec![place("U", "chip", mm(8.0, 8.0)), place("C", "cap", mm(15.0, 15.0))];
    board.nets = vec![net("P", &[("U", "1"), ("C", "1")]), net("G", &[("C", "2")])];
    board.decoupling_links = vec![copper_pcb::board::DecouplingLink {
        capacitor: pad_ref("C", "1"),
        target: pad_ref("U", "1"),
        return_pad: pad_ref("C", "2"),
        net: "P".to_owned(),
        return_net: "G".to_owned(),
    }];
    board
}

/// `ball_grid` of `tests/test_escape_plan.py`: a `size` x `size` 0.8 mm BGA
/// "bga" of round `ball_mm` SMD balls (ball 1 at U = (10, 10) mm), each net
/// `N<n>` reaching pad n of a far connector J; balls in `plane` are on GND
/// instead, with a B.Cu GND zone. The `FINE` rules (0.1 mm copper, 0.45 /
/// 0.2 mm vias).
pub fn ball_grid(size_n: i64, ball_mm: f64, plane: &[i64]) -> PhysicalBoard {
    let count = size_n * size_n;
    let mut balls = Vec::new();
    for y in 0..size_n {
        for x in 0..size_n {
            let mut ball =
                pad(&(y * size_n + x + 1).to_string(), Point::new(x * 800_000, y * 800_000), size(ball_mm, ball_mm));
            ball.shape = PadShape::Circle;
            balls.push(ball);
        }
    }
    let far = (0..count).map(|n| pad(&(n + 1).to_string(), Point::new(n * 500_000, 0), size(0.3, 0.3))).collect();
    let mut board = board("bga", 60.0, 40.0);
    add_footprint(&mut board, footprint("bga", balls, size(8.0, 8.0)));
    add_footprint(&mut board, footprint("far", far, size(40.0, 1.0)));
    board.placements = vec![place("U", "bga", mm(10.0, 10.0)), place("J", "far", mm(10.0, 30.0))];
    board.nets = (1..=count)
        .filter(|n| !plane.contains(n))
        .map(|n| net(&format!("N{n}"), &[("U", &n.to_string()), ("J", &n.to_string())]))
        .collect();
    if !plane.is_empty() {
        let mut sorted = plane.to_vec();
        sorted.sort_unstable();
        board.nets.push(PhysicalNet {
            name: "GND".to_owned(),
            pads: sorted.iter().map(|n| pad_ref("U", &n.to_string())).collect(),
        });
        board.zones = vec![zone("gnd", "GND", &[CopperLayer::Back], rect(0.0, 0.0, 60.0, 40.0))];
    }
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

/// `via_layer_board` of `tests/test_via_layer_contacts.py`: pads A and B on
/// the front, C on the back, all on net N. Fixed copper reaches C through two
/// vias, so every pad stays connected even if the first via loses F.Cu.
/// Returns the board, a three-segment front route from A to B passing the
/// first via's annulus, and its straight tangent replacement.
pub fn via_layer_board() -> (PhysicalBoard, Vec<TrackSegment>, Vec<TrackSegment>) {
    let line =
        |a: (f64, f64), b: (f64, f64), layer: CopperLayer| track("N", mm(a.0, a.1), mm(b.0, b.1), nm(0.2), layer);
    let (front, back) = (CopperLayer::Front, CopperLayer::Back);
    let mut board = board("ViaLayer", 14.0, 12.0);
    add_footprint(&mut board, footprint("pad", vec![pad("1", Point::new(0, 0), size(0.6, 0.6))], size(1.0, 1.0)));
    let mut c = place("C", "pad", mm(5.0, 8.0));
    c.side = copper_physical::BoardSide::Back;
    board.placements = vec![place("A", "pad", mm(3.0, 5.4)), place("B", "pad", mm(8.0, 5.4)), c];
    board.nets = vec![net("N", &[("A", "1"), ("B", "1"), ("C", "1")])];
    board.tracks = vec![
        line((8.0, 5.4), (8.8, 5.4), front),
        line((5.0, 5.8), (5.0, 8.0), back),
        line((8.8, 5.4), (8.8, 8.0), back),
        line((8.8, 8.0), (5.0, 8.0), back),
    ];
    board.vias = [(5.0, 5.8), (8.8, 5.4)].iter().map(|(x, y)| via("N", mm(*x, *y), nm(0.6), nm(0.3))).collect();
    let points = [(3.0, 5.4), (3.25, 5.65), (7.75, 5.65), (8.0, 5.4)];
    let before = points.windows(2).map(|pair| line(pair[0], pair[1], front)).collect();
    (board, before, vec![line(points[0], points[3], front)])
}

/// `scene` of `tests/test_plane_local_ground_regions.py`: a package `name`
/// at (10, 10) mm rotated by `rotation` degrees, whose seven interleaved
/// front lands alternate signals S1/S3/S5/S7 and GND (2, 4, 6) at local
/// y = -3 mm; an In1.Cu GND plane, a reserved front/back GND region over the
/// package (local -2..2 x -1.8..2 mm) and one held GND via at (17, 17).
pub fn local_ground_scene(rotation: i64, name: &str) -> (PhysicalBoard, Placement) {
    let mut board = board("LocalReturns", 20.0, 20.0);
    let lands = [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5]
        .iter()
        .enumerate()
        .map(|(i, x)| pad(&(i + 1).to_string(), mm(*x, -3.0), size(0.25, 1.9)))
        .collect();
    add_footprint(&mut board, footprint("interleaved", lands, size(8.0, 8.0)));
    let pose = place_rotated(name, "interleaved", mm(10.0, 10.0), rotation);
    let local: Vec<Point> = [(-2.0, -1.8), (2.0, -1.8), (2.0, 2.0), (-2.0, 2.0)]
        .iter()
        .map(|(x, y)| copper_pcb::transform::transformed_local_point(&pose, mm(*x, *y)))
        .collect();
    let plane = zone("plane", "GND", &[CopperLayer::In1], rect(1.0, 1.0, 19.0, 19.0));
    let region = CopperZone {
        reserve_routing: true,
        ..zone("local-return", "GND", &[CopperLayer::Front, CopperLayer::Back], local)
    };
    let mut nets = vec![net("GND", &[(name, "2"), (name, "4"), (name, "6")])];
    for i in [1, 3, 5, 7] {
        nets.push(net(&format!("S{i}"), &[(name, &i.to_string())]));
    }
    board.placements = vec![pose.clone()];
    board.nets = nets;
    board.stackup = four_layers();
    board.zones = vec![plane, region];
    board.vias = vec![via("GND", mm(17.0, 17.0), 450_000, 200_000)];
    board.rules = DesignRules {
        default_track_width_nm: 200_000,
        minimum_clearance_nm: 200_000,
        default_via_size_nm: 450_000,
        default_via_drill_nm: 200_000,
        ..DesignRules::default()
    };
    (board, pose)
}
