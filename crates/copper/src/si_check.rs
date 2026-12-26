//! `copper si-check BOARD [--locked] [--offline] [--layers COUNT]
//! [--fab-profile PROFILE] [--footprint-root DIR]... [--allow-proxy-footprints] [--run RUN] [--solder-mask COPPER,LAMINATE,ER] [--json]`:
//! screen impedance, reference planes, layer groups, length-match groups and ball-grid escape
//! before routing; with `--run`, the impedance of the routed lines on their final copper instead.

use std::io::Write;
use std::path::{Path, PathBuf};

use copper_drc::signal_integrity::si_check;
use copper_extract::line_impedance::{Mask, routed_lines};
use copper_json::{Value, text};
use copper_lang::compiler::{LoadError, load_design};
use copper_lang::footprints::FootprintResolver;
use copper_lang::mechanical::NOT_IMPLEMENTED;
use copper_lang::paths;
use copper_pcb::Error;
use copper_pcb::board::PhysicalBoard;
use copper_pcb::physicalize::{Footprints, physicalize};

use crate::commands::{NOT_IMPLEMENTED_EXIT, NOT_IMPLEMENTED_MARKER};
use crate::option_parser::{self, flag, value};
use crate::pypath;

const USAGE: &str = "usage: copper si-check [-h] [--locked] [--offline] [--layers COUNT] \
[--fab-profile PROFILE] [--footprint-root FOOTPRINT_ROOT] \
[--allow-proxy-footprints] [--run RUN] [--solder-mask COPPER,LAMINATE,ER] [--json] board";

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
        value("--run"),
        value("--solder-mask"),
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
    let mask = match parsed.value("--solder-mask").map(parse_mask) {
        None => None,
        Some(Some(mask)) => Some(mask),
        Some(None) => {
            return usage_error(
                err,
                "argument --solder-mask: expected its thickness over copper and over laminate in mm and its permittivity, for example 0.015,0.03,3.8",
            );
        }
    };
    if mask.is_some() && parsed.value("--run").is_none() {
        return usage_error(err, "argument --solder-mask: needs --run");
    }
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
    if let Some(run) = parsed.value("--run") {
        let report = physical.map_err(|error| error.to_string()).and_then(|physical| routed(&physical, run, mask));
        return match report {
            Ok((lines, document)) => {
                if parsed.flag("--json") {
                    let _ = out.write_all(copper_json::Dumps::compact().dumps(&document).as_bytes());
                    let _ = writeln!(out);
                } else {
                    for line in &lines {
                        let _ = text::print(out, line);
                    }
                }
                0
            }
            Err(message) => {
                let _ = text::print(out, &format!("SI CHECK ERROR: {message}"));
                2
            }
        };
    }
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

/// `COPPER,LAMINATE,ER`.
fn parse_mask(text: &str) -> Option<Mask> {
    let values: Vec<f64> = text.split(',').map(|part| part.trim().parse().ok()).collect::<Option<_>>()?;
    let [copper, laminate, er] = values[..] else { return None };
    let thin = |t: f64| t > 0.0 && t < 0.2;
    (thin(copper) && thin(laminate) && (1.0..20.0).contains(&er)).then_some(Mask {
        over_copper_nm: copper * 1e6,
        over_laminate_nm: laminate * 1e6,
        er,
    })
}

/// The impedance profile of every line of the routed board of `run` that has a target: text lines and document. The
/// rules are those of `source`, so a target can be corrected without routing again.
fn routed(source: &PhysicalBoard, run: &str, mask: Option<Mask>) -> Result<(Vec<String>, Value), String> {
    let mut board = crate::emi_check::routed_board(run)?;
    board.net_routing_rules = source.net_routing_rules.clone();
    let fills = copper_fullwave::fill::zone_fill_set(&board)?.plane_fills();
    let lines = routed_lines(&board, &fills, mask)?;
    let mm = |nm: f64| (nm / 1e3).round() / 1e3;
    let tenth = |ohms: f64| (ohms * 10.0).round() / 10.0;
    let number = |value: Option<f64>| value.filter(|v| v.is_finite()).map_or(Value::Null, Value::from);
    let object = |entries: Vec<(&str, Value)>| {
        Value::Object(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
    };
    let place = |at: copper_physical::Point| {
        Value::Array(vec![Value::from(mm(at.x_nm as f64)), Value::from(mm(at.y_nm as f64))])
    };
    let mut text = vec![format!(
        "Final-copper impedance of {run}: 2D field solutions of the routed cross-sections, {} (screening evidence, not sign-off)",
        mask.map_or("no solder mask".to_owned(), |m| format!(
            "solder mask {} mm over copper and {} mm over laminate, er {}",
            m.over_copper_nm / 1e6,
            m.over_laminate_nm / 1e6,
            m.er
        ))
    )];
    let pads = copper_drc::signal_integrity::pad_discontinuities(&board);
    text.extend(pads.iter().map(|pad| pad.line()));
    let mut entries = Vec::new();
    for line in &lines {
        let mut layers: Vec<(String, f64, f64)> = Vec::new();
        for station in &line.stations {
            let name = station.layer.value();
            let ohms = station.ohms.unwrap_or(0.0) * station.length_nm;
            match layers.iter_mut().find(|l| l.0 == name) {
                Some(layer) => (layer.1, layer.2) = (layer.1 + station.length_nm, layer.2 + ohms),
                None => layers.push((name.to_owned(), station.length_nm, ohms)),
            }
        }
        let mut references: Vec<String> = Vec::new();
        for (layer, net) in line.stations.iter().flat_map(|s| &s.reference) {
            let name = format!("{} {net}", layer.value());
            if !references.contains(&name) {
                references.push(name);
            }
        }
        references.sort();
        let far: Vec<_> = line
            .transitions
            .iter()
            .filter(|t| match (t.return_via_nm, t.limit_nm) {
                (Some(distance), Some(limit)) => distance > limit as f64,
                (None, _) => true,
                _ => false,
            })
            .collect();
        let farthest = line.transitions.iter().filter_map(|t| t.return_via_nm).fold(0.0, f64::max);
        let (low, middle, high) = (line.quantile(0.05), line.quantile(0.5), line.quantile(0.95));
        let shown = |z: Option<f64>| z.map_or("?".to_owned(), |z| format!("{z:.1}"));
        text.push(format!(
            "{}: target {} ohm ±{}%; {:.1} mm; 5/50/95 % {}/{}/{} ohm; outside {:.1} mm{}; by layer {}{}; plane missing under {:.2} mm; {} via(s), return via at most {:.2} mm away{}",
            line.nets.join(","),
            line.target_ohms,
            line.tolerance_percent,
            line.length_nm() / 1e6,
            shown(low),
            shown(middle),
            shown(high),
            line.outside_nm() / 1e6,
            line.worst_run.as_ref().map_or(String::new(), |(length, at, layer, ohms)| format!(
                " (longest stretch {:.2} mm, to {ohms:.1} ohm at ({:.3}, {:.3}) {})",
                length / 1e6,
                at.x_nm as f64 / 1e6,
                at.y_nm as f64 / 1e6,
                layer.value()
            )),
            layers
                .iter()
                .map(|(name, length, sum)| format!("{name} {:.1} mm {:.1} ohm", length / 1e6, sum / length))
                .collect::<Vec<_>>()
                .join(", "),
            if line.nets.len() == 2 { format!("; uncoupled {:.1} mm", line.uncoupled_nm() / 1e6) } else { String::new() },
            line.uncovered_nm() / 1e6,
            line.transitions.len(),
            farthest / 1e6,
            if far.is_empty() { String::new() } else { format!(" ({} beyond the rule's limit)", far.len()) },
        ));
        entries.push(object(vec![
            ("nets", Value::Array(line.nets.iter().map(|n| Value::from(n.as_str())).collect())),
            ("target_ohms", Value::from(line.target_ohms)),
            ("tolerance_percent", Value::from(line.tolerance_percent)),
            ("length_mm", Value::from(mm(line.length_nm()))),
            ("outside_mm", Value::from(mm(line.outside_nm()))),
            ("uncoupled_mm", Value::from(mm(line.uncoupled_nm()))),
            ("uncovered_mm", Value::from(mm(line.uncovered_nm()))),
            ("references", Value::Array(references.iter().map(|r| Value::from(r.as_str())).collect())),
            ("ohms_5_50_95", Value::Array([low, middle, high].iter().map(|z| number(z.map(tenth))).collect())),
            (
                "longest_outside",
                line.worst_run.as_ref().map_or(Value::Null, |(length, at, layer, ohms)| {
                    object(vec![
                        ("length_mm", Value::from(mm(*length))),
                        ("position_mm", place(*at)),
                        ("layer", Value::from(layer.value())),
                        ("ohms", number(Some(tenth(*ohms)))),
                    ])
                }),
            ),
            (
                "stations",
                Value::Array(
                    line.stations
                        .iter()
                        .map(|s| {
                            object(vec![
                                ("net", Value::from(s.net.as_str())),
                                ("layer", Value::from(s.layer.value())),
                                ("position_mm", place(s.at)),
                                ("length_mm", Value::from(mm(s.length_nm))),
                                ("width_mm", Value::from(mm(s.width_nm as f64))),
                                ("pair_gap_mm", number(s.pair_gap_nm.map(mm))),
                                ("ohms", number(s.ohms.map(tenth))),
                                ("covered", Value::Bool(s.covered)),
                                (
                                    "faces",
                                    Value::Array(
                                        s.reference
                                            .iter()
                                            .map(|(layer, net)| {
                                                Value::from(format!("{} {net}", layer.value()).as_str())
                                            })
                                            .collect(),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "transitions",
                Value::Array(
                    line.transitions
                        .iter()
                        .map(|t| {
                            object(vec![
                                ("net", Value::from(t.net.as_str())),
                                ("position_mm", place(t.at)),
                                ("layers", Value::Array(t.layers.iter().map(|l| Value::from(l.value())).collect())),
                                ("return_via_mm", number(t.return_via_nm.map(mm))),
                                ("limit_mm", number(t.limit_nm.map(|l| mm(l as f64)))),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]));
    }
    let document = object(vec![
        ("schema", Value::from("copperscript-routed-impedance/v0.1")),
        ("evidence_grade", Value::from("screening")),
        ("pads", Value::Array(pads.iter().map(|pad| pad.to_value()).collect())),
        ("lines", Value::Array(entries)),
    ]);
    Ok((text, document))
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
