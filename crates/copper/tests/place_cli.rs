//! `copper place`: editor operations from a file, without a server.

use std::path::{Path, PathBuf};
use std::process::Command;

const BOARD: &str = "board B {\n    use library \"tiny\";\n    component R1: RESISTOR { footprint = \"0402\"; }\n    \
     component R2: RESISTOR { footprint = \"0402\"; }\n    net N { R1.1; R2.1; }\n    \
     mechanical {\n        outline rectangle { width = 40mm; height = 30mm; }\n    }\n}\n";

/// A board of built-in parts in a module of its own, so nothing is fetched.
fn project(name: &str, operations: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("a scratch directory");
    std::fs::write(directory.join("copper.mod"), "module example.com/place\n").unwrap();
    std::fs::write(directory.join("board.copper"), BOARD).unwrap();
    std::fs::write(directory.join("operations.json"), operations).unwrap();
    directory
}

fn place(directory: &Path, extra: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_copper"))
        .args(["place", "board.copper", "--operations", "operations.json", "--allow-proxy-footprints", "--offline"])
        .args(extra)
        .current_dir(directory)
        .output()
        .expect("the copper binary runs");
    (output.status.code().unwrap_or(-1), String::from_utf8_lossy(&output.stdout).into_owned())
}

const MOVES: &str = r#"[
  {"action":"move","reference":"R1","x_nm":10000000,"y_nm":10000000,"rotation":"0","side":"front"},
  {"action":"move","reference":"R2","x_nm":20000000,"y_nm":10000000,"rotation":"0","side":"front"},
  {"action":"save_placement","references":[]}
]"#;

#[test]
fn without_write_the_diff_is_reported_and_the_source_is_unchanged() {
    let directory = project("place-dry", MOVES);
    let (code, out) = place(&directory, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("move R1: applied") && out.contains("move R2: applied"), "{out}");
    assert!(out.contains("save_placement: would_save"), "{out}");
    assert!(
        out.contains("+    constraint fixed_placement(R1) { x = 10mm; y = 10mm; rotation = 0; side = front; }"),
        "{out}"
    );
    assert!(out.contains("Source unchanged (no --write)."), "{out}");
    assert_eq!(std::fs::read_to_string(directory.join("board.copper")).unwrap(), BOARD);
}

#[test]
fn write_saves_the_moved_parts_and_json_reports_them() {
    let directory = project("place-write", MOVES);
    let (code, out) = place(&directory, &["--write", "--json"]);
    assert_eq!(code, 0, "{out}");
    let report = copper_json::parse(&out).expect("a JSON report");
    assert_eq!(report.get("schema").and_then(|v| v.as_str()), Some("copperscript.place/v1"));
    assert_eq!(report.get("placement_unsaved"), Some(&copper_json::Value::from(false)));
    let operations = report.get("operations").and_then(|v| v.as_array()).expect("operations");
    assert_eq!(operations.len(), 3);
    assert_eq!(operations[2].get("status").and_then(|v| v.as_str()), Some("saved"));
    let summary = report.get("summary").expect("a summary");
    assert_eq!(summary.get("components"), Some(&copper_json::Value::from(2i64)));
    assert_eq!(summary.get("source_locked"), Some(&copper_json::Value::from(2i64)));
    assert_eq!(report.get("issues").and_then(|v| v.as_array()).map(<[_]>::len), Some(0));
    let source = std::fs::read_to_string(directory.join("board.copper")).unwrap();
    assert!(source.contains("fixed_placement(R1) { x = 10mm;") && source.contains("fixed_placement(R2) { x = 20mm;"));
}

#[test]
fn an_illegal_move_is_refused_with_its_reason_and_exit_one() {
    let operations = r#"[
  {"action":"move","reference":"R1","x_nm":10000000,"y_nm":10000000,"rotation":"0","side":"front"},
  {"action":"move","reference":"R2","x_nm":10000000,"y_nm":10000000,"rotation":"0","side":"front"}
]"#;
    let directory = project("place-refused", operations);
    let (code, out) = place(&directory, &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("move R1: applied"), "{out}");
    assert!(out.contains("move R2: refused: "), "{out}");
    assert!(out.contains("R1"), "{out}");
    assert_eq!(std::fs::read_to_string(directory.join("board.copper")).unwrap(), BOARD);
}

#[test]
fn problems_are_reported_as_issue_records_with_a_frame() {
    let operations = r#"[
  {"action":"move","reference":"R2","x_nm":30000000,"y_nm":20000000,"rotation":"0","side":"front"},
  {"action":"move","reference":"R1","x_nm":10000000,"y_nm":10000000,"rotation":"0","side":"front"}
]"#;
    let directory = project("place-issues", operations);
    let board =
        BOARD.replace("    mechanical {", "    constraint max_distance(R1, R2) { distance = 2mm; }\n    mechanical {");
    std::fs::write(directory.join("board.copper"), &board).unwrap();
    let (code, out) = place(&directory, &["--json"]);
    assert_eq!(code, 0, "{out}");
    let report = copper_json::parse(&out).expect("a JSON report");
    let issues = report.get("issues").and_then(|v| v.as_array()).expect("issues");
    assert_eq!(issues.len(), 1, "{out}");
    assert_eq!(issues[0].get("stage").and_then(|v| v.as_str()), Some("placement"));
    assert_eq!(issues[0].get("code").and_then(|v| v.as_str()), Some("PLACEMENT-RELATIVE"));
    assert_eq!(issues[0].get("objects").and_then(|v| v.as_array()).map(<[_]>::len), Some(2));
    let window = issues[0].get("window_mm").and_then(|v| v.as_array()).expect("a frame");
    let number = |index: usize| match &window[index] {
        copper_json::Value::Float(f) => *f,
        other => panic!("{other:?}"),
    };
    assert!(number(0) < 10.0 && number(2) > 30.0 && number(1) < 10.0 && number(3) > 20.0, "{out}");
}
