//! `copper state show FILE`: inspect a `copperscript.state` file.
//! `copper state escape FILE [--json] [--array-flow]`: the escape diagnostics, via-site
//! lattice and decoupling-capacitor site refusals of the board a checkpoint
//! holds, without routing.

use std::io::{ErrorKind, Write};
use std::path::Path;

use copper_json::{Dumps, Object, Value, text};
use copper_pcb::board::PhysicalBoard;
use copper_route::decoupling::DecouplerSites;
use copper_route::escape_plan::{EscapeDiagnostics, EscapePlanOptions};
use copper_route::field_channels::{ChannelPlan, PackageChannels};
use copper_route::via_lattice::{BallSiteStatus, LatticeResult, PackageLattice, SiteBlocker};
use copper_state::{StateDocument, StateError, describe};

use crate::commands::{NOT_IMPLEMENTED_EXIT, NOT_IMPLEMENTED_MARKER};
use crate::option_parser::{self, flag};
use crate::pypath;

const USAGE: &str = "usage: copper state [-h] [--json] [--array-flow] {show,escape} file";

/// Site blockers and unsited balls listed per package in the text output.
const LISTED: usize = 10;

fn error(out: &mut dyn Write, message: &str) -> u8 {
    let _ = text::print(out, &format!("STATE ERROR: {message}"));
    2
}

pub fn run(arguments: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let parsed = match option_parser::parse(arguments, &[flag("--json"), flag("--array-flow")]) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(err, "{USAGE}\ncopper state: error: {message}");
            return 2;
        }
    };
    if parsed.flag("--help") {
        if let Some(action) = parsed.positionals.first().filter(|action| ["show", "escape"].contains(&action.as_str()))
        {
            let flags = if action == "escape" { " [--json] [--array-flow]" } else { "" };
            let _ = writeln!(out, "usage: copper state {action} [-h]{flags} file");
            crate::help::action_options(out, "state", action);
            return 0;
        }
        let _ =
            writeln!(out, "{USAGE}\n\ninspect copperscript.state files (routing checkpoints and saved solver inputs)");
        crate::help::options(out, "state");
        return 0;
    }
    let (action, file) = match parsed.positionals.as_slice() {
        [action, file] if action == "show" || action == "escape" => (action.as_str(), file),
        [action, _] => {
            let _ = writeln!(
                err,
                "{USAGE}\ncopper state: error: argument action: invalid choice: '{action}' (choose from show, escape)"
            );
            return 2;
        }
        _ => {
            let _ = writeln!(err, "{USAGE}\ncopper state: error: the following arguments are required: action, file");
            return 2;
        }
    };
    let json = parsed.flag("--json");
    if json && action == "show" {
        let _ = writeln!(err, "{USAGE}\ncopper state: error: --json applies to escape only");
        return 2;
    }
    let array_flow = parsed.flag("--array-flow");
    if array_flow && action == "show" {
        let _ = writeln!(err, "{USAGE}\ncopper state: error: --array-flow applies to escape only");
        return 2;
    }
    let shown = pypath::display(file);
    let bytes = match std::fs::read(Path::new(file)) {
        Ok(bytes) => bytes,
        Err(failure) if failure.kind() == ErrorKind::NotFound => {
            return error(out, &format!("[Errno 2] No such file or directory: {}", pypath::repr(&shown)));
        }
        Err(failure) => return error(out, &failure.to_string()),
    };
    let Ok(document) = std::str::from_utf8(&bytes) else {
        return error(out, "'utf-8' codec can't decode the file");
    };
    // Python reads with universal newlines before parsing.
    let document = document.replace("\r\n", "\n").replace('\r', "\n");
    let document = document.as_str();
    if action == "escape" {
        return escape(document, &shown, json, array_flow, out, err);
    }
    match describe(document, bytes.len() as u64) {
        Ok(summary) => match text::print(out, &Dumps::new().sort_keys(true).dumps(&summary)) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        Err(StateError::NotAStateFile) => error(out, &format!("{shown}: {}", StateError::NotAStateFile)),
        Err(StateError::Json(failure)) => error(out, &failure.python_message(document)),
        Err(other) => error(out, &other.to_string()),
    }
}

/// Why `state escape` stopped: a caught error (printed) or a path not ported yet.
enum Failure {
    Caught(String),
    Pending(String),
}

impl From<copper_pcb::Error> for Failure {
    fn from(error: copper_pcb::Error) -> Self {
        match error {
            copper_pcb::Error::Value(message) => Failure::Caught(message),
            copper_pcb::Error::NotImplemented(what) => Failure::Pending(what),
        }
    }
}

impl From<copper_route::unified_error::Error> for Failure {
    fn from(error: copper_route::unified_error::Error) -> Self {
        match error {
            copper_route::unified_error::Error::Value(message) => Failure::Caught(message),
            copper_route::unified_error::Error::NotImplemented(what) => Failure::Pending(what),
            other => Failure::Caught(other.crash_line()),
        }
    }
}

/// What `copper state escape` reports of one board.
struct Plans {
    board: PhysicalBoard,
    diagnostics: EscapeDiagnostics,
    lattice: LatticeResult,
    decouplers: DecouplerSites,
    channels: ChannelPlan,
}

/// The escape diagnostics, the lattice plan and the decoupler site
/// refusals of the checkpoint's board. With `array_flow` the balls that
/// escape on the surface get no via site, as in a build with that option.
fn plans(document: &str, shown: &str, array_flow: bool) -> Result<Plans, Failure> {
    let state = StateDocument::read(document).map_err(|failure| {
        Failure::Caught(match failure {
            StateError::NotAStateFile => format!("{shown}: {}", StateError::NotAStateFile),
            StateError::DigestMismatch => format!("{shown}: content digest mismatch"),
            StateError::Json(failure) => failure.python_message(document),
            other => other.to_string(),
        })
    })?;
    let board = copper_route::state_codec::checkpoint_board(&state.value)?;
    let options = EscapePlanOptions { array_flow, ..EscapePlanOptions::default() };
    let diagnostics = copper_route::escape_plan::escape_diagnostics(&board, &options)?;
    let surface_balls = copper_route::flow::array_flow_surface_balls(&board, &options)?;
    let (_, lattice) =
        copper_route::flow::plan_board_lattices(&board, surface_balls.as_ref(), options.lattice_band_rings)?;
    let channels = copper_route::field_channels::plan_field_channels(&lattice)?;
    let decouplers = if lattice.lattices.is_empty() {
        DecouplerSites { movable: 0, sited_without: Vec::new(), refusing: Vec::new() }
    } else {
        copper_route::decoupling::decoupler_sites(&board)?
    };
    Ok(Plans { board, diagnostics, lattice, decouplers, channels })
}

fn escape(document: &str, shown: &str, json: bool, array_flow: bool, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let Plans { board, diagnostics, lattice, decouplers, channels } = match plans(document, shown, array_flow) {
        Ok(planned) => planned,
        Err(Failure::Caught(message)) => return error(out, &message),
        Err(Failure::Pending(what)) => {
            let _ = writeln!(err, "copper: {NOT_IMPLEMENTED_MARKER}: state escape ({what})");
            return NOT_IMPLEMENTED_EXIT;
        }
    };
    let printed = if json {
        let mut document = Object::new();
        document.insert("escape".to_owned(), diagnostics.report());
        let mut section: Object = lattice.report().into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
        section.insert("channels".to_owned(), channels.report());
        document.insert("via_lattice".to_owned(), Value::Object(section));
        document.insert("decoupler_sites".to_owned(), decouplers.report());
        text::print(out, &Dumps::new().indent(2).sort_keys(true).dumps(&Value::Object(document)))
    } else {
        text::print(out, &escape_text(&board, &diagnostics, &lattice, &decouplers, &channels))
    };
    if printed.is_ok() { 0 } else { 1 }
}

/// A footprint's short name: no library path, no `.kicad_mod` suffix.
fn short_footprint(name: &str) -> &str {
    let base = name.rsplit(['/', ':']).next().unwrap_or(name);
    base.split(".kicad_mod").next().unwrap_or(base)
}

fn mm(nm: i64) -> String {
    format!("{:.3}", nm as f64 / 1e6)
}

/// One block per ball-grid package, then the board's escape totals.
fn escape_text(
    board: &PhysicalBoard,
    diagnostics: &EscapeDiagnostics,
    lattice: &LatticeResult,
    decouplers: &DecouplerSites,
    channels: &ChannelPlan,
) -> String {
    let mut lines = Vec::new();
    if lattice.lattices.is_empty() {
        lines.push("No ball grid on the board.".to_owned());
    }
    for package in &lattice.lattices {
        package_text(board, diagnostics, package, &mut lines);
        if let Some((_, sited)) = decouplers.sited_without.iter().find(|(name, _)| *name == package.component) {
            lines.push(format!("  without the {} movable decoupling capacitor(s): sited {sited}", decouplers.movable));
        }
        if let Some(planned) = channels.packages.iter().find(|item| item.component == package.component) {
            channel_text(planned, &mut lines);
        }
        lines.push(String::new());
    }
    if !decouplers.refusing.is_empty() {
        let total: usize = decouplers.refusing.iter().map(|(_, sites)| sites).sum();
        let listed: Vec<String> =
            decouplers.refusing.iter().take(LISTED).map(|(name, sites)| format!("{name} {sites}")).collect();
        lines.push(format!(
            "Decoupling capacitors on needed via sites: {} refuse {total} site(s) (top {}: {})",
            decouplers.refusing.len(),
            listed.len(),
            listed.join(", ")
        ));
    }
    let mut overflowing: Vec<&str> =
        diagnostics.clusters.iter().filter(|c| c.overflow() != 0).map(|c| c.component.as_str()).collect();
    overflowing.sort_unstable();
    lines.push(format!(
        "Escape: {} crossing pair(s) between packages; overflowing clusters: {}",
        diagnostics.pairs.iter().map(|pair| pair.crossing_pairs).sum::<i64>(),
        if overflowing.is_empty() { "none".to_owned() } else { overflowing.join(", ") }
    ));
    lines.join("\n")
}

fn package_text(
    board: &PhysicalBoard,
    diagnostics: &EscapeDiagnostics,
    package: &PackageLattice,
    lines: &mut Vec<String>,
) {
    let footprint = board
        .placements
        .iter()
        .find(|pose| pose.reference == package.component)
        .map_or("", |pose| short_footprint(&pose.footprint));
    lines.push(format!("{} ({footprint}), pitch {} mm", package.component, mm(package.pitch_nm)));
    let count = |test: fn(&BallSiteStatus) -> bool| package.coverage.iter().filter(|ball| test(&ball.status)).count();
    let pending = count(|status| matches!(status, BallSiteStatus::Pending(_)));
    lines.push(format!(
        "  connected balls {}: sited {}, pair sites {} ({} pairs), source launches {}, on the surface {}, \
         pending {pending}",
        package.coverage.len(),
        count(|status| matches!(status, BallSiteStatus::Allocated)),
        count(|status| matches!(status, BallSiteStatus::PairSite { .. })),
        package.pair_sites.len() / 2,
        count(|status| matches!(status, BallSiteStatus::ExistingSourceLaunch { .. })),
        count(|status| matches!(status, BallSiteStatus::SurfacePolicy)),
    ));
    let mut reasons: Vec<(String, usize)> = Vec::new();
    for ball in &package.coverage {
        if let BallSiteStatus::Pending(reason) = &ball.status {
            match reasons.iter_mut().find(|(known, _)| known == reason) {
                Some((_, count)) => *count += 1,
                None => reasons.push((reason.clone(), 1)),
            }
        }
    }
    if !reasons.is_empty() {
        reasons.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let parts: Vec<String> = reasons.iter().map(|(reason, count)| format!("{count} {reason}")).collect();
        lines.push(format!("  pending by reason: {}", parts.join(", ")));
    }
    let estimate = diagnostics
        .clusters
        .iter()
        .find(|cluster| cluster.component == package.component)
        .and_then(|cluster| cluster.via_escape.as_ref());
    if let Some(estimate) = estimate {
        lines.push(format!(
            "  through-via estimate: {} signal ball(s) on vias, {} track(s) between two vias ({} mm free), \
             {} layer(s) needed of {} allowed",
            estimate.via_balls,
            estimate.tracks_between_vias,
            mm(estimate.via_channel_nm),
            estimate.via_layers_needed.map_or_else(|| "no count".to_owned(), |needed| needed.to_string()),
            estimate.via_layers.len()
        ));
    }
    if !package.site_blockers.is_empty() {
        lines.push(format!(
            "  site blockers ({}, top {}):",
            package.site_blockers.len(),
            LISTED.min(package.site_blockers.len())
        ));
        for blocker in package.site_blockers.iter().take(LISTED) {
            let footprint =
                blocker.footprint.as_ref().map_or_else(String::new, |name| format!(" ({})", short_footprint(name)));
            lines.push(format!("    {}{footprint}: {} cells, {} balls", blocker.name, blocker.cells, blocker.balls));
        }
    }
    let located: Vec<_> = package
        .coverage
        .iter()
        .filter(|ball| matches!(ball.status, BallSiteStatus::Pending(_)) && !ball.rejections.is_empty())
        .collect();
    if located.is_empty() {
        return;
    }
    lines.push(format!("  unsited balls with refused cells ({} of {}):", LISTED.min(located.len()), located.len()));
    for ball in located.into_iter().take(LISTED) {
        let BallSiteStatus::Pending(reason) = &ball.status else { continue };
        lines.push(format!("    {}.{} {} (ring {}): {reason}", ball.pad.component, ball.pad.pad, ball.net, ball.ring));
        for rejection in &ball.rejections {
            let names: Vec<String> = rejection.blockers.iter().map(blocker_text).collect();
            let by = if names.is_empty() { String::new() } else { format!(" by {}", names.join(", ")) };
            lines.push(format!(
                "      cell ({}, {}) at ({}, {}) mm: {}{by}",
                rejection.cell.0,
                rejection.cell.1,
                mm(rejection.site.x_nm),
                mm(rejection.site.y_nm),
                rejection.reason.as_str()
            ));
        }
    }
}

/// The field channel assignment of one package (E14e, E15): per layer the
/// units with a path and the exits per side, then the units without a path.
fn channel_text(package: &PackageChannels, lines: &mut Vec<String>) {
    if let Some(why) = &package.skipped {
        lines.push(format!("  field channels: not planned ({why})"));
        return;
    }
    for pair in &package.surface_pairs {
        lines.push(format!(
            "  surface pair {} {}: facing {}, at ({}, {}) mm",
            pair.pads.iter().map(|pad| format!("{}.{}", pad.component, pad.pad)).collect::<Vec<_>>().join("/"),
            pair.nets.join("/"),
            pair.facing.unwrap_or("no side"),
            mm(pair.at.x_nm),
            mm(pair.at.y_nm)
        ));
    }
    if package.units.is_empty() {
        return;
    }
    let coupled = package.units.iter().filter(|unit| unit.pair.as_ref().is_some_and(|pair| pair.coupled)).count();
    lines.push(format!(
        "  field channels: {} unit(s), {} with a path; pairs {}, {} with a path ({coupled} coupled); pairs moved by the repair {}",
        package.units.len(),
        package.with_path(),
        package.pairs(),
        package.pairs_with_path(),
        package.repairs
    ));
    for layer in &package.layers {
        let exits: Vec<String> =
            layer.exits.iter().map(|(side, used, available)| format!("{side} {used}/{available}")).collect();
        lines.push(format!(
            "    {}: {} unit(s) with a path ({} pairs); exits used/available {}",
            layer.layer.value(),
            layer.units,
            layer.pairs,
            exits.join(", ")
        ));
    }
    if !package.joint_released.is_empty() {
        lines.push(format!("  joint exits: planned without their target: {}", package.joint_released.join(", ")));
    }
    if let Some(why) = &package.joint_refused {
        lines.push(format!("  joint exits: refused ({why}); the package is planned on its own"));
    }
    // The pair router cannot join two ends whose members leave in opposite order.
    let opposed: Vec<String> = package
        .units
        .iter()
        .filter(|unit| unit.lane_order_agrees == Some(false))
        .map(|unit| format!("{} {}", unit.name(), unit.nets.join("/")))
        .collect();
    if !opposed.is_empty() {
        lines.push(format!(
            "  pairs whose members leave in the opposite order to their other end ({}): {}",
            opposed.len(),
            opposed.join(", ")
        ));
    }
    // Pairs planned from their other end at a facing ball grid (E16).
    for unit in &package.units {
        let Some(joint) = &unit.joint else { continue };
        let place = match (unit.layer, unit.side, joint.offset_nm) {
            (Some(layer), Some(side), Some(offset)) => format!(
                "{} {side}, {} mm from the target{}",
                layer.value(),
                mm(offset),
                if joint.in_order == Some(false) { ", out of order" } else { "" }
            ),
            (Some(layer), Some(side), None) => format!("{} {side}, not the facing side", layer.value()),
            _ => "no path".to_owned(),
        };
        lines.push(format!(
            "  joint exit {} {}: from {} ({}), target {} mm: {place}",
            unit.name(),
            unit.nets.join("/"),
            joint.with,
            joint.basis,
            mm(joint.target_nm)
        ));
    }
    let without: Vec<_> = package.units.iter().filter(|unit| !unit.has_path()).collect();
    if without.is_empty() {
        return;
    }
    lines.push(format!("  units without a path ({}, first {}):", without.len(), LISTED.min(without.len())));
    for unit in without.into_iter().take(LISTED) {
        lines.push(format!(
            "    {} {} (ring {}): {}",
            unit.name(),
            unit.nets.join("/"),
            unit.ring,
            unit.reason.as_deref().unwrap_or("no path")
        ));
        for channel in unit.full.iter().take(4) {
            lines.push(format!("      {}", channel.text()));
        }
    }
}

fn blocker_text(blocker: &SiteBlocker) -> String {
    match blocker {
        SiteBlocker::Pad { net, .. } => format!("{} ({net})", blocker.name()),
        SiteBlocker::Via { at, .. } | SiteBlocker::Track { at, .. } | SiteBlocker::Hole { at } => {
            format!("{} at ({}, {}) mm", blocker.name(), mm(at.0), mm(at.1))
        }
        SiteBlocker::Keepout { .. } => format!("keep-out {}", blocker.name()),
        SiteBlocker::MacroRegion { .. } => format!("macro region {}", blocker.name()),
        SiteBlocker::ZoneReservation { net, .. } => format!("zone {} ({net})", blocker.name()),
        _ => blocker.name(),
    }
}
