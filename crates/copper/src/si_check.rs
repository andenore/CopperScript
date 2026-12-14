//! `copper si-check BOARD [--locked] [--offline] [--layers COUNT]
//! [--fab-profile PROFILE] [--footprint-root DIR]... [--allow-proxy-footprints] [--json]`:
//! screen impedance, reference planes, layer groups, length-match groups and ball-grid escape
//! before routing.

use std::io::Write;
use std::path::{Path, PathBuf};

use copper_drc::signal_integrity::si_check;
use copper_json::text;
use copper_lang::compiler::{LoadError, load_design};
use copper_lang::footprints::FootprintResolver;
use copper_lang::mechanical::NOT_IMPLEMENTED;
use copper_lang::paths;
use copper_pcb::Error;
use copper_pcb::physicalize::{Footprints, physicalize};

use crate::commands::{NOT_IMPLEMENTED_EXIT, NOT_IMPLEMENTED_MARKER};
use crate::option_parser::{self, flag, value};
use crate::pypath;

const USAGE: &str = "usage: copper si-check [-h] [--locked] [--offline] [--layers COUNT] \
[--fab-profile PROFILE] [--footprint-root FOOTPRINT_ROOT] \
[--allow-proxy-footprints] [--json] board";

fn not_implemented(err: &mut dyn Write, what: &str) -> u8 {
    let _ = writeln!(err, "copper: {NOT_IMPLEMENTED_MARKER}: si-check ({what})");
    NOT_IMPLEMENTED_EXIT
}

pub fn run(arguments: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let usage_error = |err: &mut dyn Write, message: &str| {
        let _ = writeln!(err, "{USAGE}\ncopper si-check: error: {message}");
        2
    };
    let specs = [
        flag("--locked"),
        flag("--offline"),
        value("--layers"),
        value("--fab-profile"),
        value("--footprint-root"),
        flag("--allow-proxy-footprints"),
        flag("--json"),
    ];
    // The board's `build` block supplies the fabrication preset unless one is given here.
    let arguments = &crate::source_build::with_source_options(arguments, &specs, |arguments, specs| {
        option_parser::parse(arguments, specs).ok()
    });
    let parsed = match option_parser::parse(arguments, &specs) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(err, &message),
    };
    if parsed.flag("--help") {
        let _ = writeln!(
            out,
            "{USAGE}\n\nscreen impedance, reference planes, layer groups, length-match groups and ball-grid escape before routing"
        );
        crate::help::options(out, "si-check");
        return 0;
    }
    let layers = match parsed.value("--layers").map(str::trim) {
        None => None,
        Some(text) => match text.parse::<i64>() {
            Ok(value) if copper_pcb::configuration::supported_layer_count(value) => Some(value),
            Ok(value) => {
                return usage_error(
                    err,
                    &format!("argument --layers: invalid choice: {value} (choose an even count from 2 to 32)"),
                );
            }
            Err(_) => return usage_error(err, &format!("argument --layers: invalid int value: '{text}'")),
        },
    };
    let profile = parsed.value("--fab-profile").unwrap_or("generic");
    if !copper_lang::fab::is_profile(profile) {
        return usage_error(err, &format!("argument --fab-profile: invalid choice: '{profile}'"));
    }
    let board = match parsed.positionals.as_slice() {
        [board] => board.clone(),
        [] => return usage_error(err, "the following arguments are required: board"),
        [_, extra @ ..] => return usage_error(err, &format!("unrecognized arguments: {}", extra.join(" "))),
    };
    let (locked, offline) = (parsed.flag("--locked"), parsed.flag("--offline"));
    let design = match load_design(Path::new(&board), locked, offline) {
        Ok(design) => design,
        Err(LoadError::Compile(failure)) if failure.code == NOT_IMPLEMENTED => {
            return not_implemented(err, &failure.message);
        }
        Err(failure) => {
            let _ = text::print(err, &format!("COMPILE ERROR: {failure}"));
            return 2;
        }
    };
    let physical = (|| {
        let options =
            copper_pcb::configuration::physical_options(&design, (100.0, 80.0), layers, profile, locked, offline)?;
        if parsed.flag("--allow-proxy-footprints") {
            physicalize(&design, Footprints::Proxy, &options, locked, offline)
        } else {
            let base = paths::resolve(Path::new(&board)).parent().map(Path::to_path_buf).unwrap_or_default();
            let roots: Vec<PathBuf> =
                parsed.values("--footprint-root").iter().map(|root| PathBuf::from(pypath::display(root))).collect();
            let mut resolver = FootprintResolver::new(&base, &roots, false, locked, offline);
            physicalize(&design, Footprints::Resolved(&mut resolver), &options, locked, offline)
        }
    })();
    let screened = physical.and_then(|physical| {
        let mut report = si_check(&physical)?;
        escape_capacity(&physical, &mut report)?;
        Ok(report)
    });
    let report = match screened {
        Ok(report) => report,
        Err(Error::NotImplemented(what)) => return not_implemented(err, &what),
        Err(Error::Value(message)) => {
            let _ = text::print(out, &format!("SI CHECK ERROR: {message}"));
            return 2;
        }
    };
    if parsed.flag("--json") {
        let _ = out.write_all(report.json().as_bytes());
    } else {
        for line in &report.lines {
            let _ = text::print(out, line);
        }
    }
    // Screening findings are warnings; they never fail the command.
    0
}

/// Adds the through-via escape estimate of each ball grid to the screening
/// report: what passes between two vias and how many layers the via balls need.
fn escape_capacity(
    board: &copper_pcb::board::PhysicalBoard,
    report: &mut copper_drc::signal_integrity::SiCheckReport,
) -> Result<(), Error> {
    let options = copper_route::escape_plan::EscapePlanOptions::default();
    let estimates = copper_route::escape_plan::via_escapes(board, &options)?;
    if estimates.is_empty() {
        return Ok(());
    }
    let mm = |value: i64| format!("{:.3}", value as f64 / 1e6);
    let fits = |value: Option<bool>| match value {
        Some(true) => "a coupled pair fits",
        Some(false) => "no coupled pair",
        None => "no pairs",
    };
    report.lines.push("Ball grid escape (through-via estimate):".to_owned());
    let mut entries = Vec::new();
    for (component, estimate) in &estimates {
        let needed = match estimate.via_layers_needed {
            Some(needed) => format!("{needed} layer(s) needed besides the mounting layer"),
            None => format!(
                "no track passes between two vias, so {} deeper ball(s) need a gap in the via ring or a narrower breakout",
                estimate.channel_balls
            ),
        };
        report.lines.push(format!(
            "  {component}: {} mm pitch; between vias {} mm free, {} track(s), {}; between balls {} track(s), {}; {} of {} signal balls need a via; {needed}; {} layer(s) allowed{}",
            mm(estimate.pitch_nm),
            mm(estimate.via_channel_nm),
            estimate.tracks_between_vias,
            fits(estimate.pair_between_vias),
            estimate.tracks_between_pads,
            fits(estimate.pair_between_pads),
            estimate.via_balls,
            estimate.signal_rings.iter().sum::<i64>(),
            estimate.via_layers.len(),
            if estimate.shortfall() == 0 { "" } else { " (WARNING: short)" },
        ));
        let mut entry = match estimate.report() {
            copper_json::Value::Object(entry) => entry,
            _ => unreachable!("an estimate reports an object"),
        };
        entry.insert("component".into(), copper_json::Value::from(component.as_str()));
        entries.push(copper_json::Value::Object(entry));
    }
    if let copper_json::Value::Object(document) = &mut report.document {
        document.insert("ball_grid_escape".into(), copper_json::Value::Array(entries));
    }
    Ok(())
}
