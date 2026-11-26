# Placement structure plan: grouping, rows and replication

Status: proposal, 2026-11-26. S0 is committed on branch
`placement-structure`; S1 is implemented there (uncommitted); S2 to S6 are
not started.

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

Status (2026-11-26): implemented on branch `placement-structure`
(uncommitted). The exact rule is in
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
  both seeds. Its baseline needs that macro fixed first.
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
