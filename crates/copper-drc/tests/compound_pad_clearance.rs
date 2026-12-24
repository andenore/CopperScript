#[path = "../../copper-route/tests/support_routers/boards.rs"]
mod boards;

use boards::{board, footprint, pad, placement};
use copper_drc::placement_copper_findings;

#[test]
fn overlapping_copper_of_one_unconnected_terminal_passes_placement_drc() {
    let footprint =
        footprint("compound", vec![pad("7", 0.725, 0.875, 0.25, 0.65), pad("7", 0.9, 0.7, 0.6, 0.3)], 3.0, 3.0);
    let placed = placement("U1", &footprint.name, 10.0, 10.0);
    let mut board = board("compound-pad", 30.0, 30.0, vec![footprint], vec![placed], vec![]);
    assert!(placement_copper_findings(&board).unwrap().is_empty());

    let pad = &mut board.footprints.get_mut("compound").unwrap().pads[1];
    pad.number = "8".to_owned();
    let findings = placement_copper_findings(&board).unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].code, "DRC-SHORT");
    assert_eq!(findings[0].objects, ["pad:U1.7:0", "pad:U1.8:1"]);
}

#[test]
fn disjoint_or_unnumbered_lands_and_other_footprints_keep_clearance_checks() {
    for (second_number, x, second_footprint) in [("7", 0.55, false), ("", 0.0, false), ("7", 0.0, true)] {
        let first_number = if second_number.is_empty() { "" } else { "7" };
        let mut pads = vec![pad(first_number, 0.0, 0.0, 0.5, 0.5)];
        let mut placements = vec![placement("U1", "pad-test", 10.0, 10.0)];
        if second_footprint {
            placements.push(placement("U2", "pad-test", 10.0, 10.0));
        } else {
            pads.push(pad(second_number, x, 0.0, 0.5, 0.5));
        }
        let board = board("pad-clearance", 30.0, 30.0, vec![footprint("pad-test", pads, 3.0, 3.0)], placements, vec![]);
        let findings = placement_copper_findings(&board).unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].code, if x > 0.0 { "DRC-CLEARANCE" } else { "DRC-SHORT" });
    }
}

/// Two pads of U1 0.21 mm apart and a pad of U2 0.21 mm from the second one,
/// on nets that ask for 0.5 mm.
fn close_pads() -> copper_pcb::board::PhysicalBoard {
    let jack = footprint("jack", vec![pad("1", 0.0, 0.0, 1.0, 1.0), pad("2", 1.21, 0.0, 1.0, 1.0)], 4.0, 3.0);
    let other = footprint("other", vec![pad("1", 0.0, 0.0, 1.0, 1.0)], 3.0, 3.0);
    let placements = vec![placement("U1", "jack", 10.0, 10.0), placement("U2", "other", 12.42, 10.0)];
    let nets = vec![
        boards::net("TAP_A", &[("U1", "1")]),
        boards::net("TAP_B", &[("U1", "2")]),
        boards::net("TAP_C", &[("U2", "1")]),
    ];
    let mut board = board("close-pads", 30.0, 30.0, vec![jack, other], placements, nets);
    board.net_routing_rules = ["TAP_A", "TAP_B", "TAP_C"]
        .into_iter()
        .map(|name| copper_pcb::board::NetRoutingRule { clearance_nm: Some(500_000), ..boards::rule(name) })
        .collect();
    board
}

#[test]
fn a_scoped_pad_clearance_covers_only_the_components_own_pads() {
    let mut board = close_pads();
    let objects = |board: &copper_pcb::board::PhysicalBoard| {
        placement_copper_findings(board).unwrap().into_iter().map(|finding| finding.objects).collect::<Vec<_>>()
    };
    assert_eq!(objects(&board).len(), 2);
    board.component_pad_clearances.push(copper_pcb::board::ComponentPadClearance {
        reference: "U1".to_owned(),
        clearance_nm: 200_000,
        reason: "vendor land pattern".to_owned(),
    });
    assert_eq!(objects(&board), [["pad:U1.2:1".to_owned(), "pad:U2.1:0".to_owned()]]);
    let report = copper_drc::run_physical_drc(&board, copper_drc::Policy::default()).unwrap();
    let [relaxed] = report.pad_clearance_relaxations.as_slice() else { panic!("{report:?}") };
    assert_eq!(relaxed.objects, ["pad:U1.1:0", "pad:U1.2:1"]);
    assert_eq!((relaxed.required_nm, relaxed.relaxed_nm, relaxed.measured_nm), (500_000, 200_000, 210_000));
    // Pads closer than the scoped value still fail.
    board.component_pad_clearances[0].clearance_nm = 250_000;
    assert_eq!(objects(&board).len(), 2);
}

#[test]
fn the_exported_pad_rule_follows_the_net_rules_and_names_only_relaxed_nets() {
    let mut board = close_pads();
    board.component_pad_clearances.push(copper_pcb::board::ComponentPadClearance {
        reference: "U1".to_owned(),
        clearance_nm: 200_000,
        reason: "vendor land pattern".to_owned(),
    });
    let exported = copper_pcb::kicad_pcb::generate(&board).unwrap();
    let rules = &exported.artifacts.iter().find(|item| item.name.ends_with(".kicad_dru")).unwrap().content;
    let pads = rules.find("U1 pad clearance").expect("pad rule");
    assert!(rules.rfind("CopperScript clearance TAP_").unwrap() < pads);
    assert!(rules[pads..].contains("(constraint clearance (min 0.2mm))"), "{rules}");
    assert!(
        rules[pads..].contains(
            "A.memberOfFootprint('U1') && B.memberOfFootprint('U1') && (A.NetName == 'TAP_A' || A.NetName == 'TAP_B')"
        ),
        "{rules}"
    );
}
