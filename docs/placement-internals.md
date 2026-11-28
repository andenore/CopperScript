# Placement contracts

These are implemented planner rules. Public commands and report interpretation
are in [layout workflow](layout-workflow.md); pending improvements are in the
[routing open work](routing.md#open-work). No board-specific coordinates belong in
the shared placer.

## Directional escape spacing

1. Build orientation/side-aware access profiles from actual physical pad shapes
   and package/courtyard envelopes. Count connected SMD pads, including power
   and ground. Through-hole pads already have a layer transition. Unconnected
   pads remain obstacles but do not demand an escape. No 32-pad cutoff.
2. Assign demand to the nearest facing package side. Estimate via-bank rows from
   tangential pad span and the stricter of copper-via and drill pitches. Permit
   bounded lateral staggering by one via pitch at each end of that span, capped
   by the package-side envelope; do not assume unlimited spreading. Use
   actual net widths/clearances, via dimensions, allowed layers, dedicated-plane
   policy and zero-via restrictions. Do not divide surface escape demand by the
   number of copper layers; those vias still need physical landing space.
3. Score only overlapping, facing same-side envelopes. Budget the two sides'
   demanded access depth, a configurable transit lane and placement margin.
   A blocker need not itself be a dense IC. Two-terminal passives do not demand
   their own via banks but still obstruct other packages. Close companions are
   exempt within their proximity unit; rigid macro interiors are exempt because
   they have their own fixed geometry. Other constrained IC pairs still report
   an unmet channel if their constraint prevents relief.
4. Prioritize channel deficit ahead of HPWL in local and final candidate scores.
   Preserve hard legality and relative constraints. Spacing is a soft heuristic:
   fixed or crowded designs may retain a deficit, but must expose it as a
   warning with component pair, direction and measured/target gap.
5. Translate whole rigid/proximity units, including decouplers, in bounded
   deficit-derived grid steps into unused material. Recheck complete legality
   and non-increasing coarse congestion before accepting a move. Preserve fixed
   poses and macro rotations. No example references or coordinates in the compiler.
   Score proposals before complete geometric validation, so non-improving
   trials do not repeat the full-board checks. Every selected move still
   receives complete legality validation. Progress identifies the active
   escape unit during this bounded stage.
6. Keep joint ordinary/critical/GND package-access preflight before area routing.
   A zero heuristic deficit is not proof that both packages can escape: only
   actual reserved geometry and existing native acceptance gates establish that.

Default margin is 0.5 mm per demanding side and one transit lane. Dimensions,
lane count and bounded spreading passes/movement are planner options, not
global fabrication limits. Rotate/mirror profiles with the actual footprint,
including already supported 45-degree poses. Profiles are cached within a
board-bound model; new board/rule snapshots get new models. Keep only the latest
XY pose/pair result in incremental caches so placement trials do not accumulate
an unbounded position history.

Cross-component drill checks first compare cached geometric envelopes containing
the actual lands, drills and courtyard. Distant envelopes skip narrow geometry;
nearby pairs retain the same checks on both faces. The cache contains geometry,
not a placement acceptance decision, and includes the exact footprint and pose.

## Basis and limits

The floorplanning-before-escape principle is consistent with
[TI's PCB escape-routing guide](https://www.ti.com/lit/an/sprad13a/sprad13a.pdf).
Its BGA-specific patterns are not copied into LQFP/LGA algorithms. Existing
clearance, mechanical and package-access checks remain authoritative. The
axis-projected model is deliberately conservative at diagonal/corner channels;
it does not solve exact pin-access allocation, SI, impedance or power integrity.

## Supply-domain placement

Supply-net membership and source-pad identity form a derived physical planning
view. Nets, rather than voltage labels, identify domains: switched/filtered
same-voltage nets remain distinct. Multi-domain components participate in each
group. Domain compactness/distribution is a configurable soft objective; locks,
mechanical legality, proximity and escape access remain authoritative.

## Algorithm choices

Ordinary legalization orders components by authored placement priority, weighted
connection degree, then body area. Automatically derived hierarchy groups do
not add their priority or all-to-all clique weight to those ordering keys:
placing a component inside a logical module must not alone give it first claim
on board space over a larger root component. Authored group/component priorities
and other physical grouping hints retain their existing effect. Hierarchy still
contributes unchanged to analytical seeds, group forces, pose-ranking adjacency
and spread metrics. Relative units remain scheduled together, and fixed/rigid
geometry, legal poses and bounded repair allowances are unchanged.

For a pin-relative member whose companions are not placed yet, ordinary-grid
legalization retains nearest-first search for three quarters of its existing
raw probe allowance. If that prefix has no legal pose, the remaining allowance
samples the unused position domain evenly, retaining every allowed orientation
at each sampled site. Small domains keep their complete original ordering.
If a complete orientation cycle exceeds the raw allowance, retain the original
bounded ordinary prefix instead of dropping all candidates.
Nearby successes skip the distant samples; anchored companion searches keep
their existing relative neighbourhoods. The `legalize_wide:REFERENCE` progress
event identifies this bounded coverage. This changes proposals only: exact
geometry, subsequent companion placement and complete relative checks still
decide acceptance. A free site for an IC alone does not certify its bypass unit.

Fanout precedes area routing. Critical pairs retain specialized routing and
ground/power contacts participate in the same negotiated package-access gate.
Branch checkpoints retain a legal tentative tree only as repair input; local
blocker removal stays transactional, with the safe incumbent kept on failure.
These follow the fanout/per-connection/local-repair sequencing documented by
[Freerouting](https://github.com/freerouting/freerouting/blob/master/docs/architecture.md#routing-algorithm).

Domain placement uses normalized supply-terminal distance to each domain's
sources (or centroid when no physical source exists). Normalization prevents a
large shared rail overwhelming signal relationships. Source-to-consumer
distribution and overlapping membership are heuristics, not DC drop models.
Local bypass/proximity and escape requirements outrank grouping. Manufacturer
guidance prioritizes functional blocks, short supply paths, close decoupling,
and deliberate power/reference layer planning:
[Analog Devices](https://www.analog.com/en/resources/analog-dialogue/articles/what-are-the-basic-guidelines-for-layout-design-of-mixed-signal-pcbs.html).

## Joint support-bank patterns

**Rust implementation status (checked 2026-11-05):** the current planner accepts
zero support-pattern/package-support trials. Nonzero values return
`not implemented`; the joint support-bank machinery described below is a design
and legacy implementation reference, not an available Rust optimizer. Explicit
source placement trials must still pass complete placement legality and fresh
escape/routing checks. Do not infer preserved dogbones from a legal cap pack.

`PlacementPlannerOptions.support_pattern_trials` opts into joint support
placement after ordinary capacitor refinement and before placement candidate
ranking. It defaults to zero, and the Rust planner reports any other value as
not implemented (the stage was not ported from Python). `plan-layout` and
`route-global` accept `--support-pattern-trials N`; `route-board` does not.
The stage does not move accepted routed/frozen copper. Public output remains
unrouted source poses; proof copper is separate.

The `support_patterns` module groups explicit pin-associated capacitor roles by target
pad, supply and return, without swapping same-rail components or values. A rail
feeding different package balls retains separate local banks, jointly selected
against each other. The physical IR requires one explicit target per capacitor.
It derives finite end-on/paired, staggered, underside-pocket, land-rim and split-bank
instances from actual transformed pad/courtyard dimensions. Legal source sides,
rotations, fixed/rigid membership, macro and required-array owners remain
binding. Opposite-face land-rim banks use actual outer land bounds rather than
requiring clearance outside the front package courtyard; complete placement,
hole and reserved-copper checks still apply. Source-forbidden sides are filtered
before spending raw geometry probes. A fixed bank returns `fixed_or_unsupported` with no routing trials;
unobserved association counts remain unknown rather than an invented zero pass.

Whole-bank offsets use a bounded configuration-space sweep. Each held
same-side courtyard expands into forbidden bank translations; source regions
and board boundaries bound the translation interval. At most 64 x support
events per template expose up to eight free y events each, retaining eight
nearest offsets. Exact polygon, hole, macro and complete-placement checks still
decide legality. Up to four seeds per family receive offsets, interleaved
across families within the same cumulative 512 pose-probe limit. Roughly half
the available probes go to nominal templates and the rest to offsets; no extra
placement or routing budget is created. Bounding boxes are conservative
proposal geometry and never establish infeasibility.

Source-frame templates also translate/rotate the complete existing bank at
0/90/180/270 degrees, subject to each member's authored orientations. They keep
the original per-component roles and relative geometry when fixed neighbors
prevent a compact bank. Legal source frames can receive offsets to free sites
for another mutable bank. The capacitor-to-capacitor pitch uses their actual
pair gap; the front package's courtyard gap does not inflate an opposite-face
bank. Every generated family rejects fixed, rigid, macro and array owners.

Joint selection uses the shared most-constrained-first/forward-checking kernel.
It can move groups simultaneously where neither move is legal alone. Raw bank
pose probes, retained family alternatives, compatibility checks, search states
and complete checks have separate cumulative bounds. By default at most four
groups of four members receive twelve retained alternatives each, with 512 raw
bank probes, 2,048 search states and 8,192 compatibility checks. Group priority
favours unresolved associations. Alternative families share the retained cap.

Each full combination is checked against all held geometry, complete placement
and relative rules. Ordinary exits are freshly reserved before local feeds, or
the caller can supply exact tracks/vias and terminal ports. These objects are
temporary fixed obstacles; final power-only proof copper excludes them. Existing
verified associations and ordinary ports cannot be lost. Both supply and
explicit target-package return paths must exist for every moved association.
Same-face local returns use checked paths on source-permitted layers; opposite
faces retain the standard bounded normal-via proposer. Missing return targets,
forbidden transitions and blocked combinations cannot win through compactness.

The search retains a small Pareto frontier over complete-association count,
actual local path length, via count and the support/contact surface envelope.
Selection prioritizes complete obligations and shorter local paths, then via
count and occupied envelope. These are geometry proxies, not an extracted loop
inductance or PDN model. A final clean-source regeneration must independently
restore every retained witness before returning changed poses. Baseline and
final regeneration add at most two routing passes beyond the complete-check
allowance; each pass retains the existing per-link proposer bounds. A rejected
trial retains no generated copper or moved pose. Reports expose work, family
parameters, unobserved scope/phases and `native_acceptance: false`.

Routing and fresh native gates still follow. This local placement result does
not prove onward area access, global routability, high-frequency loop quality or
board qualification.

## Inline differential-pair components

Recognize an inline component only from explicit differential-pair topology:
two two-terminal nets per group, one terminal on the inline component and one
shared external component per group. Generate deterministic bounded poses near
the external pad-pair centroid segment, with permitted rotations and
perpendicular offsets. Detailed refinement accepts a proposal only when the
complete legality, escape-spacing and placement score gates improve the
incumbent. Package/critical preflight remains required; a shorter span does not
establish impedance or EMC performance.

## Origin domains and bounded seeds

Candidate domains use the signed courtyard bounds at each allowed orientation.
The footprint origin may be at a connector's first pin rather than its centre;
symmetric half extents must not discard valid placements of such footprints.
Sampling unions the orientation-specific domains, and analytical projection uses
the same signed bounds. Board-edge proposals honor the component's declared edge
allowance. Region boundaries contain the courtyard without adding a second board
margin; exact legality still checks the independent physical board edge, actual
polygons, keepouts and all other source requirements.

Exhausting a mutable rigid-group or companion search rejects that placement seed
and records its failure before trying the remaining bounded seeds. Conflicting
fixed geometry remains fatal. If every seed exhausts its search, no partial or
invalid placement is accepted.

When every candidate fails during placement, the route run can save
the deepest failed seed (most held components, earliest seed on a tie) beside
its existing error report. `diagnostic_state` is an inspection-only physical
board consumed by `copper issues` and `copper view`. It contains held poses and
the failed component's explicitly unaccepted analytical target; remaining
components are omitted. The report and state list all three sets. Held poses
may still violate relative constraints and are not certified placement.
If any seed completes legalization but fails the final constraints, the snapshot
instead preserves the complete rejected layout with the lowest relative penalty
(earliest seed on a tie), matching the error details. All components are held,
none is an unaccepted analytical proposal, and the issue locates a violated rule
target or an illegal component when available. This complete snapshot takes
precedence over shallower bounded failures and remains uncertified.
Inspection snapshots are emitted only when the whole placement search fails.
A typed physical hard-macro rejection retains the exact rejected tracks, vias
and findings, with the actual implicated clusters and anchors. Native issues
locate rejected copper when available. Successful searches retain failed-seed
statistics but do not write failure snapshots. After a command succeeds, its
previous generated inspection sibling is removed; malformed arguments, failed
commands and unrelated files do not trigger deletion. Neither kind of snapshot
is a placement/global routing result or a reusable placement checkpoint.

Rigid groups first retain their nearest-first candidate search and ranking. If
that search finds no legal pose, a movable group samples the remaining origin
domain deterministically across its extent. Local and wider trials share the
existing raw probe allowance, including rejected transforms and rotations.
Successful local choices are unchanged when the former local domain fits this
raw allowance (including the usual one-to-four rotation groups). Larger
orientation sets are now capped too; more than 64 rotations can truncate the
former local domain. Fixed groups never enter the wider search. Every proposal
still checks the complete group and held geometry with
the same exact legality predicate. The `cluster_wide:NAME` progress stage
identifies this bounded search, without implying that a legal pose exists.

Each candidate checks its moving members first, then every held pose, against
the same complete trial and resolved group keepouts. This rejects ordinary
collisions sooner without omitting the held-pose checks: a translated keepout
can block an outsider even when every moving member is otherwise legal.

Group ordering keeps all groups with fixed members first, in their existing
name order. Movable groups with any member in a named placement region come
next, before unrestricted movable groups; name remains the tie-break within
each class. This reserves constrained placement areas before unrestricted
groups consume them. It is an ordering heuristic, not a feasibility guarantee
or permission to move fixed members or ignore any region geometry.

Region-only mutable singletons also reserve their scarce domains after fixed
groups and before movable groups. Eligibility requires no relative rule or
rigid membership, and the complete ordinary origin/orientation domain must fit
the existing legalization-candidate allowance. Order is domain size then
reference. Each unrelated scarce singleton uses its normal bounded choice once,
including on boards without rigid groups. A scarce domain whose authored region
bounds overlap a broad regional domain (including transitive overlaps and the
pair's courtyard clearance) instead joins the existing broad reservation search.
Otherwise its greedy central pose can erase every broad candidate before the
joint packer can move it. Fixed owners and rigid members are never promoted.
The broad list keeps its domain-size/name order and existing batching; disjoint
authored regions are not split into separate searches because their access
envelopes can extend beyond those regions. Bounds only select search members;
all poses still pass the same exact mechanical and electrical gates.

After the regional rigid groups, remaining region-only singletons are jointly
packed before unrestricted rigid groups and ordinary components. A broad authored
region can contain only a small usable landing after mechanical obstacles are
applied; postponing it by raw rectangle size lets unrelated components fragment
that landing. The existing local packer filters exact legal domains and checks
the selected combination. References retain deterministic domain-size/name order;
each batch has at most `exact_repair_limit` members and uses the existing domain,
search and heuristic budgets. `region_pack:REF,...` identifies the work. Regional
rigid groups keep precedence, so these reservations cannot displace their
accepted geometry. On a board without rigid groups, early reservations can
still protect a scarce landing, but exhaustion discards those preliminary poses
and lets ordinary legalization try the same seed. `region_reservation_deferred`
identifies that fallback. Boards without rigid groups or authored placement
regions bypass this phase. Separate batches are greedy with respect to earlier
batches; this is bounded scheduling, not a complete global packing search.

A failed joint regional pack reports each observed initial sampled domain's
raw-probe and individually legal-pose counts. An empty domain identifies its
actual component; otherwise the report distinguishes exhausted joint-search
work from no compatible sampled combination with work remaining.
`region_pack_failed` carries the same bounded record as `bounded_packing` on a
failed seed. These are observations of the same search, not a second sampling
pass or a proof about unsampled continuous poses. Failure snapshots remain
inspection-only.

These reservations are candidate-owned mutable poses, never additions to source
or phase locks. Ordinary legalization revalidates them against the final held
fixed/rigid geometry, then carries them in its accepted map and mutable repair
order instead of repeating their greedy turn. Later exact repair and refinement
can move them within their original region, side, orientation and clearance
constraints. Revalidation failure rejects that seed; it cannot relax geometry.

## Ordinary companions of movable macros

A movable rigid macro also accounts for ordinary parts reachable through
authored pin-to-pin maximum-distance links. Other rigid groups and source-fixed
parts are boundaries. A small driver and bypass can fit a pocket that strands
its larger external switch; legal macro geometry alone is insufficient in that
case. The selected macro pose must have a sampled exact joint placement witness
for a bounded set of its currently unplaced ordinary companions. At most
`exact_repair_limit` members are selected by shortest pin-link hop, then larger
footprint area and reference name. Earlier hops retain the selected dependencies;
members beyond that bound keep their ordinary placement path and every final
constraint. `cluster_companions_deferred:NAME:COUNT` exposes that remaining work.

Each existing nearest/wide macro pass retains the original legal-pose ranking.
At most `exact_repair_candidates` poses are checked with the existing local
packer: half retain the nearest ranked choices, while the rest span the remaining
ranked legal domain. Thus one blocked pocket does not consume the complete
shortlist. No companion packing occurs for every raw macro probe. There are at
most two passes, or 56 local packs at default options; each pack retains its
existing domain/search limits and exact gates. Repeated local packs can still
make this materially more expensive than macro-only placement. This is bounded
sampling, not a complete search of all coupled poses.

Trials operate on local placement maps. Failed trials retain no accepted macro
or companion poses. Successful companions become mutable reservations, not rigid
members or source locks, and later macro candidates preserve their geometry and
active relative constraints. Ordinary legalization revalidates and consumes
those witnesses once; its support pack skips already-held components. Failure
reports the sampled legal macro count and bounded witness trials, explicitly
distinguishing missing sampled witnesses from geometric impossibility. Complete
placement, macro copper and routing verification remain mandatory.

## Complete small relative repair units

Within a proximity unit, anchored companions are scheduled by their smallest
active maximum-distance radius squared divided by courtyard area (body area
when no courtyard is supplied). This favors a larger part with slightly more
reach over a tiny part with a tighter raw radius, preventing small supports
from taking the only pocket that can hold a large companion. The ratio uses
exact rational arithmetic; equal ratios retain the earlier distance, link-count,
body-area and reference-name tie breaks. Unit order and anchor choice are
unchanged. This is a scheduling estimate, not a legal-domain count: region,
height, side, rotation, material and clearance checks still apply to every pose.
It adds no candidate allowance, packing stage or repair members.

When greedy placement requests exact repair, reserve the failed component's
complete maximum-distance unit before filling the remaining repair slots with
the existing ranked blockers. This applies only when the complete unit fits
the current repair-member limit, every member has a target and is movable,
and no member belongs to a rigid group. The unit also includes supports whose
ordinary turn has not arrived yet; a partial repair can otherwise move its
anchor into another pocket that strands those supports. Newly accepted members
enter mutable placement order and are skipped on their later ordinary turn.
Fixed, rigid, missing-target or oversized units retain the existing blocker selection. A proximity anchor can
need relocation even when it is not a physical blocker, for example when an
IC and its decoupler occupy opposite faces.

This changes only membership of the existing bounded local search. It adds no
repair stage or budget, and leaves successful greedy choices unchanged. The
existing exact geometry and relative-constraint checks still decide every
trial; failure leaves the held base untouched. Reserving a complete unit can
leave fewer slots for unrelated blockers, so it is not a feasibility guarantee.

Ordinary repair emits `repair_pack_started` with the bounded selected references,
then `repair_pack_finished` with sampled/legal domain counts, the first empty
domain, remaining combination-search budget, and coarse/fine pass information.
Counts describe the final pass; a region-refinement pass can retain earlier
legal poses in addition to its newly sampled poses. A null remaining budget
means combination search was not reached. No candidate poses are dumped.
Failed ordinary repairs persist the same `bounded_packing` record in native
failure metadata; `copper issues RUN --issue E1 --json` exposes it as bounded
structured details independently of the shortened issue title. This is
observation of the existing search, not another placement trial or proof of
geometric impossibility.

Within the existing local pack, variable ordering prioritizes the largest
connected component of its internal pair-relative rules before independent
neighbours, retaining minimum-remaining-domain ordering within that component.
This prevents a narrow independent neighbour from repeating a coupled support
search first. Independent blockers remain movable in the same joint search and
participate in exact forward checking; no new pass, candidates or budget are
added. The ordering is a bounded-search heuristic, not a completeness guarantee.

A held peer bounds the local candidate neighbourhood only through a maximum
distance. Minimum distances are exclusions, and an alignment still leaves an
unbounded axis. Pin-relative greedy and joint searches therefore retain their
existing bounded wide-coverage samples when no held maximum-distance peer
exists, including when nearby supports have not been placed yet. All minimum,
maximum and alignment checks still apply to every accepted pose; no additional
raw probes are allowed. The boundary between nearby and wide ordinary probes
is measured within the ordinary fallback, after any relative prefix. Only a
nearby pose satisfying all active relative rules skips the wide probes.

When this repair removes a mutable pin-distance anchor from the held base,
candidate generation must not forget its companions. Validated removed poses
remain candidates; related domains are constructed anchor-first, with bounded
ordinary-grid coverage when no peer is held. A companion can use up to half its
existing raw probe allowance for relative proposals around a spread sample of
already constructed peer-domain poses (at most `exact_repair_candidates`
anchors). Unused allowance stays with ordinary proposals. Domains still retain
at most `4 * legalization_candidates` poses, and the existing search/heuristic
allowances are unchanged. The caller's original reference order is restored
before search, preserving its tie breaks. This is finite domain propagation,
not a new recovery pass or a completeness guarantee. Fixed/rigid references are
excluded; all original base constraints and exact pair/geometry gates apply.

## Named-region local packing

Initial local packing can supplement ordinary candidates for a mutable component
with a named region and no relative rules. Support-edge proposals use its actual
transformed courtyard, the ordinary component gap, and same-side held or member
target courtyards. They include edge alignments and conservative corner sites;
the region bounding box is only a proposal filter. The complete legality gate
still checks the actual region polygon, board edge, side, allowed rotation,
keepouts, macro copper and held geometry. Fixed and rigid members gain no new
motion. Components without a named region retain their existing candidate path.

Legal ordinary sites remain in their original order. Contact sites fill only
unused retained-domain slots; no contacts are added when the ordinary domain
already fills that cap. Each probe, including duplicate ordinary proposals,
spends the original per-member raw allowance. Default options provide 6,144 raw
probes and 384 retained sites per member, 172,032 local search checks and the
existing one-third heuristic allowance. These derive from planner options and
are computational limits, not fabrication or electrical requirements. Source
clearance, region size and repair-member limits are unchanged.

A repair may supply a finite tuple of its removed members' current held poses
as proposal seeds. Validate source reference, footprint, side, allowed rotation,
mutable membership and legality against the current held base. Such poses help
suggest sites; they do not become immutable obstacles or authorize releasing
any held-base geometry. Domains are freshly built for the current source,
targets and held base. Private regional fine continuation binds that exact
context, including the proposal tuple, and uses only residual search/heuristic
checks and unused original member probes. Zero residual prevents continuation.

The existing pad-associated maximum-distance fine path retains its prior
behavior and allowances. A mixed pack entering that legacy recursion rebuilds
its domains; initial contact sites of other region-only members are not carried
into that path. Mixed-pack closure is therefore not established by this change.
A bounded placement failure is not evidence of continuous-domain infeasibility,
and legal packing does not establish escape, routing, SI or manufacturing
qualification.

## Exhausted fixed-anchor packs

Keep whole-group packing when it succeeds. Only after an oversized group joined
through a fixed anchor exhausts its bounded search, split independently
constrained movable groups and retry the existing local repacker. Preserve fixed
anchors, rigid geometry and every relative rule. A failed search never permits a
constraint relaxation.

## Authored additional courtyard gaps

The ordinary fallback is 0.5 mm beyond the footprint courtyard. A source
`courtyard_gap` hard constraint can specify a nonnegative additional minimum
for selected members. Pair clearance is the larger of each member's authored
minimum or its fallback when unannotated. An unannotated neighbor therefore
keeps the default. Inside a shared audited rigid cluster, its internal contract
replaces the fallback; explicit member minima can tighten that contract.

The shared physical resolver controls legality, analytical separation, fine
search support edges, region contact proposals, pair forward checking and
decoupling search extents. Search and repair allowances remain unchanged.
Default source checking, physical DRC and native export use the same member
policy. Local helpers may still accept a caller-specific fallback; a pose-only
helper result does not alter the original board's default DRC policy.

Zero additional clearance allows boundary-only contact while requiring disjoint
courtyard interiors. Nonrectangular simple rings use exact integer triangulation
and strict projection tests; no epsilon or negative clearance is used. This
pair-only test leaves existing macro, keepout and assembly boundary predicates
unchanged. Copper,
pad, mask, paste and assembly/process requirements remain independent.

Native courtyard rules reproduce the resolved pair floors, but native geometry
is a complementary gate. KiCad 10.0.6 sampled controls matched the expected
policy cases, while a 1 um courtyard-interior overlap at zero additional gap
produced no native finding, with both 10 um and zero drawing strokes. Native
reported gaps also depend on courtyard drawing stroke. Retain the exact
Physical-IR placement/interior check; a native-only pass cannot waive it.
No epsilon, negative clearance or drawing-geometry modification is introduced.

## Footprint-owned through-drill obstacles

Incremental placement treats accepted footprint NPTH/PTH drills as physical
obstacles on both faces. Candidate and held drill owners are checked in both
move directions against foreign courtyards and copper, using the same oval/
round drill envelopes and board hole clearance as physical DRC. Courtyard
nonpenetration retains the existing positive guard used for mechanical holes.
Only accepted held poses supply peer geometry; unaccepted source seeds do not
become obstacles. Fixed/rigid constraints and search allowances remain unchanged.

Own NPTH copper checks honor the existing component-scoped hole rule. That rule,
net labels and solder mask never waive a foreign component's drill clearance.
Own PTH annuli and own courtyard are exempt from the foreign-obstacle test;
other own-PTH land checks remain unchanged. Slot-process, native quantization,
assembly and CAM qualification remain independent. Bounded caches retain only
immutable footprint and exact transformed pose geometry, never legality answers.


## Discarding an exhausted seed

The default deterministic seed count remains `max(2, candidate_count)`. An
explicit positive `seed_count` (`--placement-seeds` on `plan-layout` and
`route-global`) bounds attempts instead.
The private typed failure from exhausted mutable legalization/local repair,
or exact physical DRC rejection of a resolved hard-macro trial at the
macro/decoupling-access preflight, discards one attempt and permits the next already
planned seed. A rejected later seed cannot erase a prior accepted candidate.
The strict public macro materialization API still returns an error for that
same copper; only the planner's typed trial API distinguishes it from malformed
source and structural errors. No rejected copper enters routing. Each attempt
builds its own tentative placed map from source/fixed intent and keeps the
existing per-member, local-repair and search bounds. No partial attempt is
promoted, no budget is restarted within an attempt, and no extra seed is added.
Host-zone overlap and a connected local return via missing its declared host
plane at the trial pose are also typed candidate rejections. Missing authored
vias, disconnected private pads, malformed ports and absent plane declarations
remain hard errors. Macro acceptance runs during placement even on boards
without decoupling links. A pose that fails it is discarded here rather than
reaching the routing stage.

Unrouted-source/unknown-lock/corridor prechecks, invalid fixed geometry, rigid
contracts, malformed source and unexpected `PlacementAlgorithmError` failures
remain fatal. Retry classification does not inspect error text. Retained
candidates carry an immutable `failed_seed_attempts` statistics tuple with the
seed, failed reference, accepted count and reason, including failures after a
successful seed. The report omits this field when empty. An unattributed
failure has `failed_reference: null` and an empty `components` list in the error
record. When all attempts fail,
the final error retains all bounded reasons and the deepest accepted-count
message (earliest seed on a tie). Finite attempts never prove infeasibility.

### Seeds on worker threads

Seeds are independent: each starts from the same source poses and its own
seed number, and nothing one seed computes reaches another. They run on
worker threads (at most one per available core, each with its own `Scene`
and escape model, whose caches only memoise functions of the board and the
poses asked about), and the outcomes are taken in seed order exactly as if
the seeds had run one after another: the same candidates, the same failed
seed attempts, the same diagnostic, and the error of the first failing seed
in seed order. Stage progress is forwarded to the caller's observer as it
happens, so the `placement_seed` events of different seeds interleave (each
names its seed). The thread-local structure test hooks
(`without_row_structure`, `without_channel_replication`) carry over to the
workers; `planner::with_sequential_seeds` runs the seeds on the calling
thread for tests. A board with one seed runs on the calling thread.

### Shared hard-macro legality data

`Checker` keeps, for all its checks, each hard macro's copper at the anchor
pose last asked about, the pad-to-net and net-clearance maps, and each
macro's member set (`MacroCache`). Before this, every legality check cloned
the held placements and rebuilt every placed macro's copper, and every
macro's land check rebuilt the pad-to-net map of the whole board. A land
check against a macro also returns early when the union of the part's land
bounds is farther than the largest clearance any pair can require from the
union of the macro's track and via bounds; every pair would pass the bounds
test of `shapes_clear` there, so the verdict is the same. The cluster
keepouts and the via-array check read the anchor and owner poses without
cloning the held placements.

A non-member land of a hard macro via's own net needs no clearance from it,
but an ordinary via touching the land is via-in-pad, which physical DRC
rejects (`DRC-VIA-PAD-OVERLAP`, "via-in-pad requires explicit
qualification"); a filled-and-capped via is qualified for it. Placement's
macro land check applies the same rule (`lands_meet_macro_copper`), so a
pose that puts a same-net pad on a macro via is illegal when it is tried,
not discarded with its whole seed at the macro acceptance preflight. On
CopperLightgun a spread seed had placed `PWR/F_LOGIC` pad 1 on via 3 of the
`BATTERY_INPUT/Q_OUTPUT` macro, both on the same net; the check had skipped
same-net vias altogether. Required via arrays keep their own contact check,
which exempts the owner land.


## Unrestricted bypass sides

For a pending movable bypass with no authored side restriction, refinement
enumerates both board faces even when the target and incumbent are on the
same face. Ranked side domains are interleaved within the configured legal
pose checks, so one face cannot consume every trial. An already accessible
incumbent keeps the ordinary ranking preference. Explicit side, fixed pose,
assembly and macro constraints remain hard; opposite-face admission requires
fresh supply and return paths and full regeneration before adoption.


Bypass pose refinement skips its disposable baseline routing when every
associated capacitor is fixed by source/session constraints, rigid membership
or a required via array. Unrouted-source and macro materialization checks still
run first. This is a no-move optimization, not bypass-connectivity evidence;
the standard package-access and native routing gates remain unchanged.

Required exposed-pad via arrays reserve their actual through-via annuli during
placement, including against opposite-side pads. Moving an array owner checks
all held neighbors; moving a neighbor checks every held array. Only the declared
owner land may overlap an annulus, including on the same net. Foreign copper
and drill clearances also remain binding. This reservation does not place or
reduce the array: full materialization and native checks still validate every
site. A failed materialization retains its posed board for `copper issues` and
`copper view`.

Placement progress identifies decoupler baseline routing, each capacitor's
refinement and bounded legal-pose trials, and final regeneration. These events
are telemetry only; witness ownership, rollback and the trial budget are
unchanged.

`decoupling_placement_trials` bounds copper-access pose trials per capacitor
(API/default CLI: 64). `--decoupling-placement-trials` exposes this budget;
the quick, balanced and thorough routing profiles select 4, 16 and 64 unless
explicitly overridden. Zero disables the optional relocation heuristic after
fixed macro/array validation. It does not remove source associations or waive
package access, source distance, routing, DRC or native-fill checks. The budget
is part of placement-checkpoint identity and appears in routing work limits.

`--placement-refinement-passes` and `--escape-spacing-passes` expose the existing
optional improvement passes (both default to 2). Zero retains the legalized
poses without those optimization passes. An explicit seed budget of one with
both passes zero is a quick feasibility attempt, with fewer opportunities to
improve routability. Fixed/rigid constraints, legal geometry, relative intent,
macro/array materialization and later package/routing gates remain binding.
These settings are part of checkpoint identity and are recorded in work limits;
use matching settings for checkpoint reuse. A failed small budget is not proof
that the board is infeasible.

Pad-only copper keepouts use exact closed-shape contact in placement and
physical DRC. A zero-distance clearance query is not an overlap predicate:
rectangular corner crossings must be detected even when neither first vertex
is contained. Concave notches remain usable; no convex-hull substitution or
epsilon clearance is used.

## Structure metrics

`copper_place::structure::structure_metrics` measures group structure for
every candidate (`PlacementMetrics.structure`). The totals appear in each
candidate's `metrics` in the layout report and the per-group detail in its
`structure` section; `copper view --groups` draws it. These values are not in
`quality_vector` or `dominates`. One of them, the row defect, is also a
placement term: it is added to `fast_score` and drives row snapping (see
[Row snapping](#row-snapping)). The rest are reported only. A board with no
placement groups reports zeros and empty lists for the group measures. The
inferred repeat structure and its row sets are measured on every board; see
[Inferred repeat structure](#inferred-repeat-structure).

A group is measured when at least two of its members are placed. Its box is
the axis-aligned bounding box of its members' placed courtyards (the body
rectangle when a footprint has no courtyard), both sides together. Areas are
exact: courtyard area is `|signed_area_twice| / 2` of the placed courtyard;
reported areas are floored to square micrometres and ratios are integer parts
per million.

Generated proxy footprints (`--allow-proxy-footprints`) have no courtyard;
their body rectangle (1.6 x 0.8 mm for two pads, 4 mm wide otherwise) is
smaller than their pad span (1 mm pads at +-1 mm, or at x = +-2.5 mm), so in
`copper view --groups` their pads reach up to 0.7 mm or 1 mm past the group
box. The box is still the exact union of the courtyards placement uses.

- `fill_ppm` (per group): sum of member courtyard areas over the box area.
  `group_fill_ppm`: sum of member areas over sum of box areas across measured
  groups, so the mean is weighted by box area.
- Intruders (per group): for each side, the box of the members on that side;
  every placed non-member on that side whose courtyard bounding box overlaps
  it with positive area. The overlap area is the intersection of the two
  boxes. Membership is the group's own reference list, so a subgroup member
  is a member of its parent, while a parent member outside a subgroup can
  intrude on the subgroup. `group_intrusion_count` and
  `group_intrusion_area_um2` sum over groups; one component can count in
  several groups.
- Row sets (per group): members are bucketed by footprint and side. Members
  that are targets of a pin-relative rule (a relative rule whose every target
  names a pad) are left out; their position belongs to that rule. The
  members that can form a row at all (not pin-relative, sharing a footprint
  with another such member of the group) are computed once per board and
  bucketed by footprint (`RowCandidates`, cached on the `Scene`, with each
  footprint's neighbour reach at right-angle rotations); the metric, the
  `fast_score` row term and row snapping all evaluate the sets from it. Within a
  bucket, two members are neighbours when their origins differ by at most
  `ROW_NEIGHBOUR_PITCHES` (3) pitches on both axes, the pitch being the larger
  side of the footprint's courtyard bounding box. Each connected set of at
  least two neighbours is a row set. Its row axis is the axis of larger origin
  spread (x on a tie) and `defect_nm` is the origin spread across that axis,
  i.e. the smaller of the two spreads; zero means aligned.
- Orientation mix (per row set): the number of members whose rotation is not
  the set's most common rotation (the smaller angle on a tie). Rotations are
  reduced modulo 360, and modulo 180 for footprints with exactly two pads.
  The physical board has no polarity data, so a polarized two-pad part is
  treated as unpolarized.
- `row_set_count`, `row_defect_nm` and `orientation_mix` sum over distinct
  row sets: a set found in a module and again, with the same members, in its
  parent module counts once.
- Replicas: the physical board names hierarchy groups `module:<path>` and does
  not carry the module type. Two `hierarchy` groups are instances of the same
  module when their member references with the `<path>/` prefix removed are
  the same set and each matching pair has the same footprint; a group with an
  unplaced member or a member outside its path is not compared. The first
  such group in board order is the prototype. For each other instance the fit
  tries rotations 0, 90, 180 and 270 degrees with the least-squares
  translation (the centroid difference) and keeps the smallest exact integer
  squared error (the lower rotation on a tie); `deviation_nm` is the RMS
  distance between matched component origins after that fit, rounded to a
  nanometre. Mirroring and rotations of the individual parts are not
  considered. `replica_count` counts compared instances and
  `replica_deviation_nm` sums their deviations.

## Group seed centres

`copper_place::group_seed` decides where each placement group starts
(placement structure plan, step S3, seed part). `initial_seed` lays the
movable members of a group out on a square spiral around one centre, two grid
steps apart; the group whose priority is highest owns a member. Before this
step every centre sat on a square spiral one group step (at least 10 mm)
apart around the centre of the outline's bounding box. A hundred-part module
then started on top of the other modules, and on a concave outline that point
need not be on the board: on CopperLightgun (a gun-shaped outline) it is in
the notch beside the grip, 93 of the 108 `RECOIL` members and 25 of the 35
`PWR` members were still off the board after the analytical pass, and
legalization packed the modules, interleaved, into whatever board area was
nearest. Refinement and escape spacing cannot undo that: the group fill and
intrusions measured after legalization are those of the final placement.

Now a group with anchors starts at them:

1. Anchors: for each member the group owns, its position if it is fixed, the
   centre of the bounding box of its named region if it has one, and the pad
   position of every fixed non-member on its ordinary nets (the nets
   satellite seeding uses: no plane, power-domain or decoupling return net,
   at most 12 pads), each such pad once per net. The anchor point is their
   mean.
2. Size: a disc whose area is the members' courtyard area over
   `SEED_FILL_PPM` (50 % fill).
3. Separation, `SEPARATION_ROUNDS` (64) rounds: each pair of overlapping
   discs is pushed apart along the line between their centres by half the
   overlap, each group moving by the share of its own movable area (a large
   group, whose anchor mean averages many far-apart anchors, gives way to a
   small one, whose anchors are local; a group with no movable member stays
   put); then each centre moves 5 % of the way back to its anchor point and
   is kept on the board. Keeping samples the board (outline less cutouts) on
   a 1 mm lattice with each point's distance from the outline: a centre on
   the board whose disc fits (distance from the outline at least its radius)
   stays; otherwise it goes to the lattice point that minimises its distance
   plus twice the radius the point lacks to the outline (`EDGE_WEIGHT`).

Two other forms were measured on CopperLightgun and dropped: the larger
group moving less (the current source then failed both seeds on hard-macro
physical acceptance; the older source was not run to the end), and keeping
by disc coverage instead of edge distance (on the older source crossings 382
to 456, estimated vias 95 to 114, `PWR` intruders 41 to 107; on the current
source a hard macro-reservation error in decoupling access).

A group without anchors keeps the spiral centre and the spiral index it had,
so a board whose groups have no fixed member, region or fixed neighbour
seeds exactly as before, and a board without groups is untouched. The seed
number still shifts every member spiral and orientation; the anchored centres
are the same in every seed.

The analytical pass, legalization and everything after are unchanged; they
work from these targets. On CopperLightgun the modules start apart and on the
board, the rigid macros mostly find a legal pose among the nearest sites of
their anchors' targets instead of the whole-board sweep
(`cluster_wide:NAME`), and legalization places each module in its own area.

### Exhausted joint regional reservations

Regional components whose sampled domains interact are reserved jointly
before the movable rigid clusters (`reserve_regional_components`, batches of
`exact_repair_limit`). A batch whose joint search exhausts its budget (not
one with an empty domain) is searched once more with `WIDE_REGION_FACTOR`
(4) times the legalization and repair candidate allowances: four times the
raw probes and retained sites per member, sixteen times the joint search
checks. A whole-region domain larger than the retained-site cap is thinned to
evenly spread sites, and a tight region can need sites the thinning dropped.
A batch that packs on the first search never reaches the second, so boards
whose reservations succeed today are unchanged. On CopperLightgun the
battery, controls and power-switch connectors and the two switch resistors
share a 53 x 22 mm region; the first search failed in every seed of the group
seed build and in seed 0 of the committed planner on the current source, the
wider one packs them.

## Density spreading

`copper_place::density` spreads a crowded board in the analytical pass
(`seed::analytical_place`), after its wirelength iterations and before the
orientations are chosen. The pass pulls connected parts together and repels
only overlapping courtyards, so it leaves every module in a pile, and
legalization packs that pile at courtyard density, spreading only its overflow
locally. On a board of many small, pin-dense parts with few signal layers that
packing is too dense to route while free area elsewhere stays empty
(CopperLightgun: [placement structure plan](placement-structure-plan.md#density-spreading)).

1. Free area, per side on a grid of congestion bins (`congestion_bin_nm`,
   10 x 10 samples per bin): on the outline, off its cutouts, at least the edge
   clearance from the outline and cutouts, outside mechanical holes (radius
   and head clearance), fixed parts' courtyards and keepouts on that side. A
   keepout with a height limit counts with the share of the movable courtyard
   area on that side whose known height fits under it; a part of unknown height
   does not fit, as in exact legality.
2. Demand of a part: its courtyard area, plus per connected signal pad a lane
   as wide as its net's routing lane (one track pitch, default width plus
   minimum clearance, for an ordinary net; the declared width plus clearance
   for a wider one, see [Declared net width](#declared-net-width)) and
   `PIN_LANE_MM` (6 mm) long per two signal layers (the mean count of layers
   the board's signal nets may use, dedicated planes and per-net layer limits
   excluded), plus per plane-net pad one via pitch squared. It is spread over
   the courtyard's bounding box, widened evenly. Courtyard area alone does not
   tell the crowded board from the others; pins per signal layer do.
3. Capacity of a bin: its free area times `TARGET_UTILISATION_PPM` (70 %),
   less the demand of the parts that do not spread where the pass put them
   (fixed parts' routing allowance, region-bound parts' whole demand).
4. Strength (`Spreader::strength_ppm`, `spread_strength_ppm`): the share of
   the spreading displacement a seed gets, the product of two ramps, each 0
   at its start and 1 from its full value on.
   - Inflation, a property of the board: the movable parts' routing demand
     over their courtyard area, ramping from `INFLATION_START_PPM` (1.4) to
     `INFLATION_FULL_PPM` (1.5). The start is `TARGET_UTILISATION_PPM` over
     `PACKING_UTILISATION_PPM`: up to it, courtyards packed as legalization
     packs them ask on average for no more routing room than the target
     utilisation leaves, so legalization's packing routes.
   - Crowding (`Spreader::crowding_ppm`), per seed: the courtyards alone are
     spread by the look-ahead below to `PACKING_UTILISATION_PPM` (50 %) of
     the free area, which estimates how legalization would pack them, and the
     routing demand over capacity there is summed on blocks of two by two
     bins, in parts per million of the movable demand; it ramps from 0 to
     `CROWDING_FULL_PPM` (10 %).

   A seed at strength 0 (either ramp at 0: on the ladder boards the
   inflation, or no crowding on nrf52 and hierarchical_board) leaves the
   pass exactly as it was. Otherwise it is spread as below
   (`density_spread:CROWDING:STRENGTH` progress event, both in ppm), and
   each part ends at the pass's own position plus the strength times its
   spreading displacement (over its width factor for a part on wide nets,
   [Declared net width](#declared-net-width)); at strength 1 that is the
   spread position itself for a part with ordinary connections. There is no step anywhere: a small change of a board's inflation
   or a seed's crowding changes how far the parts move by a small amount.
   The plain overflow where the pass leaves the
   parts says nothing (every board's parts are in piles there, 25 to 60 %
   overflow on all of them), and the packed estimate alone does not tell the
   boards apart: it varies by a factor of two between seeds (CopperLightgun
   20 % and 9.8 %) and is as high on the asset tracker (24 % and 11 %),
   whose legalized placement routes, so the inflation, which does not depend
   on the seed, scales it.
5. Look-ahead (`Spreader::targets`), SimPL's look-ahead legalization (Kim,
   Lee and Markov, 2012) with the free area as capacity: every bin whose
   demand exceeds its capacity starts a window; windows that touch merge and
   each grows a bin per side until its capacity holds the demand of the parts
   whose centres it contains. Each window is cut in half by recursive
   bisection and its parts divided in proportion to the halves' capacity, in
   their order along the cut. The order is by the centroids of the part's
   placement groups (largest group first), then by its own centre, and a
   window holding more than one top-level group is cut across the axis along
   which the groups are most distinct (the larger share of the variance of the
   centres between the groups' means), so a module moves or stretches into
   free area as a whole. A lone part already in its final window stays; the
   others take evenly spaced points over their window's bins. Parts outside
   every window keep their positions.
6. Descent: `SPREAD_ROUNDS` (10) rounds of `SPREAD_ITERATIONS` (5) momentum
   steps with all the pass's forces plus springs to the look-ahead of the
   round's start, the stiffness ramped to `SPREAD_STIFFNESS` (4 per mm) in the
   last round, each round starting at rest so momentum does not carry parts
   past their targets. The pass then ends at the look-ahead of where the
   springs left the parts, projected to each part's domain: the descent
   orders the parts by wirelength, the look-ahead meets the utilisation.

Fixed, region-bound and rigid-macro geometry is unchanged: fixed and
region-bound parts are never spread, rigid clusters still legalize as wholes
at their anchor's target, and legalization, its exact checks and every later
stage work from the new targets as before. Each seed computes its own model;
the result depends only on the board and the seed, so sequential and
parallel seeds agree (`density::without_density_spreading` is the test hook
that turns the spreading off, carried to the seed workers like the structure
hooks).

Tried and dropped: a diffusion look-ahead (the demand over capacity, floored
at one, diffusing between open bins, parts moving with the flow): it keeps a
module's topology, but the pass leaves parts in coincident piles, and points
at one place move alike, so the piles did not separate. Parts sorted by their
own centre only, and windows always cut across their longer side: two
modules side by side ended interleaved where a window held both, and on
CopperLightgun `PWR` spread over 85 mm with 97 intruders. Carrying momentum
between rounds: parts overshot the round's targets, the next look-ahead saw no
overflow where they had left, and modules spread into rings around empty
cores. Placement units (rigid clusters and maximum-distance groups) as
spreading objects: their members sit on one point in the pass, so a unit
moved as a whole stays a pile.

Also dropped, in place of the strength: spreading without any gate from the
packed estimate (look-ahead windows of the routing demand where the
courtyard packing overflows, only the parts in them moving, the others held
during the spreading rounds), meant to be self-limiting. It is not: the
look-ahead lays a whole window out again on its lattice however little it
overflows, and the packed overflow is spread thinly over many bins, so the
windows merge and nearly every part moves (202 of 218 on BysseControl's free
variant at 4.6 % crowding). It changed six of the twelve ladder placements,
all for the worse (asset tracker HPWL 1782 to 2110 mm, crossings 32 to 45;
`bysse_b` HPWL 5421 to 9392 mm, crossings 297 to 515; full-vertical,
fx10-bridge, hierarchical_board and `bysse_b2` HPWL up 7 to 30 %), and on
CopperLightgun gave more crossings (375) and vias (93) than the spreading
from the pile (310, 77).

## Row snapping

`copper_place::rows::snap_rows` (placement structure plan, step S1) lines up
identical neighbours of a group into one aligned, equal-pitch row with one
orientation. It is on by default and has no option.

Position in the pipeline: after escape spacing and before decoupling access.
Escape spacing has finished, so the pass can protect its result directly (the
escape deficit is an acceptance term). Decoupling access, which comes next,
moves only decoupling capacitors, which this pass never moves, and its access
check and hard-macro materialization see the snapped poses. Cluster
refinement and escape spacing run earlier and rank with `fast_score`, which
now carries the row defect, so they do not break rows for nothing either.

Candidate sets are the row sets of the structure metrics (the same
`RowCandidates`, the same neighbour rule, the same dedup of a set shared by a
module and its parent), in board group order. A set is skipped when its
defect and orientation mix are both zero (it already is a row). Its members
are then filtered: source- and session-fixed components (the phase options,
which also lock rigid-cluster members), every rigid-cluster and hard-macro
member and every decoupling-link capacitor stay put; a set with fewer than
two movable members is skipped. Pin-relative targets are never in a set.

For a set of movable members on an axis (the set's row axis first, x when the
origin spreads tie, then the other axis):

1. Rotation: the first orientation, current majority first (most members,
   smaller angle on a tie), then the remaining orientations the first member
   allows, that every member allows. A member already at an equivalent
   rotation keeps its own (two-pad footprints count 0 and 180 degrees as one);
   others take the smallest allowed rotation with that orientation. No common
   orientation: the set is skipped on this axis.
2. Row coordinate: the median of the members' origins across the axis (the
   mean of the two middle values for an even count), rounded to the nearest
   multiple of `grid_step_nm`, halves up.
3. Order: members keep their order along the axis (group order on a tie).
4. Pitch: the largest, over consecutive members, of the left member's rotated
   courtyard extent past its origin plus the right member's extent before its
   origin plus the pair's required courtyard gap (`Scene::courtyard_gap` with
   the planner's fallback, the same rule legality uses), rounded up to a
   multiple of the grid. A pitch beyond the row neighbour reach
   (`ROW_NEIGHBOUR_PITCHES` times the larger courtyard side) is refused, since
   the snapped members would no longer form one set.
5. Positions: `start + k * pitch` along the axis, `start` the grid multiple
   nearest to `mean - (n - 1) * pitch / 2`, so the row's centroid stays as
   close to the original centroid as the grid allows.

A trial is accepted only if all of these hold, else the other axis is tried,
else the set is left exactly as it was:

- it removes row defect (the total `row_defect_nm` falls) or the movable
  members had mixed orientations;
- every moved pose is legal (`Scene::legal`) against every other pose;
- each `fast_score` entry is no worse: constraint penalty, escape deficit
  (exact, without the 0.1 mm tie band of `meaningfully_better`), local
  connection length, and the last term, wirelength plus group spread plus
  power-domain penalty plus row defect. With the row defect in the last term,
  this is "wirelength not worse by more than the row defect removed";
- coarse congestion overflow is no worse;
- the complete placement passes `placement_solution_is_legal`.

Budget per seed: at most `ROW_SNAP_MAX_SETS` (32) sets and `ROW_SNAP_AXES`
(2) trials per set, so at most 64 trials; each trial costs one legality check
per moved member against the board, two `fast_score` evaluations, at most two
coarse routes and one full legality check. Accepted sets add to the
candidate's `refinement_move_count`. Progress reports `row_snapping` once and
`row_snap:REF` per set (REF its first movable member), only on boards with
candidate sets.

Row term in `fast_score`: the last entry adds `row_defect_nm` of the structure
metrics, so detailed refinement, cluster refinement and escape spacing do not
undo a row (or skew one) unless they gain at least as much wirelength. The
row candidates are computed once per board and cached on the `Scene`; on a
board with no placement groups, or with no two group members sharing a
footprint, the term is a cached emptiness check and zero, and the planner's
output is the same as before S1 (the `row_snapping` integration tests compare
against the planner with the term and the pass turned off through the
test-only `structure::without_row_structure`).

Cost, measured with the ignored `measure_the_fast_score_row_term` test
(release, 60 resistors in ten groups of six, every part a row candidate, 50
nets): `fast_score` 49.4 us with the row term against 42.5 us without, the
term alone 6.5 us. That is the worst case of a board made only of row
candidates; on CopperAssetTracker (six row sets, all in macros) a full
`plan-layout` took 66 s with S1 and 69 s with S0 back to back, and 125 s in
a later S1 run on the same busy laptop, so the difference is below the noise.

## Inferred repeat structure

`copper_place::repeats::infer_repeats` (placement structure plan, step S1b)
finds identical parts in identical circuit roles from the physical board's
footprints, values and nets alone. A flat source has no modules and so no
placement groups; this is how a board that writes 32 copies of an output stage
out by hand still gets row structure. There is no option, syntax or selector.
The result is computed once per board and cached on the `Scene`
(`Scene::repeats`); it does not depend on the order of placements, nets or
pads (everything is ranked by sorted value, components by reference).

Signatures. A component's initial label is its `(footprint, value)`. A pad is
described by its number, or by nothing on a two-pad footprint (its pads are
interchangeable: there is no polarity data, as for the orientation key). Each
round, a component's new label is the rank of its label together with the
sorted list of its pad descriptors; refinement stops when a round splits no
class or after `REPEAT_ROUNDS` (4) rounds. A pad's descriptor is its pad and
its net's descriptor:

- Shared net: a net on which some role, `(initial label, pad)`, occurs at
  `MIN_REPEAT` (3) or more pads, e.g. ground under 32 FET sources, a bank
  rail under eight connector pins, a supply under several identical
  decoupling capacitors. Its descriptor is the rank of the sorted multiset of
  its endpoint roles, fixed for the whole refinement, so two bank rails with
  the same structure look the same and no per-copy detail travels through a
  shared net. Net names are not used: a copy's external nets differ per copy
  (the multi-channel lesson of the plan).
- Private net: every other net. Its descriptor is the sorted multiset of the
  other endpoints, each `(label, pad)`, or `(initial label, no pad)` when the
  endpoint is a hub.

The threshold is not a fan-out number tuned to a board: a net is shared
exactly when it connects at least as many copies of one role as a repeat class
needs members, so it is shared by the repetition rather than part of one copy.
A net that joins one pad of several different parts (a local node, a signal
bus between distinct chips) stays private however large it is.

Hubs. A shared driver (an octal buffer, the controller) connects to every copy
through a different pin, and those pin numbers would make every copy unique.
A component is a hub when, through private nets, it reaches at least
`MIN_REPEAT` members of one coarse class through at least `MIN_REPEAT` of its
own pads. Coarse classes come from a first refinement in which other
endpoints are described by label only (no pads, no hubs). The final, pad-aware
refinement then describes a hub endpoint by its initial label only. Two-pad
parts are never hubs.

Classes and channels. Components with at least one pad on a net with another
pad and the same final label form a class; a class with at least
`MIN_REPEAT` members is a repeat class (members in reference order, classes in
order of their first member). A channel is a connected set of at least two
non-hub repeat-class members joined by private nets; hubs and shared nets do
not join channels. Channels with the same class of every slot (members sorted
by class, then reference) are replicas: a replica set has at least two
channels, its first channel is the prototype and members correspond slot by
slot. A channel in which one part differs (another value, another
connection) is no replica: refinement carries the difference to every part of
that channel within the round limit, so its parts drop out of the classes.

Reporting. `StructureMetrics.repeats` carries the classes, channels, replica
sets, hubs, the shared net count and the rounds run, and per class the row
sets of the placement: the members that are neither pin-relative targets nor
decoupling-link capacitors, bucketed like a group's (one footprint per class;
at least two such members), with the same neighbour rule, axis,
defect and orientation mix as group row sets. A repeat row set with the same
members as a group row set is counted under the group only. Each candidate's
`metrics` gain `repeat_class_count`, `repeat_member_count`,
`repeat_channel_count`, `repeat_replica_set_count`, `repeat_row_set_count`,
`repeat_row_defect_nm` and `repeat_orientation_mix`; the report's
`structure.repeats` has the detail with each row set's and channel's
courtyard box. `copper view --groups` draws repeat row sets as solid green
boxes labelled `cN` (the class index) and channels as dotted orange boxes
labelled with their first member and `rN` (the replica set).

Placement. The repeat row sets are row candidates alongside the group buckets
(`RowCandidates`) and take part in the `fast_score` row term and in row
snapping exactly like group row sets, after them in order and de-duplicated
against them (`structure::REPEAT_ROWS_IN_PLACEMENT`). Inferred classes are not
added to `board.placement_groups`, so group spread, the analytical seed and
legalization order are unchanged. Fixed, rigid-cluster and hard-macro members
are class members and form row sets, but row snapping never moves them.

Decoupling-link capacitors are class members but form no repeat row sets. A
board's identical decouplers (four 100 nF capacitors on four core pins) share
a class by role, yet each belongs next to its own pin. With them in the row
term, the fx10-bridge example's detailed refinement pulled its four `C_CORE`
capacitors towards a line that decoupling access then broke again: the
placement changed, the half-perimeter wirelength rose from 737.2 to 751.0 mm
and the repeat row defect rose from 0.48 to 1.0 mm. Group row sets keep the
S1 rule (only pin-relative targets are left out).
The replica sets and their slot correspondence are the input of
[Channel replication](#channel-replication) (plan step S6).

Cost. Detection is a few sorts per round over the pad descriptors; on a flat
197-part board of 32 six-part channels, four drivers and a controller it takes
under 1 ms, once per board. The row term then evaluates the repeat buckets on
every `fast_score` call: on that board (six repeat row sets) the term alone
costs 18 us of a 250 us `fast_score` call, about 7 % (the ignored
`measure_the_fast_score_row_term_on_a_flat_channel_board` test in
`tests/row_snapping.rs`, release, on a busy laptop). The grouped 60-resistor
case of `measure_the_fast_score_row_term` now also has repeat classes (the
interior members of its chains) and measures 14 us for the term against
6.5 us with groups only.

## Channel replication

`copper_place::replication::replicate_channels` (placement structure plan,
step S6) places the channels of a replica set (see
[Inferred repeat structure](#inferred-repeat-structure)) as units, all with
one arrangement, before ordinary legalization. It is on by default and has
no option, syntax or selector.

Why before legalization. On BysseControl-32 with only its connectors fixed,
the per-component legalizer already scrambles the 32 output channels (it
places the controller, the drivers, then all gate resistors, then all FETs,
and so on), and refinement recovers only a few percent. The score prefers
the hand layout, so the search, not the objective, had to change. A
post-pass that copies the best channel cannot work either: no channel is
compact enough to be a prototype and the target columns are occupied.

Position in the pipeline: per seed, after rigid clusters (their poses and
reservations are obstacles) and before legalization. When anything was
replicated, the analytical seed runs again with the copied members held, so
hubs and leftovers (drivers, input pull-downs) get targets next to their
channels; legalization then places them around the held channels. The
legalization order itself is unchanged: held members are placed first, as
fixed parts always are.

Eligibility. A replica set takes part when at least `MIN_REPLICAS` (3) of its
channels are eligible. A channel is not eligible when a member is a
rigid-cluster or hard-macro member, has a named region, is a target of a
relative rule or is a decoupling-link capacitor (another pass owns its
pose), when its members are on different sides, or when every member is
fixed. The anchor slot is the slot that is fixed in most channels (lowest
slot on a tie), else the slot with the largest courtyard area. A channel
whose anchor member is fixed is anchored; one without any fixed member is
free; one with a fixed member but a movable anchor is not eligible.
Ineligible channels count as fallen back.

Prototype. Built once per variant in the anchor's local frame at one build
channel: the first anchored channel whose other members are all movable
(else the first anchored channel; without anchors, a free channel with its
anchor at its seed centroid). Members are added in hop order from the
anchor over the channel's internal nets (nets with two or more of its pads
and no pad of another channel of the set). For each member, every grid
offset within a radius (twice the sum of the members' larger half extents,
at most 40 mm) in the variant's half plane, at relative rotations 0, 90, 180
and 270 degrees, is ranked by the internal half-perimeter wiring with the
members built so far, then the variant's aspect extent, then the channel's
box area, then the hub pads (pads on nets that leave the set) farthest
along the growth direction, then lateral offset and position. In that order
at most `PROTOTYPE_PROBES` (1500) candidates are examined; the chosen one
has the fewest anchored copy sites where its copy is illegal (exact
`Scene::legal` against fixed geometry and the copies built so far), then
the smallest escape-channel deficit, then the earliest rank. A candidate
must be legal at the build channel and keep its courtyard gap from every
virtual neighbour: each pose of one anchored channel's anchor relative to
another's within reach, carried to the build site, so the copies' pitch is
respected wherever the build channel sits (a channel at the end of a row
still sees the spacing of the middle). The deficit counts the member against
held geometry, the channel so far, the virtual neighbours' members and its
own copies there, and those copies against the channel so far. A site where
a member's copy is illegal takes no further copies in the build (that
channel will fall back).

Variants. Growth direction +x, +y, -x or -y of the anchor's frame (no member
origin behind the anchor along it) times aspect: stacked (narrow across the
direction) or side-by-side (short along it), eight in all. Mirrored
prototypes are not built: the physical board carries no reflection
symmetry of footprints, and a mirrored multi-pad part is not a rotation of
itself.

Application. Each variant is applied to every eligible channel, anchored
channels first (at the fixed anchor pose: offsets through
`transformed_local_point`, rotations added to the anchor's, so a channel
whose connector is turned by 180 degrees gets the arrangement turned by 180
degrees), then free channels (anchor at the set's most common seed
rotation, the arrangement's box centred on the channel's seed centroid,
snapped to the grid, then the nearest of `legalization_candidates` grid
positions where every member is legal, preferring the first with no escape
deficit against what is held). A channel is applied transactionally: every
member must be legal (exact `Scene::legal`, which also checks the member's
allowed rotations) against everything held, and a fixed non-anchor member
must already be exactly where the arrangement puts it; otherwise the whole
channel falls back to ordinary legalization and the other channels are
unaffected. The kept variant has the fewest fallbacks, then the smallest
escape deficit of the copied members against everything held, then the
shortest board half-perimeter wirelength (other parts at their seed
targets), then the earliest variant.

Keeping it. Copied members are added to the phase's `fixed_references`,
exactly like rigid-cluster members: legalization places them first, and
relative repair, detailed refinement (moves and swaps), row snapping and
decoupling access never move them. Escape spacing runs with the source
options plus the copied members, so it cannot translate a unit containing
one. Nothing moves a copied channel after replication; a free channel keeps
the position it was given. This is the simplest correct mechanism: no later
stage can make two copies differ, and no new move type has to keep a
replica set consistent.

Fallback to the unreplicated seed. When a seed that copied anything finds no
legal candidate, or its candidate has an escape-channel deficit on a pair
that involves a copied member, the seed runs again without replication. The
unreplicated result is kept when it is a candidate and the replicated one
is not, or when it has a lower constraint penalty, or the same penalty and
an escape deficit lower by at least 0.1 mm (the band of
`meaningfully_better`). The report then names the reason and counts every
channel as fallen back. Deficits between ordinary parts are not attributed
to replication and do not trigger the rerun, which would double the seed's
time.

Report. `StructureMetrics.repeats.replication` lists per replica set the
build channel, the chosen variant, the anchored channels and the channels
applied and fallen back, and `unreplicated` when the seed fell back. Each
candidate's `metrics` gain `channel_replicas_applied`,
`channel_replicas_fallen_back`, `repeat_replica_count` and
`repeat_replica_deviation_nm`: for every channel of a replica set after the
first, the RMS distance of its member origins from the first channel's,
slot by slot, after the best right-angle rigid fit (as for module
replicas); the report's `structure.repeats.replicas` has them per channel.
Progress reports `channel_replication`, then `channel_replication:REF` per
set (REF the first member of its first eligible channel) and
`channel_replication_set:SET:VARIANT:APPLIED:FALLEN_BACK`, and
`channel_replication_check` when the seed is rerun unreplicated. The
`copper view --groups` overlay is unchanged.

Byte identity. A board with no replica set, or whose replica sets have no
eligible channel with a movable member (every real board as committed:
BysseControl-32 and both LED rings fix every channel member), returns before
any work and plans exactly as before. The
`nothing_qualifies_plans_exactly_as_before` test compares against the
planner with replication off through the test-only
`replication::without_channel_replication`.

Cost. Per replica set and seed, eight prototype builds (each at most 1500
examined candidates per member, with exact legality at every anchored site
and pairwise escape deficits against the nearby geometry) and eight
applications. On BysseControl-32 with only its connectors fixed (one set of
32 five-part channels) the stage takes about 2.5 s per seed, including the
second analytical run. The seed as a whole gets much faster because 160
locked parts leave the later stages less to do: in the placement of a
`copper build` run, seed 0 took 3 s analytical, 2.5 s replication, 14 s
legalization, 29 s refinement, 3 s escape spacing and 14 s decoupling
access, against 4, 34, 57, 30 and 23 s before (busy laptop; `plan-layout`
124 s against 315 s).

Not done: replicas at angles other than multiples of 90 degrees (a
resistor cannot follow a 30-degree LED, so those channels fall back),
whole-channel or whole-set moves after replication (a copied channel never
moves again), swaps between channels of one class, and mirrored
prototypes.

## Plane-net terminal access

`copper_place::zone_reach` makes the planner place a pad of a regional
plane net inside that net's pour. Before it, plane nets entered placement only
as quartered spans (`planning_wirelength`, the analytical seed, the
legalization adjacency) and were left out of the satellite anchors, so a part
whose only nets are plane nets (a bank fuse between a supply pour and its
bank's pour) had no reason to sit where both pours reach it. On BysseControl-32
with its drivers free, one bank fuse landed about 75 mm from its bank's pour and
the bank stayed unconnected after routing.

Targets. `ZoneTargets` lists, per net with declared (non-macro) zones, the
zone outlines and holes, but only when every zone of the net is regional: a
net with one zone whose outline covers at least four fifths of the board
outline (holes allowed) is a plane that reaches every pad and is left out,
with all its other zones. A pad's reach is its distance to the nearest of its
net's areas (zero inside an outline and outside its holes, the boundary
counting as inside); zone layers are not distinguished, since a via inside
the outline joins an inner-layer pour. The board reach (`zone_reach_nm`) is
the sum over placed pads; a component's reach is cached per pose.

Use:

- `planning_wirelength` adds the board reach in full (a pad 5 mm from its
  pour needs a 5 mm feeder), so `fast_score`, refinement, escape spacing, row
  snapping and the candidate ranking (`weighted_wire_length_nm`) see it. The
  metrics report it separately as `zone_reach_nm`.
- The analytical pass pulls each pad outside its pour toward the nearest
  boundary point like a two-pin net (the same smooth span gradient).
- Satellite anchors: a movable ungrouped part whose nets are all excluded
  from the anchor computation (plane, power-domain and return nets) and that
  has regional pads is seeded at the point found by alternating projections
  onto its pads' zones (16 rounds, from the mean of the zones' box centres),
  which converges onto the common boundary of two touching pours.
- Legalization adds the candidate's reach, weighted 250 (a two-pin
  connection's adjacency weight, quartered like a plane net), to the
  incremental cost of ordinary (not pin-relative) components.
- Detailed refinement offers a component with nonzero reach, per allowed
  rotation, the 256 grid origins nearest its pose at which every regional
  pad is inside its net's areas, next to its local moves; the usual legality
  check and `fast_score` decide. A part bridging two pours therefore moves to
  a free gap on their boundary even when that gap is far from where
  legalization put it.

Byte identity: a board each of whose zone nets has a board-wide plane
(every real board of the ladder) has no targets; every term above is zero or
skipped and the planner's output is unchanged.

## Routed-length budgets in placement

`copper_place::length_budget` lets placement see `max_length` routing rules.
Their nets' estimated length is the octilinear minimum spanning tree over the
placed pad centres (each edge the shortest path of horizontal, vertical and
45-degree segments), held against the budget less a twentieth in reserve
(`planning_budget`); the excess, summed over budgeted nets, is
`length_budget_excess_nm`. The rectilinear tree is too pessimistic: on
BysseControl-32's hand layout the switch node `SW` is 19.1 mm by it against
its 16 mm budget, which the routed board meets. The Euclidean tree is too
optimistic: a free variant placed at 15.3 mm by it routed at 16.12 mm, since
the router's tracks start at pad centres and jog onto its grid.

- `fast_score`'s first term is the relative constraint penalty plus this
  excess, and the quality vector's first entry is `constraint_penalty_nm +
  length_budget_excess_nm`. The seed's hard checks still use the relative
  penalty alone: a candidate that cannot meet a budget is kept and reports
  the excess. Between seeds the excess ranks first, so a seed a little
  closer to its budget wins over one with much shorter wirelength (seen on
  a free BysseControl-32 variant before the legalization schedule below
  brought both seeds within budget).
- The analytical pass weights a budgeted net by its half-perimeter over the
  planning budget, between one and four times an ordinary net.
- Legalization schedules the movable parts of each budgeted net together
  (`relative_cluster_order` merges them into one unit, before the ordinary
  order, as it does for maximum-distance units; escape spacing keeps its own
  units), adds the excess of the nets a candidate takes part in to the
  relative penalty of its rank (so it weighs a hundred times the incremental
  cost for ordinary components), and, when a part's budgeted net is over its
  planning budget with the part at its analytical target, probes up to 512
  budget-reaching poses (below) before its ordinary domain.
- Budget-reaching poses (`length_budget::reaching_origins`): grid origins
  that put the part's pad within half the budget (L1) of the net's nearest
  other placed pad or of the centroid of its other placed pads, nearest
  first. Detailed refinement offers up to 512 per allowed rotation to a part
  on a net over its planning budget; one-component moves alone are too local
  to fold a chain (inductor, diode, capacitor, converter in a line) into a
  cluster.

A board without budgets plans exactly as before. On a board with budgets the
legalization order changes even when every estimate is within its budget
(the budgeted parts are scheduled together); the other terms are zero then.

## Declared net width

`copper_place::net_width` lets placement see a net's declared routing width.
Before it, every net counted alike: the planning wirelength, the analytical
gradient and the spreading weighted a 2 mm battery net like a 0.18 mm logic
net, and the density model gave every signal pad one default track pitch.

Lane and factor (`NetWidths`, cached on the `Scene`). A net's lane is its
widest nonzero routing-rule `width` (the default track width without one), at
least the board's minimum track width, plus its largest nonzero rule
clearance, at least the minimum clearance; a net without either is exactly the
default lane, the default track width plus the minimum clearance (the track
pitch of the density model and the coarse routing estimate). Lanes below the
default count as the default. The factor is lane over default lane: on a
JLCPCB board (0.2 mm default, 0.09 mm clearance) a 1 mm net is 1.09 / 0.29 =
3.76 default tracks, a 0.3 mm net 1.34. It is the routing room the net takes
per millimetre in units of an ordinary track, the quantity the density model
already counts in, so there is one derived factor and no tuned constant.

Pull. The pull factor is the factor, except for plane nets (quartered span,
as before) and supply-domain nets (`supply` declarations), whose pull factor
is one: the power-domain term pulls those ([supply-domain
placement](#supply-domain-placement)), normalised per consumer so that a
large rail does not overwhelm the signals, and a width factor on a rail's
bounding box undoes that normalisation. On the free BysseControl variant
`bysse_b` the 17-pad 1 mm `V5` rail pulled by its factor moved the drivers
together: crossings 297 to 338, estimated vias 105 to 117; with supply nets
excluded the variant plans as before. The pull factor enters:

- `planning_wirelength`: the net's span times its factor (exact integer,
  `span * lane / default lane`), so `fast_score`, refinement, cluster
  refinement, escape spacing, row snapping and the candidate ranking
  (`weighted_wire_length_nm`) see it. `half_perimeter_wire_length_nm` stays
  the unweighted measure.
- The analytical pass: the net's smooth span gradient times its factor,
  together with the length-budget factor.
- Density spreading: a part moves by the strength over its part factor, the
  mean pull factor over its connected signal pads
  (`NetWidths::part_factor`), that is the look-ahead and the pass's own
  position weighted one to the factor less one. The look-ahead places parts
  by their order along each cut, not by their nets, so a part whose wide
  path runs along the bottom of a pile is laid out with the rest of that
  edge, into whatever free area lies beyond it; the share keeps it near the
  line between its path's ends. A part with ordinary connections has factor
  one and moves as before.

Demand. In the density model each connected signal pad's routing lane is its
net's lane wide instead of one default pitch (supply nets included: the
copper is as wide whatever pulls the net); plane-net pads keep their via
pitch. This raises the inflation of boards with wide nets.

Escape spacing already used each net's rule width and clearance for its
depth and transit lanes; it is unchanged. Two-terminal passives still demand
no via banks. Legalization's adjacency weights and ordering are unchanged.

A board whose nets are all declared at or below the default lane (no rule,
or a narrower one) plans exactly as before: every factor is one and every
expression reduces to the old one.

### Hard-macro copper, mechanical holes and other macros' reservations

A hard macro's tracks and vias move with its anchor. Placement checked them
against other parts' lands but not against the board's mechanical holes and
slots, which physical DRC does (`DRC-HOLE-CLEARANCE`, and
`DRC-DRILL-SPACING` for a via drill): a pose that put macro copper on a slot
was only caught by the macro acceptance preflight, which discards the whole
seed. The legality check now rejects an anchor pose whose macro copper
(tracks as capsules, vias at their copper diameter) comes within the hole
clearance of a mechanical hole or slot; the result is cached with the
macro's copper per anchor pose. On the frozen CopperLightgun copy with
width-aware placement, seed 1 had placed `RECOIL/U_DRIVER`'s macro with via
42 on the `RECOIL_KEY_REAR` slot and was discarded at the preflight.

The same gap existed between macros: placement kept a macro's protected
regions clear of other parts' courtyards, but not of another macro's tracks
and vias, which hard-macro acceptance rejects as a hard error ("hard-macro
copper intrudes into another macro reservation", raised in the global stage
after placement, so the whole route failed). When the candidate is a macro's
anchor, legality now also rejects the pose if its tracks or vias meet a
placed macro's protected regions, or that macro's copper meets its own,
with the predicate acceptance uses (`hard_macros::copper_meets_regions`:
tracks on a region's layer, vias spanning one, 1 nm). Disjoint bounding
boxes skip the exact test. Macro polygons are not checked there; acceptance
still checks them. The
width-aware placement of the CopperLightgun `board_r2` source reached such a
pose and failed this way before the check.
