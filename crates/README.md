# Rust workspace

The CopperScript implementation: the `copper` binary and the crates behind it.
Install the binary with `cargo install --locked --path crates/copper`.

| Crate | Contents |
|---|---|
| `copper-json` | JSON values and a serializer that reproduces Python's `json.dumps` byte for byte; Python text-mode newlines |
| `copper-units` | `Decimal` with Python's default context, integer nanometres (`Nm`), `Fraction`, quantities and the `100 nF` formatter |
| `copper-state` | The frozen `copperscript.state/v1` format: read, verify, write |
| `copper-physical` | Exact board geometry (outlines, cutouts, holes, slots, line/arc paths), footprints and the `.kicad_mod` importer |
| `copper-lang` | Lexer, parser, package resolution, lowering (electrical, mechanical, silkscreen), ERC, the compiled JSON and the KiCad schematic backend |
| `copper-web` | [Bounded compiler/ERC/query adapter](copper-web/README.md) for standalone source and locked browser project snapshots; builds to native Rust for tests and WebAssembly |
| `copper-web-route` | Separately loaded WASM adapter for small, source-owned synthetic boards; invokes the standard bounded routing pipeline and exports actual scene geometry and internal DRC |
| `copper-antenna` | Full-wave trace-antenna synthesis for `constraint antenna`: the board EM model on the pinned pure-Rust FDTD solver `ems`, L-section matching, resonance tuning, Nelder-Mead polish, fine verification with radiation efficiency, a pixel genetic algorithm and the `copperscript-antenna-synthesis/v0.1` report (`copper synthesize-antenna`) |
| `copper-emi` | Pure-numerics EMI screening estimators (SI units; its circuits are solved by `copper-sim`, its only copper dependency): trapezoid spectra, radiation estimators, limit lines, partial-element inductance, LISN and CISPR 16 peak/quasi-peak/average receiver emulation; every result is screening evidence, not EMC qualification |
| `copper-sim` | Pure-numerics circuit simulator core (no copper dependencies, SI units): named nodes and a flat list of named elements (R, C, L, coupling, independent sources with DC value and AC phasor, VCVS, VCCS, CCCS, CCVS), built-in `opamp`, `source` and `load` macro models, modified nodal analysis on a sparse LU (real and complex; Markowitz order with threshold pivoting, refactored in the same order while the pattern holds, the dense LU deciding singular and nearly singular systems) that names the likely cause of a singular system (no DC path to ground, voltage-source loops), linear operating point, AC sweeps probed by node and element name, adjoint noise analysis (resistor thermal and amplifier voltage and current noise, per contributor), a seeded Monte Carlo generator, and measurement helpers; Newton operating points, transient and dc sweeps with diodes and switches; law elements (behavioural expressions with exact forward-mode derivatives, and the branches of the Gummel–Poon BJT, JFET and level-1 MOSFET, with junction limiting, shot, flicker and channel noise) and pseudo-transient continuation; phases P0 to P3 of the [integrated simulation plan](../docs/integrated-simulation-plan.md) |
| `copper-spice` | Reader for vendor SPICE netlists (SPICE3, PSpice and LTspice dialects; depends on `copper-sim` only): logical lines, tokens and engineering numbers, SPICE expressions, `.SUBCKT`/`.MODEL`/`.PARAM`/`.FUNC`/`.INCLUDE`/`.LIB` scopes, and the flattening of a subcircuit into `copper-sim` elements (R, C, L, K, sources with waveforms, linear, `POLY`, `VALUE`, `TABLE`, `LAPLACE` and `B` sources, switches, diodes, Gummel–Poon BJTs, JFETs, level-1 MOSFETs); every unsupported construct is an error naming file, line, element and construct; phase P3 of the [integrated simulation plan](../docs/integrated-simulation-plan.md) |
| `copper-simulate` | Runs simulation benches (`copper sim`): lowers a compiled board, or one of its modules on its own, plus a bench to the `copper-sim` circuit (passives, part `sim` models, `sim spice` subcircuits through `copper-spice` (local files, or vendor files from the `.copper-cache/spice/` cache that `copper models fetch` fills), `replace`/`ignore`, bench `model` instances, board and bench supplies as DC sources, device unit terminals mapped to package pins), steps params, evaluates typed bench expressions (probes, `mag`/`phase`/`db`/`min`/`max`/`mean`/`at`), runs `analysis noise` with its contributor summary and `montecarlo`/`worstcase` over component, param and model tolerances (limits on the worst run), checks measures against limits (a bench's steps, Monte Carlo runs and worst-case corners on threads, `--jobs`, with results independent of the thread count), explains solver errors by net and component, and writes the `copperscript-sim/v1` JSON ([schema](../docs/sim-results-schema.md)), a CSV of plotted vectors and an interactive HTML page per bench with SVG plots |
| `copper-extract` | Quasi-static (magneto-quasi-static partial-element, PEEC) extraction of the real filled copper of a board window: per-layer rectangular filament meshes of the native zone fills, tracks, pads and vias, Hoer-Love partial inductances, a loop (mesh) solve of `R + jwL` with multi-port impedance matrices and current sharing between vias, and the hot-loop interconnect impedance of a buck cell (`copper emi-check --extract`); no external dependencies, screening evidence only |
| `copper-fullwave` | Region-of-interest full-wave (FDTD) model of a placed or routed board on `ems`: window, stack-up, pads, tracks, zones and vias as PEC sheets and wires, lumped ports (strap ports for pads that do not face each other), bridges, graded mesher with local refinement and a cell, step and wall-clock budget, multi-port Z/S/Touchstone extraction and the hot-loop inductance of a buck cell from two meshes with a mesh error estimate (`copper emi-check --fullwave`); screening evidence only |
| `copper-pcb` | Physical board IR, physicalization (proxy and resolved footprints), placement templates, hard-macro scenes and the KiCad PCB/project backend |
| `copper-drc` | Physical DRC findings and coverage, exact copper connectivity, breakout spacing, placement legality and hard-macro materialization; signal-integrity screening (`si-check`); EMI layout screening (`emi-check`) |
| `copper-lsp` | The language server (`copper lsp`): Content-Length framing, JSON-RPC dispatch with Python's error codes and messages, the debounced diagnostics worker, recovering parse, symbols, hover, definition, completion, compiler-backed diagnostics and quick fixes |
| `copper-report` | Run diagnostics and reports: diagnostic explanations, a run's issues grouped by cause, board window views (scene reader, legend and SVG) and engineering summaries |
| `copper-assembly` | Assembly locks and checks, BOM/CPL and hand-assembly/ordering CSVs, and native KiCad manufacturing files (`zipfile`-exact archives with a zlib-exact DEFLATE) |
| `copper-cam` | KiCad-free manufacturing: native zone fill with the `.kicad_pro`/`.kicad_dru` clearance rules on `i_overlay` polygons (`copper fill`), Gerber X2 layers, Excellon drills, IPC-D-356A and positions from a filled `.kicad_pcb` (`copper plot`), the newstroke font, SVG illustrations of plotted Gerbers (`copper render`), a native DRC of the filled board with a read-back of the plotted copper and drills (`copper drc`), and a CAM comparison of two file sets that rasterises Gerbers and matches drills, netlist connectivity and positions (`copper compare-cam`) |
| `copper-place` | The placement planner behind `plan-layout`: seeds, legalization, rigid clusters, refinement, escape spacing, candidate selection, requirement verification and the engineering summary |
| `copper-route` | Routing: exact clearance index, search lattices, the negotiated-congestion global router, layer assignment, the placement/routing feedback controller behind `route-global`, escape planning, the decoupler router (`route_decouplers`, cross-layer bypass witnesses, the planner's registered decoupling-access pass); the unified detailed router, fine-region planning, power islands, the typed `--unified-save-inputs` state codec; the `route-board` command line and the full routing pipeline (escape and bypass reservations, fanout, plane stitch, congestion-driven placement feedback, kicad-cli plane verification), the `bench` ladder runner, `benchmark-routing` acceptance cases and report helpers |
| `copper-editor` | The physical editor: the routed editor overlay (`editor-overlay`), and `edit-mechanical`'s board and definition (macro, board_profile) sessions, derived scene, pad-island ratsnest (exact Boruvka MST), artwork and physical feature inventory, reviewed source transactions (token patches, `difflib`-exact diffs, locked atomic saves) and the loopback HTTP editor |
| `copper-editor-wasi` | The editor session as a WASI module with one entry point, and the page side of the browser-hosted editor (`web/`): a minimal WASI host over an in-memory file system, on-demand file loading, the worker and the folder host |
| `copper` | The `copper` binary: command dispatch and option parsing for every command (`copper --help` lists them) |

## Build and test

```sh
cargo build --release -p copperscript     # target/release/copper
cargo fmt --all --check
cargo clippy --workspace --all-targets --release -- -D warnings
# Fill the package caches once, so the tests run offline:
for board in examples/*/board.copper; do
  target/release/copper check "$board" --locked
  target/release/copper audit-footprints "$board" --locked
done
cargo test --workspace --profile fast
```

`--profile fast` is the release profile without link-time optimisation and
with 16 codegen units: the same optimised code generation, built several times
faster (about 6 minutes instead of 25 for the 125 test binaries on four
cores). `cargo test --workspace --release` still works and matches the
shipped binary exactly; debug `cargo test` (as CI runs it) keeps overflow
checks. Debug builds keep line tables only, and third-party crates are
optimised, so debug tests stay small on disk and quick where they reach
num-bigint, i_overlay or the FDTD solver. A plain `cargo build` or `cargo test`
skips the two WebAssembly adapters; `--workspace` or `-p` includes them.

## Experimental package retention

The experimental `--unified-set retain_escape_copper=true` selects the
`mandatory_inner_ball_grid` policy. It applies when the via-lattice planner has
source-recognized connected inner-ball obligations, including
pending sites and verified existing source launches. Non-applicable boards keep
the legacy mutable fanout lifecycle. Missing lattice census and unsupported
dense surface-land fields are reported explicitly; they do not acquire a fixed
prefix from the option alone. A partially censused recognized field retains its
known contacts while its uncensused contacts remain pending.

`route-board` reports the requested and effective policy, applicability and
reason, allocated/existing inner sites, and pending pads and reasons. Admitted
copper occurrence preservation does not cover a mandatory site that was never
allocated. The local-coverage result also requires prefix admission and no
pending or identified unsupported fields. Package-boundary channels and
unresolved-field protection remain unimplemented. This policy does not qualify
electrical timing or allow ordinary alternatives to be deleted without proof.

Pending or identified unsupported inner fields prevent final qualification of
the requested policy, even when native connectivity closes through other pins.
An absent mandatory-inner scope keeps the legacy completion result.

## Golden fixtures

Some tests compare the crates against fixtures recorded from the former Python
implementation (last Python commit `b16122a`): decimal arithmetic, quantity
formatting, float `repr`, JSON escaping, real state files, parse outcomes (tree
digest or exact diagnostic) for in-repo sources and seeded mutations of each,
search lattices, escape plans, critical bundles and pair tuning. They live in
`crates/*/tests/fixtures/` and `tests/rust-port/critical/`, with the sources
they parse under `tests/rust-port/` and `examples/`.

These fixtures are frozen: their generators were removed with the Python code.
A deliberate behaviour change updates the affected expectation by hand, with
the reason in the commit message. `src/agent_guide_topics.json` in the binary
is the guide text; edit it in place.

## Rules

- Output must not depend on hash order: `HashMap` and `HashSet` are
  disallowed by clippy. Use `IndexMap` or `BTreeMap`.
- Text output goes through `copper_json::text` and uses LF on every platform.
- Lengths are `Nm` (`i64`); exact values use `Decimal` or `Fraction`, never
  `f64`, unless the former Python behaviour used a float (outputs keep
  Python-compatible numerics such as `pyfloat` and `json.dumps` formatting).
