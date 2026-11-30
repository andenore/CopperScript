# CopperScript examples

Each standalone example owns a directory so its source, local assets and
generated reference inputs stay together. The reusable component
packages under `packages/` are separate from these board and language examples.

| Example | Entry point |
| --- | --- |
| Antenna synthesis probe (first-order monopole template) | `antenna_synthesis/board.copper` |
| Coupling probe (antenna to a routed clock, `copper coupling`) | `coupling/board.copper` |
| Copper hard-macro definition | `macro_definition/board.copper` |
| Device model showcase | `device_model_showcase/board.copper` |
| Full vertical integration board | `full_vertical/board.copper` |
| FX10-like USB bridge, 121-ball 0.8 mm BGA (routing benchmark) | `fx10_bridge/board.copper` |
| Hierarchical board | `hierarchical_board/board.copper` |
| Invalid diagnostics fixture | `invalid_board/board.copper` |
| Mechanical anchors | `mechanical_anchors/board.copper` |
| Mechanical curves | `mechanical_curves/board.copper` |
| Mechanical editor demo | `mechanical_editor_demo/board.copper` |
| Mechanical outline | `mechanical_outline/board.copper` |
| Mechanical reference assets | `mechanical_reference/board.copper` |
| nRF52832 coin-cell board | `nrf52_coin_cell/board.copper` |
| Four-way RF switch to 10 GHz: arched coplanar lines with via fences | [`rf_switch_sp4t/board.copper`](rf_switch_sp4t/README.md) |
| nRF antenna hard-macro probe | `nrf_antenna_macro/board.copper` |
| Placement benchmark boards (synthetic; channel replication, density spreading, rows) | [six boards](placement_benchmarks/README.md) |
| TPS62130A regulator hard-macro probe | `tps62130a_macro/board.copper` |
| Resolved local footprint | `resolved_footprint_board/board.copper` |
| Valid compiler fixture | `valid_board/board.copper` |
| Analog front end (simulation removed) | [Source and recorded evidence](simulation/analog_frontend/README.md) |
| Soil impedance analyzer: battery board with the analog front end as a module, benches for the module | [Specification](simulation/impedance_analyzer/SPEC.md), [board, benches and results](simulation/impedance_analyzer/README.md) |
| Low-noise preamp: noise, Monte Carlo gain and worst-case offset benches | `simulation/preamp/board.copper` |
| Precision rectifier: a transient bench with a diode, op-amp clipping and slew, THD | `simulation/precision_rectifier/board.copper` |
| SPICE amplifier: an op-amp from a self-written SPICE model file (`sim spice`), op, AC, tran and noise benches | `simulation/spice_amplifier/board.copper` |
| Vendor models: TI's OPA810 PSpice model by URL and SHA-256 beside the built-in macro model (needs `copper models fetch`) | `simulation/vendor_models/board.copper` |

The CM4 carrier, managed-footprint, and simulation examples already use
multi-file directories and retain their existing folder names.

For a complete LED-ring board project, use
[CopperLedRing](https://github.com/andenore/CopperLedRing). It owns the current
board source, exact component selections, dependency pins and routing evidence.
Follow that project's build instructions and qualification status; its recorded
routing pass does not imply fabrication readiness.

Physical macro examples declare their bindings in `.copper` with ordinary asset
imports. Versions and hashes use the existing dependency workflow; the compiler
places and materializes those declarations without separately loading macro
scenes.

## Deprecated fixtures

`round_led_ring/board.copper` is deprecated in favor of CopperLedRing. It
remains for compiler regression tests and existing
commands, not as a second maintained LED-ring design or a routing benchmark.
See the [legacy fixture notes](../docs/round-led-ring.md).
