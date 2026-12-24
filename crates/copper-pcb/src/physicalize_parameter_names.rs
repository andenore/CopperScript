//! The constraint parameters the lowering reads are the ones the compiler accepts.
//!
//! `copper check` rejects every name outside `ConstraintKind::parameters`, so a name the lowering reads but the list
//! lacks would be refused although it works, and a name the list has but nothing reads is silently ignored again.
//! These tests read the lowering's source and compare the string literals it passes to the parameter accessors with
//! the list; a new reader fails here until its name is added to `ConstraintKind::parameters`.

use std::collections::BTreeSet;

use copper_lang::model::{ConstraintKind, ROUTING_PARAMETERS};

const PHYSICALIZE: &str = include_str!("physicalize.rs");
const ZONES: &str = include_str!("zones.rs");
const LOWER: &str = include_str!("../../copper-lang/src/lower.rs");

/// The end of the string literal opened at `start` (the index of its opening quote), escapes skipped.
fn literal_end(source: &[u8], start: usize) -> usize {
    let mut index = start + 1;
    while source[index] != b'"' {
        index += if source[index] == b'\\' { 2 } else { 1 };
    }
    index
}

/// The body of `fn name(...)`, braces matched outside string literals.
fn body<'a>(source: &'a str, name: &str) -> &'a str {
    let start = source.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("fn {name} not found"));
    let bytes = source.as_bytes();
    let open = start + source[start..].find('{').expect("a body");
    let (mut depth, mut index) = (0, open);
    loop {
        match bytes[index] {
            b'"' => index = literal_end(bytes, index),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[open..=index];
                }
            }
            _ => {}
        }
        index += 1;
    }
}

fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_lowercase())
        && text.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Every parameter name `body` reads: a literal passed to an accessor of a parameter map (`parameters.get("x")`,
/// `optional_length(parameters, "x")`, `region.contains_key("x")`, ...) or listed in an array whose members are
/// tested with `contains_key`.
fn names_read(body: &str) -> BTreeSet<String> {
    const ACCESSORS: [&str; 7] = [
        "parameters,",
        "parameters.get(",
        "parameters.contains_key(",
        "region,",
        "region.get(",
        "region.contains_key(",
        "text_parameter(constraint,",
    ];
    let bytes = body.as_bytes();
    let mut names = BTreeSet::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'"' {
            index += 1;
            continue;
        }
        let end = literal_end(bytes, index);
        let text = &body[index + 1..end];
        let before = body[..index].trim_end();
        let accessor = ACCESSORS.iter().any(|accessor| before.ends_with(accessor));
        // `["x", "y"].iter().any(|k| parameters.contains_key(*k))`, `for name in ["a", "b"] { parameters.get(name) }`.
        let listed = (before.ends_with('[') || before.ends_with(',')) && {
            let open = before.rfind('[').unwrap_or(0);
            let close = body[end..].find(']').map_or(body.len(), |offset| end + offset);
            let only_literals = body[open + 1..close].split(',').all(|member| {
                let member = member.trim();
                member.is_empty() || (member.starts_with('"') && member.ends_with('"'))
            });
            let after = &body[close..(close + 80).min(body.len())];
            only_literals && (after.contains("contains_key(") || after.contains("parameters.get("))
        };
        if is_name(text) && (accessor || listed) {
            names.insert(text.to_owned());
        }
        index = end + 1;
    }
    names
}

fn known(kinds: &[ConstraintKind]) -> BTreeSet<String> {
    kinds.iter().flat_map(|kind| kind.parameters().unwrap_or_default()).map(|name| (*name).to_owned()).collect()
}

fn assert_known(source: &str, function: &str, kinds: &[ConstraintKind]) -> BTreeSet<String> {
    let read = names_read(body(source, function));
    assert!(!read.is_empty(), "the scan found no parameter reads in {function}");
    let accepted = known(kinds);
    let unknown: Vec<&String> = read.difference(&accepted).collect();
    assert!(unknown.is_empty(), "{function} reads {unknown:?}, which ConstraintKind::parameters does not accept");
    read
}

#[test]
fn the_scan_sees_reads_and_listed_names() {
    let read = names_read(
        r#"{ optional_length(parameters, "a")?; parameters.get("b"); "c"; ["d", "e"].iter().any(|k| parameters.contains_key(*k)); enum_value(parameters, "f", "default", "Kind", Kind::parse); }"#,
    );
    assert_eq!(read, ["a", "b", "d", "e", "f"].map(str::to_owned).into());
}

#[test]
fn the_routing_rule_reads_exactly_the_accepted_names() {
    let mut read = assert_known(PHYSICALIZE, "lower_routing_rule", &[ConstraintKind::Routing]);
    read.extend(assert_known(PHYSICALIZE, "check_tuning_groups", &[ConstraintKind::Routing]));
    read.extend(assert_known(LOWER, "validate_routing", &[ConstraintKind::Routing]));
    // Every accepted name is read: none is accepted and then ignored.
    let accepted: BTreeSet<String> = ROUTING_PARAMETERS.iter().map(|name| (*name).to_owned()).collect();
    assert_eq!(read, accepted);
}

#[test]
fn every_other_reader_reads_accepted_names() {
    use ConstraintKind::*;
    let placement =
        [MaxDistance, MinDistance, PlacementRegion, CourtyardGap, FixedPlacement, AllowedOrientations, Align];
    let lowered: Vec<ConstraintKind> =
        placement.into_iter().chain([PlacementGroup, Keepout, CopperZone, ViaInPad]).collect();
    // One function lowers every placement kind; its arms are checked against the kinds it handles together.
    assert_known(PHYSICALIZE, "lower_physical_constraints", &lowered);
    assert_known(PHYSICALIZE, "lower_match_groups", &[LengthMatch]);
    assert_known(PHYSICALIZE, "lower_hole_clearances", &[HoleClearance]);
    assert_known(PHYSICALIZE, "lower_pad_clearances", &[PadClearance]);
    // A zone boundary may name a placement region, whose boundary it then reads.
    assert_known(ZONES, "lower_zone_outline", &[CopperZone, PlacementRegion]);
    assert_known(ZONES, "rectangle", &[CopperZone, PlacementRegion]);
    assert_known(LOWER, "validate_length_match", &[LengthMatch]);
    assert_known(LOWER, "validate_component_clearance", &[HoleClearance, PadClearance]);
    assert_known(LOWER, "validate_emission", &[Emission]);
    assert_known(LOWER, "validate_emi_accept", &[EmiAccept]);
}
