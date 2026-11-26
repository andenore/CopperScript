# Placement structure plan: grouping, rows and replication

Status: proposal, 2026-11-26. S0 is implemented on branch
`placement-structure` (uncommitted); S1 to S6 are not started.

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
  CopperLightgun baselines still need recording; examples that use
  CopperLib miss the offline package cache in this worktree.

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

1. Find instances of the same `module` whose member footprints and internal
   nets match one to one. External nets are ignored for matching.
2. Place and refine normally, then choose the instance with the best local
   score as the prototype.
3. For each other instance, try the prototype's relative layout as a rigid
   trial at its current anchor, in each allowed rotation and mirrored where
   sides allow. Accept under the S1 acceptance rule; otherwise keep the
   instance as placed.

Replication is a proposal, never a constraint: an instance near a board edge
or a connector may legitimately differ. `replica_deviation_nm` reports how
many instances took the prototype.

Size: large. Risk: medium; isolated to boards with repeated modules.

## Order and stopping points

| Order | Step | Depends on | Stop here if |
| --- | --- | --- | --- |
| 1 | S0 metrics | none | never; always land |
| 2 | S1 rows | S0 | baseline shows few row candidates |
| 3 | S2 orientation | S0 | ladder shows routing regressions |
| 4 | S3 group shape | S0 | fill and intrusion are already good |
| 5 | S4 group moves | S3 | S3 alone fixes fragmentation |
| 6 | S6 replication | S0, S4 | no board in use has repeated modules |
| 7 | S5 module-first | S3, S4 | modules no longer fragment |

S6 comes before S5 because it is isolated, while S5 touches the legalizer
core.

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
