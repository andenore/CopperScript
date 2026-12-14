//! Fabricator files: built-in stack-ups by name and a project's own file.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn source(build: &str, stackup: &str) -> String {
    format!(
        r#"board FabProfile {{
    use library "tiny";
    component R1: RESISTOR {{ value = 1kohm; footprint = "0402"; }}
    component R2: RESISTOR {{ value = 1kohm; footprint = "0402"; }}
    net N {{ R1.1; R2.1; }}
    no_connect R1.2, R2.2 {{ reason = "fab profile fixture"; }}
    constraint fixed_placement(R1) {{ x = 10mm; y = 15mm; }}
    constraint fixed_placement(R2) {{ x = 20mm; y = 15mm; }}
    {build}
    mechanical {{
        outline rectangle {{ width = 40mm; height = 30mm; }}
        {stackup}
    }}
}}"#
    )
}

fn scratch(name: &str, source: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fab-profiles").join(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("board.copper"), source).unwrap();
    path
}

fn export(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_copper"))
        .current_dir(dir)
        .args(["export-kicad-pcb", "board.copper", "--locked", "--offline", "--allow-proxy-footprints"])
        .args(["-o", "board.kicad_pcb"])
        .args(args)
        .output()
        .unwrap()
}

fn text(result: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr))
}

#[test]
fn a_named_stackup_is_the_written_one() {
    let named = scratch(
        "named",
        &source("build { fab_profile = \"jlcpcb-four-layer\"; }", "stackup \"jlcpcb/JLC04161H-7628\";"),
    );
    let written = scratch(
        "written",
        &source(
            "build { fab_profile = \"jlcpcb-four-layer\"; }",
            r#"stackup {
            copper F.Cu { thickness = 0.035mm; }
            dielectric PP1 { thickness = 0.2104mm; er = 4.4; material = "7628"; type = prepreg; }
            copper In1.Cu { thickness = 0.0152mm; }
            dielectric CORE1 { thickness = 1.065mm; er = 4.6; material = "FR-4 core"; type = core; }
            copper In2.Cu { thickness = 0.0152mm; }
            dielectric PP2 { thickness = 0.2104mm; er = 4.4; material = "7628"; type = prepreg; }
            copper B.Cu { thickness = 0.035mm; }
        }"#,
        ),
    );
    for dir in [&named, &written] {
        let result = export(dir, &[]);
        assert!(result.status.success(), "{}", text(&result));
    }
    let board = std::fs::read_to_string(named.join("board.kicad_pcb")).unwrap();
    assert!(board.contains("In2.Cu") && !board.contains("In3.Cu"));
    assert_eq!(board, std::fs::read_to_string(written.join("board.kicad_pcb")).unwrap());
}

#[test]
fn the_eight_layer_process_takes_its_stackup_and_refuses_another_count() {
    let dir = scratch(
        "eight",
        &source("build { fab_profile = \"jlcpcb-eight-layer\"; }", "stackup \"jlcpcb/JLC08161H-2116\";"),
    );
    // `export-kicad-pcb` takes the profile from its own option, not from the build block.
    let result = export(&dir, &["--fab-profile", "jlcpcb-eight-layer"]);
    assert!(result.status.success(), "{}", text(&result));
    let board = std::fs::read_to_string(dir.join("board.kicad_pcb")).unwrap();
    assert!(board.contains("In6.Cu") && !board.contains("In7.Cu"));

    let six = scratch(
        "eight-on-six",
        &source("build { fab_profile = \"jlcpcb-eight-layer\"; }", "stackup \"jlcpcb/JLC06161H-3313\";"),
    );
    let result = export(&six, &["--fab-profile", "jlcpcb-eight-layer"]);
    assert_eq!(result.status.code(), Some(2), "{}", text(&result));
    assert!(text(&result).contains("JLCPCB eight-layer profile requires eight copper layers"), "{}", text(&result));
}

#[test]
fn an_unknown_stackup_names_the_close_one() {
    let dir = scratch("unknown", &source("", "stackup \"jlcpcb/JLC06161H-3314\";"));
    let result = export(&dir, &[]);
    assert!(!result.status.success());
    let message = text(&result);
    assert!(message.contains("MEC006") && message.contains("did you mean 'JLC06161H-3313'?"), "{message}");
}

#[test]
fn a_project_file_adds_a_profile_with_its_rules() {
    let dir = scratch("project", &source("build { fab_profile = \"acme-two-layer\"; }", ""));
    // Without the file the profile is unknown.
    let acme = ["--fab-profile", "acme-two-layer"];
    let result = export(&dir, &acme);
    assert!(!result.status.success());
    assert!(text(&result).contains("invalid choice: 'acme-two-layer'"), "{}", text(&result));

    std::fs::create_dir_all(dir.join("fabs")).unwrap();
    std::fs::write(
        dir.join("fabs/acme.json"),
        r#"{"schema": "copperscript-fab/v1", "name": "acme", "title": "Acme",
            "processes": {"two-layer": {"layers": 2, "rules": {"default_track_width": "0.31mm"}}}}"#,
    )
    .unwrap();
    let result = export(&dir, &acme);
    assert!(result.status.success(), "{}", text(&result));
    let project = std::fs::read_to_string(dir.join("board.kicad_pro")).unwrap();
    assert!(project.contains("0.31"), "the process's default track width reaches the board's rules");

    // A file that cannot be used is named, and its profile stays unknown.
    std::fs::write(dir.join("fabs/acme.json"), r#"{"schema": "copperscript-fab/v1", "name": "other"}"#).unwrap();
    let result = export(&dir, &acme);
    assert!(!result.status.success());
    let message = text(&result);
    assert!(message.contains("fab file ignored") && message.contains("must match the file name"), "{message}");
}
