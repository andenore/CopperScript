//! `copper state escape FILE [--json]`: the escape diagnostics and via-site
//! lattice of the board a checkpoint holds, without routing.

use std::path::{Path, PathBuf};
use std::process::Command;

use copper_json::Value;
use copper_pcb::board::{PadReference, PhysicalBoard, PhysicalNet, Placement};
use copper_physical::footprint::{FootprintPad, PadKind, PadShape, PhysicalFootprint, Size};
use copper_physical::{BoardOutline, BoardSide, DesignRules, Point};
use copper_route::routing_acceptance::board;
use copper_state::{StateDocument, StateValue};
use copper_units::Decimal;
use indexmap::IndexMap;

const MM: i64 = 1_000_000;

fn scratch(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("state-escape-cli").join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    directory
}

fn pad(number: &str, x: i64, y: i64, side_nm: i64, shape: PadShape) -> FootprintPad {
    FootprintPad {
        number: number.to_owned(),
        position: Point::new(x, y),
        size: Size { width_nm: side_nm, height_nm: side_nm },
        kind: PadKind::Smd,
        shape,
        rotation_degrees: Decimal::zero(),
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

fn footprint(name: &str, pads: Vec<FootprintPad>, side_nm: i64) -> PhysicalFootprint {
    PhysicalFootprint {
        name: name.to_owned(),
        pads,
        body_size: Size { width_nm: side_nm, height_nm: side_nm },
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

/// A 6 x 6 ball grid U (0.8 mm pitch, ball 1 at (10, 10) mm) whose inner balls
/// 15 and 16 connect to a far connector J, and a back-side part C whose pad
/// covers every candidate site of ball 15 and two of ball 16.
fn placed_board() -> PhysicalBoard {
    let balls = (0..36).map(|n| pad(&(n + 1).to_string(), n % 6 * 800_000, n / 6 * 800_000, 450_000, PadShape::Circle));
    let far = (0..36).map(|n| pad(&(n + 1).to_string(), n * 500_000, 0, 300_000, PadShape::Roundrect));
    let cap = vec![pad("1", 0, 0, 1_200_000, PadShape::Roundrect)];
    let footprints = IndexMap::from([
        ("bga".to_owned(), footprint("bga", balls.collect(), 8 * MM)),
        ("far".to_owned(), footprint("far", far.collect(), 20 * MM)),
        ("cap".to_owned(), footprint("cap", cap, 2 * MM)),
    ]);
    let zero = Decimal::zero();
    let mut cap_pose = Placement::new("C", "cap", Point::new(11_600_000, 11_600_000), &zero).unwrap();
    cap_pose.side = BoardSide::Back;
    let poses = vec![
        Placement::new("U", "bga", Point::new(10 * MM, 10 * MM), &zero).unwrap(),
        Placement::new("J", "far", Point::new(10 * MM, 30 * MM), &zero).unwrap(),
        cap_pose,
    ];
    let net = |name: &str, pads: &[(&str, &str)]| PhysicalNet {
        name: name.to_owned(),
        pads: pads.iter().map(|(component, pad)| PadReference::new(component, pad)).collect(),
    };
    let nets = vec![
        net("N15", &[("U", "15"), ("J", "15")]),
        net("N16", &[("U", "16"), ("J", "16")]),
        net("CAP", &[("C", "1")]),
    ];
    let mut board = board("Escape", BoardOutline::rectangle(60 * MM, 40 * MM, None).unwrap(), footprints, poses, nets);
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

fn save(path: &Path, kind: &str, value: StateValue) {
    std::fs::write(path, StateDocument::new(kind, copper_json::Object::new(), value).to_text()).expect("state");
}

/// The exit status and standard output of `copper ARGS`.
fn run(args: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_copper")).args(args).output().expect("the copper binary runs");
    (output.status.code().unwrap_or(-1), String::from_utf8_lossy(&output.stdout).into_owned())
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn state_escape_names_the_part_that_takes_a_ball_s_sites_without_routing() {
    let directory = scratch("final-board");
    let state = directory.join("final-board.state.json");
    let board = placed_board();
    save(&state, "pcbir.physical:PhysicalBoard", copper_route::state_codec::encode_board(&board));
    let (status, printed) = run(&["state", "escape", &text(&state)]);
    assert_eq!(status, 0, "{printed}");
    for expected in [
        "U (bga), pitch 0.800 mm",
        "connected balls 2: sited 1, pair sites 0 (0 pairs), source launches 0, on the surface 0, pending 1",
        "pending by reason: 1 no legal site",
        "C (cap): 4 cells, 1 balls",
        "U.15 N15 (ring 2): no legal site",
        "cell (1, 1) at (11.200, 11.200) mm: via_blocked by C.1 (CAP)",
        // The sited signal ball is a unit of the field channel assignment (E15).
        "field channels: 1 unit(s), ",
    ] {
        assert!(printed.contains(expected), "missing {expected:?} in:\n{printed}");
    }

    let (status, first) = run(&["state", "escape", &text(&state), "--json"]);
    assert_eq!(status, 0, "{first}");
    assert_eq!(run(&["state", "escape", &text(&state), "--json"]).1, first, "deterministic output");
    let document = copper_json::parse(&first).expect("one JSON object");
    assert_eq!(
        document.get("escape").and_then(|escape| escape.get("schema")),
        Some(&Value::from("copperscript.escape-diagnostics/v0.1"))
    );
    let packages = document.get("via_lattice").and_then(|lattice| lattice.get("packages")).unwrap();
    let package = &packages.as_array().unwrap()[0];
    let blockers = package.get("site_blockers").and_then(Value::as_array).unwrap();
    assert_eq!(blockers[0].get("name"), Some(&Value::from("C")));
    assert_eq!(blockers[0].get("cells"), Some(&Value::from(4i64)));
    let coverage = package.get("coverage").and_then(Value::as_array).unwrap();
    let ball = coverage.iter().find(|ball| ball.get("pad") == Some(&Value::from("U.15"))).unwrap();
    assert_eq!(ball.get("rejections").and_then(Value::as_array).map(<[Value]>::len), Some(4));
    let channels = document.get("via_lattice").and_then(|lattice| lattice.get("channels")).unwrap();
    let planned = &channels.get("packages").and_then(Value::as_array).unwrap()[0];
    assert_eq!(planned.get("component"), Some(&Value::from("U")));
    assert_eq!(planned.get("units"), Some(&Value::from(1i64)));

    // Saved inputs (a dict with a board) give the same answer.
    let inputs = directory.join("inputs.state.json");
    let value = StateValue::Map {
        entries: vec![(StateValue::Str("board".to_owned()), copper_route::state_codec::encode_board(&board))],
        proxy: false,
    };
    save(&inputs, "dict", value);
    assert_eq!(run(&["state", "escape", &text(&inputs), "--json"]), (0, first));
    // Planned as a build with the array flow plans it; an option of this action only.
    let (status, flowed) = run(&["state", "escape", &text(&state), "--array-flow"]);
    assert_eq!(status, 0, "{flowed}");
    assert!(flowed.contains("U (bga), pitch 0.800 mm"), "{flowed}");
    assert_eq!(run(&["state", "show", &text(&inputs), "--array-flow"]).0, 2);
    // `show` still describes the file.
    assert_eq!(run(&["state", "show", &text(&inputs)]).0, 0);
}

#[test]
fn state_escape_refuses_a_state_without_a_board() {
    let directory = scratch("no-board");
    let state = directory.join("other.state.json");
    let value = StateValue::Map {
        entries: vec![(StateValue::Str("note".to_owned()), StateValue::Str("no board".to_owned()))],
        proxy: false,
    };
    save(&state, "dict", value);
    let (status, printed) = run(&["state", "escape", &text(&state)]);
    assert_eq!(status, 2);
    assert_eq!(printed.trim_end(), "STATE ERROR: a saved dict holds no placed board");
    assert_eq!(run(&["state", "show", &text(&state), "--json"]).0, 2, "--json belongs to escape");
}
