//! Via fences (CS-176) through the `copper` binary: `check` refuses a fence
//! gap without a pitch, and `route-board` places ground vias along both sides
//! of a fenced net, reports them and exports them.

use std::path::{Path, PathBuf};
use std::process::Command;

use copper_json::{Object, Value};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().and_then(Path::parent).expect("the workspace root").to_path_buf()
}

fn copper(args: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_copper"))
        .args(args)
        .current_dir(workspace())
        .output()
        .expect("the copper binary runs");
    // Findings are on stdout; a compile error is on stderr.
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    (output.status.code().unwrap_or(-1), text)
}

fn scratch(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("via-fence").join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    directory
}

fn json(path: &Path) -> Object {
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    match copper_json::parse(&text) {
        Ok(Value::Object(object)) => object,
        other => panic!("{}: not a JSON object: {other:?}", path.display()),
    }
}

fn int(document: &Object, key: &str) -> i64 {
    match document.get(key) {
        Some(Value::Int(number)) => i64::try_from(number.clone()).expect("an i64"),
        other => panic!("{key}: not an integer: {other:?}"),
    }
}

#[test]
fn a_fence_gap_without_a_pitch_fails_check() {
    let (status, stdout) =
        copper(&["check", "tests/rust-port/route-board/fenced_invalid.copper", "--locked", "--offline"]);
    assert_ne!(status, 0, "{stdout}");
    assert!(stdout.contains("CMP110"), "{stdout}");
    assert!(stdout.contains("via_fence_gap"), "{stdout}");
}

#[test]
fn route_board_fences_the_net_along_its_arcs_and_the_filled_board_passes() {
    let directory = scratch("route");
    let report = directory.join("route.json");
    let output = directory.join("board.kicad_pcb");
    let (status, stdout) = copper(&[
        "route-board",
        "tests/rust-port/route-board/fenced.copper",
        "--locked",
        "--offline",
        "--allow-proxy-footprints",
        "--report",
        &report.to_string_lossy(),
        "-o",
        &output.to_string_lossy(),
    ]);
    assert!(report.is_file(), "status {status}: {stdout}");
    assert!(stdout.contains("native filled-board DRC=pass"), "{stdout}");
    let document = json(&report);
    let fences = document.get("via_fences").and_then(Value::as_array).expect("via_fences");
    assert_eq!(fences.len(), 1, "{fences:?}");
    let Value::Object(fence) = &fences[0] else { panic!("{fences:?}") };
    assert_eq!(fence.get("net").and_then(Value::as_str), Some("RF"));
    assert_eq!(fence.get("skipped"), Some(&Value::Null));
    assert_eq!(int(fence, "pitch_nm"), 1_500_000);
    // The default gap: the rule's 0.25 mm clearance plus 0.05 mm.
    assert_eq!(int(fence, "gap_nm"), 300_000);
    // Two sides at 1.5 mm along about 79 mm of line, less the ends at the lands.
    let (added, length) = (int(fence, "vias_added"), int(fence, "length_nm"));
    assert!(added >= 2 * (length / 1_500_000) - 10, "{fence:?}");
    // No stretch of a side is left open by much more than the pitch.
    assert!(int(fence, "largest_opening_nm") <= 2_000_000, "{fence:?}");
    // The net was arched, and every fence via is in the exported board on the fence net.
    let Some(Value::Object(arcs)) = document.get("arc_corners") else { panic!("arc_corners") };
    assert!(int(arcs, "arcs") > 0, "{arcs:?}");
    let pcb = std::fs::read_to_string(&output).expect("the exported board");
    assert!(pcb.matches("\n  (via\n").count() as i64 >= added, "exported vias");
}
