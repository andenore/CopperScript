# Placement structure plan: grouping, rows and replication

Status: proposal, 2026-11-26. S0 (`cfb5cfa1`), S1 (`e17d59e5`), S1b
(inferred repeat structure, `3bd2edcb`) and S6 (channel replication, rebuilt
as placement of channels as units before legalization, `ae6dd8ce`) are
committed on branch `placement-structure`; the S6 route-gate follow-ups
(plane-net terminal access, length budgets, escape-aware decoupling access)
are committed there too (`0e8db439`). The seed part of S3 (group seed
centres) and a wider second search for exhausted joint regional
reservations are committed (`4fe9e258`); seeds on worker threads and shared
hard-macro legality data (plan time, below) are implemented on the branch
(uncommitted). The S3 score terms, S2, S4 and S5 are not started (see S3's
status for why). Six synthetic benchmark boards and the diagnostic
`--placement-ablate` option measure what each feature does on movable parts
([ablation](#ablation-on-synthetic-benchmark-boards), 2026-11-29).

The placer produces legal, routable placements, but it treats structure
(modules that stay together, rows of identical parts, repeated channels) only
as a weak pull or as hand-authored rules. This plan adds structure in six
steps, each measurable and each safe to stop after.

## What the placer does today

Checked against `crates/copper-place` on branch `codex/lightgun-placement`
(`dbe8ad07`).

| Concern | Current behaviour | Where |
| --- | --- | --- |
| Group cohesion in the seed | Pull toward the group centroid, strength at most 0.25 | `seed.rs`, group loop in `analytical_place` |
| Group cohesion in scoring | L1 distance of members from the anchor, divided by 20 and added to wirelength | `metrics.rs`, `group_spread`, `fast_score` |
| Group cohesion in ranking | Last of ten entries in the quality vector | `metrics.rs`, `quality_vector` |
| Group sources | `placement_group` constraint, proximity constraints, one group per module instance (priority 100, anchor is the part with most pins), one per interface | `copper-pcb/src/physicalize.rs` |
| Legalization order | Hierarchy groups no longer count (this branch) | `legalize.rs`, `component_priorities` |
| Refinement moves | One component at a time, then position swaps of connected pairs | `refine.rs`, `detailed_refine` |
| Whole-unit moves | Only rigid clusters and escape-spacing units | `clusters.rs` `refine_rigid_clusters`, `refine.rs` `spread_escape_components` |
| Alignment | Authored `constraint align(...)` only: span along an axis within a tolerance | `scene.rs`, `RelativePlacementKind::Align` |
| Orientation | Chosen per component by rank | `legalize.rs`, `best_legal_choice` |
| Repeated modules | `ModuleInstance { reference, module }` is known to the compiler, unused by the placer | `copper-lang/src/model.rs` |
| Support-bank patterns | Documented, not ported to Rust; trials must be zero | `docs/placement-internals.md` |

Consequences:

- Nothing prevents a foreign component from sitting inside a group, and
  nothing rewards a compact group outline.
- A module that lands in a poor spot can only be fixed by moving its parts one
  at a time, each move judged alone.
- Identical neighbours do not form rows and do not share an orientation.
- Each instance of a repeated module is placed independently.

## What other tools and the literature do

- **Rooms and replication.** Altium groups each channel into a room and copies
  placement and routing between rooms of the same type; it also offers this
  for flat projects through a channel class
  ([Altium multi-channel design](https://www.altium.com/documentation/altium-designer/schematic/creating-multi-channel-design?version=3.0),
  [flat-project replication](https://resources.altium.com/p/multi-channel-design-with-a-flat-project)).
  KiCad relies mostly on the Replicate Layout plugin; its native Repeat Layout
  has open problems with mismatched external nets and nested sheets
  ([forum report](https://forum.kicad.info/t/kicad-10-repeat-multichannel-layout-fails-with-no-compatible-component-found-when-hierarchical-sheet-pins-are-connected-to-different-external-nets/70177),
  [nested-sheet issue](https://gitlab.com/kicad/code/kicad/-/work_items/20339)).
  Lesson: match instances by internal topology, and expect external nets to
  differ per instance.
- **Region constraints in analytical placers.** DREAMPlace 3.0 handles fence
  regions inside global placement because ignoring them until legalization
  costs quality
  ([slides](https://limbo018.github.io/publications/papers/PLACE_ICCAD2020_Gu.slides.pdf)).
  Lesson: group shape belongs in the seed and the score, not only in a late
  repair pass.
- **Groups as super-blocks.** Analog placers pack a matched group as one block
  so unrelated blocks cannot interleave
  ([Ma, Young and Pun, ICCAD 2007](https://webarchive.lib.cuhk.edu.hk/20210407140955mp_/http:/www.cse.cuhk.edu.hk/~fyyoung/paper/iccad07_analog.pdf)).
  Lesson: the intrusion rule and group-level moves are the standard answer.
  Symmetry and common-centroid constraints from that literature are IC
  matching concerns and are out of scope here.

## Principles

- **On by default, no per-board knobs.** Each step must be good enough to
  ship as default behaviour or it does not ship.
- **Never trade legality or routability for looks.** A structural move is
  accepted only if constraint penalty, escape deficit and congestion overflow
  are no worse.
- **Bounded and transactional.** Every pass has a fixed work budget and leaves
  the placement unchanged when it rejects a trial.
- **No change when nothing qualifies.** A board with no groups, no identical
  neighbours and no repeated modules must produce byte-identical output.
- **Measure before changing.** Step S0 lands first and its numbers decide the
  order of the rest.

## Steps

### S0. Structure metrics and view (no behaviour change)

Add to `PlacementMetrics` and the layout report:

- `group_fill`: for each group, sum of member courtyard areas divided by the
  area of the group's bounding box. Reported per group and as a weighted mean.
- `group_intrusions`: count of non-member courtyards overlapping a group's
  bounding box, and the overlap area.
- `row_defect_nm`: for each set of same-footprint members of one group that
  are near each other, the span across the row axis. Zero means aligned.
- `orientation_mix`: for the same sets, members not at the most common
  rotation.
- `replica_deviation_nm`: for instances of the same module, the RMS position
  difference after the best rigid transform onto the first instance.

Add a `copper view` overlay that draws group bounding boxes and marks
intruders. Record the baseline for the five ladder boards, BysseControl-32 and
CopperLightgun in this document.

Size: small. Risk: none to output.

Status (2026-11-26): implemented, baseline not yet recorded.

- `copper_place::structure` computes the metrics; `PlacementMetrics.structure`
  holds them. Exact definitions, including the thresholds, are in
  [placement internals](placement-internals.md#structure-metrics).
- Each candidate's `metrics` in the layout report gains `group_fill_ppm`,
  `group_intrusion_count`, `group_intrusion_area_um2`, `row_set_count`,
  `row_defect_nm`, `orientation_mix`, `replica_count` and
  `replica_deviation_nm`; the report's `structure` section has the per-group
  boxes, intruders, row sets and replica fits.
- `copper view TARGET --groups` draws group boxes and intruders from a
  `plan-layout` report or a saved `PhysicalBoard` state. `route-board` reports
  carry no layout metrics, so a routed run needs its
  `final-board.state.json` (`--checkpoint-dir`).
- Row neighbours: within 3 courtyard pitches (larger courtyard side) on both
  axes. Pin-relative targets are excluded from rows.
- Two-pad parts count 0 and 180 degrees as one orientation; there is no
  polarity data yet.
- Replicas: the physical board has only `module:<path>` names, so instances
  are matched by member reference suffix and footprint, not by module type.
- Nothing reads the new values when ranking, so placements are unchanged.
- Sample, `examples/hierarchical_board` (`plan-layout --offline
  --allow-proxy-footprints`): fill 47.2 % weighted, one intrusion (R2 into
  `module:PWR`, 0.48 mm2), two row sets with 1.27 mm total defect and one
  mixed orientation, no repeated modules. The ladder, BysseControl-32 and
  CopperLightgun numbers are in [Baseline](#baseline).

### S1. Row snapping

A transactional pass after `detailed_refine`.

1. Collect candidate sets: same footprint, same group, at least two members,
   each within a few pitches of another member.
2. Pick the row axis from the larger spread; pick the row coordinate as the
   on-grid median; pick the pitch as courtyard extent plus the required gap.
3. Pick one rotation that every member allows, preferring the current
   majority.
4. Accept the snapped set if every pose is legal and the acceptance rule
   below holds; otherwise try the other axis, then leave the set alone.

Acceptance rule: constraint penalty, escape deficit and local connection
length not worse; wirelength term not worse by more than the row defect
removed. `row_defect_nm` joins `fast_score`'s last term so later refinement
does not undo the row.

Members with pin-relative rules (decoupling capacitors bound to a pin) are
excluded: their position is owned by the proximity rule, and the unported
support-bank patterns are the right home for them.

Size: medium. Risk: low; purely additive and gated.

Status (2026-11-26): committed on branch `placement-structure`
(`e17d59e5`). The exact rule is in
[placement internals](placement-internals.md#row-snapping).

- `copper_place::rows::snap_rows` runs after escape spacing and before
  decoupling access. Escape spacing is finished, so its deficit is protected
  directly as an acceptance term; decoupling access moves only decoupling
  capacitors, which the pass never moves, and its macro materialization sees
  the snapped poses.
- Candidate sets come from the S0 definition, now shared:
  `structure::RowCandidates` (cached on the `Scene`) feeds the metric, the
  `fast_score` row term and the pass. The pass also leaves fixed,
  rigid-cluster, hard-macro and decoupling-capacitor members in place.
- Snapping: row axis first, then the other; median row coordinate on the
  grid; members keep their order; pitch is courtyard extent plus the
  checker's pair courtyard gap, rounded up to the grid; centroid kept; one
  orientation every member allows, majority first, two-pad 0/180 kept.
- Acceptance: the snap removes row defect or unifies a mixed orientation;
  moved poses legal; every `fast_score` entry no worse (penalty, exact escape
  deficit, local length, wirelength plus row defect); coarse overflow no
  worse; complete placement legal. Otherwise the set is untouched.
- Budget: at most 32 sets and 2 trials per set per seed.
- `row_defect_nm` is added to the last `fast_score` term. Boards with no
  groups or no two same-footprint group members skip it after a cached
  check and plan byte-identically (tested against the planner with the term
  and the pass off). Where every part is a row candidate the term costs about
  15 % of a `fast_score` call (6.5 of 49.4 us).
- Two-pad polarity is still unknown, so a polarized two-pad part may be
  turned by 180 degrees relative to its neighbours.

### S1b. Inferred repeat structure

S0 and S1 only see `board.placement_groups`, and 7 of the 10 boards of the
baseline have none because their sources are flat. BysseControl-32 writes its
32 identical output channels out by hand. Structure stays fully automatic (no
syntax), so the placer infers repetition from connectivity:

1. Detection (`copper_place::repeats`, cached on the `Scene`): bounded colour
   refinement (Weisfeiler-Lehman) of `(footprint, value)` by pad and net
   descriptors. A net is shared when one role (initial label, pad) occurs at
   three or more of its pads, and is then described by its fixed role
   multiset, not its name, so bank rails of identical banks look alike. A
   component reaching three members of one coarse class through three of its
   own pads is a hub (an octal driver, the controller) and is described
   without its pins. Classes of three or more are repeat classes; non-hub
   members joined by private nets form channels; channels with the same class
   per slot are replicas, with a slot-by-slot correspondence for S6.
2. Reporting: classes, channels, replica sets and the repeat-class row sets
   (same neighbour rule as group rows) in the structure metrics, the layout
   report and `copper view --groups` (green row boxes, orange dotted channels).
3. Placement: repeat-class row sets are row candidates after the group
   buckets, de-duplicated against them, in the same `fast_score` term and S1
   pass. They are not added to `placement_groups`. Decoupling-link capacitors
   are left out of repeat rows (each belongs to its pin).

Status (2026-11-27): committed on branch `placement-structure`
(`3bd2edcb`), on by default. The exact rule is in
[placement internals](placement-internals.md#inferred-repeat-structure).

- BysseControl-32 is found as intended: 32 connectors, diodes, FETs, gate
  resistors, gate pull-downs and input pull-downs (six classes of 32), four
  drivers, four fuses and two classes of four decouplers; the drivers and the
  controller are hubs; 32 five-part channels (connector, diode, FET, both gate
  resistors) form one replica set, the input pull-down (attached only to hubs
  and ground) is a class but no channel member. Every part of that board is
  fixed, so its placement cannot change.
- Of the ten boards measured, every placement is byte-identical to `e17d59e5`
  with detection reported only and with repeat rows in placement: the repeat
  row members are fixed (BysseControl-32, both LED rings, the weave demo),
  hard-macro members (CopperAssetTracker) or decouplers (fx10-bridge). No
  board changed placement, so no routing comparison was needed.
- A first version kept decouplers in repeat rows; fx10-bridge's four
  `C_CORE` capacitors then changed its placement for the worse (HPWL 737.2 to
  751.0 mm, repeat row defect 0.48 to 1.0 mm), which is why they are excluded.
- Rows are found with the S0 neighbour reach (three courtyard pitches). On
  BysseControl-32 that finds the connector, diode and FET rows, but not the
  0603 resistor rows: their 10 mm channel pitch exceeds the 0603 reach
  (about 9 mm). S1 also snaps a row to its minimum pitch; for repeat rows
  spread over channels a pitch that keeps the channel spacing would suit
  better. Neither is changed here.
- The row metric is not meaningful on a ring: the LED rings report 2-member
  rows of neighbouring LEDs on the arc with about 8 mm defect each. Their
  LEDs are fixed; a movable ring would rely on the acceptance rule.

### S2. Orientation consistency

Add a tie-break to `best_legal_choice` and to the refinement move: among poses
of equal rank, prefer the rotation already used by same-footprint members of
the same group. For two-pin parts, 0 and 180 count as the same unless the part
is polarized. This is a tie-break only, so it cannot worsen any existing
score.

Size: small. Risk: low, but it changes output on most boards; needs the full
ladder comparison.

### S3. Group shape in the score

Replace the anchor-distance sum with two terms:

- **Compactness:** half-perimeter of the group's bounding box minus the
  half-perimeter of a square of the same total courtyard area.
- **Intrusion:** overlap area between non-member courtyards and the group's
  bounding box, converted to a length.

Nested modules need no new data: a sub-module's members are a subset of its
parent's, so both groups are scored and the inner one binds tighter. Weight
the intrusion term above compactness so a group prefers being slightly larger
to being interleaved.

Keep the centroid pull in the analytical seed; add a mild repulsion of
non-members from group centroids so seeds start separated.

Size: medium. Risk: medium. This changes the objective on every board with
modules, so it needs before/after routing results, not just placement metrics.

Status (2026-11-27): the seed part is implemented on branch
`placement-structure` (uncommitted), on by default; the score terms are not.
The exact rule is in
[placement internals](placement-internals.md#group-seed-centres).

Where the scatter comes from, measured stage by stage on CopperLightgun (the
group fill and intruders of the planner's poses after each stage of seed 0,
with the committed planner):

| Stage | `RECOIL` fill / intruders | `PWR` fill / intruders | `RECOIL` / `PWR` members off the board |
| --- | ---: | ---: | ---: |
| initial seed | 249 % / 34 | 198 % / 33 | 108 / 35 |
| analytical | 30 % / 44 | 30 % / 9 | 93 / 25 |
| rigid clusters and regional reservations | 28 % / 29 | 9 % / 61 | 76 / 19 |
| legalization | 16 % / 31 | 12 % / 56 | 0 / 0 |
| refinement | 16 % / 25 | 12 % / 56 | 0 / 0 |
| escape spacing, rows, decoupling (final) | 16 % / 25 | 12 % / 56 | 0 / 0 |

The modules are scattered by the seed: every group centre sat on a spiral
around the centre of the outline's bounding box, which on the gun-shaped
outline is in the empty notch beside the grip, so after the analytical pass
most `RECOIL` and `PWR` members were still off the board, on top of each
other. The rigid macros then searched the whole board for a pose
(`cluster_wide:NAME`, 166 s and 477 s in the earlier run) because no site
near their off-board targets was legal, and legalization packed the modules,
interleaved, into the nearest board area. Refinement and the later passes
change the structure very little (`RECOIL` intruders 31 to 25, fill the
same), as on BysseControl-32, where a post-pass could not undo scatter
already present in the legalized seed. So the change is in the seed, not in
the score or in a late repair pass: groups start at their anchors, on the
board and apart from each other (internals: group seed centres). Score terms
for compactness and intrusion and S4's group moves were not built: the
measurements show the structure is fixed by legalization, which works from
the seed's targets, and a term in `fast_score` would only weigh in the
refinement that already changes little.

### S4. Group moves in refinement

Add three moves to `detailed_refine`, built on the whole-unit translation that
`spread_escape_components` and `refine_rigid_clusters` already use:

- translate a group by nearby grid offsets;
- swap two groups whose bounding boxes are of similar size;
- rotate a group by 90 or 180 degrees about its anchor, where every member
  allows the resulting rotation.

Groups containing fixed or rigid members are skipped. Budget: a fixed number
of trials per group per pass, drawn from the existing refinement budget.

Size: medium. Risk: medium; runtime must be measured on AssetTracker and
BysseControl.

Status (2026-11-27): not built. On CopperLightgun a whole module cannot be
translated legally once the board is packed (`RECOIL` alone holds three rigid
macros and two region-bound connectors), and the stage measurements under S3
show the structure is decided by the seed and legalization; the group seed
addresses that directly. Group moves remain an option for small modules if a
later measurement shows refinement leaving one in a poor spot.

### S5. Module-first legalization

Legalize a module as a unit: place its anchor, then pack its members around it
with `pack_local_components`, in hop order from the anchor. This reuses the
"ordinary companions of movable macros" machinery added on this branch. If the
pack fails within budget, fall back to today's per-component order.

Do this only if S0 numbers after S3 and S4 still show modules fragmenting
during legalization. It is the step most likely to interact with the region
reservation and repair logic that just changed.

Size: large. Risk: high.

### S6. Channel replication

The first version of this step (replicate the best-placed instance after
refinement) was measured before it was built and could not work: on
BysseControl-32 with only the 38 connectors fixed (the "free" variant
below), no channel came out of legalization compact enough to be a
prototype, the copies' target columns were occupied by other channels'
parts, and refinement recovered only 6 % of the wirelength. The scramble is
made by legalization (controller, drivers, then all gate resistors, then all
FETs, ..., diodes last), while the score already prefers the hand layout. So
S6 was rebuilt to place channels as units before legalization.

What was built (`copper_place::replication`, on by default, no option,
syntax or selector; exact rule in
[placement internals](placement-internals.md#channel-replication)):

1. Input: the inferred replica sets of S1b and their slot correspondence.
   A set takes part with at least three eligible channels (no member owned
   by a rigid cluster, hard macro, region, relative rule or decoupling link;
   not every member fixed). The anchor slot is the slot fixed in most
   channels, else the largest member.
2. Prototype: built in the anchor's frame at one anchored channel by adding
   members in hop order from the anchor, each at the grid pose with the
   fewest illegal copy sites, then the least escape deficit (against held
   geometry, the channel so far and copies at every pitch the set has), then
   the shortest internal wiring, aspect, box area and outward hub pads.
3. Variants: growth direction (4) times stacked or side-by-side (2). Each is
   applied to every channel through the correspondence, anchored channels
   at their fixed anchor pose (a 180-degree connector turns its copy),
   free channels at their seed centroid; transactionally per channel. The
   variant with the fewest fallbacks, then least escape deficit, then
   shortest wirelength is kept. Mirroring is not built (no footprint
   reflection data).
4. Keeping it: copied members are locked for the rest of the seed exactly
   like rigid-cluster members (phase `fixed_references`, and escape spacing
   gets them too); the analytical seed reruns with them held, so hubs and
   leftovers are pulled to their channels and legalization places them
   around the held channels (no change to legalization order was needed).
5. Fallback: a channel that cannot be copied (illegal member, rotation not
   allowed, fixed member elsewhere) goes back to ordinary legalization alone.
   A seed that copied anything and then found no candidate, or has an
   escape deficit on a pair with a copied member, is rerun unreplicated and
   the better one on (penalty, escape deficit) is kept. A set whose anchors
   are mostly not a right angle apart (a ring) is left alone.
6. Report: per set the build channel, variant, anchored / applied / fallen
   back channels; `channel_replicas_applied`, `channel_replicas_fallen_back`,
   `repeat_replica_count` and `repeat_replica_deviation_nm` (RMS deviation of
   each channel from its set's first channel after the best right-angle rigid
   fit) per candidate; progress `channel_replication...`. The view overlay
   is unchanged.

Status (2026-11-27): committed on branch `placement-structure`
(`ae6dd8ce`). Results are in [S6 channel replication](#s6-channel-replication)
under Baseline; the free variants did not yet pass the route gate, which the
[route-gate follow-ups](#s6-route-gate-follow-ups) address.

Follow-ups, still relevant: replicas at non-right angles (the LED rings), a
whole-set move after replication (copied channels never move again, so a
free channel keeps its first position), same-class swaps between channels,
mirrored prototypes for symmetric parts and hub placement (the input
pull-downs end up in a cluster by the controller rather than in a row by
their drivers). Zone-aware placement of plane-net terminals is done (see
[route-gate follow-ups](#s6-route-gate-follow-ups)).

Size: large. Risk: medium; isolated to boards with movable replica channels.

## Order and stopping points

| Order | Step | Depends on | Stop here if |
| --- | --- | --- | --- |
| 1 | S0 metrics | none | never; always land |
| 2 | S1 rows | S0 | baseline shows few row candidates |
| 3 | S2 orientation | S0 | ladder shows routing regressions |
| 4 | S3 group shape | S0 | fill and intrusion are already good |
| 5 | S4 group moves | S3 | S3 alone fixes fragmentation |
| 6 | S6 replication | S0, S1b | no board in use has movable repeated channels |
| 7 | S5 module-first | S3, S4 | modules no longer fragment |

S6 comes before S5 because it is isolated, while S5 touches the legalizer
core. As built, S6 does not need S4: it places inferred channels as units
before legalization, which is the part of S5 that the BysseControl-32
measurement showed was needed for repeated channels.

## Validation for every step

- Unit tests on synthetic boards for the new pass, including the rejection
  paths.
- A "nothing qualifies" test asserting byte-identical placement.
- The five ladder boards plus BysseControl-32 and CopperLightgun, before and
  after: routed connections, vias, routed length, native opens and DRC,
  pipeline time, and the S0 metrics. No board may gain opens or DRC
  violations.
- Rendered before/after views of at least one board per step, looked at
  before committing.

## Baseline

Measured 2026-11-26 on a Windows laptop with other work running, so times
are indicative only. Placement: `copper plan-layout --locked --offline` with
each ladder board's placement options (`--layers`, `--fab-profile`,
`--candidates`, `--width-mm`, `--height-mm`, `--placement-grid-mm`,
`--allow-proxy-footprints`), selected candidate. S0 is the committed
`cfb5cfa1` binary; S1 is this branch. "Same" means the written
`placed.kicad_pcb` is byte-identical between the two. Fill is the weighted
group fill; intrusions are count / area; rows are row sets / defect /
orientation mix.

| Board | Fill S0 / S1 | Intrusions S0 / S1 | Rows S0 | Rows S1 | Placement | Plan time S0 / S1 |
| --- | ---: | ---: | ---: | ---: | --- | ---: |
| hierarchical_board (proxy) | 47.2 % / 51.5 % | 1, 0.48 mm2 / 0 | 2 / 1.27 mm / 1 | 2 / 0.27 mm / 0 | changed | 1.6 / 1.7 s |
| browser-routing-demo | no groups | none | none | none | same | 0.1 / 0.1 s |
| browser-routing-weave | no groups | none | none | none | same | 0.1 / 0.1 s |
| round-led-ring | no groups | none | none | none | same | 121 / 112 s |
| nrf52 | no groups | none | none | none | same | 124 / 103 s |
| full-vertical | 74.4 % | 14, 54.2 mm2 | 2 / 0 / 0 | 2 / 0 / 0 | same | 37 / 36 s |
| cm4 | blocked | | | | | |
| fx10-bridge | no groups | none | none | none | same | 120 / 126 s |
| led-ring (CopperLedRing) | no groups | none | none | none | same | 3.1 / 1.5 s |
| asset-tracker (CopperAssetTracker) | 62.5 % | 60, 215.2 mm2 | 6 / 5.6 mm / 0 | 6 / 5.6 mm / 0 | same | 69 / 66 s |
| BysseControl-32 (CopperOrgan) | no groups measured | none | none | none | same | 103 / 6.7 s |
| CopperLightgun | failed | | | | | 3083 / 2233 s |

- cm4: `PKG011`, CopperLib `1c169988` is in no local package cache. The other
  boards ran on copies: kicad-footprints `7ebfa6b2` and CopperLib `50655eff`
  copied into this worktree's (ignored) `.copper-cache`, and the consumer
  projects copied with their caches out of their folders.
- CopperLightgun (with a copy of the CopperLib working tree it replaces to)
  finds no legal candidate in either build: hard-macro physical acceptance of
  `RECOIL/U_EFUSE` fails with pad DRC-SHORTs after 189 accepted placements on
  both seeds. Its baseline needs that macro fixed first. The cause is not
  the macro: see [CopperLightgun](#copperlightgun) below.
- full-vertical's two row sets are already aligned with one orientation, and
  the row term changes no refinement decision there.
- asset-tracker's six row sets (5.6 mm of defect, mostly `L_LOGIC` and
  `L_MODEM`) are all members of the two TPS63020 physical macros, which row
  snapping never moves and refinement cannot move, so its placement is
  unchanged.
- hierarchical_board: `PWR/R_BOTTOM` and `PWR/R_TOP` now share a row and a
  rotation, and `R2` no longer intrudes on the `module:PWR` box. The
  remaining 0.27 mm is `PWR/C_IN` / `PWR/C_OUT`, which stay where they were;
  both are held by `max_distance` rules to the regulator and the inductor,
  and the pass does not report which acceptance term refused them.
- BysseControl-32: the S0 run was the first plan in that copied folder; the
  103 s against 6.7 s difference is not explained by the placement, which is
  identical.

Routing, `copper bench` with `--offline --allow-proxy-footprints`, only for
the board whose placement changed (the others place byte-identically under
the same placement options, so their routing is that of S0; the ladder
numbers in [routing](routing.md#measuring-a-change) stand):

| Board | Build | Completion | Opens / connections | DRC | Vias | Length | Time |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| hierarchical_board | S0 | 1.0 | 0 / 24 | 4 | 13 | 125.273 mm | 1.0 s |
| hierarchical_board | S1 | 1.0 | 0 / 24 | 3 | 13 | 124.846 mm | 0.7 s |

The proxy footprints' pads reach past their body rectangles
([placement internals](placement-internals.md#structure-metrics)), so the DRC column of this proxy board is not a fabrication
measure. Few real boards have row candidates that S1 may move: of the ten
that ran, only the proxy example changed. That matches the stopping rule
"baseline shows few row candidates"; S2 (orientation) and S3 (group shape)
address what the intrusion and fill numbers show.

### S1b inferred repeat structure

Measured 2026-11-27 the same way (same copies, caches and placement options;
cm4 and CopperLightgun skipped for the reasons above). HEAD is `e17d59e5`;
"report" is S1b with detection and reporting only; "S1b" adds repeat rows to
the row term and row snapping (decouplers excluded). Repeat rows are row sets
/ defect / off-orientation members; the numbers are the same in both S1b
builds except where noted. "Same" means `placed.kicad_pcb` is byte-identical
to HEAD in both S1b builds.

| Board | Classes (members) | Channels, replica sets | Hubs | Repeat rows | Placement | Plan time HEAD / report / S1b |
| --- | ---: | --- | --- | ---: | --- | ---: |
| BysseControl-32 | 10 (208) | 32, one set of 32 x 5 | U_DRV1-4, U_MCU | 8 / 0 / 0 (report: 9 / 0.5 mm / 0) | same | 10.6 / 7.3 / 8.7 s |
| led-ring (CopperLedRing) | 2 (24) | 12, one set of 12 x 2 | U1 | 8 / 58.9 mm / 8 | same | 136 / 113 / 1.9 s |
| round-led-ring | 2 (24) | 12, one set of 12 x 2 | U1 | 8 / 58.9 mm / 8 | same | 38 / 1.3 / 1.3 s |
| asset-tracker (CopperAssetTracker) | 4 (15) | none | none | 2 / 0 / 0 | same | 66 / 60 / 64 s |
| fx10-bridge | 1 (4) | none | none | 0 (report: 1 / 0.48 mm / 1) | same | 118 / 12 / 12 s |
| browser-routing-weave | 1 (8) | 4, one set of 4 x 2 | none | none | same | 0.0 / 0.1 / 0.0 s |
| hierarchical_board (proxy) | none | none | none | none | same | 0.5 / 0.4 / 0.4 s |
| browser-routing-demo | none | none | none | none | same | 0.0 / 0.1 / 0.0 s |
| full-vertical | none | none | none | none | same | 31 / 35 / 33 s |
| nrf52 | none | none | none | none | same | 11.5 / 1.7 / 2.0 s |

- Times are of single back-to-back runs on a busy laptop; the large HEAD
  times of led-ring, round-led-ring, nrf52 and fx10-bridge are first runs
  after a long pause and are not caused by the placement, which is identical.
- BysseControl-32's classes: 32 each of `J_SOL`, `D`, `Q`, `R_GATE`, `R_GPD`
  and `R_IPD`; four each of `U_DRV`, `F_BANK`, the driver decouplers and the
  controller-side 100 nF decouplers. Rows: the connectors and diodes in two
  rows of 16 (top and bottom edge), the FETs in four rows of 8 (the fuse gap
  between banks exceeds the SOT-23 reach), all aligned with one orientation;
  the 0603 resistors at a 10 mm channel pitch form no rows (reach about
  9 mm). The report-only build also counted `C_BAT`/`C_MCU` as a 0.5 mm row;
  decouplers are no longer repeat row candidates.
- The LED rings' repeat rows are pairs of neighbouring ring LEDs and their
  resistors on the arc, hence the large defect and mixed orientation; every
  one of those parts is fixed.
- asset-tracker's two repeat rows are the `PWR/C_*_OUT` triples inside the
  TPS63020 macros, already aligned.
- No board's placement changed with repeat rows in placement, so there is no
  routing comparison for S1b. Before decouplers were excluded, fx10-bridge's
  placement did change (selected candidate HPWL 737.2 to 751.0 mm, the
  `C_CORE` row defect 0.48 to 1.0 mm), which is the reason for the exclusion.

### S6 channel replication

Measured 2026-11-27 on the same busy laptop; plan times are of single runs
and vary by a factor of two or more between runs. The free variants are
BysseControl-32 (`CopperOrgan` `board.copper`) with fixed placements removed:
"b" keeps only the 38 connectors fixed, "b2" also the four drivers U_DRV1-4;
"hand" is the board as committed (every part fixed). ledring_r is
CopperLedRing with its LED resistors free (LEDs fixed at 30-degree steps).
Placement: `plan-layout --locked --offline --fab-profile jlcpcb-four-layer
--candidates 1` (LedRing: no options); HEAD is `3bd2edcb`. Channel boxes are
the courtyard boxes of the 32 inferred channels in mm2 (median / min / max);
repeat rows are row sets / defect / off-orientation members; replica
deviation is new in this step (not measured at HEAD).

| Board | Build | HPWL | Crossings | Est. vias | Escape deficit | Channel boxes | Repeat rows | Replicas applied / fallen back | Replica deviation | Plan time |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| BysseControl-32 hand | HEAD | 6758 mm | 336 | 84 | 9.60 mm | 221 / 221 / 221 | 8 / 0 / 0 | - | - | 6-102 s |
| bysse_b | HEAD | 10644 mm (+57 %) | 927 | 264 | 5.48 mm | 5073 / 1007 / 11143 | 20 / 174 mm / 44 | - | - | 315 s |
| bysse_b | S6 | 5485 mm (-19 %) | 312 | 116 | 2.21 mm | 177 / 177 / 177 | 10 / 30 mm / 11 | 32 / 0 | 0 | 124-152 s |
| bysse_b2 | HEAD | 8304 mm (+23 %) | 553 | 173 | 0.15 mm | 2323 / 319 / 6743 | 25 / 204 mm / 51 | - | - | 222 s |
| bysse_b2 | S6 | 5997 mm (-11 %) | 308 | 104 | 2.28 mm | 177 / 177 / 177 | 11 / 22 mm / 12 | 32 / 0 | 0 | 104-137 s |
| ledring_r | HEAD | 550.3 mm | 37 | 21 | 5.14 mm | 25 / 10 / 26 | 8 / 32.2 mm / 6 | - | - | 2 s |
| ledring_r | S6 | same file | | | | | | 0 / 12 (ring, left alone) | | 4 s |

Percentages are against the hand layout. Per-stage placement time of seed 0
inside the bysse_b `copper build` run (HEAD / S6): analytical 4.1 / 3.0 s,
channel replication - / 2.5 s (with the second analytical run),
legalization 34.0 / 14.3 s, refinement 56.6 / 28.7 s, escape spacing
30.1 / 2.9 s, row snapping 0.2 / 0.0 s, decoupling access 23 / 14 s; whole
placement (two seeds and certification) 309 / 123 s.

- Every channel of both free variants is a copy of one five-part arrangement
  under its connector: the diode across the connector, the FET below the
  diode's anode and the two gate resistors side by side below the FET, the
  bottom row turned by 180 degrees with its connectors (variant `-y stacked`
  in seed 0). The 177 mm2 channel box is smaller than the hand layout's 221
  mm2 (whose resistors sit 6 mm apart). HPWL is below the hand layout's on
  both variants. The remaining escape deficits involve no copied member
  (bysse_b: `C_U_TX`/`U_TX`, `J_SWD`/`U_MCU`; bysse_b2: those and
  `C_SWD`/`U_SWD`), so the unreplicated rerun was not triggered; on bysse_b2
  the deficit (2.28 mm) is above HEAD's 0.15 mm, a difference in the
  controller-side parts that the rule deliberately does not attribute to
  replication.
- The drivers and input pull-downs are placed by ordinary legalization
  around the held channels; the input pull-downs (class `R_IPD`, attached
  only to the controller, the drivers and ground) end up in a cluster by the
  controller, which is the remaining repeat row defect (30 mm, 10 off
  rotation), not in a row by their drivers as in the hand layout.
- ledring_r: the twelve LED anchors are 30 degrees apart, so only four
  channels could take a right-angle copy; the set is left alone (a ring) and
  the placement is byte-identical to HEAD. An earlier build that copied those
  four channels was worse (HPWL 554.2 against 550.3 mm, 41 against 37
  crossings, 24 against 21 estimated vias) and took 106 s instead of 2 s, so
  the ring rule and the pre-check of copy sites whose members cannot turn
  with their anchor were added.

Byte identity of real boards (`placed.kicad_pcb` of HEAD and S6, same
options as the S1b table; plan seconds HEAD / S6, single runs): every board
is identical. Replica sets exist on BysseControl-32, both LED rings and the
weave demo, but every channel member there is fixed, so replication does no
work.

| Board | Replica sets | Placement | Plan time HEAD / S6 |
| --- | ---: | --- | ---: |
| BysseControl-32 | 1 | same | 8 / 6 s |
| led-ring (CopperLedRing) | 1 | same | 58 / 2 s |
| round-led-ring | 1 | same | 73 / 2 s |
| browser-routing-weave | 1 | same | 0 / 1 s |
| asset-tracker (CopperAssetTracker) | 0 | same | 168 / 49 s |
| fx10-bridge | 0 | same | 50 / 9 s |
| nrf52 | 0 | same | 110 / 3 s |
| full-vertical | 0 | same | 33 / 32 s |
| hierarchical_board (proxy) | 0 | same | 1 / 0 s |
| browser-routing-demo | 0 | same | 2 / 0 s |

Routing, `copper build SRC --locked --offline --verify native --
--fab-profile jlcpcb-four-layer --candidates 1 --feedback-iterations 1
--router-iterations 5 --fanout --plane-contact-radius-mm 5 --routing-profile
quick --congestion-feedback-trials 4 --unified-set maximum_iterations=150
--unified-time-budget-s 600` (LedRing: its own `build` block), stopped at
40 minutes:

| Board | Build | Signal connections / opens | Native DRC | Vias | Routed length | Time |
| --- | --- | ---: | --- | ---: | ---: | ---: |
| BysseControl-32 hand | HEAD | 157 nets, 0 unrouted | pass (0 / 0) | 351 | 5686 mm | 92 s |
| bysse_b | HEAD | not finished | not reached | | | stopped at 40 min |
| bysse_b | S6 | 312 / 0 (157 nets) | 1 violation, 0 unconnected, 0 islands | 446 | 4933 mm | 381 s |
| bysse_b2 | HEAD | 312 / 0 (157 nets) | 0 violations, 4 unconnected (`V24` pieces) | 589 | 7924 mm | 836 s |
| bysse_b2 | S6 | 312 / 0 (157 nets) | 1 violation, 1 unconnected (`V24_BANK_2`) | 373 | 5178 mm | 379 s |
| ledring_r | HEAD = S6 | 31 nets, 0 unrouted | pass (0 / 0) | 40 | 561 mm | 7 s |

- bysse_b with S6 routes every ordinary net in 6.4 minutes where HEAD did
  not finish in 40. The build still fails its gate: native verification
  finds one dangling `V24` track end at (193.1, 17.9) mm on F.Cu, left by the
  router, which keeps the plane nets reported as not verified; the planes
  themselves have no unconnected item and no island. `SW` of the buck
  converter (free in this variant, not a channel part) exceeds its 16 mm
  maximum length (24.0 mm). Neither is in a copied channel.
- bysse_b2 with S6 routes in less than half HEAD's time with 37 % fewer vias
  and 35 % less copper; both fail native verification. S6 leaves one
  unconnected item: the bank fuse `F_BANK2` (a four-member repeat class, not
  in a channel, placed by ordinary legalization) lands at (65, 31) mm, away
  from its bank's F.Cu zone, where the hand layout has it in the gap between
  the banks at (144.5, 21) mm; plus one dangling `BUCK_EN` track end.
  Placement does not know which zone a plane-net terminal must reach; that
  is a follow-up independent of replication.
- ledring_r places byte-identically to HEAD, so its route is HEAD's.

### S6 route-gate follow-ups

Measured 2026-11-27 on the same busy laptop, with the same placement and
`copper build` options as the S6 tables. Four failures kept the free
variants from the route gate; each was diagnosed with `copper issues` and
`copper view` first.

1. bysse_b, native verification: one dangling `V24` track end at
   (195.25, 20) mm on F.Cu. It is the end of a three-segment `V24` jog lying
   on the boundary between the `V24` pour (y from 20 mm) and the
   `V24_BANK_2` pour (y up to 20 mm). Its ends sit on the pour outline,
   which routing treats as inside the pour, but the refilled pour stops short
   of it there (the clearance to the neighbouring pour and to a `GND` via at
   (195.6, 20.6) mm). Native cleanup does not trim it, by rule: it skips
   every finding on a net with a declared zone
   (`disposable_stub_candidate`) and refuses any segment whose bounding box
   touches a same-net zone (`declared_zone_contact`), because a zone-net
   segment may be a feeder whose connectivity is the fill. The census
   attributes the segment to no producer (`producer: unresolved`), and the
   run saved no per-stage checkpoint, so which stage drew the jog is not
   established. It is a symptom of the placement: with the bank fuses in the
   middle of the `V24` pour, the bank rails and `V24` were routed as tracks
   along the pour boundaries. Not changed in the router; with terminal
   access (below) no route of either variant has a dangling end.
2. bysse_b, `SW` 23.96 mm against its 16 mm maximum: placement. The planner
   did not read `max_length` at all, and the buck converter's switch node
   (`U_BUCK`, `D_BUCK`, `L_BUCK`, `C_BOOT`, all free in this variant) was
   legalized 10 to 15 mm apart. Fixed by
   [routed-length budgets in placement](placement-internals.md#routed-length-budgets-in-placement):
   the octilinear spanning-tree estimate against the budget less 5 % joins
   the first `fast_score` term and quality entry, pulls harder in the
   analytical pass, schedules the net's parts together in legalization and
   offers budget-reaching poses there and in refinement. Tried and dropped
   on the way: the rectilinear tree (calls the hand layout over budget),
   the Euclidean tree without reserve (placed at 15.3 mm, routed at
   16.12 mm), and the budget without the legalization schedule (placed 1.1 to
   1.9 mm over, routed at 17.9 mm).
3. bysse_b2, `F_BANK2` outside its bank's pour, one bank unconnected:
   placement. Plane nets entered placement only as quartered spans and were
   left out of the satellite anchors, so a part whose only nets are plane
   nets had no reason to be where its pours are. Fixed by
   [plane-net terminal access](placement-internals.md#plane-net-terminal-access):
   the distance of each pad from its net's regional pours joins the planning
   wirelength, the analytical pull, the seed anchor (alternating projections
   onto the pours), the legalization cost and the refinement candidates. All
   four fuses now straddle their bank boundary in both variants, like the
   hand layout, except bysse_b's `F_BANK2`, whose bank pad stays 5.6 mm
   below its pour (the refinement's 256 nearest zone-reaching origins found
   no free gap); the bank still routes and verifies.
4. bysse_b2, escape deficit 2.28 mm against 0.15 mm at HEAD: placement, but
   not replication. Every remaining pair but `J_SWD`/`U_MCU` was a
   decoupler in front of its own IC's pad row (`C_SWD`/`U_SWD`,
   `C_U_TX`/`U_TX`), put there by decoupling access, which runs after escape
   spacing and ranks a capacitor's poses by side, outward cone and distance
   only. Whether a seed has these pairs depends on the rotation its IC got,
   which is why HEAD's seed happened to avoid them and why the unreplicated
   rerun (which only looks at copied members) is the wrong trigger. A
   deficit key in the decoupling rank (after side and cone) removed every
   such pair on both variants (escape deficit 0.15 and 1.15 mm) but changed
   fx10-bridge's placement (selected seed 0 to 1, HPWL 737.2 to 743.5 mm,
   escape deficit 5.73 to 3.66 mm), and its bench route got worse: 6 instead
   of 4 opens of 85 (completion 0.953 to 0.929), critical skew 4 to 3, same
   crossings. It was dropped. With length budgets the buck parts now also sit
   in each other's escape channels (`D_BUCK`, `L_BUCK`, `C_BOOT`, `C_BIN1`
   against `U_BUCK`), so the deficit is higher than at S6; the budget ranks
   first. Both variants route regardless.

| Board | Build | HPWL | Crossings | Est. vias | Escape deficit | Zone reach | Length excess | Plan time |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| bysse_b | S6 | 5485 mm | 312 | 116 | 2.21 mm | not measured | not measured | 124-152 s |
| bysse_b | follow-ups | 5421 mm | 297 | 105 | 5.18 mm | 6.30 mm | 0 | 135 s (S6 115 s) |
| bysse_b2 | S6 | 5997 mm | 308 | 104 | 2.28 mm | not measured | not measured | 104-137 s |
| bysse_b2 | follow-ups | 5810 mm | 312 | 100 | 5.38 mm | 0.75 mm | 0 | 115 s (S6 103 s) |

Plan times in parentheses are S6 run back to back with the follow-up build,
alone on the laptop (single runs; about 15 % more, within the run-to-run
noise seen before). The placements are deterministic (two runs, same file).
Zone reach includes 0.75 mm of channel 8's diode cathode (`D08`), whose
copied channel ends 0.75 mm past bank 1's pour (copied members never move
after replication, and the prototype does not see pours); on bysse_b the
rest is `F_BANK2`'s bank pad. Routing, same command as
the S6 table (the two variants routed at once, with plans running beside
them):

| Board | Build | Signal connections / opens | Native verification | Requirements | Vias | Routed length | `SW` length | Time |
| --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: |
| bysse_b | S6 | 312 / 0 | fail: 1 dangling end | fail: `SW` | 446 | 4933 mm | 23.96 mm | 381 s |
| bysse_b | follow-ups | 312 / 0 | pass (0 / 0) | pass | 439 | 5001 mm | 15.99 mm | 442 s |
| bysse_b2 | S6 | 312 / 0 | fail: 1 violation, 1 unconnected | pass | 373 | 5178 mm | within | 379 s |
| bysse_b2 | follow-ups | 312 / 0 | pass (0 / 0) | pass | 386 | 5122 mm | 15.14 mm | 318 s |

Both builds exit 0: routing, requirements and native verification pass.
bysse_b's `SW` routed at 15.99 mm, inside its 16 mm budget by very little.
The explicit-copper DRC of both still lists the six plane nets as open;
native fill resolves them (the gate's plane check).

Real boards: the ten boards of the S6 identity table place byte-identically
to `ae6dd8ce` (plan seconds: browser-routing-demo 0, browser-routing-weave
0, hierarchical_board 1, round-led-ring 80, nrf52 75, full-vertical 27,
fx10-bridge 34, led-ring 94, asset-tracker 148, BysseControl-32 7, single
runs beside other jobs). Only BysseControl-32's buck switch node and
CopperAssetTracker's RF and crystal nets carry length budgets; every zone
net of the ladder boards has a board-wide plane, so none has terminal-access
targets.

### CopperLightgun

Measured 2026-11-27 on a copy of the project (source as of 08:58 that day)
and of the CopperLib working tree it replaces to, with its `build` block
(four-layer JLC profile, one candidate, 1 mm grid, thorough routing).

No legal placement, root cause: native DRC, not placement. The planner's
last check (hard-macro physical acceptance in decoupling access) runs the
copper-spacing check over the materialized board, and `RECOIL/U_EFUSE`
(TPS259470, RPW0010A) draws its corner pins 7 and 10 as two overlapping
lands each. Both pins are no-connects, so each land was its own unconnected
"net" and the two lands of one pin were a `DRC-SHORT` against each other
(`copper issues` on the failed build: `MACRO-TRIAL-REJECTED`; `copper view
--component RECOIL/U_EFUSE` shows the doubled lands of pins 1, 4, 7 and 10).
Seed 0 failed there after 189 accepted parts; seed 1 fails earlier for its
own reason (joint regional reservation of the battery connector, controls
connector and power switch parts, budget exhausted). The fix is the base
branch's commit `83669fdb` ("Recognize overlapping copper shapes of an
unconnected terminal", in copper-drc and copper-cam, with tests), which is
not in this branch; it is applied here as an uncommitted change. With it,
seed 0 is a legal candidate (`plan-layout` 1679 s, run beside a routing job).

Placement (selected candidate, seed 0): HPWL 5297 mm, 400 crossings, 100
estimated vias, escape deficit 10.0 mm over 18 pairs (largest
`PWR/U_CHARGE`/`RECOIL/C_RAIL_NOT` 1.94 mm, `RECOIL/Q_RAIL_FAULT`/`RECOIL/U_LOCK`
1.66 mm, `RECOIL/U_CURRENT`/`RECOIL/U_READY` 1.12 mm), constraint penalty 0,
length budget excess 0 (budgets on `RF_50OHM` and `PWR/LOGIC_FB`), zone reach
0 (its only zone net, `GND`, is a board-wide plane).

Structure:

- Groups (189 parts): four hierarchy groups, `module:RECOIL` (108
  members, fill 16.5 %, 25 intruders), `module:PWR` (35, 12.3 %, 56),
  `module:BATTERY_INPUT` (9, 36.3 %, 2) and `module:PWR/TS` (3, 42.1 %, 1),
  and 86 constraint groups (proximity pairs, 172 memberships, 244
  intrusions). Weighted fill 30.8 %, 328 intrusions in all.
- Group rows: 14 row sets, 35.7 mm defect, 16 off-orientation members (0402
  resistor sets of `RECOIL` and `PWR`, three SOT-23s, two 1210s).
- Inferred repeats: 5 classes, 36 members (22 0402 capacitors, four
  `RECOIL/C_OUTPUT` 1210s, four `R_AUX` 0402 resistors, three 0805 and
  three 0603 capacitors); hubs `J_CONTROLS` and
  `U_NRF`; no channels, so no replica sets; one repeat row (2 mm, one
  off-orientation member).
- S1 row snapping tried 11 sets in seed 0 and accepted none (every tried
  set still has its defect or mixed orientation; the progress log names each
  `row_snap:` trial). S6 has no replica set to work on. The row term of
  `fast_score` (S1 and S1b) still weighs in refinement, cluster refinement and
  escape spacing; whether it changed a decision is not measured, because the
  switches that turn it off are test-only (`structure::without_row_structure`,
  `replication::without_channel_replication`) and there is no option, and
  the S0 binary predates the DRC fix, so it cannot place this board either.

Routing (`copper build` with the project's `build` block, native
verification; 4462 s, placement 1586 s of it, beside other jobs): fails.
89 of 106 ordinary nets routed, 17 unrouted; native verification 21
unconnected items, 4 dangling track ends and one starved thermal spoke, 5
other violations; 6120 mm of copper, 640 vias. `copper issues` groups the
unrouted nets: 15 are rejected by the exact commit check because another
net's copper is in the way (most of them `RECOIL` control nets between the
fault, lock, pulse and ready logic, plus the camera SPI and `CAMERA_ENABLE`
crossing at the radio), one (`BATTERY_INPUT/PACK_RAW`) cannot reach its
0402 `R_UV` pad, which is walled in by `UV_UNUSED`, `SHDN` and `GND` copper
for a 2 mm net, and `GND` is open. The placement causes behind them are
visible in the structure metrics: `module:RECOIL` (108 parts) fills 16.5 %
of its box with 25 foreign courtyards inside it, so its control nets cross
the board; that is what plan steps S3 (group shape in the score) and S4
(group moves) are for, not S1, S1b or S6. Not fixed here.

### Group seed centres (S3, seed part)

Measured 2026-11-27 on two copies of CopperLightgun: the source the baseline
above was measured on ("older", 10:13 that day) and the source as of 10:56
("current": its `RECOIL` module lost the ADC conditioning parts and some
fixed sides, 93 instead of 108 members). Placement with the project's
`build` block options (`--fab-profile jlcpcb-four-layer --candidates 1
--placement-grid-mm 1`), selected candidate; group columns are fill /
intruders. HEAD is `0e8db439`.

| Source | Build | Candidate | HPWL | Crossings | Est. vias | Escape deficit (pairs) | `RECOIL` | `PWR` | `BATTERY_INPUT` | Weighted fill, intrusions |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| older | HEAD | seed 0 (seed 1: regional reservation) | 5297 mm | 400 | 100 | 10.0 mm (18) | 16 % / 25 | 12 % / 56 | 36 % / 2 | 30.8 %, 328 |
| older | group seed | seed 1 (seed 0: relative penalty 11.9 mm after refinement) | 4086 mm | 382 | 95 | 31.5 mm (37) | 19 % / 14 | 18 % / 41 | 38 % / 9 | 30.6 %, 376 |
| current | HEAD | none: seed 0 regional reservation, seed 1 `PWR/C_USB` 30.7 mm from `PWR/U_CHARGE` (6 mm allowed) | | | | | | | | |
| current | group seed | seed 0 (seed 1 also legal) | 3703 mm | 337 | 84 | 10.0 mm (18) | 19 % / 6 | 17 % / 44 | 35 % / 8 | 28.8 %, 341 |

- The modules now start apart and on the board (`RECOIL` in the barrel
  between its coil connectors and the grip neck, `BATTERY_INPUT` at the
  battery entry, `PWR` by the USB connector) and legalization keeps them
  there: `RECOIL` intruders 31 to 6 after legalization on the older source.
  The wirelength falls by a quarter. The `RECOIL` box still spans its two
  coil connectors (regions 55 to 120 mm along the barrel) and the boost
  converter in the grip neck, so its fill stays low by construction.
- The grip below the boost converter is now nearly empty and the barrel
  dense: on the older source the escape deficit triples (37 pairs, half of
  them between `RECOIL` logic parts and between the battery-entry parts and
  `PWR`). On the current source it is unchanged.
- The joint reservation of the battery, controls and power-switch connectors
  (and the two switch resistors) failed in every seed of the group seed
  build without the wider second search (internals: exhausted joint
  regional reservations), as it fails in seed 0 of HEAD on the current
  source. Larger allowances alone (16 times the checks) did not pack it;
  four times the retained sites with sixteen times the checks did.
- Deferring a failed reservation to ordinary legalization was tried and
  dropped: `PWR/J_BAT` then found no legal pose. Reserving the regional
  parts before the region-bound macros was tried and dropped: the boost
  macro then found no pose on the current source.

Routing, `copper build` with the project's `build` block and native
verification (the HEAD row is the earlier run of the baseline above):

| Source | Build | Ordinary nets routed / unrouted | Native verification | Copper | Vias | Time |
| --- | --- | ---: | --- | ---: | ---: | ---: |
| older | HEAD | 89 / 17 | 21 unconnected, 4 dangling ends, 1 starved thermal, 5 other | 6120 mm | 640 | 4462 s (beside other jobs) |
| older | group seed | 94 / 12 | 14 unconnected, 2 dangling ends, 2 other | 4987 mm | 594 | 7147 s (alone while placing, beside the other route after) |
| current | HEAD | no placement | | | | 680 s |
| current | group seed | 97 / 4 | 4 unconnected, 0 dangling ends, 0 other | 4466 mm | 541 | 4260 s (beside the other route) |

`GND` stays open in all of them (one ordinary deferred zone net). On the
older source the unrouted nets are still mostly `RECOIL` control nets
(`BOOST_UV`, `CUTOFF_GATE`, `FAULT_OK`, `LOCK_OUT`, `OC`, `RAIL_FAULT_BASE`,
`COIL_SUPPLY`, `BOOST12`, `COIL_TEMPERATURE`), now rejected because other
`RECOIL` nets' copper is in the way (the module is dense) rather than other
modules' copper; `BATTERY_INPUT/PACK_RAW` fails in both, and
`CAMERA_MISO`/`CAMERA_MOSI` still cross the radio. The new route also spent
2560 s before detailed routing in ten global placement trials: one terminal
(`BATTERY_INPUT/Q_INPUT.1`, `PACK_RAW`) has no legal local access in the new
placement, so the global route is unreachable, every trial stayed
unreachable and none was accepted; HEAD's placement had no such terminal. On
the current source (which HEAD cannot place) the route leaves `CAMERA_MOSI`,
`CAMERA_SCK`, `RECOIL/CUTOFF_BASE` and `RECOIL/FAULT_N`.

Other boards. Of the ladder boards only those with anchored groups change.
Every component pose is the same as HEAD's for browser-routing-demo,
browser-routing-weave, hierarchical_board (its groups have no anchors),
round-led-ring, nrf52, fx10-bridge, led-ring and BysseControl-32
(`placed.kicad_pcb` byte-identical in the run beside HEAD's binary; in the
final run round-led-ring's and full-vertical's files differ from the earlier
ones only in 3D model references, which the shared 3D package cache now
resolves to STEP models), and `placed.kicad_pcb` is byte-identical for the
free variants `bysse_b` and `bysse_b2` (no groups), whose routes are
therefore those of the route-gate follow-ups above (both pass).

| Board | Build | Candidate | HPWL | Crossings | Est. vias | Escape deficit | Fill, intrusions |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| full-vertical | HEAD | 01 | 1798.3 mm | 31 | 5 | 0 | 74.4 %, 14 |
| full-vertical | group seed | 02 | 1786.0 mm | 26 | 4 | 0 | 73.7 %, 13 |
| asset-tracker | HEAD | 01 | 1835.9 mm | 40 | 6 | 12.22 mm (14) | 62.5 %, 60 |
| asset-tracker | group seed | 01 | 1782.3 mm | 32 | 5 | 14.13 mm (13) | 63.1 %, 58 |

Bench routes (`copper bench bench/ladder.json --only BOARD`, HEAD and the
group seed build run side by side on the busy laptop):

| Board | Build | Completion | Opens | DRC | Native unconnected | Escape crossings | Vias | Length | Time |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| full-vertical | HEAD | 1.0 | 0 / 86 | 0 | 0 | 13 | 212 | 1579.9 mm | 82 s |
| full-vertical | group seed | 1.0 | 0 / 86 | 0 | 0 | 12 | 202 | 1625.5 mm | 85 s |
| asset-tracker | HEAD | 1.0 | 0 / 125 | 0 | 0 | 6 | 270 | 1929.0 mm | 184 s |
| asset-tracker | group seed | 1.0 | 0 / 125 | 0 | 0 | 6 | 257 | 1869.6 mm | 210 s |

asset-tracker's escape deficit estimate is 1.9 mm worse, but its route has
13 fewer vias and 59 mm less copper; full-vertical routes with 10 fewer vias
and 46 mm (3 %) more copper. Both stay complete and clean.

### Plan time

Measured with release builds and `route-board --progress` (the stages the
placer reports), alone on the laptop except where noted.

| Run | Seed 0 | Seed 1 | Placement |
| --- | --- | --- | ---: |
| HEAD, older source (earlier run, beside a route) | macro sweeps 166 s + 477 s, legalization about 400 s, refinement 280 s, cluster refinement 170 s, escape spacing 72 s, decoupling access about 50 s: the candidate | regional reservation fails after 23 s | 1586 s |
| HEAD, current source | regional reservation fails after 24 s | regional reservation 75 s, macro sweeps 31 s + 431 s, legalization fails on `PWR/C_USB` | no placement, 680 s |
| group seed, older source | rigid clusters and reservations 304 s (wide regional search 15 s), legalization 280 s, refinement 255 s, then rejected for a relative penalty left after repair (legalization had run a repair pack for `PWR/C_USB`) | clusters and reservations 385 s (one macro sweep, `LOGIC_CONTROL`, 26 s), legalization 360 s, refinement 259 s, cluster refinement 6 s, escape spacing 123 s, decoupling access 59 s: the candidate | 2019 s |

- Where the time goes: the rigid-macro searches (a whole-board sweep
  whenever none of the 96 sites nearest the anchor's target is legal),
  legalization, refinement and, on a seed that is rejected after refinement,
  a whole wasted pipeline. With HEAD the macro sweeps are 40 % of the plan;
  they come from the off-board seed targets, and with the group seed the
  `RECOIL` macros find poses near their targets (no `POWER_RECOIL_SENSE` or
  `RECOIL_BYPASS_DRIVER` sweep). The older source still plans no faster,
  because its seed 0 is now rejected late (843 s) where HEAD's seed 1 failed
  early.
- `fast_score` is not a material part. Timed term by term in an instrumented
  build on the older source (both seeds, 2546 s with three other jobs):
  20 091 calls took 45 s in all (1.8 %): escape deficit 23.0 s, spanning
  wirelength 11.5 s, power domains 4.2 s, relative penalty 2.5 s, local
  length 1.9 s, group spread 0.8 s, row defect 0.6 s, length budgets 0.16 s,
  zone reach 0.004 s. The new `length_budget` and `zone_reach` terms cost
  nothing measurable.
- The single-seed failure path is not material either when it fails early (23
  to 24 s at the regional reservation). A seed rejected after refinement
  (relative penalty left after repair) costs a full pipeline; nothing short
  of finishing refinement can tell, since refinement ranks the penalty
  first and may still clear it.
- Two cheap changes with identical results are in: cluster refinement ranks a
  macro pose by `fast_score` before the complete legality check of the whole
  placement, which only an improving pose needs (170 s in the HEAD run above,
  6 s in the group seed run; different placements, so indicative); detailed
  refinement's swap loop keeps the incumbent's score instead of recomputing it
  for every pair. Every board whose seed is unchanged places byte-identically
  with them (ladder above).
- Left as they are: the whole-board macro sweep checks every held component
  against the translated keepouts at each of up to 6144 poses, and
  refinement spends its time in per-candidate legality checks, not in the
  score. Both would need an incremental legality structure; not attempted.

Measured again on `4fe9e258` with `plan-layout --progress` (new: the
`placement_seed` events of `route-board --progress` on stderr, plus
`cluster:NAME`, `relative_repair` and `metrics` stage events), the current
source alone on the laptop except for one single-threaded job of another
session. Seconds are summed per stage over both seeds; "placement" is the
wall time from the first seed event to the end of the candidates, "plan" the
whole command.

| Build | Rigid clusters (`cluster*`) | Legalization | Refinement | Escape spacing | Regional packs | Decoupling access | Seed 0 / seed 1 | Placement | Plan |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HEAD (sequential seeds) | 337 s | 361 s | 472 s | 121 s | 129 s | 85 s | 841 / 759 s | 1600 s | 1768 s |
| shared macro data, seeds on threads | 126 s | 290 s | 376 s | 94 s | 59 s | 79 s | 569 / 523 s | 569 s | 630 s |

The placement and the report are byte-identical. Two changes, both with
identical results ([placement internals](placement-internals.md#seeds-on-worker-threads)):

- Every legality check against a hard macro cloned the held placements,
  rebuilt every placed macro's copper and, per macro, the whole board's
  pad-to-net map. On this board (nine hard macros) that was the macro sweep:
  `cluster_witness:LOGIC_CONTROL:4` to the next event took 142 s in seed 0,
  now 3 s (`LOGIC_CONTROL`) plus 38 s (`POWER_RECOIL_SENSE`). The checker now
  keeps each macro's copper at its anchor's last pose and the maps, and skips
  a part whose lands are farther from all of a macro's copper than any
  clearance. It speeds every stage that checks legality.
- The seeds run on worker threads, so the plan takes the longest seed
  instead of the sum, and a seed rejected late (the older source's seed 0,
  rejected for a relative penalty after refinement) no longer adds to it.
  Detecting that rejection before refinement was not attempted: refinement
  ranks the penalty first and may clear it, and the parallel seeds already
  hide its cost.

Older source, same binaries: HEAD placed in 2019 s (earlier run, beside a
route); now seed 0 runs 614 s to its rejection beside seed 1's 827 s, so
placement takes 828 s (plan 1225 s, beside another session's job), with the
same selected candidate (seed 1, byte-identical `placed.kicad_pcb`).

Route (`copper build` with the build block and native verification, current
source): the placement and critical-input checkpoints have the same content
digests as HEAD's route, and every finished routing event up to where the run
was stopped (313 events, through the first routing pass, the congestion
screen and twelve iterations of the second pass) matches HEAD's route except
in its timings; placement ended at 592 s instead of 1652 s and the
congestion screen at 2148 s instead of 3077 s. The rest of that route was not
run.

Ladder boards (`placed.kicad_pcb` byte-identical to HEAD's for all ten
boards of the S6 identity table and for `bysse_b` and `bysse_b2`; 3D model
lines aside). Back to back alone: nrf52 87 to 34 s, full-vertical (three
seeds) 122 to 43 s. The identity run itself ran beside a route and other
sessions' jobs, so its times (asset-tracker 677 s, BysseControl-32 192 s)
are not comparable.

### CopperLightgun remaining opens and density

The current source's route on `4fe9e258` (97 of 101 ordinary nets) leaves
four unconnected items in native verification, each looked at with `copper
issues` and `copper view`:

- `CAMERA_MOSI`, `CAMERA_SCK` (board source, then congestion at the radio).
  `U_NRF` is fixed at (176.5, 19.6) mm, turned 90 degrees, and the camera SPI
  is on P0.11 to P0.14 (pads 14 to 17, top to bottom SCK, MOSI, MISO, CS at
  x = 179.45 mm): the east edge, facing away from `J_CAMERA`, whose region
  puts it 145 mm west at the front of the barrel. All six pairs of the four
  nets cross on one layer (`ESCAPE-CROSSING` J_CAMERA/U_NRF). MISO and CS
  escape with vias next to their pads; MOSI and SCK never leave the east side
  and are rejected at the exact commit check (MOSI blocked by `CAMERA_MISO`
  copper on B.Cu at (128.9, 8.3) mm, SCK by an immutable macro region at
  (148.05, 45.75) mm). Placement cannot change either end. A source change
  would: SPI pins on the side of the radio that faces the connector, or in
  the connector's order.
- `RECOIL/CUTOFF_BASE` (`R_CUTOFF_BASE.2`) and `RECOIL/FAULT_N`
  (`U_BOOST_FAULT.6`): routing congestion in the `RECOIL` logic between the
  actuator cheek and the rear carrier post (x 103 to 150 mm), where 93
  `RECOIL` parts sit. Each unified commit round ends with about 22
  conflicted nets after 35 iterations; the first round left eight other
  `RECOIL` nets unrouted (`ARMED`, `BOOSTGOOD`, `BOOST_ENABLE`,
  `CUTOFF_GATE`, `PULSE_OUT`, `RAIL_NOT_GOOD`, `RECOIL_REQUEST`, ...), the
  one congestion-feedback move and the second round left these two, each
  blocked by a neighbour's copper (`RECOIL/PERMIT` on F.Cu at (133.4,
  24.9) mm, `RECOIL/NTC_OPEN` on B.Cu at (126.3, 38.6) mm). Which nets fail
  depends on the negotiation; the cause is the density, a placement matter.
- `GND` is not open: the explicit-copper DRC lists the deferred zone net,
  and the native fill connects it (no `GND` unconnected item, no island).

Where the density is set: footprints per 15 mm cell after each stage of seed
0 (stage dumps of the previous run) show all but two parts already east of
x = 105 mm after the analytical pass (38 parts in one 15 mm cell), and
legalization only spreading the overflow locally; the final placement is the
same. The analytical pass pulls connected parts together and repels only
overlapping courtyards, and the group seed's disc fill sets only where a
group starts, not its spread (members start on a 2 mm spiral). The west of
the barrel is mostly not free for parts: the actuator cheek keepout covers x
73.5 to 102.5 mm, y 7.5 to 31.5 mm, the carrier posts, lid and floor take
more, and the optical bore limits heights; the free areas are x 53 to 73 mm
above the floor, the strip below the floor (y 33.5 to 46 mm) and the grip
(y 46 to 145 mm, under 6.2 mm). The source's regions put the battery,
controls, switch and power connectors and the battery protection between x
146 and 200 mm, beside the fixed radio and USB connector.

Tried and dropped: a free-area density term in the analytical pass (bins of
4 mm with the free area of each, outside cutouts and keepouts without a
height allowance; courtyard area over half of it repels parts with an
inverse-square falloff). At weight 1 the current source placed with HPWL
3594 mm (-3 %), 269 crossings (-20 %), 67 estimated vias, the same escape
deficit (10.0 mm, 18 pairs) and more intrusions (415 against 341), but
barely moved parts into the free areas, and its route found one terminal
without local access (global route unreachable, the start of the ten
placement trials that cost the older source's route 2560 s); stopped there.
At weight 0.3 both seeds failed hard-macro physical acceptance
(`DRC-VIA-PAD-OVERLAP` at `PWR/F_LOGIC`). Neither is a measured improvement,
and the term would change every ladder board, so it is not in the branch.
The opens therefore remain; reaching the free areas needs a placement that
knows routing demand (the coarse congestion estimate reports 0 overflow and
35 % utilisation for this board while the router ends with 22 conflicts).

### Density spreading

The analytical pass now spreads a crowded seed to a target utilisation of
the free area before legalization ([placement internals](placement-internals.md#density-spreading)):
free area per 5 mm bin (outline, edge clearance, keepouts with their height
limits, holes and fixed parts taken out), each part's demand its courtyard
plus a routing lane per connected signal pad scaled by the board's signal
layers, look-ahead targets by capacity bisection that keeps modules whole,
and springs to them ramped over ten extra rounds. What made it work where the
dropped term did not:

- Demand counts pins per signal layer, not courtyard area. Windowed over the
  legalized placements, courtyard area does not tell CopperLightgun from the
  asset tracker (both reach about 100 % of the free area at the 99th
  percentile of 10 mm windows); connected pins do (0.33 per mm2 against
  0.22, 0.15 on BysseControl-32, 0.17 on full-vertical), and CopperLightgun
  routes its signals on 1.9 layers on average against 2.6 to 2.8.
- The force is long range. The look-ahead moves parts whole bins at a time
  into the nearest windows with capacity (on CopperLightgun mostly into the
  grip; the barrel west of the actuator cheek stays empty, its window never
  needed it), where the dropped term's inverse-square push only nudged them.
- It was gated, per seed, on inflation (routing demand over courtyard area
  of the movable parts, at least 1.5) and the routing overflow of a
  courtyard-only look-ahead that stands in for legalization's packing (over
  10 %). The gate is now a continuous strength; see
  [Density strength](#density-strength-instead-of-a-gate) below. Every
  other ladder board places byte-identically.

Measured 2026-11-28 on the frozen copies (current and older source) with
the project's `build` block, selected candidate, beside other jobs.

| Source | Build | Candidate | HPWL | Crossings | Est. vias | Escape deficit (pairs) | `RECOIL` | `PWR` | `BATTERY_INPUT` | Weighted fill, intrusions (constraint groups) |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| current | HEAD | seed 0 | 3703 mm | 337 | 84 | 10.0 mm (18) | 19 % / 6 | 17 % / 44 | 35 % / 8 | 28.8 %, 341 (282) |
| current | spreading | seed 0 (spread; seed 1 not crowded enough, 9.8 %) | 5205 mm | 310 | 77 | 4.1 mm (6) | 12 % / 23 | 28 % / 22 | 38 % / 4 | 28.9 %, 254 (204) |
| older | HEAD | seed 1 | 4086 mm | 382 | 95 | 31.5 mm (37) | 19 % / 14 | 18 % / 41 | 38 % / 9 | 30.6 %, 376 (310) |
| older | spreading | seed 1 (both spread) | 5347 mm | 446 | 111 | 7.4 mm (10) | 14 % / 21 | 30 % / 19 | 36 % / 13 | 25.4 %, 342 (288) |

Footprints per 15 mm cell (current source): the barrel between the
actuator cheek and the rear carrier post (x 105 to 150 mm, y 0 to 45 mm) held
73 parts and holds 39; the grip below the barrel (y 45 mm down) held 23 and
holds 60. The routing demand over capacity of the final placement, on 10 mm
blocks, falls from 13.6 % (seed 0) to 8.2 %. `RECOIL` now reaches into the grip
(its box to y = 98 mm), so its fill falls and its intruders rise; `PWR`,
`BATTERY_INPUT` and the constraint groups gain, and the total intrusions fall
by a quarter. The wirelength rises by 41 %, the price of using the grip;
crossings and estimated vias fall. On the older source the escape deficit
falls from 31.5 to 7.4 mm, but crossings and estimated vias rise.

Routing, `copper build` with the project's `build` block and native
verification:

| Source | Build | Ordinary nets routed / unrouted | Native verification | Copper | Vias | Time |
| --- | --- | ---: | --- | ---: | ---: | ---: |
| current | HEAD (`4fe9e258`) | 97 / 4 | 4 unconnected | 4466 mm | 541 | 4260 s (beside another route) |
| current | spreading | 101 / 0 | DRC passed: 0 violations, 0 unconnected | 6273 mm | 658 | 2784 s (beside another route and tests) |
| older | HEAD (`4fe9e258`) | 94 / 12 | 14 unconnected, 2 dangling ends, 2 other | 4987 mm | 594 | 7147 s |
| older | spreading | 99 / 7 | 7 unconnected | 6323 mm | 680 | 2996 s (beside the other route) |

On the current source every ordinary net routes, the camera SPI nets
included (their pin assignment is unchanged and still crosses on one layer,
`ESCAPE-CROSSING` J_CAMERA/U_NRF; why they now find a path was not
analysed), `GND` is the deferred zone net
the native fill connects, the build gate passes, and the global route
succeeds on the first placement (no terminal without local access, no
placement trials). The first unified round left two nets
(`RECOIL/BOOST_ENABLE`, `RECOIL/USB_BASE`); the one congestion-feedback move
cleared them. Placement took 468 s of the route (HEAD 592 s); `plan-layout`
alone, back to back, takes 471 s against HEAD's 519 s (the analytical pass
with the spreading takes under 2 s per seed; where the rest of the time went
was not broken down).

On the older source 7 ordinary nets stay unrouted instead of 12, plus
`GND`: `BATTERY_INPUT/PACK_RAW` (the `Q_INPUT` pad walled in by
`BATTERY_INPUT/GATES` copper, as on HEAD), `RECOIL/BOOST12` (the
`RECOIL/U_EFUSE` pad 5 walled in), `RECOIL_ENABLE`, `RELOAD`, `START`, `CC2`
(blocked at the USB connector by `TYPEC_OUT1`) and `SWDIO`. Its global route
also succeeds on the first placement, so the 2560 s of placement trials of
HEAD's route are gone.

Other boards: browser-routing-demo, browser-routing-weave,
hierarchical_board, round-led-ring, nrf52, full-vertical, fx10-bridge,
led-ring, asset-tracker, BysseControl-32 and the free variants `bysse_b` and
`bysse_b2` place byte-identically to HEAD (3D model lines aside), so their
routes are those measured above. Their gate values: inflation below 1.5 on
the asset tracker (1.20), the free BysseControl variants (1.24 to 1.31),
full-vertical (1.32) and fx10-bridge (1.40, crowding 1.6 to 2.2 %); on
nrf52 (1.41) and hierarchical_board (2.55, few small movable parts) the
crowding is 0; BysseControl-32, the LED rings and the browser demos have no
movable part the model counts (inflation 0). (Measured on `d834efaf`'s
model in the next section's run; the 1.28 to 1.33 quoted above were from an
earlier demand model.)

Tried and dropped on the way (details in the internals): the crowding
measure alone as the gate (it changed the asset tracker, HPWL +8 %,
crossings 32 to 39, and BysseControl's free variant `bysse_b`, HPWL +50 %,
crossings 297 to 477, both routable already); parts sorted by their own
centre only (`PWR` spread over 85 mm with 97 intruders); momentum carried
between rounds (modules spread into rings, HPWL +57 %); placement units as
spreading objects; a diffusion look-ahead.

### Density strength instead of a gate

The gate above was a cliff on two measures, and on CopperLightgun both sat
at it: the inflation `d834efaf` computes for it is 1.520 (this plan gave
1.86, measured on an earlier form of the model), 1.3 % over the 1.5
threshold, and the second
seed's crowding was 9.8 % against 10 %, so one seed spread and the other did
not.

Why the gate was needed. Without it, the spreading runs on every board
whose packed estimate overflows, and that estimate overflows on most:
crowding per seed is 24 % and 11 % on the asset tracker, 5 to 12 % on
`bysse_b`, 3 to 8 % on `bysse_b2`, 0.4 to 4.8 % on full-vertical and 1.6 to
2.2 % on fx10-bridge, against CopperLightgun's 20 % and 9.8 %. Ungated
(`d834efaf`'s crowding-only build, both seeds spread):

- `bysse_b` (no placement groups, a 230 x 100 mm board with its centre
  empty): HPWL 5421 to 8143 mm, crossings 297 to 477, estimated vias 105 to
  145; the escape deficit falls (5.2 to 2.7 mm). The look-ahead starts from
  the analytical pass's piles, where every board overflows, grows each
  window until it holds the pile at the target utilisation and lays every
  pile member out on its lattice; the springs and the final step carry the
  parts there. The `U_MCU` cluster ends scattered over the empty centre: its
  decouplers and pull resistors far from the MCU, a column of resistors on a
  lattice row, a pair of SOIC buffers moved west. The board's legalized
  placement already has 1.4 % routing overflow; nothing needed room.
- The asset tracker: HPWL 1782 to 1931 mm, crossings 32 to 39, intrusions 58
  to 63 (escape deficit 14.1 to 12.9 mm). A large four-pad `PWR` part left
  the `PWR` box for free area to the west and passives around the regulators
  were reshuffled. Its parts ask for routing room only 1.20 times their
  courtyard area.

So the damage is not the demand model over-inflating those boards (their
inflation, 1.2 to 1.32, is the lowest of all); it is the spreading moving
parts that need no room, by as much on a lightly overflowing board as on a
crowded one, because the look-ahead lays out a whole window again whatever
its overflow.

What changed (`Spreader::strength_ppm`, [placement internals](placement-internals.md#density-spreading)):
the spreading algorithm is unchanged, and each part ends at the pass's own
position plus a strength times its spreading displacement. The strength is
the product of two ramps: the board's inflation from 1.4 (the target over
the packing utilisation, 0.7 / 0.5: up to it legalization's packing leaves
the routing room the target asks for) to 1.5, and the seed's crowding from
0 to 10 %. Both are continuous, so no seed and no board sits on a step;
strength 1 is exactly the previous spreading, strength 0 exactly no
spreading.

Measured 2026-11-28 with `plan-layout` (`--candidates 2` to keep both
seeds in the report) on the frozen copies, beside other jobs:

| Board | Seed | Crowding | Strength (gate before) | HPWL | Crossings | Est. vias | Escape deficit (pairs) | Intrusions |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| CopperLightgun, current | 0 (selected) | 20.4 % | 1 (spread) | 5205 mm | 310 | 77 | 4.1 mm (6) | 254 |
| CopperLightgun, current | 1 | 9.8 % | 0.98 (not spread) | 4790 mm (3703) | 342 (337) | 85 (84) | 8.9 mm (12) (10.0 mm, 18) | 266 (341) |
| CopperLightgun, older | 1 (selected) | 18.6 % | 1 (spread) | 5347 mm | 446 | 111 | 7.4 mm (10) | 342 |
| CopperLightgun, older | 0 | 17.9 % | 1 (spread) | 4925 mm | 413 | 103 | 12.7 mm (15) | 398 |

Both seeds of both sources are spread and both survive. Seed 1 of the
current source, spread at full strength, used to fail the hard-macro
preflight (`DRC-VIA-PAD-OVERLAP`: via 3 of the `BATTERY_INPUT/Q_OUTPUT`
macro on pad 1 of `PWR/F_LOGIC`, the same net). Placement's macro land check
skipped same-net vias, which physical DRC rejects as unqualified
via-in-pad; it now applies the same rule ([internals](placement-internals.md#shared-hard-macro-legality-data)).
Forcing strength 1 on both seeds with a temporary switch: without the rule
seed 1 fails exactly so; with it seed 1 places (HPWL 4938 mm, crossings
352, vias 88, escape deficit 9.4 mm in 14 pairs). At its actual strength,
0.98, seed 1 does not reach that pose with or without the rule. Every
ladder placement is unchanged by the rule. The selected placements are
byte-identical to `d834efaf`'s, so the selected candidate does not change.
In brackets: seed 1 unspread, as the gate left it. All twelve ladder
placements (the S6 identity boards with `bysse_b` and `bysse_b2`) are
byte-identical to `d834efaf`'s: their inflation keeps the strength at 0
(fx10-bridge 1.398 is just under the ramp's start, nrf52 1.409 is inside it
but has no crowding).

Route of the current source with this build (`copper build`, the project's
`build` block, native verification; 2810 s beside two plans and a build):
101 of 101 ordinary nets routed, `GND` the deferred zone net the native
fill connects, native DRC passed with 0 violations and 0 unconnected, build
exit code 0; 6273 mm of copper and 658 vias, the same as `d834efaf`'s
route of the same placement.

`plan-layout` of the current source with no other job of this work
running: 545 s (seeds done at 468 and 500 s), against 471 s (394 and 437 s)
for `d834efaf` earlier in the day. Seed 0 does the same work in both (same
placement, the spreading unchanged), so most of the difference is the
machine; the analytical pass with the spreading ends after 4 s in each
seed.

Tried and dropped: spreading from the packed estimate without any gate,
only the parts in its routing overflow windows moving (meant to make the
displacement scale with the overflow). It changed six of the twelve ladder
placements, all for the worse (asset tracker HPWL 1782 to 2110 mm,
crossings 32 to 45; `bysse_b` HPWL 5421 to 9392 mm, crossings 297 to 515,
vias 105 to 168; full-vertical, fx10-bridge, `bysse_b2` and
hierarchical_board HPWL up 7 to 30 %) and gave CopperLightgun more crossings
and vias (375, 93) than the spreading from the pile (310, 77): the packed
overflow is thin and spread over many bins, the windows merge, and a merged
window is laid out again whole (202 of 218 parts moved on `bysse_b` at
4.6 % crowding). A decision on global utilisation (movable routing demand
over the routing capacity of a side) was looked at, not built: it is
seed-independent, but CopperLightgun's 0.33 is barely above `bysse_b`'s
0.26.

### Net-width weighting (not adopted) and macro copper legality

Measured 2026-11-28 and 2026-11-29 on scratch copies of CopperLightgun's
current source (`ec83cb9`), each a full `copper build --verify native`.

Tried and dropped: a net's pull in the placer scaled by its declared track
width (wide nets pull harder in the seed and the analytical pass, and the
spreading moves their parts less), meant to keep the 1 mm coil path short
when the spreading opens the RECOIL area. It routed longer and closed no
net:

| Source | Binary | Copper | Vias | Open ordinary nets |
| --- | --- | --- | --- | --- |
| unchanged | `98ebdcd1` | 5705 mm | 585 | `PWR/LOGIC_L2`, `V3V3` |
| unchanged | net-width | 6741 mm | 627 | `IMU_SDA`, `RECOIL_REQUEST` |
| `In2.Cu` freed | `98ebdcd1` | 4254 mm | 440 | `RECOIL/COIL_SUPPLY` |
| `In2.Cu` freed | net-width | 5745 mm | 452 | `RECOIL/BOOST12` |

The work is kept on the local branch `placement-net-width-attempt`
(`a0e13b9b`) and is not part of this branch.

The single open net with `In2.Cu` freed was not a placement problem. Pins
5 and 6 of `U_EFUSE` (TPS25947, RPW0010A) are parallel 0.3 by 2.4 mm bars
at 0.5 mm pitch that can only be left at their ends, and the source rule
`breakout_width = 0.3mm; breakout_length = 0.5mm` under `width = 1mm` does
not leave room for the 1 mm track to start: it needs about 0.475 mm beyond
the bar end before it clears the neighbouring bar. With
`breakout_length = 1mm` on `RECOIL/BOOST12` and `RECOIL/COIL_SUPPLY` the
build is clean on `98ebdcd1` and on `c42b9697`, with identical copper:
exit code 0, routing and native DRC pass, 4201 mm, 2564 tracks, 416 vias,
34 of 35 bypass connections verified, on the compact placement (the
spreading strength stays 0 with the third signal layer).

A router change that probed open space at full track width through the
neck was also tried for this pad shape; the probe still reported open
space and the copper did not change, so it is not adopted (it is on the
same side branch). Why the search reaches only a few nodes from a bar pad
while the open-space probe floods is not understood.

Adopted (`c42b9697`): a hard-macro anchor is illegal when the macro's own
tracks or vias would land on a mechanical hole, or inside another placed
macro's protected region (and the reverse). Both were accepted by the
placer and only rejected when the macro was materialised. The twelve
ladder placements are byte-identical.

### Ablation on synthetic benchmark boards

The ladder boards above show that the structure features change nothing
where they should not, not that they help: on every one of them the parts
the features act on are fixed, absent, or (four and six signal layers) the
spreading strength is 0. The boards that showed gains (`bysse_b`,
`bysse_b2`, CopperLightgun) are private. Six synthetic boards written for
this purpose are now in the repository, every part a feature acts on
movable, with local parts and land patterns so they run offline
([examples/placement_benchmarks](../examples/placement_benchmarks/README.md)):

| Board | Exercises | Parts (movable) | Channels |
| --- | --- | ---: | --- |
| free-channels | channels with no fixed member, off a TSSOP-20 driver and a shared output header | 38 (36) | 8 x 4, free |
| anchored-channels | one fixed load connector per channel on the bottom edge | 45 (36) | 8 x 5, anchored |
| mixed-constraints | anchored channels; an extra fixed member in two channels, a region-bound member, a keepout across the copies' space, a placement group | 35 (26) | 6 x 5, anchored |
| irregular-outline | U-shaped outline with a cutout; connectors on four edges at 0, 90, 180 and 270 degrees; `OUT<k>` and `IN<k>` F.Cu only | 45 (36) | 8 x 5, anchored |
| dense-cluster | 0.5 mm QFN-32 with sixteen input RC filters and five decouplers beside open area | 43 (40) | 16 x 2, free |
| swapped-pads | free LED channels whose series resistor is wired end for end in three of eight | 29 (28) | 8 x 3, free |

All six pass `copper check` without warnings. Their ladder entries (tag
`placement`) use two layers, the generic profile, one candidate, no
congestion feedback (so routing sees exactly the planned placement; the
placed parts in the routed boards were checked to equal the plans) and
`maximum_iterations=100`. The first version of irregular-outline restricted
the inputs to B.Cu; with SMD pads on F.Cu only the global router reports
those nets unreachable whatever the placement, so they are F.Cu-only like
the outputs.

`--placement-ablate replication,spreading,rows` (also `all`, `none`) on
`plan-layout` and `route-board` (so `copper build` after `--`) switches the
features off for a diagnostic run. It is a `PlannerOptions` field
(`PlacementAblation`) that `generate_placement_candidates` applies through
the existing thread-local switches, which its seed workers inherit; a
non-empty ablation adds a `PLACEMENT_ABLATED` warning to the plan report and
an `ablation` entry to the encoded options (so a placement checkpoint made
with it is not reused without it), and nothing when empty. The seven
existing boards of the S6 identity runs that need no private source
(browser-routing-demo, browser-routing-weave, hierarchical_board,
round-led-ring, nrf52, full-vertical, fx10-bridge, with the same
`plan-layout` options) write byte-identical `placed.kicad_pcb` and
placement reports with this build as with `77fa9320`, with and without
`--placement-ablate none`. `bench/placement_ablation.py` runs every
`placement` ladder board with all features on, each off singly and all
three off, through `plan-layout` and the board's `route-board` options, and
prints the tables below. (`copper bench` can run one ablation over the whole
ladder with `--extra-arg=--placement-ablate --extra-arg=NAME`, but it only
routes; the plan metrics need the script.) The six boards' default records
from this build are added to `bench/ladder-baseline.json` (the existing
records are unchanged; a `copper bench --tags placement --baseline` run
against it reports no regressions).

Measured 2026-11-29 with a release build of this branch, two runs at once
beside a 70-minute board build on the same 12-core machine, so times are
inflated and indicative only; plans and routes are deterministic (a debug
build gave the same numbers on the five boards it ran with their final
source). Selected candidate of two seeds. Length-budget
excess is 0 everywhere (no `max_length` rules) and the group row defect is
0 everywhere except mixed-constraints with all features off (4.0 mm, its
two pull-ups). Spreading strength is the `density_spread` events of the
selected seed, the second after the replication rerun of the analytical
pass; "rerun kept" means the replicated seed lost to its unreplicated rerun.

| Board | Variant | Weighted WL | Crossings | Est. vias | Escape deficit | Repeat row defect | Group spread | Replicas applied / fallen back | Spreading strength | Plan |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| free-channels | all on | 994.9 mm | 103 | 51 | 0.00 mm | 94.0 mm | 0.0 mm | 8 / 0 | 77 % / 2 % | 2.9 s |
|  | no replication | 947.9 mm | 117 | 61 | 0.00 mm | 22.0 mm | 0.0 mm | 0 / 0 | 99 % | 2.1 s |
|  | no spreading | 802.4 mm | 94 | 47 | 0.00 mm | 79.0 mm | 0.0 mm | 6 / 2 | 0 | 2.2 s |
|  | no rows | 918.5 mm | 93 | 49 | 0.00 mm | 60.0 mm | 0.0 mm | 0 / 8 (rerun kept) | 99 % / 56 % | 2.8 s |
|  | all off | 874.4 mm | 140 | 70 | 2.47 mm | 56.0 mm | 0.0 mm | 0 / 0 | 0 | 1.3 s |
| anchored-channels | all on | 664.5 mm | 63 | 31 | 0.00 mm | 0.0 mm | 0.0 mm | 8 / 0 | 100 % | 1.2 s |
|  | no replication | 1138.8 mm | 116 | 58 | 0.00 mm | 17.0 mm | 0.0 mm | 0 / 0 | 100 % | 2.2 s |
|  | no spreading | 645.3 mm | 91 | 45 | 0.00 mm | 0.0 mm | 0.0 mm | 8 / 0 | 0 | 1.0 s |
|  | no rows | 664.5 mm | 63 | 31 | 0.00 mm | 0.0 mm | 0.0 mm | 8 / 0 | 100 % | 1.0 s |
|  | all off | 921.5 mm | 124 | 62 | 0.00 mm | 46.0 mm | 0.0 mm | 0 / 0 | 0 | 1.6 s |
| mixed-constraints | all on | 598.1 mm | 62 | 31 | 0.00 mm | 21.5 mm | 1275.7 mm | 3 / 3 | 100 % / 45 % | 1.6 s |
|  | no replication | 770.5 mm | 68 | 34 | 0.00 mm | 20.0 mm | 1249.4 mm | 0 / 0 | 99 % | 1.2 s |
|  | no spreading | 757.1 mm | 71 | 35 | 0.00 mm | 28.0 mm | 2049.4 mm | 3 / 3 | 0 | 1.5 s |
|  | no rows | 596.5 mm | 61 | 30 | 0.00 mm | 28.0 mm | 1325.7 mm | 3 / 3 | 100 % / 45 % | 1.5 s |
|  | all off | 729.1 mm | 89 | 44 | 0.00 mm | 45.0 mm | 2649.4 mm | 0 / 0 | 0 | 1.2 s |
| irregular-outline | all on | 1153.7 mm | 64 | 36 | 0.00 mm | 28.0 mm | 0.0 mm | 3 / 5 | 100 % / 100 % | 15.9 s |
|  | no replication | 1382.3 mm | 93 | 49 | 0.00 mm | 34.0 mm | 0.0 mm | 0 / 0 | 100 % | 7.4 s |
|  | no spreading | 1074.1 mm | 70 | 38 | 0.00 mm | 45.5 mm | 0.0 mm | 3 / 5 | 0 | 15.9 s |
|  | no rows | 1152.5 mm | 57 | 32 | 0.00 mm | 32.0 mm | 0.0 mm | 3 / 5 | 100 % / 100 % | 14.0 s |
|  | all off | 1078.0 mm | 87 | 43 | 0.00 mm | 73.0 mm | 0.0 mm | 0 / 0 | 0 | 7.7 s |
| dense-cluster | all on | 1667.7 mm | 189 | 94 | 0.00 mm | 25.0 mm | 0.0 mm | 16 / 0 | 86 % / 92 % | 1.4 s |
|  | no replication | 1417.4 mm | 153 | 76 | 0.00 mm | 15.0 mm | 0.0 mm | 0 / 0 | 85 % | 8.0 s |
|  | no spreading | 1621.2 mm | 164 | 82 | 0.00 mm | 24.0 mm | 0.0 mm | 16 / 0 | 0 | 0.9 s |
|  | no rows | 1667.7 mm | 189 | 94 | 0.00 mm | 25.0 mm | 0.0 mm | 16 / 0 | 86 % / 92 % | 1.3 s |
|  | all off | 1392.8 mm | 100 | 58 | 4.63 mm | 41.0 mm | 0.0 mm | 0 / 0 | 0 | 9.8 s |
| swapped-pads | all on | 544.4 mm | 107 | 58 | 0.00 mm | 27.0 mm | 0.0 mm | 0 / 8 (rerun kept) | 100 % / 100 % | 1.2 s |
|  | no replication | 544.4 mm | 107 | 58 | 0.00 mm | 27.0 mm | 0.0 mm | 0 / 0 | 100 % | 1.0 s |
|  | no spreading | 489.4 mm | 109 | 58 | 1.45 mm | 30.0 mm | 0.0 mm | 0 / 8 (rerun kept) | 0 | 1.2 s |
|  | no rows | 482.5 mm | 96 | 52 | 0.45 mm | 40.0 mm | 0.0 mm | 0 / 8 (rerun kept) | 78 % / 93 % | 1.2 s |
|  | all off | 471.9 mm | 101 | 50 | 2.66 mm | 50.0 mm | 0.0 mm | 0 / 0 | 0 | 0.8 s |

| Board | Variant | Nets routed | Copper | Vias | Native DRC | Route |
| --- | --- | ---: | ---: | ---: | --- | ---: |
| free-channels | all on | 37 / 37 | 1039.6 mm | 57 | pass | 4.0 s |
|  | no replication | 37 / 37 | 985.5 mm | 76 | pass | 4.2 s |
|  | no spreading | 37 / 37 | 867.3 mm | 56 | pass | 3.9 s |
|  | no rows | 37 / 37 | 958.4 mm | 70 | pass | 4.6 s |
|  | all off | 37 / 37 | 938.8 mm | 68 | pass | 3.0 s |
| anchored-channels | all on | 37 / 37 | 779.3 mm | 48 | pass | 2.0 s |
|  | no replication | 37 / 37 | 1228.9 mm | 71 | pass | 3.3 s |
|  | no spreading | 37 / 37 | 764.1 mm | 38 | pass | 1.9 s |
|  | no rows | 37 / 37 | 779.3 mm | 48 | pass | 1.9 s |
|  | all off | 37 / 37 | 1012.0 mm | 66 | pass | 2.8 s |
| mixed-constraints | all on | 31 / 31 | 700.4 mm | 34 | pass | 2.4 s |
|  | no replication | 31 / 31 | 886.8 mm | 53 | pass | 2.2 s |
|  | no spreading | 31 / 31 | 882.3 mm | 45 | pass | 2.5 s |
|  | no rows | 31 / 31 | 701.8 mm | 34 | pass | 2.4 s |
|  | all off | 31 / 31 | 815.4 mm | 49 | pass | 2.0 s |
| irregular-outline | all on | 37 / 37 | 1485.4 mm | 65 | pass | 22.4 s |
|  | no replication | 37 / 37 | 1775.1 mm | 95 | pass | 16.6 s |
|  | no spreading | 35 / 37 (open: `IN4`, `IN5`) | 1370.9 mm | 52 | fail: 12 violations, 2 unconnected | 34.0 s |
|  | no rows | 37 / 37 | 1519.5 mm | 61 | pass | 21.9 s |
|  | all off | 37 / 37 | 1242.7 mm | 68 | pass | 14.1 s |
| dense-cluster | all on | 42 / 43 (open: `VCC`) | 1708.3 mm | 92 | fail: 0 violations, 1 unconnected | 7.0 s |
|  | no replication | 40 / 43 (open: `GND`, `RST`, `START`) | 1535.2 mm | 93 | fail: 4 violations, 3 unconnected | 32.2 s |
|  | no spreading | 43 / 43 | 1657.3 mm | 95 | pass | 4.4 s |
|  | no rows | 42 / 43 (open: `VCC`) | 1708.3 mm | 92 | fail: 0 violations, 1 unconnected | 6.3 s |
|  | all off | 39 / 43 (open: `CS`, `REF`, `SDI`, `START`) | 1383.0 mm | 79 | fail: 6 violations, 4 unconnected | 17.5 s |
| swapped-pads | all on | 36 / 36 | 604.5 mm | 40 | pass | 2.4 s |
|  | no replication | 36 / 36 | 604.5 mm | 40 | pass | 2.1 s |
|  | no spreading | 36 / 36 | 578.5 mm | 47 | pass | 2.0 s |
|  | no rows | 36 / 36 | 582.2 mm | 46 | pass | 2.4 s |
|  | all off | 36 / 36 | 566.2 mm | 36 | pass | 1.3 s |

Channel replication (compare "all on" with "no replication"):

- Helps clearly on the anchored boards: anchored-channels routes with 37 %
  less copper (779 against 1229 mm) and 48 against 71 vias, mixed-constraints
  with 21 % less copper and 34 against 53 vias although only three of its six
  channels are copied (channel 4 is ineligible through its region-bound
  member, and the two with an extra fixed member fall back because that
  member is not where the arrangement puts it; the keepout stopped no copy,
  the kept variant `-x side-by-side` fits beside it), and
  irregular-outline with 16 % less copper and 65 against 95 vias with three
  of eight copied.
- Mixed on free-channels: all eight channels copied, routed vias 57 against
  76, but weighted wirelength +5 % and copper +5.5 %. The free copies sit at
  their seed centroids and never move again; the unreplicated legalization
  packs them shorter.
- On dense-cluster the sixteen RC pairs are copied: wirelength +18 % and
  crossings 189 against 153, yet the route is better (one open net, `VCC`,
  against three and four native violations). The estimate and the routing
  disagree here (below).
- Does nothing on swapped-pads: both seeds copy all eight channels, the
  copies take part in an escape deficit (1.2 mm on the selected seed), the
  unreplicated rerun wins, and the placement is byte-identical to "no
  replication". With the three resistors wired the same way as the other
  five (a scratch copy of the board, not committed) replication is kept and
  helps: weighted wirelength 516 against 581 mm, crossings 77 against 89,
  routed 550 mm and 36 vias against the swapped board's 605 mm and 40. The
  repeat inference puts end-for-end-swapped two-pad parts in one replica
  set, so the copy turns the swapped resistors the wrong way round; the
  escape-deficit rerun catches it, but the set then loses replication
  entirely instead of turning those three members by 180 degrees.
- Near the irregular outline the falls back are not the cutout or the notch:
  the channels on the bottom edge (one under the cutout) and on the notch
  floor are copied, and the four on the left and right edges fall back.
  Their connectors (90 and 270 degrees) face the other way in their own
  frame than the bottom ones do, so the one arrangement of the set points
  off the board there. Turning those four connectors by 180 degrees (scratch
  copy) gets all eight copied (variant `+y stacked`, weighted wirelength
  1045 against 1154 mm). One arrangement per set cannot serve connectors
  that face both ways.
- Plan time: faster where many parts get locked (anchored 1.2 against 2.2
  s, dense-cluster 1.4 against 8.0 s), slower on irregular-outline (15.9
  against 7.4 s).

Density spreading (compare "all on" with "no spreading"): it is on, at 77
to 100 % strength in the first analytical pass (2 to 100 % in the rerun
after replication), on every one of these boards, sparse ones included
(free-channels is 70 x 45 mm with 38 parts). On two signal layers with
small passives the inflation is past the ramp's 1.5 and the courtyard
look-ahead crowding past 10 % from the analytical pass's piles, so the
strength gate that keeps it at 0 on the four- and six-layer ladder boards
does not hold it back here. Plan time is unchanged within noise.

- Hurts free-channels: weighted wirelength 995 against 802 mm (+24 %),
  copper 1040 against 867 mm (+20 %), vias 57 against 56; it also costs two
  of the eight copies there when off (6 / 2), so the replicated arrangement
  depends on it.
- Hurts anchored-channels: copper +2 %, vias 48 against 38 (+26 %), though
  the estimate says the opposite (crossings 63 against 91).
- Hurts dense-cluster, the board meant for it: with spreading one net
  (`VCC`, the converter's corner pad 32 walled in by `F1` and `START`
  copper) stays open; without it every net routes and native DRC passes,
  with 3 % less copper.
- Helps mixed-constraints: copper 700 against 882 mm (-21 %), vias 34
  against 45.
- Helps irregular-outline's routing: without it `IN4` and `IN5` stay open
  with 12 native violations; with it every net routes, at 8 % more copper
  and 65 against 52 vias.
- Swapped-pads: wirelength +11 % with it, but without it the selected seed
  has a 1.45 mm escape deficit; routed copper 605 against 578 mm, vias 40
  against 47.

Row structure (compare "all on" with "no rows"): only mixed-constraints has
a group row candidate (the two pull-ups of its `control` group); the rest
are repeat rows.

- Nothing on anchored-channels and dense-cluster (identical placements) and
  next to nothing on mixed-constraints (routed copper 700.4 against 701.8
  mm, same vias).
- On free-channels it decides replication: without the row term the
  replicated seed has a 1.6 mm escape deficit on copied members, its rerun
  wins, and the board routes with 70 against 57 vias and 8 % less copper.
- Small and mixed elsewhere: irregular-outline 65 against 61 vias and 2 %
  less copper with rows; swapped-pads 40 against 46 vias with rows but 13 %
  more wirelength.

All three off against all on: anchored-channels and mixed-constraints are
better with the features (copper -23 % and -14 %, vias 48 against 66 and 34
against 49); free-channels routes with 11 % more copper and 57 against 68
vias with them; irregular-outline with 20 % more copper and 65 against 68
vias; swapped-pads with 7 % more copper and 40 against 36 vias.
Dense-cluster leaves one net open with them and four without. So the
features help on balance where channels are anchored, and their cost
elsewhere is mostly the spreading.

The routing estimate (`metrics.rs`: crossings, estimated vias, congestion
overflow, here always 0) against the actual routing, across the five
variants of each board:

- dense-cluster: all off has the fewest crossings (100) and estimated vias
  (58) and routes worst (four open nets, six violations); among the variants
  without escape deficit the crossing order (no replication 153, no
  spreading 164, all on 189) is not the routing order (no spreading routes
  completely, all on leaves one net, no replication three).
- anchored-channels: the estimate prefers spreading (63 against 91
  crossings, 31 against 45 vias), the routing does not (48 against 38 vias,
  779 against 764 mm).
- irregular-outline: no spreading (70 crossings) fails, all off (87) and all
  on (64) route.
- free-channels and swapped-pads: estimated vias rank "no rows" second best
  (49 and 52) where it routes with the second most vias on both (70 and
  46).
- With `--candidates 2` (both seeds routed with `--placement-candidate`) the
  selection agrees with the routing where it matters: on irregular-outline
  seed 0 has fewer estimated vias (32 against 36) but a 2.47 mm escape
  deficit and leaves `IN1` open, seed 1 is selected and routes; on
  dense-cluster both seeds leave `VCC` open and the unselected seed 0
  (4.6 mm escape deficit) uses 7 % less copper and 81 against 92 vias. The
  escape deficit, ranked before the estimate, carries the useful signal;
  the crossing and via estimates alone would have chosen wrongly on
  irregular-outline.

Also seen, not acted on: the escape plan reports 28 crossing pairs
(`ESCAPE-CROSSING`, all pairs of eight) on every board with the input
header and the octal driver, which is the header's pin order against the
driver's; on irregular-outline those nets are F.Cu-only and still route.
Native DRC violations left by the router (irregular-outline without
spreading, dense-cluster without replication or with everything off) were
not analysed.

## Out of scope

- Symmetry and common-centroid placement.
- Porting the support-bank pattern optimizer.
- New syntax. If a need appears (for example `constraint row(...)` to force a
  row the heuristic misses), it is a follow-up once the automatic behaviour is
  measured.

## Open questions

1. Should row snapping and replication be on by default from the first
   release, or opt-in for one release while the ladder results accumulate?
2. Is explicit authoring (`row`, `replicate`) wanted at all, or should
   structure stay fully automatic?
3. Branch: start from `main` after `codex/lightgun-placement` merges, since
   S5 builds on its companion-packing code.
