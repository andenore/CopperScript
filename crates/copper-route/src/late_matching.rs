//! Length matching after all routing.
//!
//! The critical stage routes each pair without skew bumps, so they take no
//! space from nets still to route. Once the ordinary nets are in, the shorter
//! member of every pair over its `max_skew` is lengthened clear of all
//! finished copper. The longer member never changes, so a pair's
//! `length_match` group cannot get worse; a group that still fails is matched
//! last. A pair without room keeps its legal path and reports its skew.

use indexmap::{IndexMap, IndexSet};

use copper_json::Value;
use copper_pcb::board::{NetRoutingRule, PhysicalBoard, TrackSegment, Via};
use copper_pcb::{Error, Result};
use copper_physical::CopperLayer;

use crate::critical::{CriticalNetResult, CriticalRoutingResult, CriticalRoutingStatus, board_with, track_length};
use crate::critical_match::{Committed, RoutingTuning, Rules, retuned_result, tune_match_groups};
use crate::detailed::DetailedRoutingResult;
use crate::fixed_prefix::AdmittedFixedPrefix;
use crate::pair_tuning::LEFT_TO_LATE_MATCHING;
use crate::progress::{ProgressCallback, emit, int, text};

/// The finding without the track numbers in its message: new copper renumbers
/// the tracks after it, which does not make an old error a new one.
fn unnumbered(finding: &copper_drc::Finding) -> String {
    let mut text = format!("{} {} {:?}", finding.code, finding.nets.join(","), finding.measured_nm);
    let mut previous = "";
    for word in finding.message.split(' ') {
        let index = ["track", "tracks", "and"].contains(&previous) && word.bytes().all(|byte| byte.is_ascii_digit());
        text.push(' ');
        text.push_str(if index { "#" } else { word });
        previous = word;
    }
    text
}

/// Error findings of `board`: how often each occurs, and its message. Skew
/// and match-group findings are what this stage works on, not a reason
/// against its copper.
fn hard_errors(board: &PhysicalBoard) -> Result<IndexMap<String, (usize, String)>> {
    let mut errors: IndexMap<String, (usize, String)> = IndexMap::new();
    for finding in crate::drc_report::run_physical_drc(board, copper_drc::Policy::default())?.findings() {
        if finding.severity == copper_drc::Severity::Error
            && finding.code != "DRC-ROUTE-INCOMPLETE"
            && finding.code != "DRC-LENGTH-MATCH"
        {
            let message = format!("{}: {}", finding.code, finding.message);
            errors.entry(unnumbered(finding)).or_insert((0, message)).0 += 1;
        }
    }
    Ok(errors)
}

fn owned(tracks: &[TrackSegment], net: &str) -> Vec<TrackSegment> {
    tracks.iter().filter(|track| track.net == net).cloned().collect()
}

/// Replaces the tracks of `net` where its first one stood.
fn replace_tracks(tracks: &mut Vec<TrackSegment>, net: &str, new: &[TrackSegment]) {
    let at = tracks.iter().take_while(|track| track.net != net).count();
    tracks.retain(|track| track.net != net);
    tracks.splice(at..at, new.iter().cloned());
}

/// The reference layers whose declared intent covers the pair at each of its
/// shared-reference transitions: bumps must not leave them.
fn covered_references(
    board: &PhysicalBoard,
    pair: (&NetRoutingRule, &NetRoutingRule),
    tracks: &[TrackSegment],
) -> Result<IndexSet<CopperLayer>> {
    let (first, second) = pair;
    let mut covered = IndexSet::new();
    let partners: Vec<&Via> = board.vias.iter().filter(|via| via.net == second.net).collect();
    for via in board.vias.iter().filter(|via| via.net == first.net) {
        let distance = |other: &Via| {
            copper_physical::pyfloat::hypot(
                (via.position.x_nm - other.position.x_nm) as f64,
                (via.position.y_nm - other.position.y_nm) as f64,
            )
        };
        let Some(partner) = partners.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))) else { continue };
        let layers = crate::return_paths::transition_contact_layers(tracks, via);
        let points = [via.position, partner.position];
        if let Some(layer) = crate::return_paths::shared_reference_plane(board, first, second, &layers, &points)?
            && crate::return_paths::pair_reference_intent_covers(board, layer, first.return_via_net.as_deref(), tracks)?
        {
            covered.insert(layer);
        }
    }
    Ok(covered)
}

/// The finished board, with what its checks need.
struct Finished<'a> {
    board: PhysicalBoard,
    /// Its error findings before any new copper.
    errors: IndexMap<String, (usize, String)>,
    prefix: Option<&'a AdmittedFixedPrefix>,
    missing_prefix: (i64, i64),
}

impl Finished<'_> {
    /// Why `trial` is worse than the finished board, if it is.
    fn rejects(&self, trial: &PhysicalBoard) -> Result<Option<String>> {
        if !trial.hard_macros.is_empty()
            && let Err(error) = copper_pcb::hard_macros::validate_hard_macros(trial)
        {
            return match error {
                Error::Value(message) => Ok(Some(message)),
                other => Err(other),
            };
        }
        if let Some(prefix) = self.prefix {
            let missing = prefix.missing_copper_occurrences(trial);
            if missing.0 > self.missing_prefix.0 || missing.1 > self.missing_prefix.1 {
                return Ok(Some("the bumps would replace retained escape copper".to_owned()));
            }
        }
        let known = |key: &String| self.errors.get(key).map_or(0, |(count, _)| *count);
        Ok(hard_errors(trial)?
            .into_iter()
            .find(|(key, (count, _))| *count > known(key))
            .map(|(_, (_, message))| message))
    }
}

/// The bumped shorter member of one pair and its new result, or the reason
/// there is none.
type PairOutcome = std::result::Result<(String, Vec<TrackSegment>, CriticalNetResult), String>;

fn match_pair(finished: &Finished<'_>, rules: &Rules<'_>, original: &CriticalNetResult) -> Result<PairOutcome> {
    let board = &finished.board;
    let pair = [rules[original.nets[0].as_str()], rules[original.nets[1].as_str()]];
    let lanes = pair.map(|rule| owned(&board.tracks, &rule.net));
    let lengths = lanes.each_ref().map(|lane| track_length(&lane.iter().collect::<Vec<_>>()));
    let delta = (lengths[0] - lengths[1]).abs();
    let limit = pair.iter().filter_map(|rule| rule.max_skew_nm).min().unwrap_or(delta);
    let shorter = usize::from(lengths[0] >= lengths[1]);
    let rule = pair[shorter];
    if rule.tuning_amplitude_limit_nm.is_none() {
        return Ok(Err("no tuning_amplitude_limit is declared".to_owned()));
    }
    let both = |lane: &[TrackSegment]| -> Vec<TrackSegment> {
        let lanes = if shorter == 0 { [lane, &lanes[1]] } else { [&lanes[0], lane] };
        lanes.concat()
    };
    let vias: Vec<Via> = board.vias.iter().filter(|via| original.nets.contains(&via.net)).cloned().collect();
    let covered = covered_references(board, (pair[0], pair[1]), &both(&lanes[shorter]))?;
    let mut obstacles = board.clone();
    obstacles.tracks.retain(|track| track.net != rule.net);
    let own_vias = vias.iter().filter(|via| via.net == rule.net).cloned().collect();
    let mut unmatched = original.clone();
    unmatched.assumptions.retain(|item| !item.starts_with(LEFT_TO_LATE_MATCHING));
    let before = retuned_result(board, rules, &unmatched, &both(&lanes[shorter]), &vias, &[]);
    let mut reason = "no clear space for bumps".to_owned();
    let mut found = None;
    crate::pair_terminals::lane_tuning_proposals(
        board,
        &obstacles,
        rule,
        &lanes[shorter],
        own_vias,
        (delta, limit),
        &mut |proposal| {
            let lane = match proposal {
                Ok(lane) => lane,
                Err(why) => {
                    reason = why;
                    return Ok(false);
                }
            };
            let tracks = both(&lane);
            let mut result = retuned_result(board, rules, &unmatched, &tracks, &vias, &[]);
            let worse = result.diagnostics.iter().find(|item| !before.diagnostics.contains(item));
            if let Some(why) = worse.or(result.warnings.iter().find(|item| !before.warnings.contains(item))) {
                reason = why.clone();
                return Ok(false);
            }
            if !covered.is_empty() && covered_references(board, (pair[0], pair[1]), &tracks)? != covered {
                reason = "the bumps would leave the declared reference plane".to_owned();
                return Ok(false);
            }
            let mut trial = board.clone();
            replace_tracks(&mut trial.tracks, &rule.net, &lane);
            if let Some(why) = finished.rejects(&trial)? {
                reason = why;
                return Ok(false);
            }
            result.tuned_length_nm += track_length(&lane.iter().collect::<Vec<_>>()) - lengths[shorter];
            found = Some((rule.net.clone(), lane, result));
            Ok(true)
        },
    )?;
    Ok(found.ok_or(reason))
}

fn status(document: &Value) -> &str {
    document.get("status").and_then(Value::as_str).unwrap_or("")
}

/// Matches the pairs `critical` left over their skew limit on the board of
/// `detailed`, then the failing match groups they belong to. The new copper
/// also replaces the old in the locked boards of the earlier stages
/// (`critical`, `stitched`), which later stages protect as copper of the
/// final board.
pub(crate) fn match_after_routing(
    critical: &mut CriticalRoutingResult,
    stitched: Option<&mut PhysicalBoard>,
    detailed: &mut DetailedRoutingResult,
    prefix: Option<&AdmittedFixedPrefix>,
    on_progress: &mut Option<ProgressCallback<'_>>,
) -> Result<()> {
    // Also the pairs whose bumps the critical stage could not size: the
    // search here sees the real free space. Pairs with an arched member are
    // matched there.
    let corners = crate::arc_corners::corner_policies(&detailed.board);
    let bumps: IndexSet<&str> = detailed
        .board
        .net_routing_rules
        .iter()
        .filter(|rule| rule.tuning_amplitude_limit_nm.is_some() && !corners.contains_key(&rule.net))
        .map(|rule| rule.net.as_str())
        .collect();
    let left = |item: &CriticalNetResult| {
        item.connected
            && item.nets.len() == 2
            && item.nets.iter().all(|net| bumps.contains(net.as_str()))
            && (item.assumptions.iter().any(|note| note.starts_with(LEFT_TO_LATE_MATCHING))
                || item.warnings.iter().any(|note| note.starts_with("pair skew ")))
    };
    let pending: Vec<usize> = (0..critical.nets.len()).filter(|index| left(&critical.nets[*index])).collect();
    if pending.is_empty() {
        return Ok(());
    }
    emit(on_progress, "length_matching", "started", vec![("pairs", int(pending.len() as i64))]);
    let source_rules = detailed.board.net_routing_rules.clone();
    let rules: Rules<'_> = source_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let mut finished = Finished {
        board: detailed.board.clone(),
        errors: hard_errors(&detailed.board)?,
        prefix,
        missing_prefix: prefix.map_or((0, 0), |prefix| prefix.missing_copper_occurrences(&detailed.board)),
    };
    let mut changed: IndexSet<String> = IndexSet::new();
    let mut matched = 0;
    for index in &pending {
        let original = critical.nets[*index].clone();
        let outcome = match_pair(&finished, &rules, &original)?;
        let result = &mut critical.nets[*index];
        let mut reason = Value::Null;
        match outcome {
            Ok((net, lane, revised)) => {
                replace_tracks(&mut finished.board.tracks, &net, &lane);
                changed.insert(net);
                *result = revised;
                matched += 1;
            }
            Err(why) => {
                result.assumptions.retain(|item| !item.starts_with(LEFT_TO_LATE_MATCHING));
                let limit = original.nets.iter().filter_map(|net| rules[net.as_str()].max_skew_nm).min().unwrap_or(0);
                result.warnings.retain(|item| !item.starts_with("pair skew "));
                result.warnings.push(format!("pair skew {} nm exceeds {limit} nm", original.skew_nm));
                reason = text(&why);
            }
        }
        emit(
            on_progress,
            "length_matching",
            "pair",
            vec![
                ("nets", Value::Array(original.nets.iter().map(|net| text(net)).collect())),
                ("skew_before_nm", int(original.skew_nm)),
                ("skew_after_nm", int(critical.nets[*index].skew_nm)),
                ("reason", reason),
            ],
        );
    }
    let pair_nets: IndexSet<String> = pending.iter().flat_map(|index| critical.nets[*index].nets.clone()).collect();
    match_groups(critical, &mut finished, &rules, &pair_nets, &mut changed)?;
    if !changed.is_empty() {
        adopt(critical, stitched, detailed, finished.board, &changed);
    }
    if critical.status != CriticalRoutingStatus::Failed {
        let warned = critical.nets.iter().any(|item| !item.assumptions.is_empty() || !item.warnings.is_empty())
            || critical.match_tuning.iter().any(|item| status(item) == "failed");
        critical.status = if warned { CriticalRoutingStatus::Warning } else { CriticalRoutingStatus::Success };
    }
    critical.routing_fingerprint = crate::critical::fingerprint(
        &critical.global_routing_fingerprint,
        &critical.locked_tracks,
        &critical.locked_vias,
        &critical.nets,
    );
    emit(
        on_progress,
        "length_matching",
        "finished",
        vec![("matched", int(matched)), ("over_limit", int(pending.len() as i64 - matched))],
    );
    Ok(())
}

/// The match groups of the pairs `nets`, on the board with those pairs
/// matched. The critical stage measured them with each short member still short.
fn match_groups(
    critical: &mut CriticalRoutingResult,
    finished: &mut Finished<'_>,
    rules: &Rules<'_>,
    nets: &IndexSet<String>,
    changed: &mut IndexSet<String>,
) -> Result<()> {
    let mut view = finished.board.clone();
    view.match_groups.retain(|group| group.nets.iter().any(|net| nets.contains(net)));
    if view.match_groups.is_empty() {
        return Ok(());
    }
    let mut results = critical.nets.clone();
    let result_index: IndexMap<Vec<String>, usize> =
        results.iter().enumerate().map(|(index, item)| (item.nets.clone(), index)).collect();
    let mut committed: Committed = results
        .iter()
        .filter(|item| item.connected && item.nets.iter().all(|net| rules.contains_key(net.as_str())))
        .map(|item| {
            let tracks = view.tracks.iter().filter(|track| item.nets.contains(&track.net)).cloned().collect();
            let vias = view.vias.iter().filter(|via| item.nets.contains(&via.net)).cloned().collect();
            (item.nets.clone(), tracks, vias)
        })
        .collect();
    let units: IndexSet<String> = committed.iter().flat_map(|(group, _, _)| group.iter().cloned()).collect();
    let base_tracks: Vec<TrackSegment> = view.tracks.iter().filter(|t| !units.contains(&t.net)).cloned().collect();
    let base_vias: Vec<Via> = view.vias.iter().filter(|via| !units.contains(&via.net)).cloned().collect();
    let before = committed.clone();
    let outcomes = tune_match_groups(
        &view,
        rules,
        &base_tracks,
        &base_vias,
        &mut committed,
        &mut results,
        &result_index,
        &RoutingTuning::default(),
    )?;
    let mut tracks = finished.board.tracks.clone();
    let mut lengthened: IndexSet<String> = IndexSet::new();
    for ((group, new, _), (_, old, _)) in committed.iter().zip(&before) {
        if new != old {
            for net in group {
                replace_tracks(&mut tracks, net, &owned(new, net));
                lengthened.insert(net.clone());
            }
        }
    }
    if !lengthened.is_empty() {
        let trial = board_with(&finished.board, &tracks, &finished.board.vias);
        if finished.rejects(&trial)?.is_some() {
            return Ok(());
        }
        finished.board = trial;
        critical.nets = results;
        changed.extend(lengthened);
    }
    for outcome in &outcomes {
        let document = crate::critical_tuning::match_tuning_document(outcome);
        let id = document.get("id").cloned();
        match critical.match_tuning.iter_mut().find(|item| item.get("id").cloned() == id) {
            // Within the limit thanks to the tuning while routing: that record tells more.
            Some(kept) if status(kept) == "tuned" && outcome.status == "within_limit" => {}
            Some(kept) => *kept = document,
            None => critical.match_tuning.push(document),
        }
    }
    Ok(())
}

/// Puts the copper of the `changed` nets of `board` into every stage's board.
fn adopt(
    critical: &mut CriticalRoutingResult,
    stitched: Option<&mut PhysicalBoard>,
    detailed: &mut DetailedRoutingResult,
    board: PhysicalBoard,
    changed: &IndexSet<String>,
) {
    detailed.locked_track_count += board.tracks.len() as i64 - detailed.board.tracks.len() as i64;
    for net in changed {
        let new = owned(&board.tracks, net);
        for tracks in [&mut critical.board.tracks, &mut critical.locked_tracks] {
            replace_tracks(tracks, net, &new);
        }
    }
    if let Some(stitched) = stitched {
        for net in changed {
            replace_tracks(&mut stitched.tracks, net, &owned(&board.tracks, net));
        }
    }
    detailed.board = board;
    detailed.routing_fingerprint =
        crate::detailed::fingerprint(&detailed.global_routing_fingerprint, &detailed.board, &detailed.metrics);
}
