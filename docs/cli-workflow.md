# CLI design and review workflow

Physical commands share source-driven layer selection: omit `--layers` to use
the declared `mechanical.stackup`, or the smallest supported stack required by
source constraints and the fabrication profile. An explicit count must agree
with a declared stackup. See [board configuration](board-configuration.md) for
the ownership of physical requirements, build preferences and invocation
settings.

For standalone physical assets, `copper compile-macro SOURCE.copper -o ASSET.json`
lowers a `macro` definition with generated footprint digests. `--locked --offline`
verifies cached dependency inventory. Boards can import and bind named Copper
macros directly without generating JSON. This does not establish physical or
hardware qualification; see [definition syntax and contracts](macro-definitions.md).

Read only the section needed for the current task. Commands use the repository
examples; consumer projects must supply their own configuration and pins.

Install the `copper` binary with `cargo install --locked --path crates/copper`
(or use a release binary). From the repository root:

```console
copper check examples/valid_board/board.copper
copper check examples/invalid_board/board.copper
copper power-check examples/valid_board/board.copper
```

`check` prints `file:line:column` for each finding it can locate in the root
source, appends a hint such as `(did you mean 'PB7'?)` when one is available and
ends with an `OK:` or `FAILED:` summary. `--json` emits a
`copperscript.check/v1` document; a finding's `fix` carries a source `range` and
`replacement` only when the replacement is machine-applicable (for example a
misspelled endpoint or declaration keyword). Compile errors use the same
document with exit code 2. `--pins warn|error|off` controls `UNMARKED_PIN`
(see [no-connect pins](language-reference.md#no-connect-pins)).
`--sim-results build/sim/sim-results.json` also checks the pin voltages a
`copper sim` run recorded against the pins' absolute ratings and the
simulated components against their parts' stress ratings, and `copper
power-check --sim-results FILE` lists the supplies' simulated currents and
rail totals and fails a rail above its budget; both refuse results made from
other sources and never simulate ([voltage limits](language-reference.md#voltage-limits),
[stress ratings](language-reference.md#stress-ratings), [supplies](language-reference.md#supplies)).

```console
copper check examples/invalid_board/board.copper --json
copper explain UNMARKED_PIN
copper explain --list
```

`sim` runs a board's simulation benches (`benches/*.copper` beside the board):
each bench's analysis once per step, its measures against their limits as a
table, and `sim-results.json`, `BENCH.csv` and `BENCH.html` (plots and the
measures) in `--out`. A failing measure or an unsolvable bench exits 1. A
noise bench adds its contributors, and a `montecarlo` or `worstcase` bench
its statistics per measure, to the table, the JSON and the page; a limit
then applies to the worst run. A transient bench (`analysis tran`) writes
its traces on `time_s` in the CSV (in the JSON each step's `x` with the
bench's `axis`, [results schema](sim-results-schema.md)) and the solver's
step counts per step, and plots against time; a dc sweep (`analysis dc`)
writes its traces on `sweep` and plots against the swept value. The page is
interactive (zoom, cursors, step toggles, log axes) and needs no network.
`--watch` reruns the affected benches when a file changes. A limit scoped with `where` shows the steps it covers in the table
(`max 1 % where R_SOIL <= 100ohm (2 of 3 steps)`), the JSON and the page.
Files in `benches/` that start `fixture NAME for TARGET` are shared setup
for the benches that name them (`using NAME`), not benches. A part with a
`sim spice` block runs a SPICE subcircuit read natively from its model
file; a vendor model named by URL and SHA-256 must be fetched first with
`copper models fetch BOARD` (into `.copper-cache/spice/`): `copper sim`
never downloads and stops with `SIM077` naming that command. A bench's
steps, Monte Carlo runs and worst-case corners run on `--jobs N` threads
(default: one per core; `--jobs 1` is serial); each run is computed as the
serial loop computes it, so the results, tables and files do not depend on
`N`. `--timing` (or `COPPER_SIM_TIMING=1`) prints per bench its wall time,
the time of each step, the transient solver's work (accepted and rejected
steps, Newton iterations, factorisations, milliseconds per accepted step) and
the seconds spent in assembly, device evaluation, factorisation, solve, step
control, trace storage and measure evaluation (summed over threads), and
adds them to the JSON as `timing`. See
[running benches](language-reference.md#running-benches),
[SPICE subcircuits](language-reference.md#spice-subcircuits),
[transient analysis](language-reference.md#transient-analysis),
[dc sweep](language-reference.md#dc-sweep) and
[fixtures](language-reference.md#fixtures).

```console
copper sim examples/simulation/rc_filter.copper --out build/sim
copper sim examples/simulation/howland_pump/board.copper --bench CurrentFlatness
copper sim examples/simulation/preamp/board.copper --bench GainMonteCarlo
copper sim examples/simulation/precision_rectifier/board.copper --out build/sim
copper sim examples/simulation/impedance_analyzer/board.copper --bench Distortion --timing
copper sim examples/simulation/spice_amplifier/board.copper
copper models fetch examples/simulation/vendor_models/board.copper   # TI's OPA810 model, local only
copper sim examples/simulation/vendor_models/board.copper
```

`query` answers compact questions about the compiled flat design without
re-reading source. Names use hierarchical `INSTANCE/REF` paths; unknown names
fail with exit 2 and a close-match suggestion. `--json` emits deterministic,
compact `copperscript.query/v1` documents.

```console
copper query BOARD.copper pins U1          # pin, number, net, status, type, notes
copper query BOARD.copper net GND          # members, supply, decoupling capacitors
copper query BOARD.copper component C1     # part, value, footprint, properties, pins
copper query BOARD.copper unconnected      # open pins grouped by why they are open
copper query BOARD.copper components       # one line per component
copper query BOARD.copper nets             # one line per net
copper query BOARD.copper obligations      # what the README of each used package asks of the board
```

After a routing or layout run, `issues` lists grouped, located failures and `view`
renders one of them; see [routing and placement iteration](llm-workflow.md#routing-and-placement-iteration).
`issues` also reads `replay-unified`'s attempted `unrouted` nets and locates
them on its exported PCB. Other open nets in a subset replay's whole-board
summary are deliberately excluded from those attempted-failure issues. An empty
replay issue list does not establish complete-board routing or native acceptance.
Select multiple nets with repeated flags (`--only DATA --only IRQ`). Unknown names
and names outside the saved selection are rejected; `selected_nets` records the
actual replay scope.
For a bounded fine-grid diagnostic, `replay-unified --set pitch_nm=25000
--set 'grid_window_nm=[1000000,1000000,21000000,21000000]'` limits the raster
and search to an explicit rectangle in nanometres (add `--set fine_regions=off`
on a board whose plan has fine patches; a window is refused with patches). Include every attempted
terminal. The full-board lattice phase, source outline, obstacles, fixed copper,
macro/array intent and fresh exact commit checks remain in force. The window
is a search bound, not a new board outline or permission to discard outside
copper, and a successful subset is not complete-board or native acceptance.
`route-board --stop-after STAGE`, `--checkpoint-dir` and `--reuse-placement`
shorten reruns; see [shorter reruns](llm-workflow.md#shorter-reruns).
The standard critical path also saves `critical-inputs.state.json` and, when
used, `critical-retry-inputs.state.json` in the checkpoint directory. These
capture the actual temporary reservations and can be viewed or passed to
`replay-critical`. A saved bypass-only copper prefix must pass fresh source,
occurrence, complete-association and geometry admission; it is never accepted
as arbitrary routed input. Value-only decoding restores original-edge identities
only for unique exact occurrences, preserving all values and context digests.
The completed export also saves `final-board.state.json`, including on routing
failure. It captures final geometry for investigation; it is not a new approval.

`--unified-retain-escape-copper` experimentally converts the ordinary escape
groups that a failed critical retry would otherwise discard. Every planned edge
and mask of each affected owner is handled together, including remote endpoints;
unrelated owners retain their existing temporary reservations. Fresh bypass and
physical admission are mandatory. Admitted copper remains fixed through critical
retries and ordinary negotiation. An invalid plan is rejected atomically and
retains the incumbent masks and witnesses without a release-only fallback.
Critical replay restores mixed ordinary/bypass prefixes only before the same
source, ownership, association and physical checks. The default policy is unchanged.

`route-board` routes ordinary nets with the unified negotiated router, after the
established coupled differential/critical routing and decoupler preparation. It
is the only ordinary router: the former pass-based pipeline (`--router
legacy`, with package-access search, power preparation and area planning, and
the late zone-escape repair) was removed on 2026-10-26. Pair routing,
skew tuning and return-path checks remain available in this standard pipeline.
Clock fallback uses the unified engine with the original clock profile;
each clock is bounded to 60 seconds, 16 iterations and two commit rounds (or the
smaller caller bounds). Complete-group matching and exact acceptance still apply.
At equal explicit priority, coupled differential/CAN groups route before
single-ended critical groups. This reserves their joint exit before a flexible
single trace can obstruct it. An explicitly higher priority still takes
precedence; no extra search or rip-up allowance is created.

Use `--routing-profile quick|balanced|thorough` for the standard work budgets,
`--unified-time-budget-s` for negotiation time, and `--unified-pitch-mm` for the
physical routing grid. Expert solver settings use the existing repeatable
`--unified-set OPTION=VALUE` interface, shared with replay and benchmarks.
`--fanout` options seed pad escapes and repair rounds.

The routing option cleanup removes duplicate switches. Migrate existing commands
as follows; effective defaults are unchanged:

| Removed option | Replacement |
| --- | --- |
| `--unified-direct` | `--unified-set direct=true` |
| `--unified-no-decouplers` | `--unified-set pre_route_decouplers=false` |
| `--unified-retain-escape-copper` | `--unified-set retain_escape_copper=true` |
| `--unified-iterations N` | `--unified-set maximum_iterations=N` |
| `--unified-search-states N` | `--unified-set maximum_expansions=N` |
| `--unified-pair-states N` | `--unified-set critical_pair_state_limit=N` |
| `--fine-regions MODE` | `--unified-set fine_regions=MODE` |
| `--power-islands MODE` | `--unified-set power_islands=MODE`; use `null` for the former `off` |
| `--no-route-smoothing` | `--unified-set route_smoothing=false` |
| `--stitch-zone-pads` | Omit: declared copper zones stitch automatically |
| `--detailed-feedback-trials D`, `--critical-feedback-trials C` | One `--congestion-feedback-trials N`; preserve the old effective budget with `N=max(previous N, D+C)` (previous N defaults to 4) |
| `--pitch-mm P` | Omit; the global demand estimate it paced is off |

A later cut (2026-11-09) removed seventeen `route-board` solver controls that no
example, consumer board, benchmark or script set. Each keeps its former
default, and naming one fails with that value:

| Removed option | Fixed behaviour |
| --- | --- |
| `--debug` | Errors print without a traceback |
| `--support-pattern-trials`, `--package-support-trials` | 0, the only implemented value |
| `--placement-seeds` | `max(2, --candidates)` seeds |
| `--power-domain-weight` | 0.25 |
| `--critical-pin-access-step-mm` | Critical pins use `--pin-access-step-mm` |
| `--layer-preference-cost`, `--direction-preference-cost` | 4 and 2 (the global search uses half of each) |
| `--layer-assignment-passes`, `--local-demand-cost`, `--local-demand-pitch-mm` | Off |
| `--fanout-step-mm`, `--fanout-geometry-candidates` | 0.5 mm and 0 |
| `--plane-escape-width-mm` | The net's rule width |
| `--maximum-ripup-blockers`, `--zone-dependency-expansions` | 4 and 2 |
| `--filled-copper-search-states` | Set by `--routing-profile`; 4000 without one |

`plan-layout` and `route-global` keep their own placement options
(`--placement-seeds`, `--power-domain-weight`, the support trials).

Removed options fail before loading the board and name their replacement. Report
keys `work_limits.ignored_flags` and `mapped_flags` remain empty for schema
compatibility; solver work limits record the effective expert overrides.
Placement checkpoints made with a nondefault, unused `--pitch-mm` may reject
reuse because their saved global-options fingerprint includes that value;
regenerate placement rather than bypassing the checkpoint check. Saved unified
replay inputs retain their existing option fields and remain compatible.
The older removed-router options (`--router`, `--passes`, `--search-budget`,
`--soft-ripup` and related recovery controls) remain unsupported. `route-board`
takes no abbreviated options, and `--stop-after` accepts only `placement`.
The CLI plane post-stitch (`stitch_zone_pads`, then `repair_cut_off_plane_pads`)
runs unless `--unified-set direct=true`.

`replay-critical STATE --only NET --report RUN/route-report.json -o RUN/board.kicad_pcb`
isolates critical routing from a placement checkpoint or source-only saved input.
Selecting one differential member selects its whole existing group. All source
rules remain active; arbitrary routed input copper is rejected. `--pair-states`
bounds aggregate pair search (default 6000). Saved critical inputs hold a via
lattice's copper but not its plan: `--lattice PLACEMENT.state.json` (with
`--array-flow` when the route used it) plans the lattice and the field channels
of that placement again and uses them, so pairs take their planned sites and
paths as in the route. Failed groups have located `C` issues;
pair reports include a bounded port inventory with headings and departure probes.
The transition inventory distinguishes native plated-layer contacts from generated
signal-via launches and exposes which terminal has no legal transition candidates.
`pair_attempts` reports at most 16 tried endpoint orientations, state counts and
closest approaches; it contains no resumable frontier or accepted copper.
For a pair with two shared endpoint packages and one separate nearby support
contact per member, local support ties remain pending while each surface or
signal/return-via escape is formed. `pending_contacts` clears only after complete
pair acceptance. The original breakout-distance, contact, via and geometry rules
remain active. Ambiguous or unsupported contact trees retain the established
preparation; no support is dropped to fit a two-terminal guide.
This diagnostic does not rerun placement, bypass preparation or native checks,
and never establishes full-board or current-source acceptance.

`route-board --unified-set direct=true` sends ordinary and profiled
nets to unified negotiation from source-fixed copper. It skips the standard
critical, bypass, preliminary escape and late plane-contact routing stages;
immutable macro copper and required via arrays still materialize. Escape
seeding and native bridge repair are also disabled, even after a partial result.
Native refill/DRC still runs, and any needed repair must re-enter unified routing. Without `--unified-set direct=true`, the
unified flow keeps those bootstrap stages. `--unified-time-budget-s 1800`
bounds negotiation starting at the unified stage; placement/global planning
and final native verification are separate. `--unified-save-inputs STATE`
retains replay inputs. Direct mode reports final profile connectivity and
physical DRC findings, but fails differential/CAN acceptance explicitly because
unified coupling and return-path verification are not implemented. Independent
pair paths and a zero-open signal summary do not establish pair qualification.

The unified router searches a multi-resolution lattice. A base lattice covers
the board, and a fine patch is a rectangle (snapped to the base lattice, with
a 1.5 mm margin around the package's pads) refined to base pitch ÷ k, where k
is the coarsest factor that puts nodes on every ball or pin centre and on the
channel centre lines between them; coarse and fine nodes coincide on the patch
boundary. `--unified-set fine_regions=arrays` (the default) refines full ball arrays only;
`--unified-set fine_regions=dense` also refines dense non-array packages (QFN, fine-pitch
QFP) and is for measurement, not a default; `--unified-set fine_regions=off` routes one
uniform lattice whose pitch drops for the whole board when a ball array needs
it. With patches, `--unified-pitch-mm` sets the base pitch (default 0.25 mm)
and the per-package rule decides the refinement; a board without a full ball
array routes exactly as with `off`. The report records the mode as
`work_limits.fine_regions` and the plan as the `fine_regions` block (base and
finest pitch, node counts, `uniform_nodes_at_finest`, one row per patch with
its references, reason and factor, and `skipped` packages with the reason,
including the factor `dense` would give them). When the lattice has patches,
the `unified_setup` progress event also carries `patches`, `nodes` and
`uniform_nodes_at_finest`. `replay-unified --set fine_regions=dense` replays a
saved state with another mode; states saved before the option existed load
with the default.

```console
copper issues build/BOARD/runs/STAMP
copper view build/BOARD/runs/STAMP --issue R1 -o build/views/R1.png
copper state show build/trials/candidate.state.json
```

Pin status is `connected`, `no_connect`, `part_do_not_connect`, `unmarked`,
`optional`, `required_unconnected`, `power_input_unconnected`, `unmodeled` or
`open`. Queries describe declared connectivity and intent only; they do not
run ERC, placement or routing.

The examples already have a committed lock. Populate the URL dependency cache,
then reproduce without network access:

```console
copper check examples/full_vertical/board.copper --locked
copper check examples/full_vertical/board.copper --locked --offline
copper audit-footprints examples/full_vertical/board.copper --locked --offline
```

Compile a valid design to normalized JSON IR:

```console
copper compile examples/valid_board/board.copper -o build/board.json
```

Source `physical_macro` declarations and their module-owned bindings survive
compilation as realization descriptors; geometry remains in the selected JSON
assets. `copper check` reports their physical checks as pending. Prepare managed
macro assets with `copper lock board.copper`; use the normal locked/offline
physical workflow afterwards. Source-bound macros are applied automatically
by placement, routing, PCB export and editor rebuilds. `--hard-macro SCENE.json`
remains available for legacy bindings; conflicting identities/ownership fail.
See [the source syntax](language-reference.md#physical-macro-bindings).
`copper lock board.copper --locked` prepares/verifies selected assets against an
existing lock without rewriting it; add `--offline` to require cached inputs.

Generate a self-contained KiCad 8 schematic:

```console
copper export-kicad examples/valid_board/board.copper -o build/valid_board.kicad_sch
```

Generate a KiCad 8 PCB draft with resolved footprint geometry:

```console
copper export-kicad-pcb examples/resolved_footprint_board/board.copper -o build/resolved/board.kicad_pcb
```

All PCB export commands automatically write a same-stem `.kicad_pro`, a
project-local `fp-lib-table`, and a `CopperScript.pretty/` footprint library
beside the PCB. No manual KiCad library registration is needed: keep that
generated directory together when sharing or moving it. These are generated
outputs, not user-maintained source libraries. Backend export uses resolved
assets and does not modify your global KiCad configuration. Input resolution
may fetch pinned URL dependencies before generation. See [generated KiCad
projects](kicad-project-export.md) for portability and safety details.

[Managed footprint dependencies](footprint-dependencies.md) resolve exact
GitHub/GitLab `.kicad_mod` asset URLs or KiCad `Library:Footprint` identifiers
bound through `footprint-library` in `copper.mod`. They share the pinned package
cache and `copper.lock`, so no manual footprint download or installation path
is needed. Try the [standalone example](../examples/managed_footprints/README.md).

Local `.kicad_mod` paths in imported parts/modules resolve from the declaring
source; board-local paths resolve from the board. Unbound KiCad identifiers can
still use explicit roots:

```console
copper export-kicad-pcb board.copper --footprint-root path/to/kicad-footprints
```

Placement remains a deterministic inspection grid and routing is not generated,
so the output is not yet fabrication-ready. Generated proxy pads remain
available for backend development through explicit opt-in:

```console
copper export-kicad-pcb examples/valid_board/board.copper --allow-proxy-footprints
```

Produce a deterministic legal placement candidate and a four-gate readiness
report:

```console
copper plan-layout examples/valid_board/board.copper --allow-proxy-footprints --candidates 3 -o build/planned.kicad_pcb --report build/layout-report.json
```

The planner estimates global routing congestion but does not generate copper.
Its report therefore marks Route as not run and Verify as blocked. See the
[physical layout workflow](layout-workflow.md) for the research,
consolidated stages, algorithms, and limitations.
Placement now estimates facing escape corridors from connected SMD pad demand,
reserving space for via banks from both packages and a transit lane. Fixed
poses and rigid/proximity units remain authoritative; unresolved corridors
appear as `ESCAPE_CHANNEL_DEFICIT` warnings in the layout report. Optional
`--escape-margin-mm 0.5` and `--escape-transit-lanes 1` control this soft
estimate on `plan-layout`, `route-global` and `route-board`, not DRC clearance.
See the [escape-aware placement plan](placement-internals.md).
The physical planner also uses soft supply-domain distribution objectives:
weight 0.25 (`--power-domain-weight` on `plan-layout` and `route-global`; `0`
disables domain attraction).
Multi-supply parts participate in each rail group without a hard boundary or
midpoint rule. Declared plane nets have reduced generic wirelength attraction.
Package preflight reserves plane contacts by default with fanout enabled;
`--no-early-plane-stitch` opts out for comparisons. Regional power pours are
explicit `copper_zone` constraints, not automatically inferred planes. See the
[power-domain and routing plan](placement-internals.md) and
[language reference](language-reference.md).
The [detailed-routing research](detailed-routing-research.md) explains
the geometry checks, fabrication-rule profile, and current full-board limits.

Produce deterministic multilayer global-routing guides after transactional
placement feedback:

```console
copper route-global examples/valid_board/board.copper --allow-proxy-footprints -o build/global-route.json
```

Global guides reserve corridors, layers, and proposed transitions for ordinary
signal nets; declared copper-zone nets are reported as deferred and consume no
global wire corridor. Guides are not tracks or fabrication data.

Attempt detailed routing and write a native DRC report plus an inspection-only
KiCad PCB draft:

```console
copper route-board examples/valid_board/board.copper --allow-proxy-footprints --report build/route-report.json -o build/routed-draft.kicad_pcb
```

Detailed signal tracks prefer long straight runs and 45-degree bends. Nets with
declared copper zones (typically GND) are deferred from ordinary maze routing;
`route-board` instead attempts short pad escapes and plane vias. Their copper
fill remains provisional until KiCad refills the zones and verifies physical
connectivity. A net named GND without a declared zone receives no implicit
plane.

Soft plane-aware global layer costs and alternating inner-layer directions
guide the global search; they do not override explicit layer restrictions or
DRC. Accepted ordinary copper is straightened unless
`--unified-set route_smoothing=false` is given.
For intentional diagonal placement, add a
`constraint allowed_orientations(U1) { values = "0,45,90"; }`; unconstrained
parts retain 0/90/180/270-degree candidates.

The command exits nonzero when routing or DRC is incomplete. Even a successful
native check does not qualify proxy footprints or replace KiCad and CAM review.
Use `--progress` for flushed phase/group/trial events during long runs;
`copper build` always passes it and saves the events in `routing.log`.
A board's [`build` block](language-reference.md#board-build-settings) supplies
defaults for the `route-board` options (fabrication preset, placement
candidates, routing effort, plane stitching, unified router fields). An option
on the command line overrides the source, and `route-board` prints the options
it took from the source. Full ground-feedback trials can each rebuild the routing.
Progress is not completion or signoff evidence; see [routing progress](routing-progress.md).
`--unified-set maximum_expansions=N` and `--unified-time-budget-s` bound ordinary routing
work; an exhausted budget is reported per net rather than silently accepting an
unfinished path.
The report's `critical_lane_review` section reviews the exported copper of every
critical net: track lengths, layers and vias, pair and `length_match` skew,
spacing to other copper inside and outside breakout regions, coupled length to
other pairs and bends. `route-board` and `copper replay-critical`
(for the critical copper of a saved checkpoint) print it as one `CRITICAL LANES:` line; see the
[language reference](language-reference.md#critical-routing-and-qualification).
`--fanout` seeds the unified router's pad escapes; `--no-fanout` routes without
them. These options do not waive physical DRC.

Placement feedback is one congestion-driven loop:
after the first full pass, if nets stay open or critical nets fail, it builds a
per-tile congestion map (the router's own contention plus a RUDY demand
estimate, each normalised to its 95th percentile) and moves parts on failed nets
or hot tiles down the demand gradient. Only the two candidates that the estimate
and `route_global` rate best rerun the pipeline tail (critical routing,
plane stitch, ordinary routing, land closure, DRC), and a move is kept only if it
lowers the whole-board score (hard DRC, opens, critical failures, unrouted nets,
overflow, length, vias). `--congestion-feedback-trials N` bounds the reruns
(default 4; 0 disables; a run with no failed nets never reruns). The report's
`placement_feedback` block lists every trial, the accepted moves and up to 16
hot tiles.
(`--placement-feedback-trials` is the older, unrelated budget of global
placement trials per feedback iteration.)

`route-board` refills a disposable copy of the written board and includes
open-net/island findings in the report; a zone outline or stitched via alone
is not proof of connectivity. By default it uses CopperScript's own
[filler](native-filling.md) and [DRC](native-drc.md), so a run needs no KiCad
to pass. Pass `--verify-plane-fill "C:/Program Files/KiCad/10.0/bin/kicad-cli.exe"`
to use KiCad's refill and DRC instead (the qualified adapter, and broader:
courtyards and silkscreen), or `--verify-plane-fill none` to skip the check;
a run that defers zone nets then cannot pass. See [routing](routing.md).
Use the [current backlog](../TODO.md) for unresolved solver work.

### Full-vertical routing from a fresh checkout (Windows / PowerShell)

This recomputes placement and routing from the declared board inputs. Use the
shared Make configuration for the selected source.
Package access, critical compatibility and fresh native verification are
separate gates; local escape witnesses alone do not prove board closure.
Exact component/internal-contact and coupled-winding evidence is required even
when copper DRC passes. See [routing invariants](filled-copper-feedback.md).

Install Git, a Rust toolchain ([rustup](https://rustup.rs/)), GNU Make
first. KiCad 10 is optional: `make route KICAD_CLI=PATH` selects its refill and
DRC in place of CopperScript's own. The latest KiCad closure run used KiCad 10.0.6. Only CopperScript needs
checking out:

```powershell
# Use consistent package line endings in these new checkouts.
git clone -c core.autocrlf=false -c core.eol=lf https://github.com/andenore/CopperScript.git
Set-Location CopperScript

cargo install --locked --path crates/copper
# Fetch the exact locked URL dependency (subsequent runs can use --offline).
copper check examples/full_vertical/board.copper --locked
```

`copper.mod` pins CopperLib's GitHub commit; `copper.lock` verifies its exact
part, footprint and physical-asset inventory in `.copper-cache/pkg/`. No manual
library checkout, footprint download or lock refresh is required. Canonical
package line endings are declared in `.gitattributes`. This reproduces routing
inputs/options, not byte-identical historical output. After fetching,
`--locked --offline` verifies every package byte without changing the lock.
If resolution fails, investigate changed bytes/revisions rather than relocking.
Initial cloning, `cargo install` and uncached URL dependencies need network
access.

After the setup above, run the complete workflow with:

```powershell
make EXAMPLE=full-vertical route
```

The shared Make workflow recomputes placement and routing from source with the six-layer
settings below, including the pinned placement scene, critical routing, fanout,
ordinary routing, ground feedback, native DRC and independent KiCad plane
verification and saves native filled copper. Each run writes a fresh `build/full-vertical/runs/<UTC-run-id>/` with
`board.kicad_pcb`, `board.kicad_pro`, `route-report.json`, `routing.log` and
`run.json` (commands, timestamps, elapsed time, exit code and SHA-256 bindings). `build/` is ignored
by Git. Errors/interruption may leave only logs/partial artifacts; file existence
does not imply routing success. No Gerbers are generated.

The runner (`copper build`, through `make route`) uses `copper` on PATH (override with
`COPPER=PATH`) and downloads the locked dependencies if uncached; it never updates `copper.lock`. Set `RESOLVE_ARGS="--locked --offline"`
to prohibit fetching. It verifies with CopperScript's own refill and DRC unless `KICAD_CLI` names a
`kicad-cli`. Managed Git footprints are resolved from the lock; the
optional `KICAD_FOOTPRINTS` setting names KiCad's footprint folder.
Override paths when needed, preview without routing using `BUILD_ARGS=--dry-run`, or
select a new/empty directory inside `build/`:

```powershell
make EXAMPLE=full-vertical route BUILD_ARGS=--dry-run
make EXAMPLE=full-vertical route `
  KICAD_CLI="C:/Program Files/KiCad/10.0/bin/kicad-cli.exe" `
  KICAD_FOOTPRINTS="C:/Program Files/KiCad/10.0/share/kicad/footprints" `
  RUN_DIR="build/my-routing-run"
```

`copper build SOURCE -- OPTIONS` does the same inside the binary, without Make,
bash or `jq`, and verifies with CopperScript's own refill and DRC unless you pass
`--verify kicad`; see [Make builds](make-builds.md#copper-build-the-same-build-without-make).

The runner preserves the router's exit code: **1** means unmet routing/DRC
gates, **2** means setup/execution error, **3** means an unsupported path (the
compiler's not-implemented exit) and **130** means interruption.
GNU Make itself returns nonzero (usually 2) when its recipe fails.
An existing nonempty output directory is rejected so old results cannot be
mistaken for a new run. Exit 0 still does not constitute manufacturing signoff.
Allow tens of minutes for a full-vertical run; the shared workflow is not a claim
that every example has passed complete routing.

Runs are not function-profiled. See
[profiling and optimization assessment](routing-performance.md) for details,
current evidence and the prioritized optimization work list.
The detailed [optimization todos](routing-optimization-todo.md) track implementation.
Filled-copper repair supports bounded blocker-cone expansion (two expansions).
Inspect a run without changing it with `copper issues "build/full-vertical/runs/<run-id>"`
or `copper summarize "build/full-vertical/runs/<run-id>/route-report.json"`.
The [performance guide](routing-performance.md) explains guarded before/after comparisons.

Use the [build guide](make-builds.md) for effective command configuration.
Reports bind their input/output evidence; a successful historical run does not
approve changed inputs. `routing_complete=true` does not imply
`fabrication_ready=true`. Ground deferred by explicit-copper analysis needs
actual native-fill verification.
Vias avoid all pads by default, including same-net pads and annulus-edge contact.
The shared routing workflow does not enable blanket via-in-pad. Explicit
`--ground-via-in-pad` permits filled-and-capped GND vias for this six-layer
profile; that process must be explicitly qualified with the fabricator before
ordering a board.

For independent copper-layer plots and via/pad/bend metrics, see
[the layer-review workflow](routing-layer-review.md).

After a run passes, generate native Gerbers/drills from its saved filled board
using the [manufacturing-file workflow](manufacturing-files.md):

```powershell
copper export-manufacturing `
  "build/full-vertical/runs/<run-id>/board.kicad_pcb" `
  --kicad-cli "C:/Program Files/KiCad/10.0/bin/kicad-cli.exe" `
  --skip-independent-cam `
  -o "build/full-vertical/runs/<run-id>/manufacturing"
```

This refuses native opens/violations. It produces `gerbers-drill.zip` and
`manufacturing-package.zip`, not an independently qualified release. The
explicit CAM skip follows the requested prototype workflow. This fixture has
no reviewed assembly BOM/CPL; supplier availability and component/support-circuit
qualification still require review before ordering.

To repeat the final independent refill/DRC on a saved copy without modifying
the routed draft:

```powershell
Copy-Item "build/full-vertical/board.kicad_pcb" "build/full-vertical/verified.kicad_pcb"
Copy-Item "build/full-vertical/board.kicad_pro" "build/full-vertical/verified.kicad_pro"
& $kicadCli pcb drc --format json --severity-all --refill-zones --save-board `
  --output "build/full-vertical/kicad-drc.json" "build/full-vertical/verified.kicad_pcb"

$drc = Get-Content "build/full-vertical/kicad-drc.json" -Raw | ConvertFrom-Json
Write-Host "Unconnected items: $($drc.unconnected_items.Count)"
$drc.violations | Group-Object type | Select-Object Name, Count
```

Keep all reported findings visible; native results apply only to their bound inputs.

Validate and inspect a KiCad footprint before resolving it into a physical
design:

```console
copper check-footprint path/to/package.kicad_mod --strict
```

For a development build of the `copper` command:

```console
cargo build --release -p copperscript
target/release/copper check examples/valid_board/board.copper
cargo test --workspace
```

For a search that exhausts the unified router's per-path work bound, use
`--unified-set maximum_expansions=N` to choose a larger bounded search. The default is
400000 expanded states per path. `--unified-time-budget-s` remains a separate
wall-time limit. Both are computational settings; source and fabrication rules
are unchanged. The effective state limit appears in `work_limits` and replay
inputs. A failed bounded search is not proof that the connection is impossible.


### Bounding pair search before unified routing

`route-board --unified-set critical_pair_state_limit=16000` caps expanded
search states per differential pair in each direct critical-routing attempt,
including the retry after releasing ordinary escape reservations. It preserves
the existing exact copper, connectivity and pair-profile checks. Exhaustion is
reported as an incomplete pair; it never grants ordinary routing permission
to substitute independent traces for a differential pair.

The default is unchanged when the option is omitted. The separate
`--unified-time-budget-s` controls ordinary negotiated routing. Neither option
is a wall-time limit for placement, optional placement-feedback trials or
native verification. For a bounded source-placement run, use
`--congestion-feedback-trials 0` and retain the final report even on failure.
