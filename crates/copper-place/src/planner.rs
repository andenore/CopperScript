//! The candidate pipeline (`generate_placement_candidates`,
//! `select_placement_candidate`): per seed, analytical placement, rigid
//! clusters, channel replication, legalization, relative repair, refinement,
//! escape spacing, row snapping and decoupling access; then the Pareto
//! frontier of legal candidates.

use std::sync::OnceLock;

use copper_drc::macros::{MacroMaterialization, MacroRejection};
use indexmap::IndexSet;

use copper_pcb::board::{PhysicalBoard, Placement};
use copper_pcb::keepouts::placement_map;
use copper_pcb::{Error, Result};

use crate::clusters::{ClusterPlacement, refine_rigid_clusters, try_place_rigid_clusters};
use crate::escape::EscapeSpacingModel;
use crate::legalize::{Legalized, legalize_with_reservations, local_failure_details};
use crate::metrics::{PlacementMetrics, dominates, placement_metrics};
use crate::options::PlannerOptions;
use crate::refine::{detailed_refine, repair_relative_constraints, spread_escape_components};
use crate::replication::{ReplicationReport, replicate_channels};
use crate::rows::snap_rows;
use crate::scene::{PlacementProgress, Poses, Scene};
use crate::seed::{analytical_place, initial_seed};

/// `PlacementSeedFailure`: a discarded bounded attempt, never a partial placement certificate.
#[derive(Clone, Debug, PartialEq)]
pub struct SeedFailure {
    pub seed: i64,
    pub failed_reference: Option<String>,
    pub accepted_count: i64,
    pub reason: String,
}

/// Inspection-only snapshot of a bounded failed seed. Held poses are not a
/// certified placement; the proposal is the failed component's analytical target.
/// A complete constraint-rejected layout has no unaccepted proposal.
#[derive(Clone, Debug)]
pub struct PlacementFailureDiagnostic {
    pub seed: i64,
    /// Absent when the rejection cannot be attributed to a component.
    pub failed_reference: Option<String>,
    pub accepted: Poses,
    pub proposal: Option<Placement>,
    pub reason: String,
    /// Rejected immutable trial copper for inspection only; never a checkpoint.
    pub physical_rejection: Option<Box<MacroRejection>>,
    /// Compact observation of the failed ordinary local pack; no candidate poses.
    pub bounded_packing: Option<copper_json::Value>,
}

pub type PlacementFailureObserver<'a> = &'a mut dyn FnMut(&PlacementFailureDiagnostic);

/// `PlacementStatistics` (support and package patterns are not implemented).
#[derive(Clone, Debug, PartialEq)]
pub struct Statistics {
    pub analytical_iterations: i64,
    pub exact_repair_count: i64,
    pub relative_repair_count: i64,
    pub refinement_move_count: i64,
    pub refinement_swap_count: i64,
    pub routing_feedback_passes: i64,
    pub failed_seed_attempts: Vec<SeedFailure>,
}

/// `PlacementCandidate`.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub candidate_id: String,
    pub seed: i64,
    pub placements: Vec<Placement>,
    pub metrics: PlacementMetrics,
    pub statistics: Statistics,
}

fn error<T>(message: String) -> Result<T> {
    Err(Error::Value(message))
}

fn repr(text: &str) -> String {
    copper_json::python_str_repr(text)
}

/// The decoupling-access pass (`decoupling.improve_decoupling_placement`):
/// `(bypass_board, refined, phase options) -> (poses, moves)`. It runs the
/// decoupler router, which lives in `copper-route` (a dependent of this crate),
/// so `copper_route::install_hooks` registers it (the routing entry points and
/// the binary call it).
pub type DecouplingPass =
    fn(&PhysicalBoard, &Poses, &PlannerOptions, Option<&mut dyn FnMut(&str)>) -> Result<(Poses, i64)>;

static DECOUPLING_PASS: OnceLock<DecouplingPass> = OnceLock::new();

/// Install the decoupling-access pass; the first registration wins.
pub fn register_decoupling_pass(pass: DecouplingPass) {
    let _ = DECOUPLING_PASS.set(pass);
}

/// `improve_decoupling_placement`: the source checks and early exits; a movable
/// decoupler runs the registered pass on the board at the refined poses.
enum DecouplingPlacement {
    Accepted(Poses, i64),
    Rejected(Box<MacroRejection>),
}

fn improve_decoupling_placement(
    scene: &Scene,
    refined: &Poses,
    options: &PlannerOptions,
) -> Result<DecouplingPlacement> {
    let board = scene.board;
    if board.decoupling_links.is_empty() && board.hard_macros.is_empty() {
        return Ok(DecouplingPlacement::Accepted(refined.clone(), 0));
    }
    let mut fixed: IndexSet<String> = scene.fixed_placements(refined, &options.fixed_references).into_keys().collect();
    fixed.extend(board.rigid_clusters.iter().flat_map(|c| c.members.iter().map(|m| m.reference.clone())));
    for rule in board.via_in_pad_rules.iter().filter(|r| r.rows.is_some()) {
        if !refined.contains_key(&rule.pad.component) {
            return copper_pcb::not_implemented("a via-in-pad array owner without a pose (Python crashes)");
        }
        fixed.insert(rule.pad.component.clone());
    }
    let mut frame = board.clone();
    frame.placements = refined.values().cloned().collect();
    if let MacroMaterialization::Rejected(rejection) = copper_drc::macros::try_materialize_hard_macros(frame)? {
        return Ok(DecouplingPlacement::Rejected(rejection));
    }
    if board.decoupling_links.is_empty()
        || options.decoupling_placement_trials == 0
        || board.decoupling_links.iter().all(|link| fixed.contains(&link.capacitor.component))
    {
        return Ok(DecouplingPlacement::Accepted(refined.clone(), 0));
    }
    let Some(pass) = DECOUPLING_PASS.get() else {
        return copper_pcb::not_implemented(
            "decoupling-access placement without the decoupler router (call copper_route::install_hooks first)",
        );
    };
    let mut bypass_board = board.clone();
    bypass_board.placements = board.placements.iter().map(|p| refined[&p.reference].clone()).collect();
    let mut observe = |stage: &str| scene.progress(stage);
    let (poses, moves) =
        pass(&bypass_board, refined, options, if scene.observed() { Some(&mut observe) } else { None })?;
    Ok(DecouplingPlacement::Accepted(poses, moves))
}

/// `generate_placement_candidates`: a deterministic Pareto frontier of legal candidates.
pub fn generate_placement_candidates(board: &PhysicalBoard, options: &PlannerOptions) -> Result<Vec<Candidate>> {
    generate_placement_candidates_with_progress(board, options, None)
}

/// `generate_placement_candidates(progress=)`: `progress(stage, seed, seed_count)`
/// observes each seed's phases.
pub fn generate_placement_candidates_with_progress<'a>(
    board: &'a PhysicalBoard,
    options: &PlannerOptions,
    progress: Option<PlacementProgress<'a>>,
) -> Result<Vec<Candidate>> {
    generate_placement_candidates_with_diagnostics(board, options, progress, None)
}

/// Observe the deepest bounded failure only when the complete search fails.
/// Discarded seeds remain statistics of successful candidates, not artifacts.
pub fn generate_placement_candidates_with_diagnostics<'a>(
    board: &'a PhysicalBoard,
    options: &PlannerOptions,
    progress: Option<PlacementProgress<'a>>,
    on_failure: Option<PlacementFailureObserver<'_>>,
) -> Result<Vec<Candidate>> {
    // Every reader of the ablated features runs inside this call, on this
    // thread or on seed workers that inherit its switches.
    options.ablation.apply(|| candidates_with_diagnostics(board, options, progress, on_failure))
}

fn candidates_with_diagnostics<'a>(
    board: &'a PhysicalBoard,
    options: &PlannerOptions,
    progress: Option<PlacementProgress<'a>>,
    mut on_failure: Option<PlacementFailureObserver<'_>>,
) -> Result<Vec<Candidate>> {
    if !board.tracks.is_empty() || !board.vias.is_empty() {
        return error(
            "placement planning requires an unrouted board; existing copper cannot be moved safely".to_owned(),
        );
    }
    let scene = Scene::new(board, options.policy()).with_progress(progress);
    let placements = placement_map(board);
    let mut unknown: Vec<&String> = options.fixed_references.iter().filter(|r| !placements.contains_key(*r)).collect();
    unknown.sort();
    if let Some(first) = unknown.first() {
        return error(format!("fixed placement references unknown component {}", repr(first)));
    }
    // Diagnose contradictory source/session locks before any soft phase.
    let all_fixed = scene.fixed_placements(&placements, &options.fixed_references);
    let fixed_poses: Poses = all_fixed
        .iter()
        .filter(|(r, _)| {
            options.fixed_references.contains(*r)
                || scene.rule(r).is_some_and(|rule| rule.fixed_rotation_degrees.is_some())
        })
        .map(|(r, p)| (r.clone(), p.clone()))
        .collect();
    let violations = scene.violations(&fixed_poses)?;
    if !violations.is_empty() {
        let messages: Vec<String> = violations.into_iter().map(|v| v.message).collect();
        return error(format!("conflicting fixed placement constraints: {}", messages.join("; ")));
    }
    let mut conflicts: Vec<String> = Vec::new();
    for corridor in scene.checker.reserved_corridors()? {
        let mut references: Vec<&String> = all_fixed.keys().collect();
        references.sort();
        for reference in references {
            if corridor.terminal_references.contains(reference) {
                continue;
            }
            let pose = &all_fixed[reference];
            if copper_drc::legality::keepout_blocks(board, &corridor.keepout, pose, &scene.polygon(pose)) {
                conflicts.push(format!(
                    "reserved corridor {} for differential pair {}/{} overlaps fixed component {}; move {reference} \
                     out of the corridor or remove reserve_corridor from the pair's routing profile",
                    repr(&corridor.keepout.name),
                    corridor.nets.0,
                    corridor.nets.1,
                    repr(reference)
                ));
            }
        }
    }
    if !conflicts.is_empty() {
        return error(conflicts.join("; "));
    }
    // Fully specified poses cannot be repaired by the analytical pass.
    let mut accepted = Poses::new();
    let mut references: Vec<&String> = fixed_poses.keys().collect();
    references.sort();
    for reference in references {
        let pose = &fixed_poses[reference];
        if !scene.legal(pose, &accepted)? {
            let mut blockers = Vec::new();
            if scene.legal(pose, &Poses::new())? {
                for (other, held) in &accepted {
                    let single: Poses = [(other.clone(), held.clone())].into_iter().collect();
                    if !scene.legal(pose, &single)? {
                        blockers.push(other.clone());
                    }
                }
            }
            let suffix =
                if blockers.is_empty() { String::new() } else { format!("; fixed blockers: {}", blockers.join(", ")) };
            return error(format!(
                "fixed component {} violates board, keepout, region, or clearance constraints{suffix}",
                repr(reference)
            ));
        }
        accepted.insert(reference.clone(), pose.clone());
    }
    let seeds = options.seed_count.unwrap_or(2.max(options.candidate_count));
    let mut attempts: Vec<Candidate> = Vec::new();
    let mut closest_rejected: Option<(i64, i64, Poses)> = None;
    let mut failures: Vec<SeedFailure> = Vec::new();
    let mut diagnostic: Option<PlacementFailureDiagnostic> = None;
    let mut physical_diagnostic: Option<PlacementFailureDiagnostic> = None;
    let mut remember = |seed, failure: &crate::legalize::LegalizationFailure, targets: &Poses| {
        if on_failure.is_some()
            && diagnostic.as_ref().is_none_or(|previous| failure.accepted.len() > previous.accepted.len())
        {
            diagnostic = Some(PlacementFailureDiagnostic {
                seed,
                failed_reference: Some(failure.failed_reference.clone()),
                accepted: failure.accepted.clone(),
                proposal: targets.get(&failure.failed_reference).cloned(),
                reason: failure.message.clone(),
                physical_rejection: None,
                bounded_packing: failure.bounded_packing.clone(),
            });
        }
    };
    let outcomes = seed_outcomes(&scene, &placements, options, seeds)?;
    for (seed, outcome) in (0..seeds).zip(outcomes) {
        match outcome {
            SeedOutcome::LegalizationFailed { failure, targets } => {
                remember(seed, &failure, &targets);
                failures.push(SeedFailure {
                    seed,
                    failed_reference: Some(failure.failed_reference),
                    accepted_count: failure.accepted.len() as i64,
                    reason: failure.message,
                });
            }
            SeedOutcome::ConstraintsRejected { penalty, poses } => {
                if closest_rejected.as_ref().is_none_or(|(best, _, _)| penalty < *best) {
                    closest_rejected = Some((penalty, seed, poses));
                }
            }
            SeedOutcome::MacroRejected { rejection, poses } => {
                let reason = rejection.message();
                let reference = rejection.failed_reference().map(str::to_owned);
                failures.push(SeedFailure {
                    seed,
                    failed_reference: reference.clone(),
                    accepted_count: poses.len() as i64,
                    reason: reason.clone(),
                });
                if physical_diagnostic.is_none() {
                    physical_diagnostic = Some(PlacementFailureDiagnostic {
                        seed,
                        failed_reference: reference,
                        accepted: poses,
                        proposal: None,
                        reason,
                        physical_rejection: Some(rejection),
                        bounded_packing: None,
                    });
                }
            }
            SeedOutcome::Candidate { poses, metrics, statistics } => attempts.push(Candidate {
                candidate_id: format!("candidate-{seed:02}"),
                seed,
                placements: board.placements.iter().map(|p| poses[&p.reference].clone()).collect(),
                metrics,
                statistics,
            }),
        }
    }
    if attempts.is_empty() {
        let mut message = "no legal placement candidate satisfies all represented physical constraints".to_owned();
        if let Some((_, seed, poses)) = &closest_rejected {
            let details = local_failure_details(&scene, poses, options)?;
            if !details.is_empty() {
                message.push_str(&format!("; {details}"));
            }
            // Keep the same lowest-penalty complete rejection used by the error.
            // It is deeper than a bounded partial failure, but is never certified.
            if on_failure.is_some() {
                diagnostic = Some(rejected_layout_diagnostic(&scene, *seed, poses, details)?);
            }
        }
        if !failures.is_empty() {
            let best = failures.iter().min_by_key(|f| (-f.accepted_count, f.seed)).expect("failures");
            let attempts: Vec<String> = failures
                .iter()
                .map(|f| {
                    let location = f.failed_reference.as_deref().unwrap_or("unattributed failure");
                    format!("seed {}: {} after {} accepted placements", f.seed, location, f.accepted_count)
                })
                .collect();
            message.push_str(&format!("; {}; bounded seed attempts: {}", best.reason, attempts.join("; ")));
        }
        if let Some(physical) = physical_diagnostic
            && diagnostic.as_ref().is_none_or(|old| {
                physical.accepted.len() > old.accepted.len()
                    || (physical.accepted.len() == old.accepted.len() && physical.seed < old.seed)
            })
        {
            diagnostic = Some(physical);
        }
        if let (Some(observer), Some(diagnostic)) = (&mut on_failure, &diagnostic) {
            observer(diagnostic);
        }
        return error(message);
    }
    if !failures.is_empty() {
        for candidate in &mut attempts {
            candidate.statistics.failed_seed_attempts = failures.clone();
        }
    }
    let mut frontier: Vec<Candidate> = attempts
        .iter()
        .enumerate()
        .filter(|(index, candidate)| {
            !attempts
                .iter()
                .enumerate()
                .any(|(other, item)| other != *index && dominates(&item.metrics, &candidate.metrics))
        })
        .map(|(_, candidate)| candidate.clone())
        .collect();
    frontier.sort_by_key(|c| (c.metrics.quality_vector(), c.seed));
    scene.progress_at("finished", seeds, seeds);
    frontier.truncate(options.candidate_count as usize);
    Ok(frontier)
}

/// One seed's pipeline from its initial seed: analytical placement,
/// [`run_seed`], and the unreplicated rerun when replication made it worse.
fn seed_outcome(
    scene: &Scene,
    placements: &Poses,
    options: &PlannerOptions,
    spacing: &EscapeSpacingModel,
    seed: i64,
    seeds: i64,
) -> Result<SeedOutcome> {
    scene.progress_at("analytical", seed, seeds);
    let continuous = initial_seed(scene, placements, options, seed)?;
    let continuous = analytical_place(scene, &continuous, options, spacing)?;
    let (mut outcome, replication) = run_seed(scene, placements, &continuous, options, spacing, seed, true)?;
    if let Some(mut report) = replication {
        // A replicated seed must not be worse on the hard terms than the
        // unreplicated path: when it failed, or its replicated members
        // take part in an escape deficit, run the seed without
        // replication and keep that result if it is better.
        let attributable = match &outcome {
            SeedOutcome::Candidate { poses, .. } => spacing
                .channels(poses, false)
                .iter()
                .filter(|c| report.members.contains(&c.left) || report.members.contains(&c.right))
                .map(|c| c.deficit_nm())
                .sum::<i64>(),
            _ => 0,
        };
        let failed = !matches!(outcome, SeedOutcome::Candidate { .. });
        // A net over its length budget is a hard term of the final ranking
        // too (`quality_vector`), so it also asks for the comparison, beyond
        // the band that makes two escape deficits a tie: a micrometre of
        // estimated excess is no reason to give up a whole set of copies.
        let over_budget = matches!(&outcome, SeedOutcome::Candidate { metrics, .. } if metrics.length_budget_excess_nm >= ESCAPE_TIE_NM);
        if !report.members.is_empty() && (failed || attributable > 0 || over_budget) {
            scene.progress("channel_replication_check");
            let (plain, _) = run_seed(scene, placements, &continuous, options, spacing, seed, false)?;
            let reason = match (&outcome, &plain) {
                (SeedOutcome::Candidate { metrics: kept, .. }, SeedOutcome::Candidate { metrics: other, .. }) => {
                    // The first two terms of the final ranking: constraint
                    // penalty with length-budget excess, then escape deficit.
                    let hard = |m: &PlacementMetrics| {
                        [m.constraint_penalty_nm + m.length_budget_excess_nm, m.escape_channel_deficit_nm]
                    };
                    let (a, b) = (hard(other), hard(kept));
                    if a[0] < b[0]
                        && (other.constraint_penalty_nm < kept.constraint_penalty_nm || b[0] - a[0] >= ESCAPE_TIE_NM)
                    {
                        Some(format!(
                            "constraint penalty and length-budget excess {} nm replicated against {} nm unreplicated",
                            b[0], a[0]
                        ))
                    } else {
                        let tied = other.constraint_penalty_nm == kept.constraint_penalty_nm
                            && (b[0] - a[0]).abs() < ESCAPE_TIE_NM;
                        (tied && b[1] - a[1] >= ESCAPE_TIE_NM)
                            .then(|| format!("escape deficit {} nm replicated against {} nm unreplicated", b[1], a[1]))
                    }
                }
                (_, SeedOutcome::Candidate { .. }) => Some("the replicated seed found no legal candidate".to_owned()),
                _ => None,
            };
            if let Some(reason) = reason {
                report.report.unreplicated = Some(reason);
                for set in &mut report.report.sets {
                    set.fallen_back += set.applied;
                    set.applied = 0;
                }
                outcome = plain;
            } else if failed {
                // Neither path found a candidate: report today's failure.
                outcome = plain;
            }
        }
        if let SeedOutcome::Candidate { metrics, .. } = &mut outcome {
            metrics.structure.repeats.replication = report.report;
        }
    }
    Ok(outcome)
}

thread_local! {
    static SEQUENTIAL_SEEDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test hook, not a user option: run `f` with this thread's seeds run one
/// after another on it, as before seeds ran on worker threads.
#[doc(hidden)]
pub fn with_sequential_seeds<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            SEQUENTIAL_SEEDS.with(|sequential| sequential.set(self.0));
        }
    }
    let _restore = Restore(SEQUENTIAL_SEEDS.with(|sequential| sequential.replace(true)));
    f()
}

/// Stack of a seed worker thread, as the `copper` binary gives its command
/// thread: the placement pipeline is deep in unoptimized builds.
const SEED_STACK_BYTES: usize = 64 * 1024 * 1024;

/// A stage observer on a worker thread: forwards `(stage, seed, seed_count)`
/// to the calling thread, which owns the real observer.
struct ForwardStages(std::sync::mpsc::Sender<(String, i64, i64)>);

impl crate::scene::StageSink for ForwardStages {
    fn stage(&self, stage: &str, seed: i64, seed_count: i64) {
        let _ = self.0.send((stage.to_owned(), seed, seed_count));
    }
}

/// Every seed's outcome, in seed order. Seeds are independent: each starts
/// from the same source poses with its own seed number, and nothing one seed
/// computes reaches another (a scene's caches only memoise functions of the
/// board and the poses asked about). So they run on worker threads, at most
/// one per available core, each with its own scene, and the outcomes are
/// those of running the seeds one after another. An error is the one the
/// first failing seed in seed order gives. Stage progress is forwarded to
/// `scene`'s observer on this thread as it happens, so the events of
/// different seeds interleave (each names its seed).
fn seed_outcomes(scene: &Scene, placements: &Poses, options: &PlannerOptions, seeds: i64) -> Result<Vec<SeedOutcome>> {
    let count = usize::try_from(seeds).unwrap_or(0);
    let workers = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get).min(count);
    if workers <= 1 || SEQUENTIAL_SEEDS.with(std::cell::Cell::get) {
        let spacing = EscapeSpacingModel::new(scene, options.escape_margin_nm, options.escape_transit_lanes)?;
        return (0..seeds).map(|seed| seed_outcome(scene, placements, options, &spacing, seed, seeds)).collect();
    }
    // The structure and density test hooks are thread-local; the workers inherit this thread's.
    let replication = crate::replication::channel_replication_enabled();
    let rows = crate::structure::row_structure_enabled();
    let spreading = crate::density::density_spreading_enabled();
    let observed = scene.observed();
    let board = scene.board;
    let next = std::sync::atomic::AtomicUsize::new(0);
    // After an error no worker claims another seed: the seeds before it are
    // all claimed already, so the first error in seed order is still found.
    let failed = std::sync::atomic::AtomicBool::new(false);
    let mut results: Vec<Option<Result<SeedOutcome>>> = (0..count).map(|_| None).collect();
    std::thread::scope(|scope| {
        let (sender, receiver) = std::sync::mpsc::channel::<(String, i64, i64)>();
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let sink = ForwardStages(sender.clone());
                let (next, failed) = (&next, &failed);
                std::thread::Builder::new()
                    .name("placement-seed".to_owned())
                    .stack_size(SEED_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        let work = || {
                            let local = Scene::new(board, options.policy()).with_progress(if observed {
                                Some(&sink)
                            } else {
                                None
                            });
                            let spacing =
                                EscapeSpacingModel::new(&local, options.escape_margin_nm, options.escape_transit_lanes);
                            let mut done: Vec<(usize, Result<SeedOutcome>)> = Vec::new();
                            loop {
                                if failed.load(std::sync::atomic::Ordering::SeqCst) {
                                    break;
                                }
                                let index = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                if index >= count {
                                    break;
                                }
                                let outcome = match &spacing {
                                    Ok(spacing) => {
                                        seed_outcome(&local, placements, options, spacing, index as i64, seeds)
                                    }
                                    Err(error) => Err(error.clone()),
                                };
                                if outcome.is_err() {
                                    failed.store(true, std::sync::atomic::Ordering::SeqCst);
                                }
                                done.push((index, outcome));
                            }
                            done
                        };
                        let work = || if spreading { work() } else { crate::density::without_density_spreading(work) };
                        let work = || if rows { work() } else { crate::structure::without_row_structure(work) };
                        if replication { work() } else { crate::replication::without_channel_replication(work) }
                    })
                    .expect("a placement seed worker starts")
            })
            .collect();
        drop(sender);
        for (stage, seed, seed_count) in receiver {
            scene.progress_at(&stage, seed, seed_count);
        }
        for handle in handles {
            match handle.join() {
                Ok(done) => {
                    for (index, outcome) in done {
                        results[index] = Some(outcome);
                    }
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    let mut outcomes = Vec::with_capacity(count);
    for outcome in results {
        // Only seeds after an error can be missing.
        outcomes.push(outcome.expect("every seed before an error ran")?);
    }
    Ok(outcomes)
}

/// Escape-deficit differences below this are ties when a replicated seed is
/// compared with its unreplicated run (`metrics::meaningfully_better`'s band).
const ESCAPE_TIE_NM: i64 = 100_000;

/// The end of one seed's pipeline.
#[allow(clippy::large_enum_variant)]
enum SeedOutcome {
    Candidate {
        poses: Poses,
        metrics: PlacementMetrics,
        statistics: Statistics,
    },
    /// Rigid-cluster or ordinary legalization exhausted its budget; `targets`
    /// are the analytical targets it worked from.
    LegalizationFailed {
        failure: crate::legalize::LegalizationFailure,
        targets: Poses,
    },
    /// A complete layout with a constraint penalty or illegal geometry.
    ConstraintsRejected {
        penalty: i64,
        poses: Poses,
    },
    MacroRejected {
        rejection: Box<MacroRejection>,
        poses: Poses,
    },
}

/// What channel replication did in a seed.
struct SeedReplication {
    report: ReplicationReport,
    members: IndexSet<String>,
}

/// One seed from its analytical placement: rigid clusters, channel
/// replication (when `replicate`), legalization, relative repair, refinement,
/// cluster refinement, escape spacing, row snapping and decoupling access.
#[allow(clippy::too_many_arguments)]
fn run_seed(
    scene: &Scene,
    placements: &Poses,
    continuous: &Poses,
    options: &PlannerOptions,
    spacing: &EscapeSpacingModel,
    seed: i64,
    replicate: bool,
) -> Result<(SeedOutcome, Option<SeedReplication>)> {
    scene.progress("legalization");
    let (continuous, seeded_original, phase, reservations) =
        match try_place_rigid_clusters(scene, continuous, placements, options, spacing)? {
            ClusterPlacement::Placed(targets, original, phase, reservations) => {
                (targets, original, phase, reservations)
            }
            ClusterPlacement::Failed(failure) => {
                scene.progress("legalization_failed");
                let targets = continuous.clone();
                return Ok((SeedOutcome::LegalizationFailed { failure, targets }, None));
            }
        };
    // Replicated channels are locked like rigid-cluster members; the hubs and
    // leftovers get fresh analytical targets against them.
    let (continuous, seeded_original, phase, replication) = match if replicate {
        replicate_channels(scene, &continuous, &seeded_original, &reservations, &phase, spacing)?
    } else {
        None
    } {
        Some(replicated) if !replicated.members.is_empty() => {
            let targets = analytical_place(scene, &replicated.targets, &replicated.phase, spacing)?;
            let replication = SeedReplication { report: replicated.report, members: replicated.members };
            (targets, replicated.original, replicated.phase, Some(replication))
        }
        Some(replicated) => (
            continuous,
            seeded_original,
            phase,
            Some(SeedReplication { report: replicated.report, members: IndexSet::new() }),
        ),
        None => (continuous, seeded_original, phase, None),
    };
    // Escape spacing runs with the source options (rigid members are not
    // locked there); replicated members are added to them.
    let unit_options = match &replication {
        Some(replicated) if !replicated.members.is_empty() => {
            let mut locked = options.clone();
            locked.fixed_references.extend(replicated.members.iter().cloned());
            locked
        }
        _ => options.clone(),
    };
    let (legalized, exact_repairs) =
        match legalize_with_reservations(scene, &continuous, &seeded_original, &reservations, &phase, spacing, seed)? {
            Legalized::Placed(poses, repairs) => (poses, repairs),
            Legalized::Failed(failure) => {
                scene.progress("legalization_failed");
                return Ok((SeedOutcome::LegalizationFailed { failure, targets: continuous }, replication));
            }
        };
    scene.progress("relative_repair");
    let (legalized, relative_before) = repair_relative_constraints(scene, &legalized, &phase, spacing)?;
    scene.progress("refinement");
    let refined = detailed_refine(scene, &legalized, &phase, spacing)?;
    let (mut moves, swaps, feedback_passes) = (refined.moves, refined.swaps, refined.feedback_passes);
    scene.progress("relative_repair");
    let (refined, relative_after) = repair_relative_constraints(scene, &refined.placements, &phase, spacing)?;
    // A bounded relative repair can leave an infeasible seed; keep it as diagnostic evidence.
    let penalty = scene.penalty(&refined)?;
    if penalty != 0 || !scene.checker.placement_solution_is_legal(&refined)? {
        scene.progress("constraints_rejected");
        return Ok((SeedOutcome::ConstraintsRejected { penalty, poses: refined }, replication));
    }
    scene.progress("cluster_refinement");
    let (refined, cluster_moves) = refine_rigid_clusters(scene, &refined, options, spacing)?;
    moves += cluster_moves;
    scene.progress("escape_spacing");
    let (refined, spacing_moves) = spread_escape_components(scene, &refined, &unit_options, spacing)?;
    moves += spacing_moves;
    // Rows snap after escape spacing, which they may not undo (the escape
    // deficit is an acceptance term), and before decoupling access, so its
    // access check and macro materialization see the final ordinary poses.
    // Decoupling access moves only decoupling capacitors, which row snapping leaves alone.
    let snapped = snap_rows(scene, &refined, &phase, spacing)?;
    moves += snapped.snapped_sets;
    let refined = snapped.placements;
    scene.progress("decoupling_access");
    let (refined, bypass_moves) = match improve_decoupling_placement(scene, &refined, &phase)? {
        DecouplingPlacement::Accepted(poses, moves) => (poses, moves),
        DecouplingPlacement::Rejected(rejection) => {
            scene.progress("macro_physical_rejected");
            return Ok((SeedOutcome::MacroRejected { rejection, poses: refined }, replication));
        }
    };
    moves += bypass_moves;
    if options.support_pattern_trials != 0 {
        scene.progress("support_patterns");
        return copper_pcb::not_implemented("support-pattern placement trials");
    }
    if options.package_support_trials != 0 {
        return copper_pcb::not_implemented("package-support placement trials");
    }
    scene.progress("metrics");
    let metrics = placement_metrics(scene, &refined, options, spacing)?;
    if metrics.constraint_penalty_nm != 0 || !scene.checker.placement_solution_is_legal(&refined)? {
        let penalty = metrics.constraint_penalty_nm;
        return Ok((SeedOutcome::ConstraintsRejected { penalty, poses: refined }, replication));
    }
    let statistics = Statistics {
        analytical_iterations: options.analytical_iterations,
        exact_repair_count: exact_repairs,
        relative_repair_count: relative_before + relative_after,
        refinement_move_count: moves,
        refinement_swap_count: swaps,
        routing_feedback_passes: feedback_passes,
        failed_seed_attempts: Vec::new(),
    };
    Ok((SeedOutcome::Candidate { poses: refined, metrics, statistics }, replication))
}

fn rejected_layout_diagnostic(
    scene: &Scene,
    seed: i64,
    poses: &Poses,
    details: String,
) -> Result<PlacementFailureDiagnostic> {
    let violations = scene.violations(poses)?;
    let mut reference = violations.iter().flat_map(|v| v.references.iter()).find(|r| poses.contains_key(*r)).cloned();
    if reference.is_none() {
        let keepouts = copper_pcb::keepouts::resolved_cluster_keepouts(scene.board, poses);
        let mut references: Vec<&String> = poses.keys().collect();
        references.sort();
        for candidate in references {
            if !scene.checker.legal(&poses[candidate], &crate::scene::without(poses, candidate), Some(&keepouts))? {
                reference = Some(candidate.clone());
                break;
            }
        }
    }
    Ok(PlacementFailureDiagnostic {
        seed,
        // Global inventory or rigid/fixed invariants need not identify one illegal pose.
        failed_reference: reference,
        accepted: poses.clone(),
        proposal: None,
        reason: format!("complete layout rejected by final placement constraints; {details}"),
        physical_rejection: None,
        bounded_packing: None,
    })
}

/// `select_placement_candidate`: the best quality vector, then the lowest seed.
pub fn select_placement_candidate(candidates: &[Candidate]) -> Result<&Candidate> {
    candidates
        .iter()
        .min_by_key(|c| (c.metrics.quality_vector(), c.seed))
        .ok_or_else(|| Error::Value("cannot select from an empty candidate set".to_owned()))
}
