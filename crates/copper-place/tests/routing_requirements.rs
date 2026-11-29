//! Route-stage requirement verification of `constraint routing(...)` declarations with impedance and return-via
//! parameters: the verdict comes from the final copper, the final DRC and the native zone fill, and stays blocked
//! with a named reason where one of them is missing.

use copper_drc::emi::return_path::{PlaneFill, PlaneFills};
use copper_json::Value;
use copper_lang::compiler::{Design, compile_design_source};
use copper_pcb::board::{PhysicalBoard, Placement, TrackSegment, Via};
use copper_pcb::physicalize::{Footprints, physicalize};
use copper_physical::{CopperLayer, Point};
use copper_place::requirements::{RouteEvidence, verify_stage_requirements};
use copper_units::Decimal;

const MM: i64 = 1_000_000;

fn source(rule: &str) -> String {
    format!(
        "board RfRequirements {{
        use library \"tiny\";
        mechanical {{
            outline rectangle {{ width = 40mm; height = 30mm; }}
            stackup {{
                copper F.Cu {{ thickness = 0.035mm; }}
                dielectric PP_TOP {{ thickness = 0.2104mm; er = 4.4; loss_tangent = 0.02; material = \"7628\"; type = prepreg; }}
                copper In1.Cu {{ thickness = 0.0152mm; }}
                dielectric CORE {{ thickness = 1.065mm; er = 4.6; loss_tangent = 0.02; material = \"FR4\"; type = core; }}
                copper In2.Cu {{ thickness = 0.0152mm; }}
                dielectric PP_BOTTOM {{ thickness = 0.2104mm; er = 4.4; loss_tangent = 0.02; material = \"7628\"; type = prepreg; }}
                copper B.Cu {{ thickness = 0.035mm; }}
            }}
        }}
        component R1: RESISTOR {{ footprint = \"0402\"; }}
        component R2: RESISTOR {{ footprint = \"0402\"; }}
        net RF {{ R1.1; R2.1; }}
        net GND {{ R1.2; R2.2; }}
        constraint routing(RF) {{ {rule} }}
    }}"
    )
}

/// The design and its board with R1 and R2 facing each other along y = 15 mm and one 0.35 mm F.Cu track between
/// their RF pads.
fn routed(rule: &str) -> (Design, PhysicalBoard) {
    let design = compile_design_source(&source(rule), "rf.copper", false, true).unwrap_or_else(|e| panic!("{e}"));
    let options = copper_pcb::configuration::physical_options(&design, (40.0, 30.0), None, "generic", false, true)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut board = physicalize(&design, Footprints::Proxy, &options, false, true).unwrap_or_else(|e| panic!("{e:?}"));
    for (reference, x, rotation) in [("R1", 10, 180), ("R2", 30, 0)] {
        let placement = board.placements.iter_mut().find(|p| p.reference == reference).unwrap();
        let footprint = placement.footprint.clone();
        *placement =
            Placement::new(reference, &footprint, Point::new(x * MM, 15 * MM), &Decimal::from_i64(rotation)).unwrap();
    }
    let pad = |reference: &str| {
        let placement = board.placements.iter().find(|p| p.reference == reference).unwrap();
        let footprint = &board.footprints[&placement.footprint];
        let pad = footprint.pads.iter().find(|pad| pad.number == "1").unwrap();
        copper_pcb::transform::transformed_local_point(placement, pad.position)
    };
    let (start, end) = (pad("R1"), pad("R2"));
    assert!(start.x_nm < end.x_nm && start.y_nm == end.y_nm, "{start:?} {end:?}");
    board.tracks.push(TrackSegment { net: "RF".to_owned(), start, end, width_nm: 350_000, layer: CopperLayer::Front });
    (design, board)
}

fn via(net: &str, x: i64, y: i64) -> Via {
    Via {
        net: net.to_owned(),
        position: Point::new(x, y),
        size_nm: 600_000,
        drill_nm: 300_000,
        from_layer: CopperLayer::Front,
        to_layer: CopperLayer::Back,
        technology: None,
        finish: "tented".to_owned(),
    }
}

/// A solid GND fill over the board on In1.Cu.
fn ground() -> PlaneFills {
    let ring = vec![Point::new(0, 0), Point::new(40 * MM, 0), Point::new(40 * MM, 30 * MM), Point::new(0, 30 * MM)];
    PlaneFills { fills: vec![PlaneFill::polygon("GND", CopperLayer::In1, &ring, &[])] }
}

fn evidence(board: &PhysicalBoard, drc: bool, fills: Option<PlaneFills>) -> RouteEvidence {
    let policy = copper_drc::Policy { require_completed_detailed_route: false, fail_on_warnings: false };
    RouteEvidence {
        drc_board_digest: None,
        native: None,
        drc: drc.then(|| copper_drc::run_physical_drc(board, policy).expect("DRC")),
        plane_fills: fills.map(Ok),
    }
}

/// The routing requirement's `(status, detail, measurements)`.
fn requirement(design: &Design, board: &PhysicalBoard, route: &RouteEvidence) -> (String, String, Vec<Value>) {
    let report = verify_stage_requirements(design, board, Some(route)).expect("verified");
    let rows = report.get("requirements").and_then(Value::as_array).unwrap();
    let row = rows.iter().find(|row| row.get("kind").and_then(Value::as_str) == Some("routing")).unwrap();
    let field = |key: &str| row.get(key).and_then(Value::as_str).unwrap().to_owned();
    (field("status"), field("detail"), row.get("measurements").and_then(Value::as_array).unwrap().to_vec())
}

fn property<'a>(measurements: &'a [Value], name: &str) -> &'a Value {
    measurements.iter().find(|m| m.get("property").and_then(Value::as_str) == Some(name)).unwrap()
}

const RF_RULE: &str = "width = 0.35mm; allowed_layers = \"F.Cu\"; max_vias = 0; target_impedance_ohms = 50; \
    require_return_vias = true; return_via_net = GND; maximum_return_via_distance = 1.5mm;";

#[test]
fn a_surface_rf_feed_over_a_filled_plane_passes_impedance_and_return_vias() {
    let (design, board) = routed(RF_RULE);
    let (status, detail, measurements) = requirement(&design, &board, &evidence(&board, true, Some(ground())));
    assert_eq!(status, "pass", "{detail}");
    // No signal via: no transition needs a return via.
    assert!(detail.contains("RF has no signal via, so no transition needs a GND return via"), "{detail}");
    assert!(detail.contains("49.7 ohm within 50 ohm"), "{detail}");
    assert!(detail.contains("screening estimate, not sign-off or RF qualification"), "{detail}");
    let returns = property(&measurements, "return_vias");
    assert_eq!(returns.get("signal_vias"), Some(&Value::from(0i64)));
    let estimate = property(&measurements, "impedance");
    assert_eq!(estimate.get("passed"), Some(&Value::Bool(true)));
}

#[test]
fn without_the_fill_or_the_drc_the_requirement_stays_blocked_and_says_why() {
    let (design, board) = routed(RF_RULE);
    let (status, detail, _) = requirement(&design, &board, &evidence(&board, true, None));
    assert_eq!(status, "blocked");
    assert!(detail.contains("no native zone fill of the final board was supplied"), "{detail}");
    let (status, detail, _) = requirement(&design, &board, &evidence(&board, false, Some(ground())));
    assert_eq!(status, "blocked");
    assert!(detail.contains("no current single-ended return-via DRC coverage"), "{detail}");
}

#[test]
fn a_wrong_width_fails_even_when_return_vias_pass() {
    let (design, mut board) = routed(&RF_RULE.replace("0.35mm", "0.2mm"));
    board.tracks[0].width_nm = 200_000;
    let (status, detail, _) = requirement(&design, &board, &evidence(&board, true, Some(ground())));
    assert_eq!(status, "fail", "{detail}");
    assert!(detail.contains("at 0.2 mm width on F.Cu screens at"), "{detail}");
}

const RETURN_RULE: &str = "width = 0.35mm; require_return_vias = true; return_via_net = GND; \
    maximum_return_via_distance = 1.5mm;";

#[test]
fn a_signal_via_without_a_return_via_fails_and_one_with_a_return_via_passes() {
    let (design, mut board) = routed(RETURN_RULE);
    board.vias.push(via("RF", 20 * MM, 15 * MM));
    let (status, detail, measurements) = requirement(&design, &board, &evidence(&board, true, None));
    assert_eq!(status, "fail", "{detail}");
    assert!(detail.contains("lacks an existing GND return barrel"), "{detail}");
    assert_eq!(property(&measurements, "return_vias").get("uncovered_signal_vias"), Some(&Value::from(1i64)));
    // A GND via 1.2 mm away covers it.
    board.vias.push(via("GND", 20 * MM, 15 * MM + 1_200_000));
    let (status, detail, _) = requirement(&design, &board, &evidence(&board, true, None));
    assert_eq!(status, "pass", "{detail}");
    assert!(detail.contains("each of 1 signal via(s) has an existing GND return barrel"), "{detail}");
    // 1.6 mm away is beyond the declared distance.
    board.vias.pop();
    board.vias.push(via("GND", 20 * MM, 15 * MM + 1_600_000));
    assert_eq!(requirement(&design, &board, &evidence(&board, true, None)).0, "fail");
    // A final board whose rule allows 2 mm passes its own DRC, but that is not the source's contract.
    board.net_routing_rules[0].maximum_return_via_distance_nm = Some(2 * MM);
    let (status, detail, _) = requirement(&design, &board, &evidence(&board, true, None));
    assert_eq!(status, "blocked", "{detail}");
    assert!(detail.contains("final return-via rule differs from the source"), "{detail}");
}

#[test]
fn parameters_without_a_final_copper_verifier_still_block() {
    let (design, board) = routed(&format!("{RF_RULE} maximum_stub_length = 1mm;"));
    let (status, detail, _) = requirement(&design, &board, &evidence(&board, true, Some(ground())));
    assert_eq!(status, "blocked");
    assert!(
        detail.contains("no complete final-geometry/electrical verifier for parameters: maximum_stub_length"),
        "{detail}"
    );
    // A failing verdict wins over a blocked one.
    let (design, mut board) = routed(&format!("{RETURN_RULE} maximum_stub_length = 1mm;"));
    board.vias.push(via("RF", 20 * MM, 15 * MM));
    assert_eq!(requirement(&design, &board, &evidence(&board, true, None)).0, "fail");
}
