//! `copper view --groups`: placement group boxes and intruders from a saved
//! PhysicalBoard and from a plan-layout report's structure section.

#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use std::path::PathBuf;
use std::process::Command;

use boards::*;
use copper_pcb::board::PlacementGroup;

fn directory(name: &str) -> PathBuf {
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn view(target: &std::path::Path, output: &std::path::Path) -> (String, String) {
    let result = Command::new(env!("CARGO_BIN_EXE_copper"))
        .arg("view")
        .arg(target)
        .args(["--groups", "--layers", "F.Cu", "-o"])
        .arg(output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    (String::from_utf8(result.stdout).unwrap(), std::fs::read_to_string(output).unwrap())
}

#[test]
fn groups_of_a_saved_physical_board_are_boxed_and_intruders_marked() {
    let directory = directory("view-groups-state");
    let fp = footprint("test/pad", vec![pad("1", 0.0, 0.0, 0.6, 0.6)], 1.0, 1.0);
    let placements = vec![
        placement("A", &fp.name, 10.0, 10.0),
        placement("B", &fp.name, 13.0, 10.0),
        placement("C", &fp.name, 11.5, 10.0),
    ];
    let nets = vec![net("N1", &[("A", "1")]), net("N2", &[("B", "1")]), net("N3", &[("C", "1")])];
    let mut board = board("groups", 30.0, 20.0, vec![fp], placements, nets);
    board
        .placement_groups
        .push(PlacementGroup::new("module:m", &["A".to_owned(), "B".to_owned()], Some("A"), 100, "hierarchy").unwrap());
    let state = copper_state::StateDocument::new(
        "pcbir.physical:PhysicalBoard",
        copper_json::Object::new(),
        copper_route::state_codec::encode_board(&board),
    );
    let target = directory.join("board.state.json");
    std::fs::write(&target, state.to_text()).unwrap();
    let (legend, svg) = view(&target, &directory.join("groups.svg"));
    assert!(legend.contains("placement groups"), "{legend}");
    assert!(legend.contains("group module:m (hierarchy): 2 members, fill 50.0%, 1 intruder(s): C"), "{legend}");
    assert_eq!(svg.matches("class=\"group_box\"").count(), 1);
    assert_eq!(svg.matches("class=\"group_intruder\"").count(), 1);
    assert!(svg.contains(">module:m</text>"));
}

#[test]
fn inferred_repeat_rows_and_channels_of_a_flat_board_are_drawn() {
    let directory = directory("view-groups-repeats");
    let fp = footprint("test/two-pad", vec![pad("1", -0.5, 0.0, 0.5, 0.6), pad("2", 0.5, 0.0, 0.5, 0.6)], 1.6, 0.8);
    // Three channels R<k> + C<k> joined by a private net, both parts on GND:
    // no placement group, but two repeat classes and three replica channels.
    let mut placements = Vec::new();
    let mut nets = vec![net("GND", &[])];
    for k in 1..=3 {
        let x = 7.0 + 3.0 * k as f64;
        let (r, c) = (format!("R{k}"), format!("C{k}"));
        placements.push(placement(&r, &fp.name, x, if k == 2 { 10.3 } else { 10.0 }));
        placements.push(copper_pcb::board::Placement { value: "100nF".to_owned(), ..placement(&c, &fp.name, x, 13.0) });
        nets[0].pads.push(copper_pcb::board::PadReference::new(&r, "1"));
        nets[0].pads.push(copper_pcb::board::PadReference::new(&c, "1"));
        nets.push(net(&format!("N{k}"), &[(r.as_str(), "2"), (c.as_str(), "2")]));
    }
    let board = board("repeats", 30.0, 20.0, vec![fp], placements, nets);
    let state = copper_state::StateDocument::new(
        "pcbir.physical:PhysicalBoard",
        copper_json::Object::new(),
        copper_route::state_codec::encode_board(&board),
    );
    let target = directory.join("board.state.json");
    std::fs::write(&target, state.to_text()).unwrap();
    let (legend, svg) = view(&target, &directory.join("repeats.svg"));
    assert!(legend.contains("inferred repeats"), "{legend}");
    assert!(
        legend.contains("2 class(es), 2 of 2 row set(s) and 3 of 3 channel(s) in window, 1 replica set(s)"),
        "{legend}"
    );
    assert!(legend.contains("class c1: 3 x test/two-pad (R1, R2, R3): 1 row set(s), defect 0.300 mm"), "{legend}");
    assert_eq!(svg.matches("class=\"repeat_row\"").count(), 2);
    assert_eq!(svg.matches("class=\"repeat_channel\"").count(), 3);
    assert_eq!(svg.matches("class=\"group_box\"").count(), 0);
}

#[test]
fn groups_of_a_layout_report_are_read_from_its_structure_section() {
    let directory = directory("view-groups-report");
    std::fs::write(
        directory.join("board.kicad_pcb"),
        r#"(kicad_pcb
        (layers (0 "F.Cu" signal) (31 "B.Cu" signal))
        (net 1 "SIG")
        (footprint "test" (layer "F.Cu") (at 10 10)
            (property "Reference" "A")
            (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG")))
        (footprint "test" (layer "F.Cu") (at 14 10)
            (property "Reference" "B")
            (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "SIG"))))"#,
    )
    .unwrap();
    std::fs::write(
        directory.join("layout-report.json"),
        r#"{"schema": "copperscript-layout-report/v0.1", "structure": {"groups": [
            {"name": "pair", "source": "constraint", "member_count": 2, "fill_ppm": 400000,
             "bounds_nm": [9500000, 9500000, 14500000, 10500000],
             "intruders": [{"reference": "X", "bounds_nm": [11000000, 9500000, 12000000, 10500000]}]}
        ], "replicas": []}}"#,
    )
    .unwrap();
    let (legend, svg) = view(&directory, &directory.join("groups.svg"));
    assert!(legend.contains("group pair (constraint): 2 members, fill 40.0%, 1 intruder(s): X"), "{legend}");
    assert!(svg.contains("class=\"group_box\" d=\"M 9.5 9.5 L 14.5 9.5 L 14.5 10.5 L 9.5 10.5 Z\""), "{svg}");
    assert_eq!(svg.matches("class=\"group_intruder\"").count(), 1);
}

#[test]
fn groups_need_a_board_that_carries_them() {
    let directory = directory("view-groups-kicad");
    let target = directory.join("board.kicad_pcb");
    std::fs::write(&target, r#"(kicad_pcb (layers (0 "F.Cu" signal)))"#).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_copper"))
        .arg("view")
        .arg(&target)
        .args(["--groups", "-o"])
        .arg(directory.join("groups.svg"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    let text = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(text.contains("--groups needs a plan-layout report with a structure section"), "{text}");
}
