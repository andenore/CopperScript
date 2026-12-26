# CopperScript v0.1 language reference

## Decoupling role and pin association

```copper
component C_BYPASS: CAPACITOR {
    value = 100nF;
    footprint = "Capacitor_SMD:C_0402_1005Metric";
    role = decoupling;
    decouples = U.VDD;
}
```

`decouples` takes the pin like a net endpoint, `U.VDD`; the quoted form
`"U.VDD"` is equivalent and compiles to the same IR.

This is semantic component intent, not a numeric placement constraint. The
association must name a real connected pin on the capacitor's feed net, with
its other terminal on a declared zero-volt return. Reusable circuits can declare
it once in CopperLib; module expansion qualifies the protected component path.
Do not mark RF matching, crystal load or bulk reservoir capacitors indiscriminately.

Placement prefers same-side proximity using the actual feed land, respecting
fixed poses, allowed orientations, mechanical constraints and hard macros.
Ordinary routing reserves a direct surface path before package via escapes and
plane access. Ground return vias and remote power-feed transitions remain legal.
Explicit critical/RF profiles keep their specialized routing policies; no
universal distance, capacitance, return-loop or power qualification is inferred.
Placement checks actual direct pin access as well as pad distance. Routing tries
short direct candidates, then a bounded octilinear surface search with exact
terminal attachment and clearance/width checks. Computational search bounds are
not electrical length limits. Existing verified surface chains are reused;
neither ground-return vias nor remote power-distribution vias are banned.

Blocked surface paths are exposed in `fanout.decoupling_pending`, rather than
silently reported as direct bypasses. Placement never moves existing routed copper.

See [routing-quality progress and remaining work](routing-quality-todo.md).

## Board silkscreen

Board-level `silkscreen` blocks support text, the Cu logo and line, rectangle,
circle, arc and polygon artwork on either board side. The CopperScript logo,
name and compiler version are included by default. Opt out explicitly:

```copper
silkscreen {
    branding { enabled = false; }
    text REVISION { text = "Rev A"; position = (10mm, 10mm); }
}
```

See [board silkscreen](silkscreen.md) for positioning, defaults and validation.
Each item can opt into `material = copper`; `side` selects the outer copper
layer and `exposed = true` adds a matching mask opening. Copper artwork reserves
placement/routing space without acquiring an electrical net. Copper text,
filled artwork feature widths and exposed-mask qualification currently keep
physical signoff incomplete; see the same reference for the exact limits.

## Board build settings

A board may hold one `build` block. It sets defaults for options of the
physical commands, so a project keeps them in its source instead of in a
Makefile. The block is board-only: a module, part, device or macro file with a
`build` block is an error, and so is a second block.

```copper
board Example {
    build {
        fab_profile = "jlcpcb-six-layer";
        placement { candidates = 2; candidate = "candidate-01"; grid = 0.25mm; }
        routing { effort = balanced; fanout_maze = true; time_budget = 600s; }
        planes { contact_radius = 3mm; stitch_step = 0.1mm; early_stitch = false; }
        router { fine_regions = dense; maximum_expansions = 2000000; }
    }
}
```

Each setting stands for one command line option. Precedence is: command line,
then the board's `build` block, then the compiler default. A command reads the
block from the board file it is given, keeps the settings whose option it
accepts, and evaluates them before its own arguments. A conflict is not an
error: the command line overrides the source. A setting given explicitly, in
the source or on the command line, also outranks what an effort preset implies.

| Command | Settings it reads |
|---|---|
| `route-board`, and so `copper build` | all |
| `plan-layout` | `fab_profile`, and `placement` except `candidate` and `feedback_trials` |
| `si-check`, `synthesize-antenna`, `edit-mechanical` | `fab_profile` |

`route-board` prints one line naming the options it took from the source.
`copper build` shows them in its plan and records them in `run.json` as
`source_build_options`. `copper check` validates the block. The compiled JSON
holds the settings under `build`, with lengths in nanometres (`grid_nm`) and
durations in seconds (`time_budget_s`).

Value types: an integer is a whole number, not negative unless a minimum is
given. A boolean is `true` or `false`. A length needs a unit (`mm`, `um`, `m`)
and must be a whole number of nanometres. A duration needs a unit and must be
a positive whole number of seconds (`600s`). A name may be written bare or as
a string.

Top level:

| Key | Type | Default | Option |
|---|---|---|---|
| `fab_profile` | `generic` or a [fabricator file](fab-profiles.md) process, `<fab>-<process>`: `jlcpcb-four-layer`, `jlcpcb-six-layer`, `jlcpcb-eight-layer` | `generic` | `--fab-profile` |

`placement`:

| Key | Type | Default | Option |
|---|---|---|---|
| `candidates` | integer, at least 1 | 1 (`plan-layout`: 3) | `--candidates` |
| `candidate` | string | the planner's choice | `--placement-candidate` |
| `grid` | length, positive | 1 mm | `--placement-grid-mm` |
| `decoupling_trials` | integer | 64 | `--decoupling-placement-trials` |
| `refinement_passes` | integer | 2 | `--placement-refinement-passes` |
| `escape_spacing_passes` | integer | 2 | `--escape-spacing-passes` |
| `feedback_trials` | integer | 24 | `--placement-feedback-trials` |

`routing`:

| Key | Type | Default | Option |
|---|---|---|---|
| `effort` | `quick`, `balanced` or `thorough` | none | `--routing-profile` |
| `feedback_iterations` | integer, at least 1 | 1 | `--feedback-iterations` |
| `router_iterations` | integer, at least 1 | 5 | `--router-iterations` |
| `fanout` | boolean | `true` | `--fanout` / `--no-fanout` |
| `fanout_maze` | boolean | `false` | `--fanout-maze` when `true` |
| `array_flow` | boolean | `false` | `--array-flow` / `--no-array-flow` |
| `via_lattice` | boolean | `false` | `--via-lattice` / `--no-via-lattice` |
| `congestion_feedback_trials` | integer | 4 | `--congestion-feedback-trials` |
| `filled_copper_trials` | integer | 8 | `--filled-copper-trials` |
| `pair_states` | integer | 6000 | `--package-initial-pair-states` |
| `pitch` | length; 0 selects the default | 0.25 mm | `--unified-pitch-mm` |
| `time_budget` | duration | no limit | `--unified-time-budget-s` |

`effort` sets `filled_copper_trials` and `decoupling_trials` unless they are
given: quick 2 and 4, balanced 8 and 16, thorough 16 and 64.

`planes`:

| Key | Type | Default | Option |
|---|---|---|---|
| `early_stitch` | boolean | `true` | `--early-plane-stitch` / `--no-early-plane-stitch` |
| `surface_zones` | boolean | `true` | `--stitch-surface-zones` / `--no-stitch-surface-zones` |
| `stitch_step` | length, positive | 0.5 mm | `--plane-stitch-step-mm` |
| `stitch_radius` | length, positive | 3 mm | `--plane-stitch-radius-mm` |
| `stitch_detour` | length | 0 mm | `--plane-stitch-detour-mm` |
| `contact_radius` | length; 0 disables it | 5 mm | `--plane-contact-radius-mm` |
| `maze_step` | length, positive | 0.1 mm | `--plane-maze-step-mm` |
| `maze_budget` | integer, at least 1 | 12000 | `--plane-maze-budget` |

`router` is the expert group. Each `key = value;` stands for
`--unified-set key=value`. The key must be a field of the unified router;
`copper route-board --list-unified-options` lists them with their types and
defaults. The value is a number without a unit, `true`, `false`, a name or a
string. `copper check`, `copper build` and `copper route-board` reject an
unknown key at its source location.

Diagnostics: `PAR018` (block outside a board), `PAR019` (second block),
`PAR020` (unknown group), `PAR021` (unknown setting), `PAR004` (duplicate
setting), `BLD001` (wrong type, unit or name), `BLD002` (value out of range)
and `BLD003` (unknown router setting). Each points at the group or key.

Settings that describe the board itself do not belong here: the stackup and
design rules are `mechanical` declarations, and net widths, layers and lengths
are constraints. See [board configuration](board-configuration.md).

## Mechanical geometry status

A board may declare a separate `mechanical` section containing a circular,
rectangular or polygonal outline, polygonal cutouts, NPTH holes and physical
rule overrides. See [the mechanical language specification](mechanical-language.md)
for the complete grammar, validation rules and API separation.

```copper
mechanical {
    outline circle { diameter = 50mm; center = (25mm, 25mm); }
}
```

Electrical connectivity remains geometry-free. Generic `export-kicad-pcb`,
`plan-layout`, `route-global` and `route-board` consume the source outline.
Source geometry takes precedence over rectangle fallback dimensions.

The `mechanical` block may also declare the board stack-up, top to bottom:

```copper
stackup {
    copper F.Cu { thickness = 0.035mm; }
    dielectric P1 { thickness = 0.1mm; er = 4.1; loss_tangent = 0.02; material = "3313"; type = prepreg; }
    copper In1.Cu { thickness = 0.0175mm; }
    ...
    copper B.Cu { thickness = 0.035mm; }
}
```

A fabricator's stack-up can be taken by name instead of written out:

```copper
stackup "jlcpcb/JLC06161H-3313";
```

The names come from the [fabricator files](fab-profiles.md).

Either form lowers to `Stackup.physical_layers` and selects the copper layer count
automatically. An explicit `--layers` must match the declared copper layers.
Without a declared stack-up or explicit count, physical commands select the
smallest supported stack accommodating source layer requirements and the
fabrication profile; they do not invent dielectric properties. See
[board configuration](board-configuration.md). The stack-up feeds impedance screening
(see [signal-integrity screening](#signal-integrity-screening)) and the KiCad
board stack-up. See [the mechanical language specification](mechanical-language.md#board-stack-up)
for its validation rules.

## Permanent component-internal pad connections

Parts may declare `internal_pad_groups = "1; 2";`. Semicolons separate
independent groups; commas/spaces separate numbers within a group. A singleton
joins every physical land with that number. `"1, 3; 2, 4"` joins lands numbered
1/3 and, independently, 2/4. Numbers must exist and groups must not overlap.
Different-net assignments fail ERC and physical validation. An otherwise
unmentioned numbered terminal inherits its group's net during physical lowering.

This is a verified installed-component connection, not a net tie, switched
connection, resistor or copper-clearance waiver. Do not declare groups where
every external land is required for power/current sharing or thermal reasons.
Source references remain optional. With `assembled = false`, component-internal
connections are disabled. Repeated footprint numbers alone never imply a group.

The router may reach any land of a declared group and does not add a redundant
PCB bridge. All solder lands remain in the footprint. Assembly-aware and bare
copper connectivity are separate (`include_internal_connections=False` requests
the latter). Exports containing groups require KiCad 10 and preserve explicit
jumper-pad/pin groups in generated PCB, footprint and schematic files. Via-in-pad
permission is independent and remains explicitly scoped.

CopperScript source is UTF-8. Comments begin with `//` or `#` and continue to
the end of the line. Identifiers are case-sensitive.

## Boards, libraries, and packages

Each file contains one board. Libraries provide part definitions.

```copper
board SensorBoard {
    use library "tiny";
}
```

`tiny` is the bundled demonstration library. `standard` is currently an alias
for it while the library format is being designed.

Reusable packages are imported by stable URL-like path and assigned a local
alias. The alias qualifies exported parts and modules:

```copper
import sensors "github.com/copperscript/examples/sensors";
component U1: sensors.BME280;
```

The nearest `copper.mod` controls versions and local replacements:

```text
module github.com/example/product
require github.com/vendor/copper-parts v1.2.0
replace github.com/vendor/copper-parts => ../copper-parts
```

`require` selects a module version. `replace` is optional and redirects that
module to a local directory, relative to `copper.mod`. A remote replacement
names another GitHub/GitLab repository and its own tag or commit instead:

```text
require github.com/KiCad/kicad-footprints 7ebfa6b23cc292a56f751b7b5f4a0e12eeef69dd
replace github.com/KiCad/kicad-footprints => gitlab.com/kicad/libraries/kicad-footprints 10.0.6
```

The module keeps its identity: imports, footprint bindings and macro member
URLs still name `github.com/KiCad/kicad-footprints/...`, but the content comes
from the replacement repository at its revision. The lock keeps the required
version as the module key and records `replace:git:https://SOURCE.git@REVISION`
as its source, so retargeting the replacement is a lock change even when the
bytes are identical. `copper lock board.copper`
writes the canonical `copper.lock` inventory. The lock contains a module digest
and an individual SHA-256 and size for each consumable `.copper`, `.kicad_mod`,
3D-model, JSON, and CSV asset. Local replacements are locked exactly like
downloaded modules. Use `--locked` to reject missing or changed content in what
the design reads ([what is hashed](footprint-dependencies.md)) and
`--offline` to reject remote cache misses. Remote resolution supports
tagged or commit-pinned GitHub and GitLab repositories and caches them in `.copper-cache`; package code is
never executed.

A package is a directory. Every `.copper` file directly in it exports one
`device`, `part`, `module`, or `board_profile`; boards cannot be exported from packages.
Project-local imports such as `import carrier "./mechanics";` are relative to
the importing file and confined to its source module. Local source retains
content-hash provenance but is not an external locked dependency.

Reusable [mechanical profiles](mechanical-profiles.md) supply outlines, holes,
keepouts and explicit connector roles without changing electrical connectivity:

```copper
mechanical {
    use carrier.Carrier as host { debug = J_DEBUG; }
}
```

## Part definitions

Packages can define electrical parts independently of component instances:

```copper
part BME280 {
    category = "sensor.environmental";
    manufacturer = "Bosch";
    footprint = "LGA-8";

    pin VDD {
        number = "1";
        domains = "power";
        directions = "input";
        voltage_min = 1.71V;
        voltage_max = 3.6V;
    }
    pin GND {
        number = "2";
        domains = "ground";
        directions = "input";
    }
}
```

Supported part properties are open `category` and `traits` strings,
`manufacturer`, `assembled` (boolean, default `true`), one `footprint`, an
optional package-independent `device`, and the optional 3D fields `model` (a
file path string) and `height` (a positive typed length); see
[3D models](3d-models.md). Every pin requires a quoted `number`;
`voltage_min` and `voltage_max` are optional typed voltage quantities (the
operating range), and `absolute_min` and `absolute_max` are optional
absolute-maximum ratings (see [Voltage limits](#voltage-limits)).
`current_max` (a positive current) is the largest current the pin may carry
continuously, either direction: a regulator's rated output, a diode's or
transistor's rated current (see [Stress ratings](#stress-ratings)).
Standalone parts declare `domains` and `directions`, with optional
`drive_modes` and `traits`. Domains are `digital`, `analog`, `power`, `ground`,
`clock`, and `rf`. Directions are `input`, `output`, `bidirectional`, and
`passive`; drive modes are `push_pull`, `open_drain`, and `high_impedance`.
Pins may use `connection = required`, `do_not_connect`, `optional`, or `normal`
and may declare comma-separated `required_net_traits`.

Power-only output pins may explicitly declare
parallel_power_group = "CORE". Matching names permit a manufacturer-approved
external tie only within one component instance. Other output groups, separate
regulators and digital push-pull outputs still conflict. Declare this only from
the applicable manufacturer's external connection contract; it is not evidence
of internal package bonding. It does not join physical pads, omit either contact,
or alter routing/DRC. Use connection = required when each contact is mandatory.
The value is a quoted identifier; profileless, mixed-domain, input and
bidirectional pins cannot use it.

As an exception, `optional` or `do_not_connect` pins may omit their electrical
profile to preserve a known physical pad whose function has not yet been
verified. An unmodeled optional pin cannot be connected to any net: ERC reports
`UNMODELED_PIN`. This supports complete footprint-pad coverage without
asserting invented electrical facts.
Set `assembled = false` for bare-board targets such as Tag-Connect programming
pads; the KiCad schematic then excludes them from its BOM while retaining them
on the board. The selected footprint must separately carry KiCad's
`exclude_from_bom` and `exclude_from_pos_files` attributes for PCB export.

### Stress ratings

Ratings that only simulation results check (`copper check --sim-results`,
`copper power-check --sim-results`); ERC alone never assumes a current or a
power:

```copper
part RC0603_1R {
    category = "passive.resistor";
    rated_power = 100mW;       // two-terminal parts only
    pin 1 { number = "1"; domains = "power"; directions = "passive"; }
    pin 2 { number = "2"; domains = "power"; directions = "passive"; }
}

part TPS7A4901DGNR {
    category = "power.regulator.ldo";
    pin OUT { number = "1"; domains = "power"; directions = "output"; current_max = 150mA; }
    ...
}
```

| Declaration | Limits | Judged against |
| --- | --- | --- |
| part `rated_power = q;` (W, mW) | the power into a two-terminal part, `V(a, b) x I(a)` (a and b its first and second pin) | its steady value: the operating point, a transient run's mean, each point of a dc sweep |
| part `rated_voltage = q;` (V) | the voltage across a two-terminal part, either polarity | its peak |
| pin `current_max = q;` (A) | the current into that pin, either direction | its steady value, as power |

A rating needs a positive quantity of its dimension, and `rated_power` and
`rated_voltage` a part with exactly two pins (`CMP213`). They enter the
compiled design (`rated_power` and `rated_voltage` in the part's metadata,
`current_max` as the pin profile's `current`, `rating = "rated"`), so changing
one makes earlier simulation results stale. With `copper check BOARD
--sim-results FILE`, each component a bench simulated with its own model is
judged against its part's ratings:

| Finding | Diagnostic |
| --- | --- |
| a simulated power, voltage or current beyond the rating (more than `1e-9` of it) | error `SIM_STRESS_POWER_HIGH`, `SIM_STRESS_VOLTAGE_HIGH` or `SIM_STRESS_CURRENT_HIGH` on the component (or `COMPONENT.PIN`), naming the bench, the worst step, the value (with the peak beside a mean) and how many steps exceed it |
| simulated resistors, capacitors, diodes and transistors whose parts declare no rating, and rated components no bench simulated with their own model | one warning `SIM_STRESS_NOT_CHECKED`: how many ratings were checked and the three highest fractions of their ratings, how many components of each kind were not checked, and which rated ones were in no record |

A rating that a part does not declare stays unchecked; nothing is assumed
from the part's category or value. A stand-in (a replaced component) and an
ignored one are not judged: their quantities are the stand-in's.

### Voltage limits

Package pins and device pads carry two independent voltage ranges:

```copper
pad VDD {
    domains = "power"; directions = "input";
    voltage_min = 1.0V;   voltage_max = 1.3V;    // operating range
    absolute_min = -0.3V; absolute_max = 1.5V;   // absolute-maximum ratings
}
pad AUX {
    domains = "power"; directions = "input";
    voltage_max = 1.3V;
    absolute_max = "VTERM+0.1V, 1.36V";          // relative, capped at 1.36 V
}
```

An absolute limit is either a voltage (`V` or `mV`) or a quoted
pad-relative limit `"PAD"`, `"PAD+OFFSET"` or `"PAD-OFFSET"`, for example
`"VTERM+0.1V"` or `"VDDIO - 300mV"`. A relative limit may add one fixed
voltage after a comma; the tighter of the two applies, so
`absolute_max = "VTERM+0.1V, 1.36V"` means `min(VTERM + 0.1 V, 1.36 V)` and
`absolute_min = "VSS-0.3V, -0.5V"` means `max(VSS - 0.3 V, -0.5 V)`. `PAD`
names another package pin of the same part or, for a device-backed part, a
device pad of the same device; a device pad's reference must name a pad of its
own device. Unknown references are rejected at compile time (`CMP122`),
malformed values with `CMP120`. Fixed absolute limits (including the fixed part
of a capped relative limit) must enclose the fixed operating limits, and
`absolute_min` may not exceed `absolute_max` (`CMP121`).

ERC compares the voltage of every declared supply with the limits of each pin
on its net:

| Supply voltage | Diagnostic |
| --- | --- |
| outside the absolute range | error `SUPPLY_VOLTAGE_ABSOLUTE_LOW` / `SUPPLY_VOLTAGE_ABSOLUTE_HIGH` |
| outside the operating range, inside a declared absolute bound on that side | warning `SUPPLY_VOLTAGE_LOW` / `SUPPLY_VOLTAGE_HIGH` |
| outside the operating range, no absolute bound on that side | error `SUPPLY_VOLTAGE_LOW` / `SUPPLY_VOLTAGE_HIGH` |

Parts that declare only `voltage_min`/`voltage_max` therefore keep their
operating range as a hard limit. A relative limit is evaluated per component:
the reference pin (or every package pin actively bonded to the reference
device pad in the component's modes) must sit on a net with a declared supply,
and the limit is that supply's voltage plus the offset. When it cannot be
resolved, because the reference is not on a declared supply, is connected to
supplies with different voltages, or names no pin or active pad, ERC reports
the error `VOLTAGE_LIMIT_UNRESOLVED`, a fixed cap still applies on its own, and
the operating bound on that side stays a hard limit. Limits are only evaluated
for pins on nets with a declared supply by the supply checks above; the logic
levels of signal nets are checked as described in
[Logic levels](#logic-levels). When several active profiles of one package pin declare a range, the
package pin's own range wins, then the first bonded device pad's.
Power-domain `voltage_min`/`voltage_max` remain operating limits checked as
errors. The serialized IR carries the absolute range as
`profile.absolute_voltage` (`rating = "absolute"`); a relative bound is
`{"reference", "offset", "limit"}`.

With `copper check BOARD --sim-results FILE` the absolute ratings are also
checked against the pin voltages a `copper sim` run recorded in `FILE`
(`sim-results.json`, [the results schema](sim-results-schema.md#added-within-v1)):
per step of every `op`, `dc` and `tran` bench, the extremes of each pin's
voltage and, for a relative rating, of its difference to the reference pin at
the same instants, so `absolute_max = "VP+0.2V"` is judged against the rail as
it ramps; and at the bias point of every `ac`, `noise`, `loop` and `pz` bench,
the operating point of its circuit (a node with no DC path is held to ground
for it, as the small-signal analyses hold it, and pins on such a node are not
judged). A module bench's pins are those of every instance of the module. ERC
never runs a simulation, and it uses only results made from the board and
benches as they are now:

| Finding | Diagnostic |
| --- | --- |
| a simulated voltage beyond the absolute range (more than `1e-9` of the limit, at least 1 nV) | error `SIM_PIN_ABSOLUTE_HIGH` / `SIM_PIN_ABSOLUTE_LOW`, naming the bench, the worst step, the value, where on the axis it was reached and how many steps exceed it |
| results of another board, of another version of its sources (parts, packages and ratings included; not comments), of other bench sources or of other local SPICE model files (a `sim spice` `file` or a file it includes), or without a source identity | error `SIM_RESULTS_STALE`; the pins are not judged |
| simulated pins that declare no absolute rating (ground and passive-only pins excepted), or whose relative rating refers to a pin no bench solved | one warning `SIM_PIN_NOT_CHECKED` listing them |
| rated pins that no bench solved | one warning `SIM_PIN_NOT_SIMULATED` listing the components |

A fixed rating is judged against the bench's ground.

### EMI roles and switching metadata

Switching converters, clock drivers and their passives can carry optional EMI
facts as flat attributes; nothing is required, and a library without them
compiles to the same IR and produces no new diagnostics. Pins and device pads
take `emi_role` (`switch`, `hot_supply`, `hot_return`, `bootstrap`,
`gate_drive`, `feedback`, `sense` or `shield`), `rise_time`, `fall_time`, `slew_rate`
(the switch-node dv/dt, written with a slash unit: `3V/ns`, `500V/us` or `2kV/us`),
`current_peak`, and `current_rise_time`/`current_fall_time` (the 10-90 % time in which
the switch current commutates, a different quantity from the voltage edge);
parts take `switching_frequency` or
`switching_frequency_min`/`_max`, `topology`, `shielding`, `esl`, `esr`,
`self_resonance`, `output_capacitance` and `external_cable`. A component may
fix `switching_frequency` inside the part's range, declare `load_current`
(the operating point of a buck converter, a positive current at most the switch
pin's `current_peak`; `CMP133`, also for a converter whose topology is not a
buck) and, for a capacitor, `capacitance_at_bias` (its effective capacitance at
the DC bias of the board, from the datasheet curve; at most its value, `CMP133`):

```copper
component U1: Buck { switching_frequency = 500kHz; load_current = 2A; }
component CIN: Cap { value = 10uF; capacitance_at_bias = 4.2uF; role = decoupling; decouples = U1.VIN; }
```

A buck whose component declares no `load_current` takes the `load_current` of
the supply on its inductor's output net ([Supplies](#supplies)). A component that
declares `load_current` without being a switching cell gets the warning
`EMI_OPERATING_POINT_NO_CELL`.

```copper
part Buck {
    category = "power.regulator.buck";
    switching_frequency = 500kHz;
    pin VIN { number = "2"; domains = "power"; directions = "input"; emi_role = hot_supply; }
    pin SW  { number = "8"; domains = "power"; directions = "output";
              emi_role = switch; rise_time = 5ns; current_peak = 4.5A; }
}
```

`slew_rate` is a positive voltage slew rate; it classifies the device (a value
of 20 V/ns or more is reported as wide-bandgap class) and gives the edge time
`0.8 V_swing / slew_rate` when no `rise_time`/`fall_time` is declared. When both
are declared `rise_time` wins for the timing and `emi-check` notes a
disagreement of more than a factor 3. Edge time, device capacitance, ceramic
DC-bias loss and the inductor ripple (when the power inductor's value cannot be read) that the language
leaves open are filled by
rule-of-thumb defaults of `copper emi-check` (see the EMI specification, section
10.1): declared values always win, a default is tagged and printed with its
rule, and a result that rests on one is reported as a band.

#### Fast digital signals

A driver of a fast signal says what it drives with four more optional pin and device-pad attributes, beside
`rise_time` and `fall_time` (which now also describe a signal edge):

| Attribute | Unit | Meaning |
|---|---|---|
| `data_rate` | `bps`, `kbps`, `Mbps`, `Gbps` | Bits per second of the pin's signal, NRZ assumed (`2.5Gbps`) |
| `clock_frequency` | frequency | The fundamental of a clock output (`24MHz`) |
| `signal_swing` | voltage | The loaded voltage at the driver's pins (not an open-circuit voltage): the swing of a single-ended signal, or the differential peak-to-peak of a pair (`400mV`) |
| `spread_spectrum` | `%` | Down-spread fraction of a spread clock (`0.5%`); recorded, not modelled |

All must be positive values with the units shown; `%` is the unit of a ratio and must follow the number without
a space (`CMP130` otherwise, also for a bare number). A pin with only `rise_time` is still accepted: it sets the
edge and leaves the rate unknown.

A part with more than two pins that a signal can cross (a four-pin common-mode choke) declares its pin pairs with the
pin attribute `passes_to = <pin>`:

```copper
part Choke {
    category = "passive.inductor.common_mode";
    pin IN1  { number = "1"; domains = "digital"; directions = "passive"; passes_to = OUT1; }
    pin IN2  { number = "2"; domains = "digital"; directions = "passive"; passes_to = OUT2; }
    pin OUT1 { number = "4"; domains = "digital"; directions = "passive"; }
    pin OUT2 { number = "3"; domains = "digital"; directions = "passive"; }
}
```

One side of a pair is enough; if both sides declare it they must name each other. The named pin must exist, must be a
different pin, may be the target of one pin only, and the part must have more than two pins (`CMP130`). `passes_to` is a
package-pin attribute, not a device-pad attribute. Without it the signal walk of `copper query BOARD emi` stops at the
part and says where and why. The serialized IR carries `data_rate`, `clock_frequency`, `signal_swing` and
`spread_spectrum` in `profile.emi` and `passes_to` on the pin, each only when declared. Section 14 of the EMI
specification describes what is derived from them.

#### Cable common mode

The cable check (`EMI-CABLE-COMMON-MODE`, section 18 of the EMI specification) reads a few more optional attributes; a design
that declares none compiles to the IR it had before, and each key reaches the IR only when declared.

| Where | Attribute | Unit | Meaning |
|---|---|---|---|
| pin | `emi_role = shield` | name | A connector pin bonded to the cable's shield or shell; a victim-side role (never an aggressor, it makes no switching cell) |
| pin, device pad | `open_circuit_swing` | voltage | The open-circuit swing of a driver, the Thevenin representation of the source (`2V`); exclusive with `signal_swing` |
| pin, device pad | `output_impedance` | `ohm`, `kohm`, `Mohm` | The impedance behind `open_circuit_swing`; used only with it, and `open_circuit_swing` needs it (`CMP130` otherwise) |
| part | `cable_shielded` | `true` or `false` | The cable the connector takes is shielded |
| part | `cable_common_mode_impedance` | impedance | The common-mode impedance the cable presents at the connector; without it the cable is taken as matched to the channel's common-mode reference |
| part | `common_mode_impedance` with `common_mode_impedance_frequency` | impedance, frequency | The series impedance a common-mode current sees through a choke or ferrite, at the declared frequencies |

`signal_swing` is the voltage at the pin while it drives the line, so a source is declared in one representation only: the loaded
voltage (`signal_swing`), or the open-circuit voltage with its source impedance (`open_circuit_swing` and `output_impedance`).

```copper
part Choke {
    category = "passive.inductor.common_mode";
    common_mode_impedance = "90+j500 ohm, 681.5+j0 ohm";
    common_mode_impedance_frequency = "100 MHz, 1.25 GHz";
    pin IN1  { number = "1"; domains = "digital"; directions = "passive"; passes_to = OUT1; }
    pin IN2  { number = "2"; domains = "digital"; directions = "passive"; passes_to = OUT2; }
    pin OUT1 { number = "4"; domains = "digital"; directions = "passive"; }
    pin OUT2 { number = "3"; domains = "digital"; directions = "passive"; }
}
part Conn {
    category = "connector.header";
    external_cable = true;
    cable_shielded = true;
    pin SIG { number = "1"; domains = "digital"; directions = "passive"; }
    pin SHELL { number = "2"; domains = "ground"; directions = "passive"; emi_role = shield; }
}
```

One declared point is two quantities (`common_mode_impedance = 120ohm; common_mode_impedance_frequency = 100MHz;`); several are two quoted
lists of equal length with the frequencies strictly increasing. An entry is a magnitude (`120 ohm`) or a complex value `R+jX` (inductive
reactance positive, resistance not negative); zero is accepted. Between declared points the magnitude is interpolated on log axes and
nothing is extrapolated: outside the declared range, or at another frequency than a single declared point, the part is present and its
attenuation is not modelled. Errors are `CMP130`. The serialized IR carries `common_mode_impedance` as a list of `{frequency, magnitude}` or
`{frequency, resistance, reactance}`.

Invalid values are `CMP130`. `constraint emission(J1) { standard = "cispr32_class_b"; }`
names cable connectors (`CMP131`; at most one per board) and
`constraint emi_accept(U1.SW) { code = "..."; reason = "..."; }` acknowledges a
reviewed finding (`CMP132`). The compiler derives switching cells and net
classes (`copper query BOARD emi`) and `copper check` warns about declared
cells only: `EMI_HOT_LOOP_NO_CAPACITOR`, `EMI_HOT_CAPACITOR_UNDECLARED`,
`EMI_SWITCH_NODE_NO_MAGNETIC`, `EMI_BOOTSTRAP_NO_CAPACITOR`,
`EMI_SENSITIVE_ON_SWITCH_NODE`, `EMI_SWITCH_NODE_EXTERNAL`,
`EMI_SWITCHING_FREQUENCY_UNKNOWN` and `EMI_OPERATING_POINT_NO_CELL`. The serialized IR
carries `profile.emi` and `part.emi` only when declared, and the component properties
`load_current` and `capacitance_at_bias` only when declared. All of this is screening input, never EMC
evidence; see [EMI noise-source analysis](emi-noise-analysis.md).

### Logic levels

Signal nets carry no voltage in the IR, so the supply checks above never see
them. A pin or pad can instead name its I/O rail and declare logic thresholds,
and ERC then compares the drivers and receivers of every net that has no
declared supply:

```copper
pin IO1 {
    number = "5";
    domains = "digital"; directions = "bidirectional"; drive_modes = "push_pull";
    io_supply = VDDIO;            // the pin or pad whose supply is the I/O rail
    vih = "0.7*VDDIO";            // input-high minimum
    vil = "0.3*VDDIO";            // input-low maximum
    voh = "VDDIO-0.4V";           // output-high minimum
    vol = 0.4V;                   // output-low maximum
    absolute_max = "VDDIO+0.3V";
}
```

`io_supply` on a pin names another pin of the same part or, for a device-backed
part, a pad of its device; on a device pad it names a pad of the same device. Each threshold is either a voltage
(`2.0V`) or a quoted rail-relative level `"[SCALE*]PAD[+|-]OFFSET"`, for example
`"0.7*VDD"`, `"VDD-0.4V"`, `"VDD"` or `"0.3*VDD+0.1V"`. `PAD` is named like the
reference of a relative absolute limit and is evaluated per component. Unknown
references are rejected at compile time (`CMP127`), malformed values with
`CMP120`, and a fixed `vil` above a fixed `vih` with `CMP121`. The thresholds
are optional and appear in the IR as `profile.io_supply` and
`profile.logic_levels` only when declared.

ERC resolves the I/O rail of a pin in this order: its `io_supply`, then, for a
device-backed pin, the `power_domain` of its active bonded pads through that
domain's `supply_pads` (when they all resolve to one voltage). The rail voltage
is the declared supply voltage on the net of the named pin or pad. A pin whose
rail cannot be resolved takes no part in rail-based checks and gets no
diagnostic. If a pin declares `io_supply` or a rail-relative threshold and it
cannot be evaluated, ERC reports the warning `LOGIC_LEVEL_UNRESOLVED`: the levels are not checked,
usually because the rail net has no declared `supply`.

A driver is a pin with direction `output` or `bidirectional`, a `digital` or
`clock` domain and the `push_pull` drive mode. A pin that declares no drive mode
is not assumed to be push-pull. Every other pin on the net is a receiver, except
pins that are only `power` or `ground`; a bidirectional pin is both. A pin is
never compared with itself, and two pins of one component on identical rails are
skipped.

| Condition | Diagnostic |
| --- | --- |
| driver rail voltage above the receiver's absolute maximum | error `LOGIC_HIGH_OVERVOLTAGE` |
| above the operating maximum, inside a declared and resolved absolute maximum | warning `LOGIC_HIGH_OVERVOLTAGE` |
| above the operating maximum, no absolute bound | error `LOGIC_HIGH_OVERVOLTAGE` |
| driver output-high below the receiver's `vih` | error `LOGIC_HIGH_TOO_LOW` |
| driver `vol` above the receiver's `vil` | error `LOGIC_LOW_TOO_HIGH` |

The overvoltage severities follow the supply checks. The driver's output-high
level is its `voh` when declared, otherwise its rail voltage; `LOGIC_HIGH_TOO_LOW`
and `LOGIC_LOW_TOO_HIGH` need the receiver's threshold and, for `vol`, the
driver's, and both sides must resolve. There is one diagnostic per driver,
receiver and code. Messages name both pins, the net and the numbers with their
derivation.

ERC cannot know which way a bidirectional pin is used. When a driver that may
also be an input (`bidirectional`) exceeds the limit of a pin that can itself
drive the net (`output` or `bidirectional`), `LOGIC_HIGH_OVERVOLTAGE` is a
warning that says the excess exists only if the first pin is configured as an
output. Against an input-only pin the severities in the table apply.
`LOGIC_LEVEL_UNRESOLVED` is reported once per component and reference, not
once per pin.

A resistor from a signal net to a net with a declared non-zero supply is a
pull-up. Its supply voltage is a high level on the net and is checked against
the limits of every pin on it with `LOGIC_HIGH_OVERVOLTAGE`, and against every
declared `vih` with `LOGIC_HIGH_TOO_LOW`, so an open-drain
pin gets a high level only through such a resistor. A net with resistors to
supplies of different voltages (a divider or bias network, including one to
ground) has no single high level and is not checked this way.

Limits of the check: it compares logic levels, not analog voltages, and it does
not model timing, hysteresis, current or the signal's rise time. Pins without
`io_supply`, power domain or thresholds are not checked, so unannotated
libraries stay quiet.

### Pull resistors and undriven inputs

A pin or pad can record what its datasheet says about pulls:

```copper
pin NRST {
    number = "7";
    domains = "digital"; directions = "input";
    requires_pull = up;           // the datasheet demands an external pull-up
    internal_pull = "up,down";    // a built-in or firmware-selectable pull
}
```

`requires_pull` is `up` or `down`; any other value is `CMP120`. `internal_pull`
is a comma-separated list of `up` and `down`, parsed like `drive_modes`; an
unknown name is `CMP120`. Both are optional and appear in the IR as
`profile.requires_pull` and `profile.internal_pull` only when declared.

| Condition | Diagnostic |
| --- | --- |
| a pin with `requires_pull` is on a net with neither that pull nor a direct tie | error `MISSING_PULL` |
| every pin on a net is a digital or clock input and nothing drives or pulls it | error `UNDRIVEN_INPUT` (warning when the net has a single pin) |
| every pin that can drive a net is open-drain and the net has no pull-up | warning `OPEN_DRAIN_NO_PULLUP` |

A net has a pull-up when a resistor joins it to a net with a declared non-zero
supply, and a pull-down when a resistor joins it to a net with a declared 0 V
supply. A net that itself carries a declared supply counts as tied high or low.
`MISSING_PULL` is satisfied only by a resistor or a tie of the required
direction; `internal_pull` does not satisfy it, because the datasheet asks for
an external part. A pin that is on no net is left to the unconnected-pin checks.

`UNDRIVEN_INPUT` looks only at nets without a declared supply. Every resolved
pin must be input-only (direction exactly `input`) in a `digital` or `clock`
domain. Any output, bidirectional, passive, power or analog pin, or a pin the
library does not model, counts as a driver, as it does in KiCad, so a connector
or switch contact keeps a net clean. A pull resistor to a supply or ground, or
an `internal_pull` on any pin of the net, also satisfies it. A net with a
single input pin is reported as a warning, like an unmarked pin. A net with an
endpoint that does not resolve gets no `OPEN_DRAIN_NO_PULLUP`. There is one
diagnostic per net.

`OPEN_DRAIN_NO_PULLUP` looks only at nets without a declared supply. A driver
is a pin with direction `output` or `bidirectional` in a `digital` or `clock`
domain; the check applies when every driver has exactly the `open_drain` drive
mode. A pull-up resistor, or any pin with `internal_pull` containing `up`,
satisfies it. The `sda` and `scl` nets of an `i2c` interface are skipped
because `I2C_MISSING_PULLUP` covers them, and a net with a `requires_pull = up`
pin gets only `MISSING_PULL`.

Limits: the resistor value is not checked, and an `internal_pull` is a
firmware obligation that ERC does not verify. `UNDRIVEN_INPUT` and
`OPEN_DRAIN_NO_PULLUP` need only `domains`, `directions` and `drive_modes`, so
they also apply to libraries that declare no pull properties.

Part and device provenance is optional. Definitions may use
`source_document`, `source_revision`, `source_location`, `source_url`, and
`source_checksum`; none is required to compile.

## Devices and peripheral selection

A `device` describes package-independent silicon capabilities. Device pads are
separate from package pins. Peripheral signals are typed, required by default,
and mux options map them to device pads:

```copper
device STM32G0B1 {
    vendor = "STMicroelectronics";

    power_domain VDDIO1 {
        supply_pads = "VDD";
        voltage_min = 1.7V;
        voltage_max = 3.6V;
    }

    pad VDD {
        domains = "power";
        directions = "input";
    }
    pad PB6 {
        domains = "digital";
        directions = "bidirectional";
        drive_modes = "push_pull,open_drain";
        power_domain = VDDIO1;
        unpowered = clamped;
        voltage_max = 3.6V;
    }
    pad PB7 {
        domains = "digital";
        directions = "bidirectional";
        drive_modes = "push_pull,open_drain";
        power_domain = VDDIO1;
        unpowered = clamped;
        voltage_max = 3.6V;
    }

    peripheral I2C1: i2c {
        signal SDA: open_drain;
        signal SCL: open_drain;
    }

    peripheral USART2: uart {
        signal TX: output;
        signal RX: input;
        signal CK: output { required = false; }
    }

    resource USART2_REMAP;

    mux PB7: I2C1.SDA { selector = "AF6"; }
    mux PB6: I2C1.SCL { selector = "AF6"; }
    mux PA2: USART2.TX {
        selector = "AF1";
        resource = USART2_REMAP;
        setting = default;
    }
}
```

A package-specific MCU part refers to its underlying device and declares its
physical pins plus explicit device-pad bonds:

```copper
part STM32G0B1CBT6 {
    category = "semiconductor.mcu";
    footprint = "LQFP-48";
    device = STM32G0B1;

    pin VDD { number = "24"; bond = VDD; }
    pin PB6 { number = "45"; bond = PB6; }
    pin PB7 { number = "46"; bond = PB7; }
}
```

`bond` is a comma-separated list when one package pin connects to multiple
device pads. A conditional entry uses `PAD@MODE=CHOICE`. Multiple package pins
may also name the same device pad. A device-backed package pin combines its
electrical profile with its active bonded pads, that is the bonds whose
condition holds and whose device pad's own `when` condition holds in the
component's effective modes (see below).

Devices may define functional units, differential groups, finite modes, and
regular routing rules:

```copper
unit A: std.opamp { INP = A_INP; INN = A_INN; OUT = A_OUT; }
group AIN0: differential_pair { positive = AIN0P; negative = AIN0N; }
mode_group PORT0 { choices = "LVCMOS,LVDS"; default = LVCMOS; }
pad_set GPIO_PSEL { pads = "P0_00,P0_01"; }
route UARTE0.TX { pad_set = GPIO_PSEL; selector = nrf_psel; }
```

Unit terminals may be used as net endpoints, for example `U1.A.OUT`. The
compiler resolves them to canonical package pins before ERC. Components select
non-default modes with `modes = "PORT0=LVDS"`. Conditions are comma-separated
equality selections; general boolean expressions are intentionally unsupported.

A component's effective modes are its explicit `modes` selections layered over
the `default` of every mode group it does not select. They govern every mode
condition: bond conditions (`PAD@MODE=CHOICE` and a pin-level `when`), pad
`when`, mux options, route rules and signal groups, in ERC, pin resolution,
power-state analysis, physical lowering and the KiCad backends alike. A device
can therefore bond its package pins for the default mode without each
component repeating `modes`:

```copper
mode_group PHY { choices = "DPHY,CPHY"; default = DPHY; }
group DA0: differential_pair { positive = DA0P; negative = DA0N; when = "PHY=DPHY"; }

// in the package part
pin L0 { number = "3"; bond = "DA0P@PHY=DPHY,TA0A@PHY=CPHY"; }
pin L1 { number = "4"; bond = "DA0N@PHY=DPHY,TA0B@PHY=CPHY"; }
```

`component U1: BRIDGE;` uses the D-PHY bonding and checks the `DA0` pair;
`component U1: BRIDGE { modes = "PHY=CPHY"; }` uses the C-PHY bonding instead.
A mode group without a default and without a selection has no active choice:
no condition on it holds and ERC reports `MODE_NOT_SELECTED`.

Boards and modules explicitly select peripheral pins:

```copper
component U1: stm32.STM32G0B1CBT6;

configure U1.I2C1 as SENSOR_BUS {
    SDA = PB7;
    SCL = PB6;
}

net I2C_SDA { U1.PB7; SENSOR.SDA; }
net I2C_SCL { U1.PB6; SENSOR.SCL; }
```

`configure` does not connect pins. It selects pin behavior and lowers each
choice to a concrete selector such as `AF6` in IR. ERC checks required signals,
package pin availability, valid mux mappings, duplicate peripheral or pin use,
electrical compatibility, and incompatible settings of shared resources.
Automatic pin assignment is intentionally not part of v0.1.

Selections are exclusive by default. For hardware modes that firmware switches
at runtime, add `usage = firmware_managed;` inside each relevant `configure`
block. This permits sharing of peripherals, pins, and resource settings between
those modes, while invalid muxes, missing signals, and electrical mismatches
remain errors. If no peripheral-level validation is wanted, omit `configure`
and treat the connection as ordinary GPIO.

## Power states

Boards may describe named steady-state rail scenarios:

```copper
power_state NORMAL {
    VBUS = on;
    V3V3 = on;
    GND = on;
}

power_state STANDBY {
    VBUS = on;
    V3V3 = off;
    GND = on;
}
```

Each name must refer to a declared supply and each value is `on`, `off`, or
`unknown`. Run `copper power-check board.copper` to validate
these scenarios. The current analysis warns about possible back-power into an
off device domain; it is not transient or firmware simulation. Power states are
board-level declarations in v0.1.

`copper power-check board.copper --sim-results build/sim/sim-results.json`
adds each board supply's simulated current and compares it with the rail's
budgets ([Supplies](#supplies)). Per bench and supply that drove the supply's
net (a module bench's through the instance's port connections; a supply a
simulated component drives through its `source` pin), it lists the current
the supply delivers with its source: the operating point's (or a small-signal
bench's bias point's) value, a transient run's mean and peak with the step
and time of the peak, a dc sweep's largest. Then per rail:

- `budget:` each declared budget, what it applies to (mean, peak) and where it
  comes from;
- `total (...)`: each board bench's figure, a total of what it simulated, and
  the module instances' shares summed (each instance's worst bench and step;
  peaks summed as if they coincided), with how many of the rail's loads (the
  components with a pin on its net, its source excepted) each covers;
- `in no bench:` the loads no bench simulated with their own model (ignored
  or replaced everywhere), capacitors apart (no DC current; their charging
  current is not in the peak).

| Finding | Diagnostic |
| --- | --- |
| a total's mean (steady value) or peak above a budget that applies to it (more than `1e-9` of it) | error `SIM_RAIL_MEAN_HIGH` / `SIM_RAIL_PEAK_HIGH` on the supply: the value, which total, bench and step it comes from, the budget and its source, the excess; the largest excess of each kind |
| a rail with a budget whose loads are not all in some bench | warning `SIM_RAIL_INCOMPLETE` listing them: its total is not the rail's whole current |
| budgets that no bench simulated, simulated rails without a budget | one warning `SIM_RAIL_NOT_CHECKED` |

Supplies no bench drove are listed as not simulated. The check never runs a
simulation, and results made from other sources are refused
(`SIM_RESULTS_STALE`); power-state findings and an `OK:` line are as without
`--sim-results`, unless the rail check finds an error.

## Hierarchical modules

A module is a reusable circuit with a typed electrical boundary. Modules are
exported by packages and instantiated inside boards or other modules.

```copper
// github.com/example/power/supply.copper
module Supply3V3 {
    use library "tiny";

    port VIN: power_in;
    port VOUT: power_out;
    port GND: power_in;

    component U1: REGULATOR_3V3;

    net VIN  { port.VIN;  U1.IN; }
    net VOUT { port.VOUT; U1.OUT; }
    net GND  { port.GND;  U1.GND; }
}
```

The parent imports the module and connects its ports through ordinary nets:

```copper
board Product {
    import power "github.com/example/power";

    module PWR: power.Supply3V3;

    net VBUS { PWR.VIN; }
    net V3V3 { PWR.VOUT; }
    net GND  { PWR.GND; }
}
```

Every declared port must occur on exactly one internal net and every instantiated
port must be connected by the parent. Imported modules may instantiate sibling
modules or modules from other packages; circular imports are rejected.

The compiled IR preserves module definitions, local names, instances, ports, and
boundary connections. Consumers that require a global view may explicitly run
hierarchy elaboration, which derives `/`-qualified names such as `PWR/U1`. This
flat view is not authoritative and is not the default serialized IR.

Board-owned physical constraints can explicitly address a resolved descendant:

```copper
constraint fixed_placement(PWR/U1) { x = 12mm; y = 8mm; }
constraint fixed_placement(J1) { rotation = 90; side = front; }
```

Position (`x` and `y` together), rotation and side are independent locks.
Omitted properties remain free; explicit allowed-orientation rules still apply.
Conflicting imported and board-owned poses are errors. `/` is an instance path
separator for constraint targets; electrical nets continue to use module ports.

A module may declare `param`s, which its components use like a board's
([Params](#params)). A simulation bench can target a module on its own, with
the bench supplying its ports
([Benches for a module](#benches-for-a-module)).

Module ports do not provide a second connectivity mechanism. `port.VIN` and
`PWR.VIN` are ordinary net endpoints that identify opposite sides of the same
boundary during elaboration.

## Hard-macro definitions

`macro NAME { ... }` defines a named physical realization exported from an
ordinary package. `import layouts "PROVIDER/PACKAGE";` selects that package;
`physical_macro UNIT: layouts.NAME { ... }` binds its definition to existing
circuitry. Definitions use engineering quantities, explicit pad/net roles,
named fixed geometry and independently resolved footprint assets with generated
digests. See [the full syntax reference](macro-definitions.md) and
[the runnable example](../examples/macro_definition/README.md).

## Panels

`panel NAME { ... }` places already-routed boards on a fabrication panel,
using the macro grammar: root properties (`preset`, `spacing`, `rails`,
`tab_width`, `mouse_bite`, `fiducials`, `fiducial_offset`, `tooling_hole`,
`cutter`, `frame_fill`, `assemble_after_depanel`) and
`board NAME { source; pcb; at; rotation; }` and
`tab NAME { board; side; at; width; }` blocks. A panel is not compiled as a
board: `copper panelize` composes it into one `.kicad_pcb` and refuses tabs
on antenna regions opened to the perimeter or on body overhangs, and bodies
overhanging a rail or another board. `preset = "jlcpcb"` (or `jlcpcb-smt`,
`pcbway`, `eurocircuits`) fills the properties a panel leaves out and checks
the panel against that fab's documented rules. See [panelization](panelization.md) and
[the runnable example](../examples/panel/README.md).

## Physical macro bindings

Import an exact physical hard-macro JSON asset, then map its members and net
roles onto existing circuitry. The asset URL uses the same `copper.mod`
requirements, replacements and `copper.lock` inventory as managed footprints.
No content hash is authored in `.copper`.

```copper
import buck_layout "github.com/vendor/power/assets/buck.json";
physical_macro BUCK: buck_layout on PWR {
    member U = U1;
    member L = L1;
    member CIN = C_IN;
    member COUT = C_OUT;
    net VIN = port.VIN;
    net VOUT = port.VOUT;
    net GND = port.GND;
    net SW = SWITCH;
}
```

The example assumes the asset exposes exactly those member keys and net roles.
`on PWR` resolves targets within that existing module instance; omit it to bind
a component set in the declaring board/module, including explicit descendants
such as `PWR/U1`. Net names, descendant net paths and module port references
select existing electrical nets. Elaboration maps boundary nets to their actual
parent nets; bindings never create components, connect nets or rewrite the circuit.
Member mappings cannot name pins. Net mappings cannot use component-pin selectors.

Declarations are supported in boards and modules. Module-authored bindings repeat
with qualified identities for each instance. Duplicate ownership, unknown
references and distinct asset roles collapsing onto one net are errors; there
is no implicit override or name-based binding. Asset keys can be quoted strings.

`import layout "./assets/layout.json";` selects a local asset relative to its
declaring source. Imported package paths remain confined to that module and
retain its provider identity. Workspace assets are hashed as build inputs;
files outside required modules are not pinned by the package lock.

Electrical checks validate source references without loading geometry and
leave asset/physical validation pending. `copper lock` prepares selected assets
and checks exact mapping coverage. Physical commands bind exact footprints,
pads, nets and layer contracts through the existing immutable macro lifecycle.
See [physical hard macros](physical-hard-macros.md) for routing, export and
qualification limits, and [the implementation plan](physical-macro-syntax-plan.md).

## Components

```copper
component U1: STM32_LIKE;

component R1: RESISTOR {
    value = 4.7kohm;
    footprint = "0402";
}
```

Supported component properties are `value` and `footprint`. A value can be a
typed quantity or a quoted string.

A footprint can be a direct KiCad `.kicad_mod` path relative to the board:

```copper
component R1: RESISTOR {
    footprint = "footprints/R_0402_1005Metric.kicad_mod";
}
```

A footprint is drawn as mounted on the front. A surface pad may still be on
`B.Cu` (with `B.Mask`, and `B.Paste` if it is pasted): it becomes a land on the
side opposite the part, such as the second row of an edge connector that
straddles the board. Rule checks, zones, the exports and the placer treat it on
that side. The plane stitcher starts from the lands on the part's own side, so
place ground vias near an opposite land yourself. A pad with layers of both
sides is refused.

It can also use KiCad's `Library:Footprint` identifier form. Bind the library
to a versioned provider in the consuming project's `copper.mod`:

```text
require github.com/KiCad/kicad-footprints 7ebfa6b23cc292a56f751b7b5f4a0e12eeef69dd
footprint-library Resistor_SMD github.com/KiCad/kicad-footprints/Resistor_SMD.pretty
```

`Resistor_SMD:R_0402_1005Metric` then resolves its exact footprint through the
managed cache and lock without `--footprint-root`. A part or component may also
name an exact `.kicad_mod` module asset URL, with or without `https://`:

```copper
footprint = "github.com/KiCad/kicad-footprints/Resistor_SMD.pretty/R_0402_1005Metric.kicad_mod";
```

Relative `.kicad_mod` paths authored in imported parts/modules resolve from the
declaring package and remain confined to its source module. Entry-board paths
retain their board-relative behavior. Local roots remain explicit development
overrides; a locked bound namespace always selects its managed provider.
`copper lock BOARD` prepares selected managed footprints as well as source
imports. See [footprint dependencies](footprint-dependencies.md) for complete
syntax, provenance and independent `--locked`/`--offline` behavior. Missing and ambiguous
references are errors. Imported numbered pads must exactly match the electrical
part's physical pin numbers; unnumbered non-plated mounting holes do not
participate in that comparison.

## Nets

Nets are the single source of truth for connectivity.

```copper
net I2C_SDA {
    U1.PB7;
    U2.SDA;
    R1.2;
}
```

An endpoint has the form `component.pin`. A pin pattern `component.PREFIX*`
names every pin of the component's part whose name starts with `PREFIX`, in
the part's pin order, so a module's ground pins need one line:

```copper
net GND {
    U_MODEM.GND*;      // GND, GND_1, GND_27, ... as the part declares them
    C1.2;
}
```

The `*` follows the prefix directly and ends the name; it matches only part
pin names (not device unit terminals). A pattern that matches no pin is an
error (`CMP211`), as is one on a component whose part is unknown (`CMP212`).
A pin the net already names is not repeated. Patterns may name a component
declared further down the file. Check what a pattern selected with
`copper query BOARD net NAME`.

## No-connect pins

`no_connect` records that pins are left open on purpose, so a deliberate
decision is distinguishable from a forgotten connection:

```copper
no_connect U_NRF.DEC2, U_NRF.DCC {
    reason = "QFAA LDO reference: C6 not mounted, DC/DC disabled";
}
no_connect U1.PA0;
```

One declaration lists one or more `component.pin` endpoints; `reason` is the
only property and must be a non-empty string. Boards and modules may declare
no-connects; module declarations are qualified by instance path. Module boundary
ports cannot be targeted (`CMP125`).

ERC reports `NO_CONNECT_CONNECTED` when a declared pin is also on a net,
`NO_CONNECT_REQUIRED_PIN` when the part requires the pin, `DUPLICATE_NO_CONNECT`
(warning) for repeats, and `UNKNOWN_COMPONENT`/`UNKNOWN_PIN` for bad endpoints.
A no-connect does not silence `UNSOURCED_POWER_INPUT`.

`copper check` and the language server also report `UNMARKED_PIN`: one warning
per component listing ordinary modeled pins that are neither on a net nor
declared no-connect. Power inputs, required, optional and part-level
do-not-connect pins, and pins without an electrical profile are excluded because
they are reported or decided elsewhere. Components inside module instances are
excluded: only the module's own source can declare their no-connects, and a
`no_connect` on a module port is an error (`NO_CONNECT_MODULE_PORT`).
`copper check --pins error` makes the
warning blocking; `--pins off` hides it. The `erc.check()` API reports it only
with `unmarked_pins=True`. No-connects appear in the IR as `no_connects` only
when declared, and do not change KiCad export, which already marks every
unconnected schematic pin.

## Supplies

Supplies annotate nets with voltage and source information.

```copper
supply V3V3 {
    voltage = 3.3V;
    source = U1.OUT;
}

supply GND {
    voltage = 0V;
    external = true;
}
```

The supply name is also its net name unless `net = OTHER_NET;` is specified.
`external = true` marks a rail established outside the modeled board.

A supply may declare its current budget, which only simulation results are
compared with (`copper power-check --sim-results`, [Power states](#power-states)):

```copper
supply VP {
    voltage = 4.5V;
    source = U_LDOP.OUT;
    current_max = 70mA;        // mean, and peak unless current_peak_max is given
    current_peak_max = 100mA;  // optional: the peak alone
}
```

`current_max` bounds the rail's mean current (the operating point, a
transient run's time mean, each point of a dc sweep) and, without
`current_peak_max`, its peak too; `current_peak_max` bounds the peak and may
not be below `current_max` (`CMP213`). Both are positive currents and bound
the magnitude, so a negative rail's budget is written positive. A rail with a
`source` pin also takes its source's ratings as budgets: the pin's
`current_max` ([Stress ratings](#stress-ratings), against the mean) and the
`output_current_limit` of the source part's `sim regulator` or `sim reference`
block whose `out` is that pin (against the mean and the peak). The budgets
enter the compiled design only when declared.

A supply may also declare its expected mean load, the board's estimate of what
its consumers draw in normal operation:

```copper
supply VCORE { voltage = 1.0V; source = BUCK_CORE.VOUT; load_current = 400mA; }
```

`load_current` is a positive current, at most `current_max` when both are
given (`CMP213`), and enters the compiled design only when declared. It is not
a budget: nothing is judged against it. A buck converter whose power inductor
feeds the supply's net takes it as its operating point for the EMI screening
when the converter's own component declares no `load_current` (that one wins).
This is how a board gives an operating point to a converter inside a library
module, whose components it cannot annotate.

A standalone passive part can explicitly declare `dc_power_path = "P1,P2";`
between two passive, power-only pins. ERC follows this path only from an existing
source and only when the part is assembled and both ends connect unambiguously.
An unpowered loop cannot create a source. This describes the intended DC feed
through a ferrite or similar component; it does not merge nets, bond PCB lands,
assign an ideal-inductor model, or prove voltage drop, current, bias impedance,
inrush or resonance. Declare each downstream supply's nominal voltage separately.
Assembly-lock population changes need their own engineering validation; basic
source ERC does not load the assembly lock.

## I²C interfaces

Interfaces add protocol intent without duplicating net connectivity.

```copper
interface SENSOR_I2C: i2c {
    sda = I2C_SDA;
    scl = I2C_SCL;
    pullup = V3V3;

    bind U1 { sda = PB7; scl = PB6; }
    bind U2 { sda = SDA; scl = SCL; }
}
```

The checker verifies both bindings, compatible pin capabilities, and one pull-up
resistor from each signal to the named supply.

## Constraints

Constraints remain separate from electrical connectivity. The physicalizer
lowers the placement kinds below into typed physical IR, and `plan-layout`
enforces them. A target may be a component (`U1`) or, for distance and
alignment rules, a component pin (`U1.VDD`), which is resolved to its physical
pad.

```copper
constraint max_distance(C1, U1.VDD) {
    distance = 3mm;
    weight = 10;
}

constraint min_distance(U1, J1) {
    distance = 8mm;
}

constraint placement_region(U2) {
    name = "radio";
    x = 45mm;
    y = 2mm;
    width = 20mm;
    height = 15mm;
    side = front;
}

constraint keepout() {
    name = "antenna-clearance";
    x = 60mm;
    y = 0mm;
    width = 15mm;
    height = 8mm;
    side = both;
}

constraint fixed_placement(J1) {
    x = 2mm;
    y = 18mm;
    rotation = 90;
    side = front;
}

constraint allowed_orientations(U1) {
    values = "0,45,90,135,180,225,270,315";
}

constraint align(U1, U2) {
    axis = y;
    tolerance = 0.5mm;
}

constraint placement_group(U1, U2, C1) {
    name = "controller";
    anchor = U1;
    priority = 50;
}

constraint routing(USB_DP) {
    id = "usb.dp";
    mode = require;
    consumers = "critical_router,physical_drc";
    verifier = "DRC-DIFF";
    kind = differential;
    partner = USB_DM;
    width = 0.18mm;
    clearance = 0.15mm;
    pair_gap = 0.2mm;
    max_skew = 1mm;
    allowed_layers = "F.Cu,B.Cu";
    target_impedance_ohms = 90;
    require_return_vias = true;
    return_via_net = GND;
    maximum_return_via_distance = 2mm;
    impedance_evidence_digest = "<64 hexadecimal SHA-256 characters>";
}
```

`placement_region` also accepts `polygon_mm = "45,2;65,2;65,17;45,17";`
instead of `x`, `y`, `width` and `height`. Concave polygons are supported; the
complete component courtyard must remain inside the region. Rectangle and
polygon boundary parameters are mutually exclusive. `side = both` preserves
either board side. A copper zone can reference the same named polygon region;
nonzero zone inset still requires a rectangular boundary.

Known constraint kinds are `max_distance`, `min_distance`, `courtyard_gap`,
`placement_region`, `fixed_placement`, `allowed_orientations`, `align`,
`placement_group`, `keepout`, `routing`, `copper_zone`, `via_in_pad`,
`length_match`, `hole_clearance`, `pad_clearance`, `antenna` (see
[trace antenna synthesis](#trace-antenna-synthesis)), and `note`. Coordinates and rectangle dimensions
are lengths in the physical board coordinate system; orientation values are
unitless degrees. The legalizer accepts any explicitly permitted angle,
including 45-degree increments; unconstrained components still default to
0, 90, 180, or 270 degrees. Use `allowed_orientations` when a diagonal
placement is acceptable for assembly and interface alignment. `note` remains
metadata and has no placement effect.

`courtyard_gap` declares a hard additional gap between audited component
courtyards. It does not shrink the courtyard or change copper, pad, mask,
paste, routing-access or assembly-process checks:

```copper
constraint courtyard_gap(C1, C2) { additional = 0.1 mm; }
```

Targets must be components, including module-qualified component paths, rather
than pins. `additional` must be a nonnegative length exactly representable in
integer nanometres. Zero permits no additional gap; courtyard interiors still
must not overlap. Only hard `require` (the default) and `external` modes are
supported; this declaration is not a preferred/rework spacing objective.
`placement_region` may include `courtyard_gap = 0.1 mm;` as shorthand for the
same member policy. Repeated declarations combine by maximum, independently
of declaration order, and an absent field never erases an explicit value.

Each ordinary same-side pair uses the maximum of its two member gaps. A member
without an explicit policy retains the ordinary 0.5 mm default, so annotating
one member does not relax its unannotated neighbour. An audited rigid cluster's
internal-clearance contract replaces the generic fallback inside that cluster;
explicit member gaps can only tighten that contract. Source fixed poses,
orientations, sides, regions and immutable macro geometry remain authoritative.
Planner APIs retain their explicit caller fallback behavior for unannotated
members. Changing source policy changes the physical intent and invalidates
evidence bound to the earlier inputs. A declared dense prototype gap is a
design choice, not a guarantee of vendor, assembler, CAM or electrical
qualification; selected parts and manufacturing processes require separate
checks.

All constraints accept the ownership metadata `id`, `mode`, `consumers`, and
`verifier`. Modes are `require`, `target`, `prefer`, `assume`, and `external`.
Hard `require` and `external` constraints must have a complete consumer/verifier
pair when either is stated, and the normalized coverage gate supplies the known
placement/routing defaults when neither is stated. Routing parameters lower to
`NetRoutingRule`; the accepted names are `kind`, `priority`, `width`,
`clearance`, `allowed_layers`, `max_vias`, `max_length`, `partner`, `pair_gap`,
`max_skew`, `topology`, `target_impedance_ohms`,
`maximum_uncoupled_length`, `maximum_stub_length`,
`tuning_amplitude_limit`, `require_return_vias`, `reserve_corridor`,
`return_via_net`, `maximum_return_via_distance`, `return_via_policy`,
`shared_reference_layer`, `impedance_evidence_digest`,
`target_single_ended_ohms`, `impedance_tolerance_percent`, `layer_group`,
`breakout_length`, `breakout_width`, `breakout_gap`, `breakout_clearance`,
`tuning_style`, `tuning_spacing`, `tuning_group`, `corner_style` and
`corner_radius` (see
[signal-integrity routing intent](#signal-integrity-routing-intent)).

Every constraint kind except `note` accepts only its own parameters (and the
ownership metadata above); any other name is a compile error at `copper check`,
never silently ignored. A routing rule restricts its layers with
`allowed_layers`; `layers = "F.Cu";` (the `copper_zone` spelling) is rejected:

```text
board.copper:847:16: CMP110: unknown routing parameter 'layers' (did you mean 'allowed_layers'?)
```

The hint names the closest accepted name, or lists them all. The error uses the
kind's own code where it has one (`CMP110` routing, `CMP111` `length_match`,
`CMP112` `hole_clearance`, `CMP123` `courtyard_gap`, `CMP126` `antenna`,
`CMP131` `emission`, `CMP132` `emi_accept`, `CMP135` `pad_clearance`) and `CMP134` for the other kinds.
The accepted names per kind:

| Kind | Parameters |
| --- | --- |
| `max_distance`, `min_distance` | `distance`, `weight`, `priority` |
| `placement_region` | `name`, `x`, `y`, `width`, `height`, `polygon_mm`, `side`, `courtyard_gap` |
| `courtyard_gap` | `additional` |
| `fixed_placement` | `x`, `y`, `rotation`, `side`, `edge_clearance`, `priority` |
| `allowed_orientations` | `values` |
| `align` | `axis`, `tolerance`, `weight` |
| `placement_group` | `name`, `anchor`, `priority` |
| `keepout` | `name`, `x`, `y`, `width`, `height`, `side`, `maximum_height` |
| `routing` | the list above |
| `copper_zone` | `layers`, `x`, `y`, `width`, `height`, `polygon_mm`, `region`, `inset`, `priority`, `clearance`, `minimum_width`, `pad_connection`, `thermal_gap`, `thermal_spoke_width`, `island_policy`, `stitch_pitch`, `reserve_routing`, `allow_same_net_hard_macro_overlap` |
| `via_in_pad` | `process`, `rows`, `columns`, `pitch` |
| `length_match` | `max_skew` |
| `hole_clearance`, `pad_clearance` | `clearance`, `reason` |
| `antenna` | see [trace antenna synthesis](#trace-antenna-synthesis) |
| `emission` | `standard`, `cable_length` |
| `emi_accept` | `code`, `reason` |
| `note` | any: free metadata that nothing reads |

Length and skew budgets (`max_length`, a pair's `max_skew`, a
`length_match` group's `max_skew`) are review warnings on connected copper,
not opens or geometry errors. Every router keeps searching for a route within
the budget and prefers it; when none is found it keeps the best connected
route (fewest misses, then the smaller pair skew, then the shorter copper)
and reports the miss in the net result's `warnings`. DRC reports
`DRC-MAX-LENGTH`, `DRC-DIFF-SKEW` and `DRC-LENGTH-MATCH` as warnings,
`copper issues` lists them as `review` issues (`B1`, ...) to resolve by
placement or manual review, and requirement verification still fails the
declared constraint. `max_vias`, `maximum_uncoupled_length` and every other
profile gate stay hard. Reused critical copper must meet its current budget.

`maximum_stub_length` limits the stubs of a net's routed copper. The copper is
a graph of junctions joined by tracks and arcs, and its route ends are the
net's pads, pours and synthesized antenna copper. Copper that lies on a simple
path between two route ends is route copper, including every loop that joins
two of them; all other copper is stub copper: a dangling track or arc, an
unused via, or a loop that hangs off the route. A stub's length is the
greatest distance along the copper, by the shortest way, from the junction
where it attaches to the route to any point of it (for a loop, the point
halfway round, which may lie partway along a track), so how the copper is cut
into tracks does not change it; arcs count at their true length and a via
barrel adds nothing. A branch that ends on another pad is
a route, not a stub, so a multi-pad net is not held to the limit on its
branches to pads. Exact DRC reports one `DRC-STUB-LENGTH` error per net, for
its longest stub, when that exceeds the limit. Only nets whose pads are all
connected are measured (an open net is reported as `DRC-OPEN-NET`).

Pieces of copper join where they overlap: ends that overlap share a junction;
an end on the body of another piece, a via or pad on the body of a track, and
a crossing of two centre lines split the pieces there; an end on a via, pad or
pour joins it. Copper laid over copper, such as a duplicated or overlapping
segment, adds a parallel stretch between the same junctions and does not
hide or lengthen a stub. The check does not look for electrical effects: it is
not a via-stub resonance or impedance analysis.

USB/differential profiles need not be top-layer-only. For example,
`allowed_layers = "F.Cu,In2.Cu"; max_vias = 2;` permits matched terminal
transitions and another-layer paired middle route. `max_vias` counts signal
vias **per member**, not across both nets; return-net vias are reported
separately. Required return vias must satisfy `return_via_net` and
`maximum_return_via_distance` at each transition by default
(`return_via_policy = "always"`). For an explicitly declared common reference,
opt in with:

```copper
require_return_vias = true;
return_via_net = "GND";
maximum_return_via_distance = 2mm;
return_via_policy = "reference_change";
shared_reference_layer = "In1.Cu";
```

For single-ended profiles, the unified router can reuse existing return vias.
`require_return_vias`, `return_via_net` and `maximum_return_via_distance` constrain
both early launch proposals and negotiated transition sites. Exact commit and
independent `DRC-RETURN-VIA` checking require an existing return barrel spanning
the entire physical signal via within the stated center distance. No ground
vias are generated, moved or removed. Missing returns remain unresolved. This
single-ended path conservatively requires actual return vias even when a
shared-reference waiver might otherwise be requested; it does not infer one.
Native filled-reference continuity and electrical SI remain separate checks.

Both paired rules must agree. Only actual signal layers adjacent to that same
unambiguous dedicated return plane can omit a stitching via; unknown or
different references still require one. The owning router checks the entire
pair against declared plane bounds/voids, not just the transition sites.
`shared_reference_layer` requires `reference_change` and an available layer
which is not a permitted signal layer. Native filled-plane validation remains
required; this policy is not impedance or return-path qualification.
Dedicated plane layers
remain unavailable to foreign signal tracks. See
[paired layer transitions](paired-layer-transitions.md) for the bounded
implementation and its impedance/return-path limitations.

The routing property `reserve_corridor` (boolean, default `false`) reserves
the space between a differential pair's terminal lands during placement:

```copper
constraint routing(CSI_D0P) {
    kind = differential;
    partner = CSI_D0N;
    width = 0.1mm;
    pair_gap = 0.1mm;
    clearance = 0.1mm;
    reserve_corridor = true;
}
```

It must be set on a profile that declares `partner`, and it applies to the
pair when either member sets it. The corridor is derived only when every
component with a land on either pair net has a `fixed_placement` with both
position and rotation. It is the convex hull of all terminal lands of both
nets, expanded on every side by the pair's `width` + `pair_gap` + clearance.
Clearance is the larger of the rule's `clearance` and the board minimum
clearance. A missing `width` falls back to the board default track width,
and a missing `pair_gap` to the board minimum clearance. The corridor applies
on the terminal components' side, or on both sides when they are on
different sides. Placement treats it like a hand-drawn `keepout()` for every
component except the pair's own terminal components. Tracks may still pass
through it. Component legality checks enforce it, including the placement
editor, placement feedback and the DRC placement check. If a terminal
component is movable, or a net has fewer than two lands, the corridor is not
derived. `plan-layout` then reports a `CORRIDOR_NOT_RESERVED` warning with
the reason. A fixed component that is not one of the pair's terminals and
overlaps the corridor is an error that names the corridor and the component.
`plan-layout --report` lists each derived corridor under
`reserved_corridors`, sorted by net pair, with its nets, side, margin,
terminal components and polygon in nanometres. Skipped requests are listed
under `skipped_corridors`.

A provisional plane can be declared separately from electrical connectivity:

```copper
constraint copper_zone(GND) {
    id = "ground-return-plane";
    layers = "In1.Cu";
    inset = 0.5mm;
}
```

`copper_zone` targets exactly one existing net and lowers to an unfilled
physical zone inside the declared board outline. `layers` is required;
`inset`, `clearance`, `minimum_width`, `pad_connection`, `thermal_gap`,
`thermal_spoke_width` and `stitch_pitch` are optional.

Pads join a zone through thermal reliefs by default: the fill keeps
`thermal_gap` (default 0.3 mm) around each same-net pad and bridges it with
four spokes `thermal_spoke_width` wide (default 0.3 mm, or the zone's
`minimum_width` when that is larger). Reliefs keep the pour from sinking the
heat of a hand or reflow solder joint, which matters most for ground pads and
through-hole pins on large pours. `pad_connection` selects `thermal` (the
default), `solid` (pads flood directly, for example an exposed thermal pad that
must spread heat or a high-current contact), `tht_thermal` (reliefs on
through-hole pads only, SMD pads solid) or `none`. A footprint pad's own
`zone_connect` overrides the zone's setting. Vias always connect solidly.
Spokes narrower than `minimum_width` are rejected, since the fill would prune
them; native DRC reports a pad left with fewer than two spokes as
`starved_thermal`.

```copper
constraint copper_zone(GND) {
    layers = "F.Cu,B.Cu";
    thermal_gap = 0.25mm;
    thermal_spoke_width = 0.4mm;
}
```

`stitch_pitch` (a positive length, optional) joins the zone's layers with a
grid of through vias of the board's default size at that pitch. `route-board`
places them after routing and before the exact DRC and the native fill
verification, which see them like any other via: a grid site takes a via only
where the zone's net is filled on every copper layer with the via's pad inside
the fill (so clear of other nets' copper, keepouts and antipads), its drill is
at least the board's hole clearance from every other drill, and its pad is at
least the board clearance from every pad of the net. A zone on only some of the
layers, such as a surface pour at a regulator over the inner plane it feeds,
takes a via where its net is filled on each of the zone's layers and on at
least two layers in all, and where the via clears other nets' tracks, pads and
keepouts on the remaining layers. The route report's `pour_stitching` gives the
grid sites and the vias added per zone, and says why when a zone gets none. Two pours of one net joined only where pads and
routed vias happen to join them are, at radio frequencies, a parallel-plate
cavity that couples every port inside it (see
[the coupling plan](coupling-query-plan.md), section 3.1).

```copper
constraint copper_zone(GND) {
    layers = "F.Cu,B.Cu";
    stitch_pitch = 5mm;
}
```

The
`island_policy` optionally selects `remove_all`, `keep_all`, or
`remove_below_area` (the existing default, with a 10 mm² threshold). Use
`remove_all` to discard disconnected fill rather than waive native warnings.
The selected layers must exist in the chosen physical stackup. A zone declaration
does not establish electrical connectivity or fabrication readiness: its
actual fill and connected copper require later verification.

A zone may instead have an explicit regional boundary. Choose exactly one:
`x`, `y`, `width`, `height` (all typed lengths); `region` referencing a named
`placement_region`; or `polygon_mm`, a semicolon-separated string of `x,y`
coordinates in millimeters. Named regions may be declared after the zone.
`priority` is an optional nonnegative integer for overlapping zone intent.

Set `allow_same_net_hard_macro_overlap = true` to opt this host zone into
overlapping a hard macro's local zone on the same net and layer. The macro must
allow zones on that layer, and its own copper keepouts still apply; foreign-net
overlap is never permitted. This permits connected native fill but does not
combine the source zone objects or replace native refill/DRC verification.

```copper
constraint copper_zone(V3V3) {
    id = "logic-power";
    layers = "In2.Cu";
    polygon_mm = "4,4; 35,4; 35,28; 4,28";
    priority = 1;
    pad_connection = solid;
}
```

The polygon must be simple and wholly inside the board. A completely enclosed
board cutout is retained; a partially intersecting cutout is rejected because
general polygon clipping is not implemented. Nonzero `inset` currently requires
a rectangular or circular boundary. Boundary modes cannot be combined. A
regional pour does not automatically distribute power to distant pads: deferred
zone terminals must still reach prospective contacts, and native refill must
prove that all contacts actually join. Regions never authorize split reference
planes or waive current/impedance review.

Set `reserve_routing = true` to reserve a zone's polygon for its own net's
tracks on its declared layers. This boolean defaults to `false`. Foreign
tracks must remain outside the region by their half-width plus the largest
applicable board, zone or net clearance. Other layers and foreign through-vias
retain their normal routing rules; native fill supplies via antipads. The
reservation is net-aware compiler intent, not a blanket KiCad keepout, and it
does not override hard-macro ownership. Distinct-net reservations on a common
layer may neither overlap nor touch, regardless of zone priority.
Dense general-net pads on reserved regions retain their normal joint fanout
exits before plane stitching. By default, stitching first tries an existing
nearby via, including a bounded, legal track to its own zone, before adding a
new drill.
These contacts survive ordinary-routing cleanup and still require native fill
verification. Unreserved plane nets continue directly to plane stitching,
without new joint fanout.

The same region checks apply to terminal access, detailed routing, repair,
smoothing and final physical DRC. Global routing excludes unavailable planar
guide resources for each foreign net; it does not reserve the whole layer.
Enabled reservations enter physical/global fingerprints and the editor scene.
For a surface power pour, use `--stitch-surface-zones` to enable contacts from
the other side. Neither reservations nor contacts establish filled connectivity:
native refill must still prove each consumer joins its source.

Physical placement derives overlapping power-domain membership from nonzero
supply nets and active power-pin profiles. Ground is excluded. Distinct nets
remain distinct even at the same voltage. The soft source-to-load
distribution attraction is 0.25 (`--power-domain-weight` on `plan-layout` and
`route-global`, range `0..1`, `0` disables it).
Source-free rails use a consumer centroid; consumers are normalized by
component, not supply-pin count. Fixed/relative/macro constraints and escape
space remain stronger objectives. Multi-domain parts are not forced to a
geometric midpoint. Layout reports expose `power_domain_penalty_nm` and
`weighted_wire_length_nm`; raw HPWL remains separately reported.

With fanout enabled, package preflight now reserves declared plane contacts
before ordinary area routing by default. Critical routes and plane contacts
are revalidated together with ordinary escape-pattern alternatives. Use
`--no-early-plane-stitch` for an explicit late-contact comparison, or
`--early-plane-pad` to select contacts. These options never certify zone fill.
Local-contact preference is on by default for every GND pad. Use
`--no-prefer-local-ground` to restore reuse-first behavior, optionally with
`--prefer-local-ground-pad REF.PAD` to select individual exceptions.
Pads over their own non-GND distribution zone, such as an inner `V3V3` fill,
also prefer a nearby via over a longer surface route to a reusable contact.
The preference applies to eligible SMD pads outside protected hard macros;
through-hole pads already provide a plated contact. It compares a nearby legal
via with reuse of an existing contact, using surface escape length and a
small penalty for another drill or shared primary contact. A local via is not
guaranteed when no legal site exists. Native refill still has to prove the
zone connection.

`--plane-maze-step-mm` (default 0.1 mm) and `--plane-maze-budget` (default
12,000 states) bound the local surface-path fallback when cheap contact
candidates fail. A finer mesh, such as 0.025 mm, can resolve an escape missed
by the coarser search. It never reduces trace width, clearance, drill size or
source routing limits, and a successful contact still requires native refill
and DRC. The report records both controls; early and late stitching use the
same configured bounds.

A pad-scoped fabrication permission is separate from connectivity:

```copper
constraint via_in_pad(BT1.NEG) { process = "filled-capped"; }
```

The target is one semantic component pin, resolved through the part/device pin
mapping to `PadViaInPadRule` in physical IR. This initial implementation supports
only connected SMD GND lands, an inner GND zone, and the JLCPCB six-layer or
four-layer profile (JLCPCB includes filled and capped vias on six layers and
sells them as an option on four).
The only process is `filled-capped` (also the default); unsupported processes,
unknown targets, duplicate permissions and incompatible profiles
fail closed, and an unknown parameter is a compile error (`CMP134`). The plane-contact stage may use a checked centred 0.30/0.20 mm
through-via as a fallback when off-pad escape fails. The annulus must fit the
land and may not contact other lands, including same-net lands. Existing copper,
all-layer keepouts, board edges, foreign-copper and drill spacing remain checked.
This permits via-in-pad; it does not require insertion if an ordinary contact
already exists. Pad size never enables it implicitly. Signal fanout and all
unselected pads retain the no-pad-overlap default. The route report records
the filled/capped fabrication requirement; geometry alone does not order that
manufacturing process or prove filled-plane continuity.

`rows` and `columns` (positive integers, both or neither) turn the permission
into a required array, such as the thermal/ground vias of an exposed pad:

```copper
constraint via_in_pad(U1.EP) { process = "filled-capped"; rows = 3; columns = 3; }
```

The array is a centred grid of the same 0.30/0.20 mm filled/capped
through-vias inside the pad's single SMD land; columns run along the land's
own x axis, rows along its y axis. The default pitch puts the vias at the
centres of equal cells, using the smaller cell (rounded down to 0.01 mm) for
both axes, so the outer annuli keep half a cell of margin; a `pitch` length
overrides it. A pitch below the drill spacing (drill plus the board's
`minimum_hole_clearance`) or a site outside the land is rejected when the
board is lowered. The array is fixed copper, placed with hard-macro copper
before package access, critical and ordinary routing, and it is the pad's
plane contact: stitching adds no other. Every site must lie in the inner GND
zone and pass the fallback via's checks, including drill spacing between the
array's own vias; one failed site rejects the whole array, naming the pad and
the site. Route and preflight reports list each array (`via_in_pad_arrays`:
count, pitch, positions), and `via_in_pad_count` and the fabrication
requirements include its vias.

### Trace antenna synthesis

`constraint antenna(COMPONENT.PIN)` reserves a board-edge region and places a
printed antenna inside it, fed from that pin. The target is the feed pad of a
one-land antenna feed component; its net is the antenna feed net. Without a
`geometry`, lowering uses a first-order template; `copper synthesize-antenna`
tunes the geometry in a full-wave model of the board and prints the
`geometry` and `tuned_for` lines to paste back.

```copper
constraint antenna(ANT1.FEED) {
    name = "bt";                      // macro and keepout identity; default antenna:N
    x = 18mm; y = 0mm; width = 22mm; height = 6mm;
    // or region = "radio-corner";    (a named placement_region)
    // or polygon_mm = "18,0;40,0;40,6;18,6";
    ground = GND;                     // the host reference ground net
    bands = "2400 MHz-2483.5 MHz";    // LOW-HIGH with units; ';' separates bands
    max_return_loss_db = -10;         // synthesis target over every band (default -10)
    sensitivity_dbm = -95;            // receiver sensitivity at the feed, for `copper coupling` (optional)
    desense_margin_db = 6;            // how far below it a spur must stay (default 0; needs sensitivity_dbm)
    track_width = 1mm;                // default: the board's default track width
    keepout_margin = 0.5mm;           // extra component clearance around the region
    topology = auto;                  // auto | monopole | meander | inverted_f | pixel
    short = R1;                       // inverted_f: the two-land link that ties the arm to ground
    geometry = "meander height=4.6mm depth=3.1mm pitch=2mm turns=1 tail=6.2mm";
    tuned_for = "sha256:...";         // site digest the geometry was tuned for
}
```

`sensitivity_dbm` and `desense_margin_db` describe the receiver behind the
feed; they change no copper and are not in the site digest, so `tuned_for`
stays valid. `copper coupling BOARD --antenna NAME --to NET` holds every
in-band line of `NET`'s declared signal, coupled to the feed from its driver,
to `sensitivity_dbm - desense_margin_db` (`EMI-RF-DESENSE`, see
[the coupling plan](coupling-query-plan.md)); without `sensitivity_dbm` it
reports the spurs without a verdict. Both must be numbers, and a margin
without a sensitivity is a compile error.

Exactly one region form is required; the region must be a rectangle whose
one edge lies on the straight outer board perimeter while the opposite edge
faces the host ground. When both axes qualify (a corner), the longer run is
used. `ground` must name an existing net (ERC reports an unknown one). An
inverted-F needs `short`: a placed two-land component (a 0 ohm link, or a
tuning inductor) with one land on the feed net and the other on the ground
net; ERC reports an unknown one, and `topology = inverted_f` without it is a
compile error. `loop` is reserved and fails as not implemented, as do
back-side antennas and curved regions or outlines.

#### Geometry

Local coordinates run along the board edge (`u`, from the region's low end)
and across it (`v`, from the ground edge). Every geometry starts at the feed
pad, just outside the region on the ground side, with a stub up the feed's
column:

- `monopole height=H length=L`: the stub to `H`, then a run along the edge;
  `L` is the conductor length from the ground edge.
- `meander height=H depth=D pitch=P turns=N tail=T`: the stub to `H`, one
  pitch along, `N` U-shaped meanders hanging `D` below `H` with legs `P`
  apart centre to centre, then a straight `T`.
- `inverted_f height=H length=L short=S`: the stub to `H`, where the arm
  runs `L` from the short leg to its open end; the leg stands `S` before
  the feed and runs down to the link's feed land. The link is rotated so its
  feed land faces the region, and stands between the region start and the
  feed: `S` must keep both bodies and both legs clear, and may use up to a
  fifth of the region (at most 6 mm). A ground-net stub and a through via at
  the link's ground land return it to the ground plane; the via must sit in
  a ground zone.
- `pixel cell=C columns=M rows=K bits=HEX`: an `M` x `K` grid of `C` tiles,
  row-major from the ground edge, with one column centred on the feed; only
  tiles 4-connected to the tile above the feed are realized. Tiles are
  owned copper polygons, so no `F.Cu` `copper_zone` may overlap or touch the
  antenna region: draw the ground zone with a gap around it.

Lengths are millimetres with an `mm` suffix, on whole nanometres. Every
geometry must keep its copper the board clearance plus half a track inside
the region, and meander legs at least the clearance apart; a geometry that
does not fit fails with the length it needs.

#### Tuning and staleness

`tuned_for` is the site digest: a hash of every input the full-wave model
reads (outline and cutouts, stack-up thicknesses, permittivities and loss
tangents, the ground net's zones, region, frame, track width, clearance,
feed land and position, bands, target, generator version and the model
revision, which changes whenever the simulated model itself changes). When
`tuned_for` is present and differs from the current board's digest,
lowering fails and names both digests: re-run `copper synthesize-antenna`,
or remove `tuned_for` to keep the geometry as an untuned manual one.
Placements of other components, other nets and the enclosure are not in the
model and so not in the digest.

```sh
copper synthesize-antenna board.copper --antenna bt --report build/bt-antenna.json --locked --offline
copper synthesize-antenna board.copper --antenna bt --verify --locked --offline
```

The command physicalizes the board without its antenna declarations,
resolves the site, and searches in a full-wave FDTD model (the pure-Rust
`ems` solver): the length is scaled until the series resonance sits on the
band centre, then a bounded Nelder-Mead search over height and length
polishes the worst-case return loss on a coarse mesh (two cells across the
track), and the winner is verified on a mesh twice as fine with one more
length correction and the radiation efficiency from a near-to-far-field box.
`topology = pixel` runs a seeded genetic algorithm over the region's tiles
instead; an inverted-F searches height, length and the short spacing, and
is scored on its bare return loss, since the short spacing is its own
impedance knob and the matching network is only reported for it. Every candidate is scored by its worst return loss over every band
with the best two-element L-section matching network synthesized from its
simulated feed impedance, unless it already meets the target bare.
`--budget` caps coarse evaluations (default 12); `--threads` sets the
solver threads (default one per physical core: the time loop is
memory-bound, so SMT siblings only slow it); `--no-fine` skips
verification; `--verify` evaluates the declared geometry without searching.
The report (`copperscript-antenna-synthesis/v0.1`) holds the search history,
the final curve, the matching values, efficiency, assumptions and the
unresolved bench work. The model leaves out components, other nets, zone
holes, the enclosure and cables, and its matching parts are ideal: the result
is simulation evidence, not bench or regulatory evidence.

#### Lowering

Lowering generates a one-member hard macro in the `v0.5` asset contract and
binds it through the ordinary immutable binder, so placement, routing, fill
exclusion, export locking and port-continuity proof need nothing new:

- The feed component is the anchor, fixed just outside the region on the
  ground side (its pad at the board clearance from the region, its courtyard
  clear of the component keepout). A conflicting `fixed_placement` fails.
  An inverted-F's link is the second member, fixed the same way; its ground
  land is a private pad with a `plane_return` proved by the macro's via.
- The radiator is locked `F.Cu` copper: the geometry's track of
  `track_width`, and for pixel geometries one copper polygon per tile. The
  template is a monopole whose run sits on the region's centreline, totalling
  one quarter wave at the band centre scaled by the Hammerstad-Jensen
  effective permittivity of the dielectric under `F.Cu`; a stack-up without
  `er` there fails.
- The region is a protected region on every copper layer (no foreign tracks,
  vias or fill), a zone keepout with `edge_openings` for its perimeter edges,
  and a `PlacementKeepout` (both sides, expanded by `keepout_margin`) for
  other components. Other pads of the feed footprint must be unconnected.
- The feed pad is the macro's one external port; ordinary routing reaches it
  from the matching network. The macro's copper is the antenna, not a route:
  a `max_length` (or pair skew) on the feed net measures only the routed
  feed, leaving out the radiator, its feed stub and an inverted-F's short.

KiCad's DRC reports the radiator's open end as a dangling track; native
verification (`route-board --verify-plane-fill`) excludes that one finding
per antenna, by net and region, and records it as an expected open end, also
by point, net and layer (`plane_verification.expected_open_ends`), so
`copper drc FILLED --expected-open-ends ROUTE_REPORT` excuses exactly those
ends on the filled board. A
ground island that the short's via joins only through the zone fill is
proved by that refill, so an inverted-F needs native verification for a
passing route.

`metadata["antenna_synthesis"]` records each synthesis (provenance
`template`, `tuned` or `manual`, geometry, site digest, band, effective
permittivity, path, pose, region) and the macro's `source` repeats it.
Requirement verification passes an antenna declaration only when its
generated copper is present and materialized, and says so without any
return-loss, radiation, matching or regulatory claim; the macro's
`unresolved` list keeps bench tuning in the final enclosure mandatory. The
example is `examples/antenna_synthesis`; the design, validation and
remaining work are in [the research note](pcb-antenna-synthesis-research.md).

A component-scoped drill clearance is a documented exception to the board's
`minimum_hole_clearance` (mechanical `rules`, default 0.25 mm), for a vendor
land pattern that puts pads closer to the part's own non-plated holes:

```copper
constraint hole_clearance(J1) {
    clearance = 0.19mm;
    reason = "Vendor land pattern: GND pads 0.194 mm from the receptacle's own plastic locating pegs";
}
```

The target is exactly one component, local (`J1`) or a module descendant
(`OUT_PORT/J`). `clearance` (a positive length, at most the board
`minimum_hole_clearance`) and `reason` (a nonempty string) are required;
there are no other parameters besides the ownership metadata. It lowers to
`ComponentHoleClearance(reference, clearance_nm, reason)` in
`PhysicalBoard.component_hole_clearances`, sorted by reference and bound by
the physical signoff digest.

The scope is deliberately narrow. The value applies only between the copper
pads of that component's footprint and the non-plated holes of the same
footprint instance. Every other pair keeps `minimum_hole_clearance`: tracks
and vias of any net (the component's own nets included) near those holes,
other components' pads near them, and the component's pads near any other
hole. Board-owned mechanical `hole`s and slots are never covered. Routing is
unchanged: the router only adds tracks and vias, which keep the board value.

Physical DRC checks each of these pad/hole pairs against the scoped value. A
pad still below it is the usual `DRC-HOLE-CLEARANCE`; the message says it was
checked against the component's scoped `hole_clearance` and the finding
carries `required_nm` (the scoped value) and `measured_nm`. A pair that passes
only because of the scoped value is recorded in
`PhysicalDrcReport.hole_clearance_relaxations` and under
`hole_clearance_relaxations` in the report JSON: the component, the objects
(pad and hole), the pad's net, the board value it does not meet
(`required_nm`), the scoped value it meets (`relaxed_nm`), the measured
pad-copper-to-drill spacing (`measured_nm`) and the reason. The coverage
entry `component_hole_clearance` appears when any scoped rule exists. Boards
without the constraint give byte-identical reports, digests and KiCad exports.

The KiCad export keeps the board value in Board Setup and writes
`<board>.kicad_dru` beside the same-stem `.kicad_pro`, one custom rule per
component:

```
(version 1)
# Generated by CopperScript from hole_clearance constraints; do not edit.
# J1: Vendor land pattern: GND pads 0.194 mm from the receptacle's own plastic locating pegs
(rule "J1 hole clearance"
  (constraint hole_clearance (min 0.19mm))
  (condition "A.memberOfFootprint('J1') && B.memberOfFootprint('J1') && (A.Pad_Type == 'NPTH, mechanical' || B.Pad_Type == 'NPTH, mechanical')"))
```

Checked with KiCad 10 `kicad-cli pcb drc`: a matching custom
`hole_clearance` rule replaces the Board Setup value, also below it, so Board
Setup is not a floor and stays at the board value. Tracks, vias, zones and
other footprints (including exported board holes) are never members of the
footprint, so they keep the board value. The condition uses the exported
KiCad reference (`OUT_PORT/J` becomes `OUT_PORT_J`), which must be unique on
the board. KiCad silently ignores a malformed rules file, so keep the
generated file unedited beside the project. An export without scoped rules
removes a stale generated rules file of the same stem; a hand-written one is
kept. `export-manufacturing` copies the file with the project. Proxy
footprints (`--allow-proxy-footprints`) have no holes, so the constraint is
not lowered there.

Errors carry the constraint's source location. `CMP112` is a malformed
declaration (not exactly one target, a pin target, a missing or invalid
`clearance` or `reason`, an unknown parameter), `CMP113` a target that is not
a component and `CMP114` a second `hole_clearance` for one component,
including one declared inside its module. These are compile errors.
`CMP115` (the component has no footprint with non-plated holes) and `CMP116`
(`clearance` exceeds the board `minimum_hole_clearance`) need the resolved
footprint and rules, so physicalization reports them.

A component-scoped pad clearance does the same for the spacing between a
component's own pads, when its land pattern puts them closer than the routing
`clearance` of their nets:

```copper
constraint pad_clearance(J1) {
    clearance = 0.2mm;
    reason = "Vendor hole pattern: 1.46 mm pitch, so 1.25 mm pads are 0.21 mm apart";
}
```

It takes one component and the same two required parameters. It applies only
between two pads of that component; tracks, vias, zones and other components
keep the clearance of the nets. The value may not go below the board
`minimum_clearance`, and pads closer than it are still `DRC-CLEARANCE`. Pairs
that pass only because of it are listed in `pad_clearance_relaxations` of the
DRC report, with coverage entry `component_pad_clearance`. The KiCad export
adds one custom `clearance` rule per component after the net rules, naming
only the nets it relaxes. Errors are `CMP135`. The constraint states that the
spacing is acceptable; it does not show that it is safe at the working voltage.

Package escape sampling on `route-board` steps 0.5 mm, and
`--fanout-refinement-step-mm` (default 0.1 mm) sets the finer pass. Empty
coarse domains and conflicting selected escapes receive bounded finer radial
and, when enabled, two-leg alternatives against the same immutable input.
Easy pins keep their coarse choices. Refinement must be no coarser than the
initial step; equal steps disable the finer pass. Candidate counts and both
steps are reported. This remains a bounded search, not proof that an empty
domain is physically unroutable.

A pin of an ordinary net that may not change layer (`allowed_layers` with one
layer, or `max_vias = 0`) gets no via. It escapes on its own pad layer to
beyond the package collar, and the router continues from there on that layer
(CS-172); the route report lists it under `fanout.surface_escaped_pads`.

### Critical routing and qualification

`routing` profiles, not net-name heuristics, select critical geometry. The
full-vertical example explicitly declares both USB pairs on either side of its
common-mode choke. Pair members are accepted together only after exact native
geometry and connectivity checks. A rejected candidate contributes no locked
tracks/vias and does not fall back to independent D+/D- routing. Reports state
the routing `strategy` and whether a materialized candidate was rejected.
Measured candidate lengths may remain in a rejection report for diagnosis;
accepted track/via counts are zero.

Aligned terminals use a midpoint channel with 45-degree tapers. Terminals are
aligned when, at each end, the two lands sit side by side across one straight
channel on the same layer, both ends share one midpoint and the members keep
their order. The land pitch may differ from the pair pitch (width + gap) at
either or both ends, for example 0.5 mm package lands to 0.4 mm connector
lands: each land then tapers at 45 degrees onto its lane, symmetrically about
the channel centre. Tapers are uncoupled length, so they count in
`uncoupled_lengths_nm` and against `maximum_uncoupled_length`. Native DRC and
connectivity still gate the channel. Other pair geometries (for example
midpoints that need a jog) depend on coarse-guide candidates and the joint
searches and can fail preflight; joint package-access search remains necessary. Single-ended critical nets can
use bounded exact search while earlier critical copper stays immutable.
When the unified router is selected, clock and general `critical` single-net
fallbacks use that engine with their original source rules. Each fallback is
bounded to at most 16 iterations, two commit rounds and 60 seconds (or the
smaller caller limits). Pair routing retains its coupled engine; RF/power
profiles retain their existing specialized behavior.
General fanout/subset repair skips critical nets. Duplicate-land cleanup may
reuse an existing critical connection but leaves new bridges pending for the
owning critical router rather than altering pair skew or adding RF stubs.

Critical groups are routed one at a time by priority, kind and net name, and
accepted copper is immutable. A *bundle* is two or more differential (or CAN)
groups of the same kind and priority whose members each connect the same two
components, for example the data and clock lanes between a package and a
connector. A bundle is routed outermost first along the terminal row instead
of by name: each group's depth is its distance in ranks from the nearer end of
the row at both components (summed), with the lower row position at the
alphabetically first component, then the net names, breaking ties. The bundle
keeps the slots its groups held in the default order, so other groups keep
their place. A group with a different priority is not part of the bundle.

When a bundle group still fails, and a rejected candidate's first-failing gate
is a spacing finding (`DRC-CLEARANCE`, `DRC-SHORT`, `DRC-HOLE-CLEARANCE` or
`DRC-DRILL-SPACING`) against copper of an already accepted group of the same
bundle, the router tries a bounded repair: it removes that group's copper,
routes the failed group first, then routes the removed group again. Both use
the same coarse candidate, joint searches, state budget and atomic validation
as the main pass. Both are kept only when both are accepted; otherwise the
state is restored exactly. Candidates are the blocking groups in acceptance
order, one per attempt, at most 4 attempts per bundle (the
`bundle_repair_limit` argument of `route_critical_nets`; `BUNDLE_REPAIR_LIMIT`
in `copper_route::critical_bundles`). Spacing findings come from the coarse candidate
and from exact candidates. When the failed group has no spacing finding at all
(its exact searches found no candidate, as for a middle pair squeezed between
pairs routed before it), the candidates are instead its two physically nearest
accepted groups of the bundle, by the distance between the pairs' mean land
positions at both components. A repaired group keeps
its place in the report and is committed after the failed group; progress
reports it again as `started`/`finished`. The critical report's `bundles` list
gives, per bundle, the `components`, `kind`, `priority`, the `order` used,
the default `name_order`, `repair_limit`, `repairs_attempted`,
`repairs_accepted` and each repair (`failed`, `ripped_up`, `accepted`,
`reason`). `copper replay-critical` prints one line per bundle.

When the pair order of a bundle is inverted between its two components, as on
a mirrored connector pinout, some pairs must cross others. Each pair's rank at
a component is read by angle around the component's courtyard centre, starting
on the side that faces away from the other component, in one rotational sense
for both components; two pairs must cross when their order differs at the two
ends. The surface keeps a set of pairs with no crossing among them: as many
pairs that cannot change layer as possible, then as many pairs as possible
(the inner pairs, later in the bundle order, on a tie). Every other pair gets
one planned paired layer swap: a layer both members allow (and every member of
their `layer_group`), other than the terminal surface and reachable by a via;
layers next to a declared `copper_zone` come first; never the layer of another
moving pair it crosses. Moving pairs are routed first in the bundle, then
the pairs they cross, then the rest; among the surface pairs, those nearest a
moving pair along the terminal rows come first, so the pairs beside the
transition vias can step aside before the outer pairs take the room. Moving
pairs use only the paired-via search on that layer: matched vias at both ends,
return vias within `maximum_return_via_distance` or a declared shared
reference, transitions inside the pair's reserved corridor first and
transition vias inside a breakout region last. They skip the coarse candidate and the surface
search, so each member gets exactly two vias; every candidate passes the same
profile, plane and native DRC gates, and bundle repair keeps the plan. A
member whose `max_vias` is below 2, or a pair with no crossing layer left, is
reported impossible and fails without copper. A bundle with crossings has a
`crossings` list: per pair its `group`, the pairs it `crosses`, `surface`,
`layer`, `reference_planes`, `status` (`routed`, `failed` or `impossible`),
`reason` and `transitions` (`component`, each member's via centre in `vias`,
`reference` = `return_vias`, `shared_reference` or `not_required`,
`return_vias` and `shared_reference_layer`). The preflight prints one line per
crossing. Bundles without crossings route and report exactly as before
(`route_critical_nets(plan_crossings=False)` turns planning off).

Each group in the critical report records why exact pair candidates were
rejected. `rejections` counts the first-failing gate of every rejected joint
search candidate, for example `{"DRC-CLEARANCE": 4, "skew": 2}`, and
`rejection_examples` keeps at most three messages, one per gate first. The
profile gates `length_budget`, `via_budget`, `via_pairing`, `return_via`,
`skew` and `uncoupled_length` are evaluated first, then `plane_reservation`,
then native DRC, whose codes are reported verbatim. `connectivity` (the pair is
left open) counts only when no other gate failed. The counts are kept when a later candidate is accepted, appear
in the "none accepted" diagnostic, and are streamed in `route-board --progress`
`critical_group` events and preflight checkpoints.

The coarse global-guide candidate places no layer transitions for a pair with
`max_vias = 0` or a single common allowed layer. Otherwise every guide
transition (both signal vias and any return via) must clear all lands, drilled
holes, via keep-outs and the board edge, or the coarse candidate is rejected
without copper and the exact paired searches decide. When `max_skew` and
`tuning_amplitude_limit` are both set, skew beyond the limit is compensated on
the shorter member: bumps no taller than the amplitude limit, 3 × width wide
and 3 × width from each other and from the segment ends, on the axis-aligned
segments nearest the terminal or bend where the length difference arises
(segments inside a breakout region last), bulging away from the partner, with 45° corners (below; the chamfer leg is at
most the member's narrowest width). At most eight bumps are used; when they do
not fit, the geometry is unchanged and the skew gate reports it. On a board
with breakout regions the compensation aims 32 nm inside `max_skew`, because a
45° piece re-cut at a region boundary may round a nanometre differently. Tuned
candidates pass the same atomic budget and native DRC gates. In the exact
paired searches a bump must also stay out of the space held for the planned
escape of a pair not routed yet. When bumps are rejected but the path without
them passes every gate, at most two tuning proposals that see the surrounding
copper and keep-outs are tried; when neither passes, the pair is kept without
bumps, connected, with the skew warning. Without `tuning_amplitude_limit` no
bump is placed and `max_skew` is only reported.

In the staged pipeline a pair is not bumped while other nets are still to
route. The critical stage only checks that bumps of this kind could bring the
path within `max_skew`, keeps the path as it is, and notes the skew in the
pair's `assumptions`. After ordinary routing (progress phase
`length_matching`) the shorter member is lengthened clear of all finished
copper: matched to the longer one, or else by the least that meets `max_skew`.
New copper may add no DRC error, and the longer member never changes. The
`length_match` groups of those pairs are then measured again and tuned where
they still fail. A pair without room stays connected, with the skew warning.
Two cases are still tuned while routing: arc-style pairs, and local pair
contacts prepared before the search.

Tuning bumps have no 90° corners (D-PHY plan R9): each keeps its perpendicular
legs, and every corner is a 45° chamfer. For a bump of height h on track width
w, the member inside a turn gets chamfer leg c = min(w, ⌊h/4⌋, ⌊(h − d)/2⌋)
and the other member of a pair c + d, where d = ⌊(2 − √2) × lane spacing⌋ (0
for a single net). These are the offset chamfers of a coupled 45° bend, so
parallel pieces of the two lanes are never closer than the lane spacing and at
most 2 nm farther apart. Each member of a pair is inside the turn at two
corners of a bump and outside at the other two, so both gain exactly the same
length, 2h − 4(2c + d) plus four rounded 45° pieces: about
2h − 2(2 − √2)(2c + d), or 2h − 4(2 − √2)c for a single net. A bump too low
for c ≥ 1 has one 45° ramp per side. The tuners count this loss when choosing
bump counts and heights, so a pair needs more or taller bumps than with square
corners (a 0.2/0.2 mm pair gains about 63% of 2h at 1 mm height).

Once every critical group is accepted, each `length_match` group whose skew
exceeds its `max_skew` is tuned, group by group in declaration order. Tuning
works on accepted critical groups (*units*). A differential pair is one unit:
both members get the same bumps, bent together at the pair's lane spacing, so
each gains exactly the same length and the pair's own skew and `max_skew` are
unaffected. A single-ended critical net is tuned alone.
Each unit is first lengthened so that its longest group member matches the
group's longest member; when that does not fit or does not validate, by the
least length that brings its shortest member within `max_skew` (32 nm inside
it on a board with breakout regions). Bumps are no taller than the unit's
`tuning_amplitude_limit` (the smaller of a pair); a unit without one is not
tuned. They sit on straight axis-aligned runs (for a
pair, where both members are parallel at the pair spacing; where they run
parallel up to three times wider, as beside the pair's vias, both members
bulge apart over the same interval as single nets), at least
3 × width from either end of the run and 3 × width apart, and are 3 × width
wide (the outer member of a pair 3 × width + 2 × spacing), on either side of
the run. Placement rule: the room of each slot is the tallest bump, up to the
amplitude limit, whose swept area (the convex outline of the chamfered bump)
clears all other copper, lands, holes, keep-outs and the board edge by the
applicable clearance; slots outside breakout regions come first (inside one
the clearance is relaxed for the dense lands, and a bump there takes the room
the neighbouring lands' lanes need to escape), then slots with the most room,
then those farthest from the unit's terminals, then by position. The fewest bumps that
provide the length are used, at most 16 per unit (`MATCH_TUNING_BUMP_LIMIT` in
`copper_route::critical_tuning`), with levelled heights. Each tuned unit passes the same profile gates (length and via
budgets, pair skew and `maximum_uncoupled_length`) and atomic native-DRC
validation against all other copper as a routed candidate. In the coupled-length
measure, a pair bump adds up to about 3.3 lane spacings of uncoupled length per
member, so a tight `maximum_uncoupled_length` can rule tuning out.
A group's copper changes only when every unit is accepted and the group ends
within `max_skew`. Otherwise its copper and results are kept exactly as
routed, the group is reported `failed` with the reason, the critical stage
warns, and final verification reports the `DRC-LENGTH-MATCH` review warning
(requirement verification fails the group). Groups within their
limit are untouched. Groups with a member that is not connected after critical
routing (for example an ordinary net) are `incomplete` and left to final
verification. Candidate validation during critical routing does not reject a
candidate for `DRC-LENGTH-MATCH`, because group skew depends on every member
and on this tuning pass. The critical report's `match_tuning` list gives, per
group, `id`, `max_skew_nm`, `status` (`within_limit`, `tuned`, `failed` or
`incomplete`), `skew_before_nm`, `skew_after_nm`, the `members` with
`length_before_nm`, `length_after_nm` and `added_length_nm`, the number of
`bumps` and the `reason`. The `nets` entries and `lanes` table report the
tuned copper. `copper replay-critical` prints one line per group.

A unit whose rules declare `tuning_style = "serpentine"` (D-PHY plan R10)
snakes about its original line instead of bumping off it. Its pieces are first
joined into straight lines where collinear pieces of equal width meet end to
end with nothing else of the net at the joint (for example where a line was
cut at a breakout-region boundary). On a straight line, legs cross the line
perpendicular to it at a pitch of the lane width (both members and their gap)
plus the leg gap (`tuning_spacing`), on a grid centred in the run
3 × width from its ends; the *tops* between adjacent legs alternate sides,
each no higher than `tuning_amplitude_limit` off the line and at least
d + 2 nm (4 nm for a single net), so every corner has a 45° chamfer. A top of
height a adds 2a. Each leg has one corner at each end, and every member is
inside one and outside the other, so with one chamfer leg c for the whole
unit (R9's rule on every leg, and small enough to leave a straight piece on
every top) both members of a pair gain exactly 2 × (sum of heights) −
(n + 1)(f(c) + f(c + d)) from n tops, where f(k) = 2k − round(k√2), and the
pair's skew is unchanged. A top's room on its side is measured like a bump's
over its two legs, with the outline taken at the least top and largest foot
chamfer. Each line takes at most one serpentine: a window of two or more
consecutive tops with room on their sides; windows with the most capacity
come first, and the last one is trimmed to the fewest tops that add the
length. Lines without a serpentine keep one-sided bumps, and a unit whose
serpentines cannot provide the length falls back to bumps alone (also when the
length is too small for tops of that height). Serpentines and then bumps are
tried outside breakout regions first, and only then anywhere, so a serpentine
beside the lands never wins over bumps in the open run. At most 32 legs are used per
unit (`MATCH_TUNING_LEG_LIMIT`, a bump counting two); heights are levelled
across tops and bumps, and c is lowered until it suits every leg and makes the
added length exact. Adjacent legs couple, so a serpentine's delay is slightly
shorter than its length suggests; reports keep the geometric length. Units
without the property tune exactly as described above.

Bundle pairs (same two components, kind and priority) of a `length_match`
group are also tuned while the bundle routes (plan R12). Each time one of
them is accepted, every accepted pair of the bundle that is short of the
group's longest accepted member by more than `max_skew` is tuned toward it,
in acceptance order, with the same targets, geometry, gates and atomic
validation as above. A pair is thus tuned while its inner neighbours are
still unrouted, and later pairs route around its copper; the pairs routed
before the longest one are topped up as soon as it is accepted. A pair that
cannot be tuned keeps its copper and is retried only after it is re-routed or
the target grows. When a later bundle pair then finds no candidate, the
tuning added while routing is removed from the bundle and that pair is
searched once more, before any rip-up repair. The pass after all groups then
tops up what is left. The tuning target is always a measured, accepted
length: global guides are too coarse and land-to-land distances too
optimistic to predict a group's longest member, and a pair tuned past it
cannot be shortened. Groups within their limit, and bundles without a
`length_match` group, route exactly as before. When any step used a
serpentine or ran while routing, the `match_tuning` entry also has `legs` and
`units`: every step's `nets`, `stage` (`routing` or `final`), `style`
(`bumps` or `serpentine`), `added_length_nm`, `bumps`, `legs` and
`amplitudes_nm`, and its lengths and skew before tuning are those of the
copper as routed. The preflight line then lists each step and its style.

Units whose rules name the same `tuning_group` (plan R14) are bent together,
like a DDR byte lane, where each alone is hemmed in by its neighbours. Their
collinear pieces are joined into lines; a *run* is a stretch along one axis
and layer where every net of the group has one straight line, each unit's
lanes are adjacent (a pair's at its lane spacing), and the lanes span W across
it. Every lane rises the same height off its own line through every bump or
serpentine top, so every lane gains the same length; on each leg the lanes
turn one after another, each keeping its distance to the next, so for a
one-sided bump the outermost lane's interval along the run is the innermost
lane's plus 2 × W. Corners are R9's 45° chamfers for N lanes: at each end of a
leg the lane inside the turn takes chamfer leg c and each lane further out c
plus ⌊(2 − √2) × gap⌋ per gap crossed, lowered by a few nanometres where
needed so that every lane's rounded length gain is exactly equal (a pair's
skew is unchanged; a piece re-cut at a breakout-region boundary may still
round a nanometre differently). A leg must hold both corners, so a group top
is at least D + 2 nm high (D the sum of those offsets across the span; about
0.59 × W), and each leg costs every lane the same length. Room is measured
like a unit's, on the outline of the outermost lane's chamfered top together
with the innermost lane's feet, against all other copper; bumps keep the
innermost lane 3 × width wide and 3 × width from each other and from the run's
ends, on the densest grid, centred in the run or shifted along it in steps of
at least 3 × width (most room first, then farthest from the terminals). Where
every member declares `tuning_style = "serpentine"`, tops lie at a pitch of W
+ width + `tuning_spacing` and alternate sides where both sides have room,
else the group takes one-sided bumps. Heights are levelled, no taller than the
smallest `tuning_amplitude_limit` of the members. The group adds what the unit
nearest the group's longest member needs to match it, so no unit overshoots,
else the least that brings one unit within `max_skew`; each unit's remainder
is then topped up on its own as above. A group is tuned as soon as all its
units are accepted in one bundle (until then its pairs wait) and again in the
final pass, each step with the profile gates of every unit and one atomic
native-DRC validation; later pairs route around it. When a unit of a group
tuned while routing is re-routed, the others return to their copper as routed
and the group is tuned again. A group that does not fit leaves the copper
unchanged, and its units are tuned one by one instead. Each group step is a
`units` entry with `group` and `lanes` (the nets across the run, in order),
and the `match_tuning` entry gains `tuning_groups`: per group its `name`,
`nets`, `status` (`tuned`, `failed`, `within_limit` or `incomplete`) and
`reason`, which for a group that does not fit gives the longest run against
the run a group bump needs, the amplitude against the least group height, or
the room on each side. The preflight line names each group step and every
group that was not tuned.

The critical report also has a `lanes` table with one row per critical net:
`routed_length_nm`, `layer_lengths_nm`, `layers` in stack-up order and the net's
own `via_count` (return vias count for their reference net). When the board
declares a physical stack-up, `estimated_delay_ps` is a quasi-TEM screening
estimate (`delay_evidence_grade: "screening"`), never sign-off. Outer layers use
the Hammerstad-Jensen microstrip effective permittivity of the inward dielectric
and the net's dominant width. Inner layers use the thickness-weighted
permittivity of both adjacent dielectrics. Via barrels are excluded. Without a
stack-up the delay is `null` with `delay_reason: "no stack-up declared"`.
`copper replay-critical` also prints one line per lane.

The `route-board` report's `critical_lane_review` section reviews the exported
copper of the critical nets against common layout guidance; the critical
preflight report has the same section for its critical copper. It changes no
copper. `nets` has one entry per critical net: its `lanes` row, `partner`,
`breakout` (the rule declares breakout properties), `spacing`, coupling and
`bends`. `spacing` is the least edge-to-edge distance from the net's tracks and
vias to another net's tracks, vias and pads on a shared layer, for its copper
`inside_breakout` (in one of its own breakout regions) and `outside_breakout`,
each against `critical` neighbours (a non-general rule) and `signal`
neighbours (all other nets). A minimum names the `neighbour`, `object`
(`track`, `via` or `pad`, with the `pad`), `layer` and `at_nm`, the nearest
point of the net's centreline; `null` means nothing within `search_radius_nm`
(1 mm). The pair partner, pads without a net and nets that own a `copper_zone`
(`ignored_zone_nets`) are ignored. For pair members, `coupled_length_nm` is the
track length outside the net's breakout regions that lies closer than
`coupling_threshold_nm` (2 × `pair_gap`), edge to edge, to copper of another
critical pair (`coupled_nets`). `bends` gives the `sharpest_degrees` direction
change where exactly two of the net's tracks meet on one layer, and each bend
over 45° (`sharp`). `pairs` gives each pair's `lengths_nm`, `skew_nm`,
`max_skew_nm` (the smaller member value) and `status` (`pass`, `fail`,
`no_limit` or `incomplete`); `match_groups` gives each `length_match` group's
member lengths, `skew_nm`, `max_skew_nm`, `status` and `tuning_status`. With
critical nets, both commands print one line with the outside-breakout minima
and the total coupled length:

```text
CRITICAL LANES: 5 nets; pairs=2, worst skew=0.800 mm, over max_skew=1; match groups=1, over max_skew=0; min spacing outside breakout: critical=0.300 mm (A_N to B_P), signal=0.507 mm (A_P to S); coupled length=20.763 mm; bends>45deg=2 (sharpest 90.0 deg)
```

An impedance target is not proof that the provisional width/gap meets it.
Missing stackup/field-solver evidence stays an explicit assumption. Nordic's
chip-side matching connection is not labelled a generic 50-ohm RF feed; its
multi-terminal antenna/matching network remains unqualified critical geometry.
The prototype does not yet certify matching-network topology or reference
layout, RF isolation, antenna keepouts, or the continuous return path.

### Signal-integrity routing intent

These routing properties describe D-PHY-style intent. All are optional; none
adds a limit the source does not declare.

```copper
constraint routing(CSI_SRC_CKP) {
    kind = differential; partner = CSI_SRC_CKN;
    width = 0.14mm; pair_gap = 0.26mm; clearance = 0.52mm;
    allowed_layers = "F.Cu"; max_vias = 0;
    target_impedance_ohms = 100;          // differential target for a pair
    target_single_ended_ohms = 50;        // each member's single-ended target
    impedance_tolerance_percent = 15;     // default 10
    layer_group = "csi-src";              // clock and data on the same layers
    breakout_length = 1.2mm;              // breakout region around terminal pads
    breakout_width = 0.12mm;
    breakout_gap = 0.2mm;
    breakout_clearance = 0.15mm;
}

constraint length_match(CSI_SRC_CKP, CSI_SRC_CKN, CSI_SRC_DA0P, CSI_SRC_DA0N) {
    id = "csi-src-lanes";
    max_skew = 1.5mm;
}
```

- `target_impedance_ohms` is the **differential** target on a `differential`
  or `can_bus` rule and the single-ended target on any other kind.
  `target_single_ended_ohms` (positive integer) adds the single-ended target
  of each pair member; on a single-ended rule it must agree with
  `target_impedance_ohms` when both are given.
- `impedance_tolerance_percent` (number, greater than 0 and below 100,
  default 10) applies to both targets and requires one of them.
- `layer_group` (nonempty name) groups nets that should route on the same
  layers, such as a D-PHY clock and its data lanes.
- `breakout_length`, `breakout_width`, `breakout_gap` and
  `breakout_clearance` (positive lengths) describe the pin-field breakout:
  within `breakout_length` of a terminal pad, the breakout values replace
  `width`, `pair_gap` and `clearance`. Breakout values may only relax the
  profile, never tighten it: `breakout_width` may not exceed `width` (or the
  board default track width), `breakout_gap` requires and may not exceed
  `pair_gap`, and `breakout_clearance` may not exceed `clearance` (or the
  board minimum clearance). Width and clearance may not go below the board
  minimum track width and clearance. `breakout_length` is required with any
  other breakout value and is meaningless alone. The router, its clearance
  checks and physical DRC apply them as described under
  [breakout regions](#breakout-regions).
- `tuning_style` is `"bumps"` (the default: one-sided bumps) or
  `"serpentine"` (S-shaped legs on both sides of the line, where both sides
  have room) for `length_match` tuning; both members of a pair must agree.
  `tuning_spacing` (a positive length, only with `"serpentine"`) is the least
  edge gap between adjacent legs, by default the larger of 3 × `width` and
  `clearance`. `tuning_amplitude_limit` stays the largest excursion on each
  side of the original line. Intra-pair skew compensation keeps one-sided
  bumps either way.
- `tuning_group` (nonempty name, critical kinds only) tunes adjacent units of
  one `length_match` group together: every lane bends through the same bumps
  or serpentine (see [critical routing](#critical-routing-and-qualification)).
  Every net with the property must belong to a `length_match` group, all nets
  of one tuning group to the same one, and both members of a pair must name
  the same tuning group.
- `length_match(NET, NET, ...)` lowers to `NetMatchGroup(id, nets,
  max_skew_nm)` on the physical board. It needs at least two distinct nets
  (not pins), each existing net may belong to only one group, and
  `max_skew` (a positive length) is the only parameter besides the ownership
  metadata. A group without `id` is named `length_match:<index>`. A member's
  length is its total routed track length plus, for each of its vias, the
  depth between the outermost copper layers its tracks end on there (from the
  declared stack-up, else the layers spread evenly over the board thickness),
  and the group skew is the longest minus the shortest member. Once every member
  net is connected, a skew above `max_skew` is the DRC review warning
  `DRC-LENGTH-MATCH` (requirement verification fails it); before that the
  group is reported as incomplete. The
  critical router tunes critically routed members toward the group's longest
  member (see [critical routing](#critical-routing-and-qualification)).

Invalid values fail with source locations (`CMP110` for routing properties,
`CMP111` for `length_match`); semantic errors found while lowering (unknown
nets, a net in two groups, duplicate group ids) carry the constraint's
location, and `CMP117` with the routing constraint's location marks a
`tuning_group` outside any `length_match` group, one spanning two of them,
or pair members that disagree.

### Arched corners

```copper
constraint routing(RF_FEED) { kind = rf_feed; width = 0.3mm; corner_style = "arc"; corner_radius = 1mm; }
constraint routing(LVDS_P) {
    kind = differential; partner = LVDS_N; width = 0.1mm; pair_gap = 0.1mm;
    corner_style = "arc"; corner_radius = 0.3mm; tuning_style = "serpentine"; tuning_amplitude_limit = 1mm;
}
```

- `corner_style` is `"octilinear"` (the default: 45° chamfers where the
  router can place them) or `"arc"`. After routing, smoothing, tuning and
  cleanup, the arc-corner stage replaces every corner of an arc-style net
  where exactly two of its tracks of one layer and width meet, away from
  vias, lands and immutable macro copper, by a circular arc tangent to both
  legs. KiCad receives native `(arc ...)` tracks.
- `corner_radius` (a positive length, only with `"arc"`) is the arc radius,
  by default three times the net's routing width. Where a piece between two
  corners cannot hold both tangents (r·tan(θ/2) each), the larger radii on
  that piece come down to a common level that fits; a corner whose legs
  cannot hold half the width keeps its octilinear shape. Consecutive corners
  that turn the same way, such as the two 45° corners of a chamfer, form one
  compound turn of at most 90° when an arc of the radius tangent to the
  outer legs swallows the pieces between them, so a chamfered 90° bend
  becomes one quarter circle and a chamfered U-turn two; a compound turn
  that does not fit or is refused is arched corner by corner. Both members
  of a pair must declare the same `corner_style` and `corner_radius`; the
  member inside a turn takes the radius and its partner the radius plus the
  lane spacing, so the pair stays concentric and keeps its gap. A pair
  member's compound turn needs its partner's. Where the legs are too short
  for concentric arcs, the outside member first gives up its extra radius,
  down to equal arcs (translates of each other, which keep the pair's skew),
  and only then does the radius shrink; the gap never narrows and widens
  mid-turn by at most 1/cos(θ/2) − 1 (8 % at 45°, 41 % at 90°). A member
  turning alone takes its own radius.
- An arc is emitted only when its copper is clear of foreign copper,
  keep-outs, macro regions, routing reservations and the board edge by the
  clearance plus 2 nm, with breakout values inside breakout regions as the
  exact DRC applies them (the partner's copper keeps its gap by
  construction). A refused corner keeps its octilinear shape, as does one
  blocked by a via or land. The route report's `arc_corners` entry counts the arcs and lists
  every retained corner with its reason; `summary.copper.arcs` counts them
  and `track_length_mm` includes their length. The stage is the last change
  to the copper before the exact DRC and the native checks, so KiCad sees
  the arcs; a net the filled-copper feedback loop reroutes afterwards loses
  its arcs (its new copper is octilinear).
- Arc-style nets are routed and tuned exactly as octilinear ones (45°
  route chamfers, chamfered bumps and serpentines); the stage only rounds
  their corners, so arching never makes a corner sharper. One difference:
  both members of an arc-style pair take the same chamfers on bumps and
  serpentines (octilinear pairs widen the outside member's by the lane
  spacing), so every right-angle turn of a tuning feature becomes one arc
  per member and the chamfers stay skew-neutral if the stage refuses one. Lengths count an
  arc at radius × sweep: length-match and pair-skew tuning of arc-style nets
  measure every unit as arched, and a step may gain up to 4 nm beyond its
  even target. `tuning_group` requires octilinear corners. The final `DRC-LENGTH-MATCH` check measures the emitted copper,
  so a corner the stage refused shows up there.
- Exact DRC measures arc distances in floating point from the exact centre
  of the three stored points and reports a violation when a distance falls
  more than 8 nm short (the rounding of those points moves a circle by a few
  nanometres); board-edge checks use the inscribed chord chain widened by its
  sagitta, which is conservative. A `DRC-ARC-GEOMETRY` error marks an arc
  whose points are collinear or span more than 180°.

Invalid values fail with `CMP110` (`corner_style` outside the two names,
`corner_radius` without `"arc"`, `tuning_group` with `"arc"`), and pair
members that disagree on corner style or radius fail when the board is
physicalized.

### Via fences

```copper
constraint routing(RF_OUT) {
    kind = rf_feed; width = 0.36mm; clearance = 0.2mm; allowed_layers = "F.Cu"; max_vias = 0;
    corner_style = "arc"; corner_radius = 3mm;
    via_fence_pitch = 1mm;
}
constraint copper_zone(GND) { layers = "F.Cu,In1.Cu,In2.Cu,B.Cu"; pad_connection = solid; }
```

- `via_fence_pitch` (a positive length) asks for a row of ground vias along
  both sides of the net's routed copper: the shielding of a grounded
  coplanar line. The pours beside a surface trace act as its side grounds
  only while they are tied to the plane below; a row of vias along each pour
  edge does that and keeps the field of one line from reaching the next.
  Keep the pitch below about a tenth of the wavelength in the board at the
  highest frequency (10 GHz in FR-4 is about 14 mm, so 1 mm is ample).
  A pitch below one via pad plus the board clearance is raised to that.
- `via_fence_gap` (a positive length, only with `via_fence_pitch`) is the
  distance from the track's edge to the edge of the via pads. The default is
  the clearance the pour keeps from the net (the rule's `clearance`, else
  the board minimum) plus 0.05 mm, the closest the vias can stand while their
  pads stay inside the pour.
- `route-board` places the fence after the arc-corner stage and before pour
  stitching (`stitch_pitch`), so it follows the final copper: a parallel
  line beside a track, a concentric arc beside an arc, and an arc around a
  joint where two pieces meet at an angle. Where a side would come closer
  than its distance to another piece of the same net (inside a sharp
  corner, at a branch), that part of the side is left out. A side also ends
  beside a land of the net itself, where the track runs into its own pad.
- Vias are through vias of the board's default size. Along each side the
  first legal position takes one, then the next legal position at least a
  pitch further along, so a blocked stretch costs only its own length. A
  position is legal where the fence net is filled on every copper layer with
  the whole via pad inside the fill (which keeps it clear of other nets'
  copper, keep-outs and antipads), the drill keeps the board's hole
  clearance from every other drill, the pad keeps the board clearance from
  every pad of the fence net, and the centre is at least a via pad plus the
  board clearance from every other fence via.
- A through via of the fence net that already stands within a via pad of a
  side, such as a plane contact the router placed beside a package, is part
  of the fence: the pitch counts on from it.
- The fence net is the rule's `return_via_net` when it declares one. Without
  it, every net that has a `copper_zone` on every copper layer is tried, in
  the order of the zones; a board with one ground poured on all layers needs
  no declaration. A net with no such pour gets no fence, and the report says
  why.
- The route report's `via_fences` lists, per net, the `fence_nets`,
  `pitch_nm`, `gap_nm`, the fenced `length_nm`, `vias_added`, `vias_reused` (vias that already stood on
  a side),
  `largest_opening_nm` (the longest stretch of one side without a via,
  between two vias or from a via to the end of the side; hold it against the
  wavelength), `largest_opening_ends_nm` (the two ends of that stretch, for
  `copper view --window`) and `skipped`. The exact DRC and the native fill verification
  see the vias like any other. The fence does not reserve room while the
  board is routed: other copper that already stands where a via would go
  leaves an opening there, which `largest_opening_nm` shows.

Invalid values fail with `CMP110` (a length that is not positive,
`via_fence_gap` without `via_fence_pitch`).

### Breakout regions

A breakout region lets a pair leave a fine-pitch pin field (a 0.4–0.5 mm
pitch package or connector) with small spacing while the channel beyond keeps
the full clearance, and lets a wide ordinary net reach such pins. The
routers, the routing clearance checks and physical DRC share one definition:

- **Region.** Every land of every pad on the net is a terminal land. Its
  region is every point within `breakout_length` of the land's copper
  outline: straight-line distance in plan view, the same on every copper
  layer. A point on the land is at distance 0, so the length counts from the
  land's edge, not its centre. The region is the land swept by
  `breakout_length`, so it is convex.
- **Inside.** Copper is inside when its whole centreline is inside one
  terminal land's region: both ends of a track segment, the centre of a via,
  every vertex of a pad outline. Each pad of the net is inside its own region.
  A segment that crosses the boundary is outside and keeps the normal values.
  The router cuts its tracks at the boundary instead: an octilinear segment is
  cut at its last whole-nanometre step inside, so the outside piece starts on
  the region's edge. Segments in other directions are not cut.
- **Values.** Inside, the net's copper uses `breakout_width` as its minimum
  width, `breakout_clearance` toward foreign copper and `breakout_gap` toward
  its partner. Outside, `width`, `clearance` and `pair_gap` apply to every
  foreign object. An undeclared breakout value leaves the normal one in
  force. Two objects of different nets keep the larger of the two nets'
  values and the board minimum clearance, each net's value taken at its own
  copper. A lane inside its region still keeps another net's normal
  clearance from that net's copper outside its region.
- **Pair members.** When either member of a pair declares breakout
  properties, the members are spaced by `pair_gap` (`breakout_gap` inside a
  region) instead of `clearance`. The channel clearance can then exceed the
  gap, for example `pair_gap = 0.26mm; clearance = 0.52mm`. A pair without
  breakout properties keeps `clearance` between its members as before. Each
  member contributes its own values, so declare the same breakout values on
  both. Matched transition vias of such a pair are spaced by the via size plus
  the larger of `pair_gap` and the clearance.
- **Router.** The critical pair candidates (coarse, aligned, joint, paired-via
  and shortcut proposals) and the single-ended guide candidate cut their
  tracks at the region boundary. Pieces inside carry `breakout_width`, a
  neck-down at the land; the rest keeps `width`. The coupled channel keeps its
  `width + pair_gap` pitch. Inside a region the members may come as close as
  `breakout_gap`, for example on a taper from narrow-pitch lands. Every
  routing clearance query (pad access, fan-out, the pair search, the detailed
  router) applies the region values to copper inside a region; a queried
  segment that crosses the boundary is outside. Global-routing demand still
  uses `clearance`.
- **Ordinary nets.** A `general` net with breakout properties necks down
  too, so a wide rail stays wide in the open field and narrows at
  fine-pitch pins. For example, `width = 0.4mm; breakout_width = 0.2mm;
  breakout_length = 1mm` lets a supply rail reach the middle pin of a
  0.4 mm-pitch row, where no 0.4 mm track fits between the neighbouring
  lands. The detailed router's search edges and line-of-sight shortcuts,
  pad access paths (including fan-out lead-ins and package escapes) and the
  global router's pin access are each checked as their pieces, cut at the
  region boundary: `breakout_width` and `breakout_clearance` inside, `width`
  and `clearance` outside. The router emits exactly those pieces. Straight
  runs merge only when the result stays outside every region or inside one,
  and a necked corner is chamfered only inside its region. After stub
  pruning and the release of unused escapes the changed copper is cut
  again, unless narrowing would split the net. Route smoothing checks and
  emits its new segments as pieces, with width changes as anchors. A necked
  piece is thus always inside a region, and copper outside always has
  `width`. Global-routing demand and the package-escape maze keep `width`.
  Nets without breakout properties route exactly as before.
- **DRC.** Track width, copper spacing (tracks, vias, pads) and zone-fill
  spacing apply the breakout values only to copper inside its region, and the
  pair gap between the members of a breakout pair. A violation is the usual
  `DRC-TRACK-WIDTH`, `DRC-CLEARANCE` or `DRC-SHORT`; between pair members the
  message names the `pair gap`. A check that passes only because of a breakout
  value is recorded in `PhysicalDrcReport.breakout_relaxations` and under
  `breakout_relaxations` in the report JSON. Each entry gives the check
  (`track_width`, `clearance` or `pair_gap`), objects, nets and layers; the
  normal value it does not meet (`required_nm`), the breakout value it meets
  (`relaxed_nm`) and the measured width or copper-to-copper spacing
  (`measured_nm`, `null` for zone fills); and, for each relaxed net, the
  terminal land whose region holds its copper and the breakout length. For
  example, a 0.2 mm gap from a lane to a neighbouring land lists the lane's
  net, `pad:U1.3:2` and `1000000`. The coverage entry `breakout_regions`
  appears when any rule declares breakout properties. Boards without breakout
  properties give byte-identical reports.

### Signal-integrity screening

`copper si-check BOARD [--locked] [--offline] [--layers N] [--fab-profile P]
[--footprint-root R] [--allow-proxy-footprints] [--json]` physicalizes the
board and runs the pre-route screening below, then summarises the
`length_match` groups and layer groups. It prints one line per estimate and
warning (or deterministic JSON with `--json`, schema
`copperscript-si-check/v0.1`) and exits 0 when it reports only warnings; a
compile or physicalization error exits 2. Every result is screening evidence
(`EvidenceGrade.SCREENING`), never sign-off: confirm impedance with the
fabricator's calculator or a field solver and record it in
`impedance_evidence_digest`.

- **Impedance (`SI-IMPEDANCE`, `SI-NO-STACKUP`).** For every rule with an
  impedance target, on every allowed layer (all copper layers when
  `allowed_layers` is empty), the declared stack-up gives the line geometry.
  Outer layers are microstrip over the adjacent dielectric: Hammerstad
  single-ended impedance and IPC-2141A edge coupling,
  `Zdiff = 2·Z0·(1 − 0.48·e^(−0.96·s/h))`. Inner layers are stripline between
  the dielectrics above and below: the IPC-2141A symmetric stripline, or the
  offset stripline (two symmetric lines in parallel) when the heights differ,
  with `Zdiff = 2·Z0·(1 − 0.347·e^(−2.9·s/b))`. Stripline permittivity is the
  thickness-weighted mean of both dielectrics. Width defaults to the board
  default track width. An estimate outside `target ± tolerance` is the
  warning `SI-IMPEDANCE`; a target without a declared stack-up is
  `SI-NO-STACKUP`. For example, JLCPCB's six-layer outer layer (0.10 mm
  prepreg, εr 4.1, 0.035 mm copper) with 0.14 mm width and 0.26 mm gap screens
  to about 99.7 Ω differential and 51.9 Ω single-ended.
- **Lands on controlled lines (`SI-PAD-IMPEDANCE`).** A land much wider than
  its line is a capacitor to the plane under it. Every surface land of a net
  with an impedance target is taken as a short microstrip over the nearest
  `copper_zone` that reaches under its centre and is not removed there by a
  `copper_keepout` with `block_zones`. The report gives its impedance, the
  capacitance beyond the line's own and the frequency at which the land alone
  reflects 10 % (20 dB return loss). Lands that do so below 6 GHz are listed,
  below 1 GHz they are warnings; whether it matters depends on the signal.
  Positions are those of the physicalized board, so repeat it with `--run`.
  For example, a 1.5 x 4.25 mm connector land 0.1 mm over a plane is about
  10 Ω and 2.6 pF too much, and reflects 10 % at 0.24 GHz. Through-hole pads,
  balls' vias and coplanar ground beside the land are not included.
- **Reference planes (`SI-NO-REFERENCE-PLANE`).** A `differential`, `clock`
  or `rf_feed` rule that allows a layer with no `copper_zone` on an adjacent
  copper layer is warned about. Whether the plane is continuous under the
  route is checked after a fill: `signal_integrity.return_path_report` runs
  `engineering.return_path_continuity` for every critical net of a board with
  normalized zone fills and returns the covered fraction and the uncovered
  track segments. The reference is the rule's `return_via_net`, otherwise
  every zone net.
- **Final-copper impedance (route-stage requirements).** After routing, the
  requirement verifier of `route-board` screens a single-ended rule's
  `target_impedance_ohms`/`target_single_ended_ohms` on the copper that was
  built rather than on the rule: every routed track and arc chord of the net
  at its own width and on its own layer, with the closed forms above, against
  `target ± impedance_tolerance_percent` (default 10). Copper of a synthesized
  antenna and breakout necks (copper narrower than the rule's width inside its
  declared breakout region) are exempt; line-width copper beside a pad is
  screened. `route-board` fills the zones of the final board natively when a
  rule declares an impedance target, and a piece counts only where that fill
  puts reference copper (the rule's `return_via_net`, otherwise any zone net)
  on each plane layer the closed form assumes, under the conductor and 3 H
  (the dielectric height) each side of it, and no zone fill on the piece's own
  layer lies within that window. The requirement fails when such a piece's
  estimate is outside the tolerance, is blocked with the reason when any
  piece cannot be screened (no declared stack-up, a dielectric not bounded by
  copper, no fill, missing or partial reference copper, coplanar zone copper,
  or a differential target, whose coupled geometry is not established from
  final copper), and passes otherwise. Its measurements give, per layer and
  width, the length, estimate, target and tolerance, and per layer the
  reference layers and the uncovered and coplanar lengths. A pass is a 2D
  closed-form screening estimate: it ignores solder mask, roughness, weave,
  etch profile, pads and tracks of other nets beside the trace and frequency,
  and is neither the fabricator's impedance control nor RF qualification.
- **Impedance of the routed lines (`si-check BOARD --run RUN`).** Instead of the
  screening before routing, cuts every net and pair with an impedance target
  across every 0.25 mm of its final copper and solves each distinct
  cross-section with the 2D field solver of `copper-extract`: ground pours
  beside the line, partial or missing planes, the partner's real gap and
  breakout necks are in it. The rules are read from `BOARD`, the copper from
  the run. It prints per line the length outside the tolerance and its longest
  connected stretch, the impedance per layer, the length without its pair, the
  length whose nearest plane is missing under the track, and the distance from
  each via to the nearest via of the return net. `--solder-mask
  COPPER,LAMINATE,ER` (such as `0.015,0.03,3.8`) adds solder mask over the outer
  layers; it lowers a line over a thin dielectric by about 7 %, so give it when
  the board has one. `--json` writes `copperscript-routed-impedance/v0.1` with
  every station. All other copper counts as ground; pads, via barrels, etch
  profile, roughness and dispersion are not modelled. It is screening evidence
  and changes no requirement verdict.
- **Layer groups (`SI-LAYER-GROUP`, `SI-LAYER-GROUP-SPLIT`).** Before
  routing, members of one `layer_group` that allow different layer sets (or
  a group with a single member) are warned about. After routing,
  `signal_integrity.layer_group_report` lists each member's routed layers and
  main layer (the layer with the most track length) and warns when members'
  main runs differ.

### EMI screening

`copper emi-check BOARD [--locked] [--offline] [--layers N] [--fab-profile P]
[--footprint-root R] [--allow-proxy-footprints] [--run RUN] [--plot-spectrum OUT.svg]
[--plot-field OUT.svg [--field-height MM]] [--plot-impedance OUT.svg] [--plot-current OUT.svg (needs --extract)]
[--plot-summary OUT.svg]
[--fullwave [--fullwave-fidelity coarse|fine]
[--fullwave-budget SECONDS] [--fullwave-margin MM] [--fullwave-single-mesh] [--fullwave-zone-outline]]
[--extract [--extract-budget FILAMENTS] [--extract-margin MM] [--extract-cell MM]
[--extract-single-mesh] [--extract-no-switch-bar]] [--verbose] [--json]`
physicalizes the board like `si-check` and screens every switching cell of the
EMI model (`copper query BOARD emi`; see [the EMI specification](emi-noise-analysis.md))
for `EMI-HOT-LOOP`, `EMI-SWITCH-NODE` and `EMI-PROXIMITY`, applies `emi_accept`
constraints (`EMI-ACCEPT-UNUSED` for a stale one) and lists what it could not
measure as coverage. It prints a compact report (one line of at most 110
characters per finding, grouped by cell, signal and pair, and cable connector, then
the checks that did not run), the full text with `--verbose`, or JSON
(`copperscript-emi-check/v0.1`), and always exits 0
when the board loads. Every result is screening evidence, and margins against an
`emission` standard are never a pass or a fail. No accuracy figure is claimed:
the closed forms, the circuit solver and the receiver emulation are checked against
hand calculations and analytic cases, and no estimate has been correlated with a
measurement (`limits.validation`). What an estimate leaves out is stated with it in
three separate parts: `estimate.numerical_sensitivity` (`null` for a closed form;
the full-wave model reports its mesh sensitivity in `measures.fullwave`),
the parameter band that rule-of-thumb defaults open (`band_db`, `basis`), and
`estimate.not_modelled`, the named mechanisms the estimate does not contain. Cells whose roles come from the structural
fallback are marked `inferred`. A four-switch buck-boost cell
(`topology = buck_boost`) gets an `input loop` and an `output loop` finding;
the output pins are the controller's `VOUT*` pins. Among a cell's hot
capacitors one that declares `decouples` of a hot-supply pin is preferred.

For each `buck` cell it also predicts the conducted emission at the input
(`EMI-CONDUCTED`, 150 kHz to 30 MHz, dBuV at a 50 uH V-network, differential
mode only; common mode is not modelled) of a fixed-frequency buck in continuous conduction, from the declared
supply voltages of the hot-supply and output nets, the switching frequency and one of two scenarios named in
`measures.scenario`. `declared_operating_point`: the converter's component declares `load_current`, and the input
current is a ramp from `I_out - dI/2` to `I_out + dI/2` during the on-time (zero in the off-time),
`dI = (Vin - Vout) D / (L f)` with the value of the power inductor on the switch net (when it cannot be read, a
ripple of 0.2, 0.3 and 0.4 x the load current, tagged `rule_of_thumb_ripple`); the switch pin's `current_peak` then
appears as a secondary worst case, `measures.secondary_scenario`. The hot-loop estimates of the same cell
(`EMI-HOT-LOOP` radiated field, stored energy and overshoot, and the near-field map) use the same scenario
(`measures.scenario`, `operating_point` and `loop_current` of the hot-loop finding; tags `scenario_declared_operating_point`
or `scenario_current_limit`): the field of a declared point is the exact harmonic lines of the high-side switch current,
the stored energy and overshoot are figured at the turn-off current `I_out + dI/2` (the turn-on valley and the current
limit also given), and the map draws that current. Radiated findings are ordered by their headline level in dBuV/m, each in
its own cell's scenario, and `limits.notes` says so when a board holds both scenarios. A declared point with `I_out < dI/2` is
discontinuous conduction, pulse skipping or forced-PWM light-load operation, which the model does not cover: the
finding says so (`measures.operating_point.status = outside_model`, tag `operating_point_outside_model`) and the current-limit
scenario is the only one. `current_limit`: no operating point is declared, and the switch pin's `current_peak` is the amplitude of
a flat-top pulse, a worst case that bounds operation and is not a prediction of it (tag `worst_case_current`; declare
`load_current` on the component to give the cell an operating point). The current commutation time is the switch pin's
`current_rise_time`/`current_fall_time`, else the voltage edge stands in for it (tag `current_edge_from_voltage_edge`),
and drives the conducted spectrum and the hot-loop radiated estimate; the voltage edge (`rise_time`/`fall_time`,
`slew_rate`) keeps the switch-node common-mode score and the ringing. Every capacitor of the hot net and of the supply side of a
recognised series input filter (one inductor or ferrite between the hot-supply net and an upstream net with capacitors to
the hot return) is its own branch with its ESR and ESL (the part's `esr`/`esl`/`self_resonance`, else package defaults tagged
`default_capacitor_parasitics`) and, for the capacitors other than the hot capacitor, an estimated connection
inductance (tag `estimated_connection_inductance`); the hot-loop inductance sits between the converter and the hot
capacitor's node and does not change the level at the LISN. A ceramic capacitor's DC-bias loss is a package rule of thumb
(tag `rule_of_thumb_dc_bias`) unless its component declares `capacitance_at_bias`. The finding reports, per capacitor, which
values were declared and which defaulted, the capacitor with the largest share of the ripple current at the fundamental and at the worst
harmonic (a ratio |I_branch| / |I_source| of complex-current magnitudes, not a partition: the ratios can add to more than
100 %), and every anti-resonance of the input network between 150 kHz and 30 MHz (`measures.capacitor_branches`,
`largest_current_share_*`, `anti_resonances`, each with its height over the best single capacitor branch); only one that
raises a reported harmonic at the LISN by at least 6 dB over that reference is tagged `anti_resonance_in_band` and named in the
headline. A missing edge time
becomes a default slew band (3 V/ns nominal, 10 V/ns fast, 1 V/ns slow on the
hot-supply voltage, tagged `rule_of_thumb_edge`) and every harmonic to 30 MHz
is reported with `low_dbuv` and `high_dbuv`; the headline and the margin use
the high end. The radiated estimates (`EMI-HOT-LOOP`, `EMI-SWITCH-NODE`) use
the same band: the nominal level with `band_db` `[slow, fast]` and the margin
from the fast bound. Other missing inputs skip the prediction with the reason
as coverage. With a `cispr32_class_a` or `cispr32_class_b` `emission`
constraint the worst harmonic carries a margin to the quasi-peak and average
lines, but only where the levels are detector readings: `measures.detector_applicability`
is `isolated_lines` when the switching frequency is one constant value and the harmonic
spacing exceeds twice the receiver bandwidth (9 kHz in Band B), each harmonic then being an
isolated line with peak = quasi-peak = average. When the spacing is too small but the frequency is one constant value it is
`receiver_emulation`: at most 48 harmonics (the least-margin ones, the highest ones and a spread over the band, stated in
`measures.receiver_emulation.selection_rule`) are run through a time-domain receiver model of the periodic waveform, with
the Gaussian IF filter of each CISPR band and quasi-peak time constants remembered from CISPR 16-1-1 and unverified; only
those harmonics carry `limit_qp`, `limit_avg`, margins and a `receiver` object with the peak, quasi-peak and average
readings, the finding stays `conducted_emission` tagged `detector_receiver_emulation`, `margins_scope` is
`evaluated_harmonics_only`, and the other harmonics are line amplitudes. Otherwise it is `not_applicable` (with
`detector_reason` and the per-band `detector_bands`): the part
declares `switching_frequency_min`/`_max` without the component fixing the frequency. The
finding is then `conducted_line_amplitude` instead of `conducted_emission`, tagged
`detector_not_applicable` and `line_amplitudes_only`, the levels are line amplitudes and are
not detector readings, and no limit, margin or `EMI-CONDUCTED` wording about a limit is
produced (`limit_qp`, `limit_avg` and the margins are `null`; `--plot-spectrum` draws the
panel without limit lines). A declared frequency range is evaluated as two separate
fixed-frequency scenarios, its lower and its upper bound (one `EMI-CONDUCTED` finding each,
coverage `EMI-CONDUCTED:<cell>@min` and `@max`, tags `frequency_scenario_min`/`_max`); the swept
or modulated case is not modelled. Declare `switching_frequency` on the component to fix the
frequency and get the detector comparison. Conducted levels (dBuV) are not comparable with the
radiated ones (dBuV/m).

`EMI-HOT-LOOP` is the only absolute radiated estimate (the differential-mode small-loop field,
`kind = absolute_screening`). `measures.radiated_validity` states its conditions at the frequency
and distance used: the loop path at most a tenth of a wavelength (the sweep stops at that
frequency, tag `radiated_band_truncated` and a sentence in the message when it is below 1 GHz),
the distance beyond lambda/2pi at 30 MHz, and the distance at least three times the loop's
longest dimension; the tag `small_loop_validity_failed` and the message say which fails.
`EMI-SWITCH-NODE` reports the voltage-driven common mode as a coupling-risk SCORE
(`cm_coupling_score`, `kind = ranking_score`, unit dB, tag `ranking_only`):
`20 log10(f C V / (100 MHz x 1 pF x 1 V))` at its worst point, with `measures.cm_drivers`
giving the island capacitance, swing, edge time, frequency and duty it comes from. It is
relative, not a field: it has no distance, no field-per-current constant, no margin, never
appears against a limit line, and ranks after the absolute estimates. An absolute prediction
needs the cable and attached-conductor geometry, the board-to-environment coupling and the
return impedance of the common-mode path (`estimate.not_modelled`,
`measures.missing_for_absolute_prediction`).

`--fullwave` adds, for each `buck` cell (asynchronous or synchronous), the hot-loop
inductance from a region full-wave (FDTD) model of the loop on the pinned `ems`
solver (`copper-fullwave`): the finding gains a `fullwave:` line and
`measures.fullwave` (`inductance_nh`, `status`, `mesh_sensitivity_pct`, `mesh_difference_pct`, `not_modelled`,
`meshes`, `closed_form_nh`, `ratio`, `port_strap_nh`,
`inductance_static_nh`, `band_mhz`, `flatness`, `cells`, `steps`, `seconds`, `flags`,
`solver`, `model`, ...), and coverage `EMI-FULLWAVE:<cell>` says `executed`,
`not_applicable` (other topologies) or `failed` with the reason (for example a model
over `--fullwave-budget`, which is checked before the solver starts; a run that
takes half as long again as the budget is stopped by a wall-clock guard and reported
as `budget_exceeded` with its partial statistics, `measures.fullwave.status`). The
mesh is refined (about 0.2 to 0.25 mm) around the loop and coarser elsewhere. Unless
the budget is short, two meshes are run, the standard one and one with the refined
cell divided by 1.5 (or, when that does not fit, multiplied by 1.5): the reported
`inductance_nh` is that of the finer of the two and `mesh_difference_pct` is their
relative difference, a measured difference between two discretisations, not an error bound.
`mesh_sensitivity_pct` is the numerical sensitivity of `inductance_nh` to the mesh: the larger of that
difference and a floor of 4 % (`mesh_sensitivity_floor_pct`), the scatter of L over meshes of one loop that
two meshes cannot see (the placed example reads 4.62 to 4.90 nH over eleven meshes while its standard and
refined meshes differ by 0.5 %); it is a sensitivity, not an accuracy, and it leaves out the model's
omissions, which `not_modelled` names (components, copper loss, zone fills, via barrels, the window's cut nets,
the assumed stack-up and the strap bias where they apply). When the record did not decay and the ring-down
fit did not pass its checks (`energy_not_converged` without `ring_fitted`; `ring_fit_rejected` when a fit was tried), `status` is `indicative`,
`mesh_sensitivity_pct` is `null`, `mesh_sensitivity_unavailable` and `status_reasons` give the reasons, and `inductance_nh` is the plain transform of the truncated record, a marked number. A fit is accepted only when it predicts
the withheld last 30 % of its tail to 10 %, its model orders agree to 5 %, none of its poles grows over the tail and the completed response is passive; `measures.fullwave.ring_fit` states each figure and its limit.
The pours are the native zone fill of the exported board (`zone_fill_used`) unless `--fullwave-zone-outline` asks for the zone outlines minus clearances or the export fails (a board with an unmaterialised hard macro, for one);
`inductance_lowest_nh` and `lowest_frequency_mhz` give L at the lowest analysis frequency, which the extraction's cross-check reads. `--fullwave-single-mesh`,
or a budget that fits one mesh only, gives one mesh: `mesh_difference_pct` is `null`, the sensitivity is the
floor and the flag `single_mesh` is set. A loop whose record has not decayed (it rings) is completed by a fit of its
ring-down, ends when the fit is stable instead of at the 3x time cap, and gets the flag `ring_fitted` (and a
note with the ring frequency and Q) instead of `energy_not_converged`. A port whose pads do not face each other across free space is
joined to them by short copper straps (`port_strap`; in the air above a package's
exposed pad, `port_strap_in_air`); their closed-form inductance is `port_strap_nh`, a
bias that the inductance includes. A loop that resonates under 750 MHz gets
`band_near_resonance` and `inductance_static_nh`, L(f) with the resonance factor
removed. It is never part of the default run and takes minutes per cell;
`--fullwave-fidelity fine` halves the general copper cell: about twice the work on the placed example. Screening
evidence, see [the EMI specification](emi-noise-analysis.md#11-region-of-interest-full-wave-phase-4).

`--extract` adds, for each `buck` cell, the hot-loop **interconnect impedance** from a quasi-static
partial-element (PEEC) extraction of the real filled copper (`copper-extract`): the board is exported in memory
and its zones are filled with the native filler (`copper fill`; thermal reliefs, clearances, openings and
islands as in the board), the tracks, pads, vias and fills of the loop's nets and of the planes that reach the
window are meshed layer by layer into rectangular filaments, and the loop equations of `R + jwL` are solved at
1, 10 and 100 MHz. The finding gains an `extract:` line and `measures.extract`
(`inductance_nh`, `resistance_mohm`, `frequencies_mhz`, `closed_form_nh`, `ratio_to_closed_form`, `fullwave_nh`
and `ratio_to_fullwave` where `--fullwave` ran, `status`, `status_reasons`, `numerical_sensitivity_pct`
(the difference of the two finest meshes of a series of three, per frequency; `null` with
`numerical_sensitivity_unavailable` for a single mesh) and `numerical_sensitivity_earlier_pct` (the step before),
`convergence_threshold_pct`, `cross_check` (with `--fullwave`: the extraction's 100 MHz value beside the full wave's at its lowest frequency with both numerical
sensitivities and a plain statement of agreement within them, disagreement beyond them, or none; never a pass or fail), `port_labels`, `inductance_matrix_nh`,
`numerical_sensitivity_basis`, `parameter_assumptions` (inputs the board does not fix), `not_modelled`
(the omissions), `flags`, `notes`, `meshes`, `via_currents` (vias that carry at least 1 % of the port current,
with their share of the net's via current), `nets`, `window_mm`, `layers`, `copper`, `seconds`, `method`), and
the coverage entry `EMI-EXTRACT:<cell>` says `executed`, `not_applicable` (other topologies) or `failed` with
the reason. The status is `indicative` when a terminal had to be joined by its nearest node, when a via joins fewer
than two layers, when the two finest meshes differ by more than 3 % at 10 MHz or when only one mesh was run. The
capacitor and the catch diode are copper bars between their pads, the switch is the port in a
gap in a bar between its pads (`--extract-no-switch-bar` puts the port between facing pad sides instead), and
no lumped element is modelled. The other capacitors of the cell that hang on the hot node get a port across
their pads in the same extraction; the resulting inductance matrix (the hot loop and those capacitors, at 10 MHz)
replaces the estimated connection inductances of `EMI-CONDUCTED` and becomes mutual inductances between them (tag
`extracted_connection_inductance`, `measures.extracted_connections`, the estimate kept in
`connection_inductance_estimate_nh`; tag `extraction_indicative` when the extraction is only indicative);
capacitors on the supply side of an input filter keep the estimate. The dense inductance matrix bounds the mesh:
`--extract-budget` (default 9000 filaments, at most 20000) is the most filaments of the finest mesh, and a larger
mesh is coarsened by 1.3 until it fits (flag `coarsened`); the two other meshes of the series have pitches 1.5 and 2.25
times larger. `--extract-margin` (default 3 mm) sets the window margin and the corridor the zone fills are cut
to, `--extract-cell` the fine pitch (default 0.2 mm), `--extract-single-mesh` runs one mesh. Screening
evidence, never part of the default run; see
[the EMI specification](emi-noise-analysis.md#13-quasi-static-network-extraction-phase-5).

The hot loop is the polygon through pad centres (`placement_estimate`) until
copper is present on its nets. Where tracks, arcs, vias, polygons or the copper
of hard macros join the loop's pads, each copper leg is replaced by the
shortest copper path (`traced_copper` when every copper leg is traced,
`partially_traced` with `unrouted_leg` otherwise; a path through a polygon or
zone is a straight line, `plane_shortcut`), and the finding reports traced
length, enclosed area, via count, layer changes, narrowest width and the
inductance of the traced bars. `--run RUN` analyses the routed board of a
`route-board --checkpoint-dir` run (`final-board.state.json`, a file or the
directory holding it) instead of the placed prototype; a run that holds only a
`.kicad_pcb` cannot be loaded. Positions that no `fixed_placement` fixes are
marked `provisional_placement`.

`--plot-spectrum OUT.svg` writes the conducted spectrum of every cell with an
`EMI-CONDUCTED` finding as an SVG (harmonic markers and envelope 150 kHz to 30 MHz in dBuV, stems for the first ten, the worst harmonic ringed with its margin to each limit, the
quasi-peak and average limit lines across the whole band when a conducted `emission` standard is
declared and the levels are detector readings, and the assumptions as plain sentences; a `receiver_emulation` panel marks the harmonics
the receiver model read with diamonds and draws the limits through them only; a panel whose levels are only line
amplitudes is headed "NOT a detector reading" and draws no limit line or margin). The common-mode score is
a ranking and is never plotted.
`--plot-field OUT.svg [--field-height 1mm]` (and `copper view RUN --issue ID
--emi-field` for an `EMI-HOT-LOOP` issue of a run) draws the quasi-static
magnetic near field `|H|` of the hot-loop current path, in dB(uA/m) in a plane
above the top copper, over the layout, in dB relative to the map maximum with 10 dB contours, the loop drawn from its traced
path (solid on the component layer, dashed on another layer, circles at vias), and the level below the peak at the pads of `sensitive`
nets and cable connectors. Both are screening estimates: the field uses the amplitude and scenario of the hot-loop
finding (`I_out + dI/2` at a declared operating point, else the loop's `current_peak`, per ampere without one; the map
names which) with an ideal ground plane by images, and does not include the power inductor's own field (coverage
`unsupported EMI-FIELD:inductor`). See [the EMI specification](emi-noise-analysis.md).
`--plot-impedance OUT.svg` draws, per `EMI-CONDUCTED` finding, the impedance of the input network the conducted
estimate solves (`|Z|` at the node where the capacitors meet, each capacitor branch's own impedance, the
self-resonances of the branches, the anti-resonances of the total, a tick at every switching harmonic with the ones
within 5 % of an anti-resonance highlighted) and, below it, the share of each harmonic's current that every branch
carries; with `--extract` the connection inductances are the extracted ones. `--plot-current OUT.svg` (needs
`--extract`) draws the current distribution of the extraction's hot-loop port at 10 MHz: the sheet current in the
copper of each layer that carries loop current, direction arrows, the vias sized by their share of the layer change,
the loop's pads and the port, with the loop inductance and the division between the vias beside it; it is made from
the extraction of the same run and is not stored in the report. Both are screening estimates; see
[the EMI specification](emi-noise-analysis.md).
`--plot-summary OUT.svg` writes the picture to open first, one page per switching cell (stacked for several; a board with `EMI-RETURN-PATH` findings gets the return-path map after them, or alone when it has no switching cell), about 1400 px
wide: the converter, its switching frequency, input voltage and current scenario in a sentence; the key numbers (the hot-loop
inductance by method, the closed form always, the quasi-static extraction with `--extract` and the full wave with
`--fullwave`, with their status and the cross-check of the two; the loop area and path; the worst conducted harmonic with
its margin to each limit as "x dB over the average limit" or "x dB under the quasi-peak limit"; the anti-resonances and
the harmonic that lands on each; the switch node); the cell's findings by severity, at most ten (the `M` ids of
`copper issues` when `--run` is given); four thumbnails of the near-field map, the conducted spectrum, the
input-network impedance and, with `--extract`, the current distribution, each drawn by the code of its full-size picture;
and the assumptions, what is not modelled and the command lines of the full-size pictures. Every number is read from the
report or the pictures' own results; a value the report does not hold is left out. It changes no number of the report
and is a screening estimate, not a compliance measurement. The message of an `EMI-CONDUCTED` finding states the margin
of its worst harmonic in the same words (the `margin_*_db` fields keep the signed numbers, limit minus level).

### Native copper connectivity and package escape

Native physical DRC checks contact between actual track/pad/via shapes on
common copper layers, including interior T junctions and pad-edge contacts.
Vias connect only their physical spans; open drill holes are not solid copper.
Repeated pad numbers do not create virtual connections between separate lands.
Zone outlines still do not establish connectivity: use independent filled-zone
verification. A late package-escape feedback trial reserves the entire failing
package's same-zone-net pin group before ordinary routing, including neighbour
pins that already escaped; other packages and rails remain unaffected.

Full and subset routing candidates close duplicate lands before connectivity
scoring. The stitcher reuses existing exact copper paths across physical layers
and adds bounded surface bridges only between disconnected land groups. A net
with one logical pin can still have disconnected physical lands and fail DRC.
Failed searches and zone deferrals are not converted into routed signals.

The route report separates `surface_pending_pads` from effective `pending_pads`
and `zone_verified_pads`. A pending zone-pad reference can be resolved only by
fresh board/export-bound KiCad fill evidence with zero opens/islands and no
non-library violations. `zone_connectivity_verified` can be true while overall
`zone_fill_verified` and signoff remain false because of library findings.
Native open/route-completeness findings and fabrication gates remain unchanged.
Duplicate-land `added_track_count` counts final-stage additions;
`pipeline_added_track_count` records additions in the selected pipeline closure.

### Routing search costs

The global guide search adds soft layer- and direction-preference rates of 2
and 1 cost units/mm on top of a baseline distance rate of 10 cost units/mm;
they are not electrical properties or hard layer restrictions. Via and bend
events have separate fixed costs. The unified router prices its own lattice through the
`--unified-set OPTION=VALUE` options and `--unified-pitch-mm`.

Accepted ordinary copper is straightened by default; `--unified-set route_smoothing=false`
keeps it as searched. Smoothing never moves vias, reserved or immutable copper.

## Simulation

Status: phases P0, P1 (noise, tolerances, Monte Carlo and worst case),
P2 (transient analysis, diodes, switches, source waveforms, initial
conditions, dc sweeps) and P3 (SPICE subcircuits read natively,
[`sim spice`](#spice-subcircuits)) of
the [integrated simulation plan](integrated-simulation-plan.md). The constructs
below parse, are checked as far as that is possible without simulating, and
compile to plain data (`copper_lang::simulation`, `copper_lang::bench`);
`copper sim BOARD.copper` runs the board's benches (see
[Running benches](#running-benches)). A board that uses none of them compiles
to the same JSON as before; `params` and part `sim` keys appear only when
declared.

### Params

```copper
board HowlandPump {
    param R_SET = 10kohm;
    component R_SENSE: RESISTOR { value = R_SET; }
}
```

`param NAME = quantity;` declares a typed named value in a board, a module or
a bench (parts cannot declare params). A module's params belong to its
definition: every instance of the module has the same values, the module's
JSON lists them like a board's, and a bench for the module may override them
([Benches for a module](#benches-for-a-module)). In a bench a param may
instead be derived from earlier params: `param R_CONTACT = R_TRANSFER * 2 *
3.14159 * PITCH / (4 * PAD_RADIUS);`. A derived param's expression uses
numbers, quantities, earlier params (the target's included) and `+ - * /` only,
and its units must be those of a quantity (`SIM001`; `%` for a dimensionless
one). A simulator re-evaluates it at every step, so it follows the params it is
computed from; it cannot itself be stepped (`SIM041`). A param stands in for a
component quantity of its dimension: `value`, `switching_frequency`,
`load_current` and `capacitance_at_bias`. The compiled component carries the
param's value; the board JSON lists each param with its value and the
component attributes that use it. A component `value = NAME;` naming no param
stays text, as before. A param must be a quantity with a unit (`SIM001`), its
name is unique (`SIM002`), and it must fit the attribute it is used for
(`SIM003`).

### Part `sim` blocks

```copper
part OPAMP_ADA4817_LIKE {
    pin INP { ... } pin INN { ... } pin OUT { ... } pin VP { ... } pin VN { ... }
    pin NC { number = "7"; connection = do_not_connect; }
    sim opamp {
        inp = INP; inn = INN; out = OUT; vp = VP; vn = VN;
        unmodelled = NC;
        gbw = 400MHz;
        open_loop_gain = 65dB;
        input_capacitance_common = 1.3pF;
    }
}
```

`sim KIND [UNIT] { ... }` binds a part to a built-in model. Role assignments
name the part's pins; every role of the kind is required. Every pin of a part
with `sim` blocks is either a role of some block or listed in
`unmodelled = PIN, PIN;`, so omissions are explicit. A multi-unit part names
the unit each block models (`sim opamp A { ... }`, `sim opamp B { ... }`);
blocks may share a pin only in the same role (shared supply pins). `sim = value;`
remains an ordinary part property.

| Kind | Roles | Typed parameters (all optional) |
| --- | --- | --- |
| `opamp` | `inp`, `inn`, `out`, `vp`, `vn` | `gbw` (Hz), `open_loop_gain` (dB), `second_pole` (Hz), `cmrr` (dB), `cmrr_corner` (Hz), `input_capacitance_common`, `input_capacitance_differential` (F), `input_resistance_common`, `input_resistance_differential` (ohm), `input_bias_current`, `input_offset_current` (A), `input_offset_voltage` (V), `voltage_noise` (V/rtHz), `current_noise` (A/rtHz), `voltage_noise_corner`, `current_noise_corner` (Hz, the 1/f corners), `slew_rate` (V/s), `output_resistance` (ohm), `output_swing_from_rail`, `output_swing_from_positive_rail`, `output_swing_from_negative_rail` (V), `output_current_limit` (A; needs `output_resistance`), `quiescent_current` (A), `psrr` (dB), `psrr_corner` (Hz), `input_offset_drift` (V/degC), `input_bias_current_tempco`, `gbw_tempco`, `slew_rate_tempco` (ppm/degC; all from 27 degC, [Temperature](#temperature)); `datasheet FIGURE { ... }` entries ([Data-sheet figures](#data-sheet-figures)) |
| `diffamp` | `inp`, `inn`, `ref`, `fb`, `out`, `vp`, `vn` | as `opamp` |
| `source` | `out`, `ref` | `output = voltage` (default) or `current`; `dc`, `ac` (V or A, following `output`), `ac_phase` (deg), `output_resistance` (ohm), `output_capacitance` (F), `waveform = sine { ... };`, `pulse`, `pwl` or `step` ([Transient analysis](#transient-analysis)) |
| `regulator` | `in`, `out`, `gnd`; `en` optional | `output_voltage` (V, required; negative for a negative rail), `dropout` (V), `output_resistance` (ohm), `output_impedance_corner` (Hz), `psrr` (dB), `psrr_corner` (Hz), `output_current_limit` (A), `soft_start` (s), `enable_threshold` (V), `quiescent_current` (A), `efficiency` (%), `voltage_noise` (V/rtHz), `voltage_noise_corner` (Hz) ([Rail models](#rail-models-regulator-and-reference)) |
| `reference` | as `regulator` | as `regulator`, with `startup_time` (s) in place of `soft_start` and no `efficiency`; `temperature_coefficient` (ppm/degC, from 27 degC; [Temperature](#temperature)) |
| `diode`, `switch` | `anode`, `cathode`; `a`, `b`, `ctrl`, `ctrl_ref` | see [Transient analysis](#transient-analysis) |
| `load` | `inp`, `ref` | `resistance` (ohm), `capacitance` (F); at least one |

`diffamp` is an active-feedback differential receiver (AD8130 class): the
amplifier sees `(V(inp) - V(inn)) + (V(ref) - V(fb))`, so `fb` tied to `out`
and `ref` to the output reference is gain 1, and a divider from `out` to `ref`
with its tap on `fb` sets `1 + RF/RG`. The input parameters apply to the
`inp`/`inn` pair only. `cmrr` adds the input-referred error `V_cm / CMRR` with
`V_cm` the mean of `inp` and `inn` against ground; `cmrr_corner` makes the CMRR
fall 20 dB per decade above that frequency (and needs `cmrr`), down to a floor
it reaches at `f_p = min(gbw, cmrr_corner x CMRR)` (in V/V; `cmrr_corner x
CMRR` alone when the corner is at or above `gbw`): `CMRR(f) = CMRR (1 + j f /
f_p) / (1 + j f / f_c)`. The error never exceeds the common-mode signal, and
what reaches the output falls 20 dB per decade above the gain-bandwidth, as in
an amplifier, where the conversion is bounded by the input pair's mismatch and
the feedthrough falls beyond the bandwidth; a corner alone used to pass a
constant common-mode feedthrough to any frequency. In transient runs with a
`slew_rate` the common-mode error is part of the slew-limited input stage.
`copper_sim::models` derives the pole and lists the vendor models it was
compared with. `second_pole` adds a second open-loop pole.

**Supply current and rejection.** Without these parameters an amplifier's
`vp` and `vn` pins carry no current and its output does not see its rails
(except for clipping in tran and dc runs), as before. They are opt-in per
block, so a part that declares neither simulates as it always did.

```copper
sim opamp {
    inp = INP; inn = INN; out = OUT; vp = VP; vn = VN;
    gbw = 410MHz; open_loop_gain = 65dB; output_resistance = 10ohm;
    quiescent_current = 19mA;    // into VP, out of VN
    psrr = 80dB; psrr_corner = 10kHz;
}
```

- `quiescent_current` (zero or positive; zero is allowed) makes the supply
  pins carry the amplifier's current in every analysis: the quiescent current
  flows into `vp` and out of `vn`, and the current the output delivers comes
  from the rail on its side, into `vp` while the output sources current and
  out of `vn` while it sinks it. The current into `vp`, `vn` and `out`
  therefore sums to zero (input bias currents, which the model returns to
  ground, aside); a single-supply part whose `vn` is the ground net sinks
  into ground. `I(U1.VP)`, `I(U1.VN)` and `I(SUPPLY)` read it. The split
  makes the circuit nonlinear (a Newton operating point, AC linearised at
  it): a small-signal output current reaches the rail the operating point
  sources from, and neither while the operating point is exactly 0 A. The
  quiescent current does not depend on the rail voltage (an amplifier on a
  rail held at 0 V still draws it). Each rail of such an amplifier needs a DC
  path to ground, a supply, a source or a resistor to one (`SIM102` names the
  net otherwise).
- `psrr` adds the input-referred error `(V(vp) - V(vn) - span) / PSRR(f)`,
  where `span` is the supply span the bench sets: the DC values of the
  supplies and DC sources on the `vp` and `vn` nets, as for parameter sets per
  supply, without a dc sweep's override (`SIM102` when no supply, DC source or
  rail model sets a rail; a rail ramped by a source waveform takes that source's
  `dc`, a rail from a `regulator` or `reference` its `output_voltage`).
  At the nominal supply the operating point is the one without a PSRR, a dc
  sweep of a supply moves the output by the swept deviation over the PSRR,
  and an AC source on a rail (a rail replaced with a `source` that has an
  `ac` value) reaches the output through it. Both rails count alike and the
  sign is the model's (a rising span is a positive offset at `inp`).
  `psrr_corner` makes the PSRR fall 20 dB per decade above that frequency
  and needs `psrr` (`SIM102`); it stops falling at `min(gbw, psrr_corner x
  PSRR)`, as the CMRR does.

**Rails with impedance.** The bench decides how ideal the rails are. A
supply simulated as its DC source is an AC short, so supply current changes
no voltage. To let the rail sag and its ripple reach the outputs through the
PSRR, drive the rail through an impedance: replace a board supply, or give a
module's rail port a bench model, with a `source` that has an
`output_resistance` (and `ac` for a tone, a `waveform` for a step). The
board's own decoupling capacitors are then in the circuit:

```copper
replace POS with source { out = VP; ref = GND; dc = 4.5V; ac = 10mV; output_resistance = 0.5ohm; }
measure rejection = db(at(V(OUT), 100kHz) / at(V(VP), 100kHz));
measure rail_current = I(POS);
```

A rail can also come from a model of its regulator instead
([Rail models](#rail-models-regulator-and-reference)): its set point, dropout,
output impedance, line rejection and start-up then act, and the decoupling
behind it carries the current the regulator delivers.

Blocks may share a pin only in the same role, except `load` blocks: a load is a
passive two-terminal element, so a pin may be the `inp` of one load and the
`ref` of another. A resistor network is four `load` resistors plus `load`
capacitances from their ends to the exposed pad
(`examples/simulation/impedance_analyzer/parts/analog_lt5400.copper`).

**Parameter sets per supply.** An `opamp` or `diffamp` block may hold the
parameters that differ with its supply, one set per supply span (the data
sheet's tables for `VS = 3.3 V` and `VS = +/-5 V`):

```copper
sim opamp {
    inp = INP; inn = INN; out = OUT; vp = VP; vn = VN;
    gbw = 180MHz; open_loop_gain = 100dB; slew_rate = 225V/us; output_swing_from_rail = 0.9V;
    supply 3.3V { slew_rate = 175V/us; output_swing_from_rail = 0.1V; }
    supply 10V { slew_rate = 225V/us; output_swing_from_rail = 0.9V; }
}
```

`supply SPAN { ... }` names the span `V(vp) - V(vn)` in volts (positive, each
span once) and holds typed parameters of the kind, checked as the block's own
(`SIM096`, ranges `SIM019`). When a bench runs, each instance takes the set
whose span is nearest its own supply span, read from the supplies and DC
sources the bench puts on its `vp` and `vn` nets (a supply simulated as its DC
source, a supply replaced with a voltage `source` to ground, a bench `model`
or replaced component that is one; their `dc` value), on top of the block's
other parameters; a rail that no supply or DC source sets is an error of the
run naming the pin. The results name the set (`opamp (parameter set for a
3.3 V supply)`), and a tolerance on a parameter a set overrides varies the
set's value. Sets belong to part blocks only, not to a bench `replace` or
`model`, whose parameters are written for their one use.

### Rail models: regulator and reference

```copper
model U_LDOP: regulator {
    in = VPOS_F; out = VP; gnd = GND; en = VPOS_F;    // EN tied to IN
    output_voltage = 4.5V; dropout = 0.26V;
    output_resistance = 20mohm; output_impedance_corner = 30kHz;
    psrr = 70dB; psrr_corner = 10kHz;
    output_current_limit = 200mA;
    soft_start = 14ms; enable_threshold = 2.1V;
    quiescent_current = 49uA;
}
model U_PWR_INVERTER: regulator {
    in = VSYS; out = VNEG_RAW; gnd = GND; en = ANA_EN;
    output_voltage = -5.24V; soft_start = 1ms; enable_threshold = 1.2V;
    efficiency = 85%;                                 // an averaged DC-DC converter
}
part REF2033 {
    ...
    sim reference VBIAS { in = VIN; out = VBIAS; gnd = GND; output_voltage = 1.65V; dropout = 1.67V; }
}
```

`sim regulator` is a linear regulator, or with an `efficiency` a DC-DC
converter as an **averaged** model: its output is the regulated DC level, with
no switching ripple and no loop dynamics of its own. `sim reference` is the
same model for a voltage reference, with a `startup_time` instead of a
`soft_start` and no efficiency. Both act in the operating point, ac, noise,
transient and dc sweep analyses (loop and pz see them linearised like any
other model; there a soft-start adds a real pole at `1000 / (2 pi t_ss)` on
the model's internal node, which no input reaches), as part blocks, bench
`model`s and `replace`ments. Voltages are taken against `gnd`; `output_voltage` is
required and its sign is the rail's polarity, and every relation below holds
in that polarity (a negative regulator's dropout limits how far its output may
come up to its input from below). The parameters, each optional:

- `dropout`: the output is at most the input less the dropout, `|V(out)| <= |V(in)| - dropout`
  (no limit without one, so a boost or an inverter declares none). In dropout
  the output follows the input and the line rejection is 0 dB. The output
  never takes the wrong polarity.
- `output_resistance` (load regulation) and `output_impedance_corner`: the
  output impedance `R (1 + j f / f_z)`, rising 20 dB per decade above the
  corner, which needs a resistance. The board's output capacitors are then in
  the circuit with it.
- `psrr` and `psrr_corner`: line rejection, `V(out)` moves by
  `(V(in) - V_in0) / PSRR(f)` with `PSRR(f) = PSRR / (1 + j f / f_c)`, an
  amplifier's form without its second pole (a rail model has no
  gain-bandwidth). `V_in0` is the input the bench sets (the DC
  values of the supplies, DC sources and rail models on the `in` net, as for
  an amplifier's span; `SIM104` when nothing sets it), so at the nominal
  input the operating point is the one without a PSRR and a dc sweep of the
  input shows the line regulation.
- `output_current_limit`: the output current is clamped to this either way;
  at the limit the output is a current source. It needs an output resistance;
  with an `output_impedance_corner` it holds exactly at DC (the clamp acts
  ahead of the inductance, so a fast transient may pass it briefly).
- `en` and `enable_threshold` go together (`SIM103`): the model is on while
  `|V(en) - V(gnd)|` is above the threshold (either polarity: a logic level on
  an inverting converter, or an enable tied to a negative regulator's input),
  switching over 10 mV. Off, the reference is 0 V and the model holds its
  output at 0 V (as an output discharge would); it draws no quiescent current.
  The `en` terminal draws no current.
- `soft_start` (`startup_time`): once enabled, the output ramps linearly from
  0 V to the set point over this time (the reference charges as a
  capacitor would, with a time constant of a thousandth of the ramp at its
  end; the ramp is fast by at most 0.1 %); off, it falls with that time
  constant. At an operating point the model is at its final state, so the ramp
  acts in transient runs only (listed as inactive elsewhere); a transient run
  that starts enabled starts at the set point.
- `quiescent_current`: drawn from `in` to `gnd` while enabled. A linear
  regulator's input carries the quiescent current plus the current its output
  sources (a sunk output current returns through `gnd`). With an `efficiency`
  the input carries `P_out / (efficiency V_in)` plus the quiescent current,
  `P_out = (V(out) - V(gnd)) I_out`, so input power is output power over
  efficiency (the input voltage is taken as at least 0.1 V in magnitude).
- `voltage_noise` and `voltage_noise_corner`: output noise density, white
  with an optional 1/f corner, in the noise analysis. The model's internal
  resistors are noiseless.

`I(X.in)`, `I(X.out)` and `I(X.gnd)` read the current into each terminal; the
three sum to zero. A regulator's `out` counts as set to its `output_voltage`
(when its `gnd` is the ground) for the rules that read the rails' DC values:
an amplifier's parameter set per supply and its `psrr` span, and another
regulator's `psrr` input. An adjustable regulator is modelled at the set
point its divider gives: the model does not regulate through a feedback pin,
so a part block suits fixed-output parts (`examples/simulation/impedance_analyzer/parts/power_ref2033aiddcr.copper`)
and a bench `model` an adjustable one with the board's set point
(`examples/simulation/impedance_analyzer/benches/startup.copper`).
`copper_sim::regulator` documents the expansion.

`sim spice { ... }` binds a part to a SPICE subcircuit instead of a built-in
model ([SPICE subcircuits](#spice-subcircuits)). The `diode` and `switch`
kinds, the waveforms and the op-amp's transient limits are described under
[Transient analysis](#transient-analysis).

### SPICE subcircuits

```copper
part OPAMP_SPICE {
    pin INN { ... } pin INP { ... } pin VN { ... } pin OUT { ... } pin VP { ... }
    sim spice {
        file = "../models/behavioural_opamp.lib";   // the user's own file, relative to this source file
        subckt = "BEHAVIOURAL_OPAMP";
        dialect = pspice;                           // spice3 (default), pspice or ltspice
        terminals = INP, INN, VP, VN, OUT;          // part pins on the subcircuit's nodes, in its order
    }
}

part OPA810_VENDOR {
    ...
    sim spice {
        source = "https://www.ti.com/lit/zip/SBOMB73";   // a vendor file, never committed
        sha256 = "bee7ec13330e01d291d3e05c3b703647af276f3b174a51d40680d36905c4a0a0";
        member = "opa810_a.lib";                          // the model inside a ZIP archive
        subckt = "OPA810";
        dialect = pspice;
        terminals = INP, INN, OUT, VP, VN;
    }
}
```

(`examples/simulation/spice_amplifier/`, `examples/simulation/vendor_models/`.)
A `sim spice` block runs a subcircuit of a SPICE model file in place of a
built-in model; the simulator reads the file itself (`copper-spice`), no
external tool is involved. Its properties:

| Property | Meaning and checks (`SIM076`) |
| --- | --- |
| `file = "..."` | the user's own model file, resolved against the directory of the file that declares the part; it may include other local files (`.INCLUDE`, `.LIB file`) |
| `source = "https://..."; sha256 = "...";` | a vendor file by URL, pinned by its SHA-256 (64 hexadecimal digits); `copper models fetch BOARD` downloads it into `.copper-cache/spice/` of the board's project (beside the nearest `copper.mod` above the board file, also for a part from a library package; else beside the board), refusing bytes of another hash. `copper sim` never downloads: an uncached model is `SIM077` naming the command. A fetched file is one file (includes are refused) |
| `sha256 = "..."; download = "...";` | a vendor file registered by hand: one that cannot be fetched by a script (a site that refuses scripted downloads, a licence to accept). `download` is the note of where to get it. The user downloads it and runs `copper models add BOARD FILE`, which checks the file's SHA-256 against the parts' and copies it into the same cache, `.copper-cache/spice/<sha256>/<file name>`; from there it runs like a fetched file. Not in the cache, it is `SIM108`, naming the note and the command ([Vendor files registered by hand](#vendor-files-registered-by-hand)) |
| `member = "..."` | with `source` or `download`: the file is a ZIP archive (as Texas Instruments ships its models), the hash is the archive's, and the model is this member (matched by its path or file name, ignoring case), extracted into the cache on first use |
| `subckt = "..."` | the subcircuit (case-insensitive) |
| `terminals = PIN, ...;` | part pins on the subcircuit's nodes in its `.SUBCKT` order; their count must be the subcircuit's (`SIM078` when run); a pin may be on several nodes |
| `dialect = ...;` | `spice3` (the default, ngspice), `pspice` or `ltspice`: `$` comments (SPICE3 only), `^` (a power, an exclusive or in LTspice) and a diode's default `IBV` (PSpice 1e-10 A, otherwise 1e-3 A) differ |
| `unmodelled = PIN, ...;` | pins on no node, as for built-in blocks |
| `params = values { NAME = value; ... };` | values for the subcircuit's `PARAMS:` defaults (names ignore case): plain numbers, or quantities in a simulation unit taken at their SI value (`10kohm` is 10000); decibels, text and repeated names are `SIM105`. A name the subcircuit does not declare is a global parameter, as a `.PARAM` of the calling netlist is in PSpice (TI's TPS7A20 model reads its output voltage `V_out` without defining it): it is set before the file's own top-level `.PARAM`s, which it overrides, and must be a name the file reads (`SIM078` when run otherwise). The model list shows them (`spice AMP (..., GAIN = 7)`) |
| `note = "...";` | what is established where the vendor model differs from the data sheet (that the model, not the reader, gives a figure, and how that was shown); `copper sim --check-model` prints it as `note: vendor model: ...` |

Exactly one of `file`, `source` (with `sha256`) and `download` (with
`sha256`) is given. A multi-unit
part has one block per unit (`sim spice A { ... }`), and units may share
supply pins at any position. The block's roles are positional (`1` to `n`
in the part JSON's `pins`); `I(U1.PIN)` is the current into that pin, the
sum of the currents of the subcircuit's elements attached to its node. The
results name the component's fidelity `vendor` and its model as `spice
SUBCKT (file, dialect, sha256 ...)`; the SHA-256 of a local file is the
content it ran with.

**What is read.** The reader accepts SPICE3, PSpice and LTspice netlists:
`*` comment lines, `;` comments, `+` continuations, case-insensitive names,
engineering suffixes (`T G MEG K M MIL U N P F`, trailing unit letters
ignored), `{...}` and `'...'` expressions (braces nested inside one group
like parentheses, `{IF(V(A) > {VTH}, 1, 0)}`), node `0` as ground, a DOS
end-of-file mark; a file that is not UTF-8 is read byte for byte as Latin-1
(a Windows-1252 dash in a comment). Cards and elements:

| Construct | Notes |
| --- | --- |
| `.SUBCKT NAME nodes [PARAMS:] p=v ...` / `.ENDS` | nested definitions are local; instance values override the defaults; a name defined again in the same scope with the same content (TI's TLV75718P model repeats two subcircuits in lower case) is noted in the model list and the first definition used, with other content it is an error naming both lines |
| `.PARAM`, `.FUNC f(a, b) {expr}`, `.MODEL` (with `AKO:`), `.INCLUDE`, `.INC`, `.LIB file`, `.LIB name` / `.ENDL` | parameters are evaluated per instance (global, the caller's, the defaults, then local ones in order); functions are inlined |
| `.LIB file SECTION` | only the cards between `.LIB SECTION` and its `.ENDL` in that (local) file; a missing section is an error naming it |
| `.OPTIONS` | solver and output controls (`RELTOL`, `ITL4`, `NOPAGE`, ...; `GMIN=1e-12`) are read and ignored, and the model list names them (`.OPTIONS RELTOL ITL4 ignored`); `TNOM=` sets the temperature the file's models without their own `TNOM` were measured at (noted in the model list); any other option (`SCALE`, `DEFL`, another `GMIN`, ...) is rejected, as it could change the circuit |
| `.TEMP` | ignored with a note in the model list: the bench sets the temperature ([Temperature](#temperature)) |
| `.IC V(node) = value`, `.IC I(inductor) = value` (the `=` optional, as PSpice writes it) | inside a subcircuit, per instance: every transient run starts with the node held at the value in its operating point (a bench `ic` for the same node wins); the operating point of the other analyses does not hold it (PSpice holds it in every bias point). Outside a subcircuit it names the file's own circuit and is ignored with a note |
| `R C L K` | values may be expressions of parameters; `TC1`, `TC2` (`TC = a, b` on the element, or on a `RES`, `CAP` or `IND` model) scale the value by `1 + TC1 dT + TC2 dT^2` from the model's `TNOM`; `T_ABS` (the element's own temperature; a resistor's noise temperature too: `T_ABS = -273.15` is noiseless) and `T_REL_GLOBAL` (degrees above the bench's); LTspice `noiseless`; a negative resistance; a zero capacitor is dropped. `C` and `L` take `IC=` in the `pspice` dialect: the transient run starts with the capacitor voltage (inductor current) held at it, as PSpice's bias point does; ngspice and LTspice use it only with `UIC`, so the other dialects reject it |
| `V I` | `DC`, `AC mag [phase]`, `SIN`, `PULSE`, `PWL`, `EXP`; without `DC`, the waveform's value at 0 |
| `E G F H` | linear, `POLY(n)` (SPICE2 coefficient order), `VALUE = {expr}`, `TABLE {x} = (x, y) ...`, `LAPLACE {x} = {H(s)}` (and LTspice `E a b c d LAPLACE = H(s)`): a rational `H(s)` times at most one delay `exp(-s T)` (`exp(a - s T)` is the gain `exp(a)` and the delay `T`; terms added together must share their delay), realised exactly as a state-space network and an ideal delay |
| `B V= / I=` | an expression of node voltages, of currents of elements of the same subcircuit and of `TIME` |
| `DDT(x)`, `DELAY(x, T)` | in any behavioural expression: the exact time derivative (0 at the operating point, `j w x` in AC; `x` drives 1 F in series with a 0 V sense source whose current the expression reads) and `x` delayed by a constant `T > 0` (an ideal delay) |
| `T a1 b1 a2 b2 Z0= TD=` (or `F=` with `NL=`, default 0.25) | the lossless transmission line (Branin's method: at each port `Z0`, noiseless, behind the other port's `v + Z0 i` one delay earlier) |
| `D` | `IS N RS CJO VJ M TT BV IBV FC KF AF`, area; in the `pspice` dialect also PSpice's `ISR NR` (recombination current `ISR (exp(v / NR V_T) - 1) ((1 - v/VJ)^2 + 0.005)^(M/2)`) and `IKF` (high injection: the normal current times `sqrt(IKF / (IKF + I_nrm))`); temperature: `TNOM` (`T_MEASURED`), `EG`, `XTI`, `TBV1`, `TBV2`, `TCV`, `TRS1` (`TRS`), `TRS2`, `TIKF`, `TTT1`, `TTT2`, `T_ABS`, `T_REL_GLOBAL`; `TM1`, `TM2` only at the model's `TNOM` |
| `Q` | Gummel–Poon NPN/PNP: `IS BF BR NF NR VAF VAR IKF IKR ISE NE ISC NC RB RBM IRB RE RC CJE VJE MJE CJC VJC MJC XCJC CJS VJS MJS FC TF XTF VTF ITF TR KF AF`, area, substrate node; with `IRB` the base resistance is SPICE's current-crowding form; `SUBS` (1 vertical, -1 lateral: the substrate junction at the base), a PNP lateral by default in the `spice3` dialect as in ngspice; temperature: `TNOM`, `EG`, `XTI`, `XTB`, `TRE1`, `TRE2`, `TRB1`, `TRB2`, `TRM1`, `TRM2`, `TRC1`, `TRC2`, `T_ABS`, `T_REL_GLOBAL`; `BEX`, `BEXV` only at `TNOM` |
| `J` | NJF/PJF: `VTO BETA LAMBDA IS N RD RS CGS CGD PB M FC KF AF`, area (`M` is ignored in the `spice3` dialect, as ngspice has none); temperature: `TNOM`, `EG`, `XTI`, `VTOTC`, `BETATCE`, `TCV`, `BEX`, `T_ABS`, `T_REL_GLOBAL` |
| `M` | NMOS/PMOS level 1: `VTO KP GAMMA PHI LAMBDA RD RS IS JS CBD CBS CJ MJ CJSW MJSW PB FC CGSO CGDO CGBO LD KF AF`, and level 3 with `XJ ETA THETA KAPPA DELTA VMAX NFS WD` as well (SPICE3's `mos3load` with `KAPPA` in the saturation field, as ngspice has it; level 3 has no `LAMBDA`; in the `spice3` dialect `PHI` from `NSUB` uses ngspice's intrinsic density at `TNOM`); `TOX` gives the intrinsic gate charge (below), `U0` the default `KP`, `NSUB` (with `TPG`, `NSS`) the defaults of `PHI`, `GAMMA` and `VTO` as SPICE3 derives them and, at level 3, the depletion width; a level-3 model without `TOX` takes SPICE's 100 nm; `L W AD AS PD PS M` on the element; temperature: `TNOM`, `T_ABS`, `T_REL_GLOBAL` (SPICE3's level 1 and 3 have no `XTI` or `EG`, which are accepted and have no effect); `BEX`, `TCV` only at `TNOM` |
| `S W` | `SW`/`CSW` (hysteresis), PSpice `VSWITCH`/`ISWITCH` (the smooth switch); `ON` / `OFF` after the model set the state the operating point starts from, which decides a hysteresis switch whose control sits inside its band (a smooth switch has no state, so the flag has no effect) |
| `X` | with `PARAMS:` or bare `name=value` |

Expression functions: `abs sgn sqrt exp ln log log10 sin cos tan asin acos
atan atan2 sinh cosh tanh min max limit pwr pwrs pow u stp uramp floor ceil
round int hypot if table` (`pwr` keeps its base's sign in the `spice3`
dialect, as ngspice's does), the operators `+ - * / ** ^ == != < <= > >= && ||
& | ! ?:`, `PI`, `TEMP` (the bench temperature, degC) and `TNOM`. Device
equations and their noise are those of SPICE3 at the bench temperature,
scaled from each model's `TNOM` ([Temperature](#temperature),
`copper_sim::semiconductors`, `copper_sim::temperature`). Newton iteration uses the
exact derivatives of every expression and device equation (forward-mode
automatic differentiation), junction and FET voltage limiting, and for a
circuit with such elements pseudo-transient continuation besides gmin and
source stepping; when all of these fail, the parts of the circuit whose
operating points do not depend on each other (joined only through nodes a
grounded voltage source fixes, such as supply rails, or through capacitors)
are solved one by one and Newton finishes the whole from their solutions
(the analyzer's front end with the ADA4807 and ADA4817 vendor models: each
part settles alone, not together); in a transient run, a node that jumps (a behavioural source
switching) is accepted as a discontinuity once the step reaches a
billionth of the run, and integration restarts there. A junction converges
on its current as well as its voltage (SPICE's current test: a diode with
`N = 0.001`, as in TI's TL431 model, has `n V_T` = 26 uV, below the voltage
tolerance at 100 V), and a Newton iteration that reaches its limit with only
branch currents unconverged, each within `1e-6` of the currents it is the
sum of at its node, is accepted rather than failed (TI's OPA2182 model: its
mid-supply source's current alternates by 6 pA between iterations).

**MOSFET gate charge.** With `TOX`, a MOSFET carries the intrinsic gate
charge of SPICE's Meyer model as charges on three branches (gate to source,
drain and bulk), so a transient run conserves charge exactly. With `x =
v_gs - V_on` (drain and source exchanged for `v_ds < 0`) and `C_ox = 3.9
eps_0 / TOX * W L_eff M`: below turn-on, the gate-bulk charge is the
integral of Meyer's `C_gb` and of his depletion-edge `C_gs`; above it, the
channel charge is `2/3 C_ox (a^2 + a b + b^2) / (a + b)` with `a = V_dsat`
and `b = max(V_dsat - v_ds, 0)`, split as `a^2 (a + 2b)` to the source and
`b^2 (b + 2a)` to the drain (over `(a + b)^2`). The gate's capacitances are
then exactly Meyer's in every region (level 1, bulk on the source), and in
saturation and below turn-on every capacitance is; in the linear region a
source-drain transcapacitance of at most `C_ox / 6` appears that Meyer's
model (which does not conserve charge) lacks (ngspice's differences from
copper in a CMOS inverter's supply current, 7 %, and a level-3 drain
admittance, 0.83 fF, are exactly this term: `crates/copper-spice/tests/reference/README.md`), and the depletion-edge part of
`C_gs` sits between gate and bulk. At level 3, `a` is `V_dsat` less its value
at turn-on, so the charge is continuous where Meyer's capacitances jump.
`KF` together with `TOX` is rejected: the simulators normalise flicker noise
by the oxide capacitance differently. In the `spice3` dialect a MOSFET's `KF`
is rejected also without `TOX`: ngspice's default (`NLEV = 2`) is
`KF g_m^2 / (f C_ox W L_eff)` with `TOX` = 100 nm when it is not given.

**Ideal delays.** A transmission line, a `LAPLACE` delay and `DELAY()` are
ideal delays: a VCVS at the operating point, `exp(-j w T)` in AC and noise;
in a transient run the step is at most the shortest delay, the delayed
value is interpolated linearly between accepted points (the operating point
before `t = 0`), and every source corner is repeated one delay (and its
multiples, up to 1000) later as a breakpoint. `analysis pz` refuses a
circuit with a delay (it has infinitely many poles).

**What is rejected.** Every construct outside the list is an error naming the
file, the line, the element (with its instance path, `U1.X2.G5`) and the
construct (`SIM078`); nothing is approximated. Unsupported elements and
models inside a subcircuit are reported when that subcircuit is used, so a
library of many parts stays usable for the ones it can simulate. Among
them: encrypted models; lossy transmission lines (`T` with `R L G C LEN`,
and `O`), `U A Z` elements; `FREQ` and `CHEBYSHEV` sources; `LAPLACE` of a
non-rational `H(s)` other than one delay (`sqrt(s)`, a sum of differently
delayed terms, `exp(+s T)`); `SDT`, `IDT`, `ABSDELAY` and random functions;
`SFFM`, `AM` and damped `SIN`; element `IC=` outside the `pspice` dialect; `.IC V(a, b)`; MOSFET levels other than 1
and 3 (BSIM by name), LTspice's `VDMOS` (the three-terminal `M` card and the
model type), `RSH`, and `KF` with `TOX`; temperature coefficients the
reader does not model (`TM1`, `TM2`, `BEX`, `BEXV`, a MOSFET's `TCV`) at a
temperature other than the model's `TNOM`; diode `ISR`, `IKF` outside the `pspice` dialect; BJT `PTF`,
quasi-saturation (`QUASIMOD`, `RCO`, `QCO`); JFET `ALPHA`, `VK`, `ISR`, `B`;
saturating and hysteretic inductors and cores; unknown model parameters;
`.OPTIONS` that may change the circuit, `.GLOBAL`, `.NODESET`.
Analysis cards of a test deck at the top level (`.TRAN`, `.AC`,
...) have no effect.

**Compared with ngspice.** Self-written decks of every device and a few
circuits, run by ngspice-46 (the library KiCad 10 ships) and committed as
CSV, are compared on every test run (`crates/copper-spice/tests/reference/`,
21 November 2026; copper never runs ngspice): op, dc, ac, noise and tran at
-40, 27 and 85 degC, 168 932 values. Within the comparison's bounds (DC
1e-5, AC and noise 2e-4, transients 2e-3 of the swing) except where listed:

| Device or construct | Listed difference (cause in the reference README) |
| --- | --- |
| Diode | near `-BV` at 85 degC, at most `IS` (breakdown branch) |
| Gummel-Poon BJT | AC with `RBM` or `IRB`, up to 6 % (ngspice linearises `r_bb` without its derivative); pA substrate leak (ngspice's `G_MIN` there) |
| JFET | reverse gate current, up to 0.4 % of `IS` (SPICE's cubic below `-3 N V_T`) |
| MOSFET level 1 | gate admittance above 1 GHz with `RS`, `RD` (transcapacitance of the charge model); CMOS inverter supply-current peak 7 % |
| MOSFET level 3 | AC `g_m` 7 %, `g_ds` 3 % (ngspice's derivatives are not those of its own DC current); without `VMAX` up to 10 % (ngspice's change of SPICE3f5, `.options badmos3`) |
| Switches, `E F G H`, `POLY`, `B`, lossless `T` | none |
| Common-emitter stage, differential pair, bridge rectifier, RLC, two-stage BJT op amp | none |

**Real models checked.** Texas Instruments' own model archives, fetched by
URL and SHA-256 with `copper models fetch` (never committed), run by the
`#[ignore]`d harness `crates/copper-spice/tests/vendor_models.rs`
(20 November 2026, rerun 22 November 2026). An op amp runs on its data sheet supplies in open loop
(an inductor from the output to the inverting input, a capacitor from that
input to ground); the gain-bandwidth product is 100 times the frequency
where `|A_OL|` falls through 100, as data sheets state it at `G = 100`;
the follower is the small-signal `-3 dB` bandwidth at unity gain.

| Part (archive) | Loads | Operating point | Simulated | Data sheet / product page |
| --- | --- | --- | --- | --- |
| OPA810 (SBOMB73) | yes | converges | GBW 66.2 MHz; follower 124 MHz | GBW 70 MHz |
| OPA1612 (SBOM396) | yes | converges | GBW 91.7 MHz; open-loop crossover 59.9 MHz; follower 50.4 MHz | GBW 80 MHz (`G = 100`); bandwidth 40 MHz (`G = +1`) |
| OPA2134 (SBOM042) | yes | converges | GBW 8.09 MHz | 8 MHz |
| TL072 (SLOJ067) | yes | converges | GBW 3.45 MHz | 3 MHz |
| LM358 (SNOM268, LMx58/LM2904) | yes | converges | GBW 0.963 MHz | 0.7 MHz |
| OPA2277 (SBOM063) | yes | converges | GBW 1.05 MHz | 1 MHz |
| OPA350 (SBOM071) | yes | converges | GBW 39.4 MHz | 38 MHz |
| OPA1641 (SBOM627) | yes | converges | GBW 11.0 MHz | 11 MHz |
| OPA828 (SBOMAJ0) | yes | converges | GBW 45.2 MHz | 45 MHz |
| OPA1656 (SBOMAW6) | yes | converges | GBW 53.1 MHz | 53 MHz |
| TLV9002 (SBOMAL2) | yes | converges | GBW 1.13 MHz | 1 MHz |
| TL431 (SLVM071) | yes (needs `VALUE {expr}` without `=`) | converges: 2.4982 V at 10 mA from a current source (was a false 100.45 V, which ngspice-46 also gives); 2.4980 V fed from 12 V through 1 kOhm, as ngspice | `z_KA` 0.318 ohm at 1 kHz; fed through 1 kOhm the transient settles at 2.4980 V. Fed by an ideal current source the model's loop oscillates between 2.00 V and 2.57 V in a transient run, in ngspice too (trapezoidal and Gear) | 2.495 V (2.440 to 2.550 V); 0.2 ohm |
| CSD18563Q5A (SLPM082) | no: BSIM3 (`LEVEL=7`) channel (its `TNOM=25` alone would now load) | - | - | V_GS(th) 2 V |
| TLV75718P (SBVM780) | yes (needs `.IC` in a subcircuit, `IC=` on a capacitor, a subcircuit defined twice) | converges: 1.8085 V at 1 mA from 3.45 V, as ngspice | `--check-model` passes: quiescent current 5.3 uA, output resistance 64 mohm, rejection 65 dB at 1 Hz, dropout 660 mV at 1 mA, start-up 385 us | 1.8 V; 25 uA; 44 mohm; 52 dB |
| TPS7A20 (SBVM961, `TPS7A20_ADJ_TRANS`) | yes (needs the global parameter `V_out`: `params = values { V_out = 1.8; }`) | converges: 1.8 V and 2.5 V for `V_out` 1.8 and 2.5 | `--check-model` passes: quiescent current 5.1 and 6.7 uA, output resistance 72 mohm, rejection 75 dB at 1 Hz and 1 kHz, dropout 71 mV at 1 mA, start-up 627 and 621 us | 6.5 uA; 63.5 mohm; 95 dB |
| OPA2182 (SBOMB13) | yes | converges | slew rate 5.33 V/us on the check's 2.5 V follower step (the step used to stop with a collapsing time step; ngspice 5.32 V/us), 5.6 V/us on a 10 V step in ngspice | 10 V/us |
| OPA2189 (SBOMAE9) | yes | converges | slew rate 11.6 V/us on the check's 1.8 V step (ngspice 11.6 V/us), 14.0 V/us on a 10 V step in ngspice | 20 V/us |
| OPA548 (SBOM088) | yes | converges: supply current 4.295 mA at +/-30 V (ngspice 4.295 mA) | slew rate 5.8 V/us on the check's 12.7 V step (ngspice 5.9 V/us) | 17 mA; 10 V/us |
| ADA4817 (`ada4817.cir` Rev. 2.1, registered by hand) | yes | converges: 19.0 mA at +/-4.5 V, as ngspice | GBW 415 MHz; open-loop gain 64.0 dB; follower 1.37 GHz with 14.0 dB of peaking (ngspice: the same resonance, 13.1 dB at its 1.06 GHz sample); slew 720 V/us | GBW 410 MHz; 65 dB; 870 V/us |
| ADA4807 (`ADA4807.cir` Rev. 4.0, by hand) | yes | converges: 1.002 mA at +/-4.5 V, as ngspice | GBW 191 MHz; open-loop gain 130.8 dB at 9 V and 3.3 V alike; follower 204 MHz; slew 203 V/us | 180 MHz (`G = +1`); 130 dB at +/-5 V, 113 dB at 3 V; 225 V/us |
| AD8130 (`ad8130.cir` 2012, by hand) | yes | converges: 14.15 mA and 3.0 mV offset at +/-4.5 V, as ngspice | GBW 176 MHz; phase margin 58.0 degrees; follower 245 MHz; slew 2.19 kV/us; noise not modelled (its notes) | 10.8 mA, 0.4 mV; 270 MHz (`G = +1`); 58 degrees; 1090 V/us |

Where these models differ from their data sheets (OPA548 supply current
and slew, OPA2182 and OPA2189 slew), ngspice-46 in PSpice mode gives the
same figure from the same file within 2 %: the figure is the model's, not
the reader's. The TL431, TLV75718P, OPA548, OPA2182 and OPA2189 rows are
compared node by node with ngspice in the gitignored vendor decks of the
reference comparison (every series within its bound). ngspice's PSpice mode
turns the TPS7A20's load switch, a `VSWITCH` with `ROFF` below `RON`, into
an open one (a self-written deck shows it), where PSpice's switch has `ROFF`
at `VOFF`, and rounds the corners of its dropout `TABLE`; with the switch
written with `RON` below `ROFF` and the table as linear segments (the same
laws in PSpice) the model agrees with ngspice at 1 mA, at no load and over
the input from 1.5 V to 5 V. The quiescent currents (TLV75718P 5.29 uA,
TPS7A2018 5.06 uA) and the line rejection at 1 Hz (65.0 dB and 75.0 dB) are
ngspice's too: the models' own figures (the TPS7A20 sets its rejection with
`psrr = 178u`, -75.0 dB; the TLV75718P file says its quiescent current is
not modelled).

The OPA1612's 40 MHz is the data sheet's closed-loop bandwidth at unity
gain, not its open-loop crossover; its gain-bandwidth product is specified
at 80 MHz (`G = 100`). The model's open-loop response was worked out by
hand from its element values (its gain stages and lead networks, and the
local loop around its output stage) and agrees with the reader's within
0.1 % to 1 MHz and 2 % at 60 MHz, so the reader runs the model as written:
the model itself has 15 % more gain-bandwidth and 26 % more follower
bandwidth than the data sheet states.

### Macro and vendor models of one part

```copper
part OPA810 {
    ...
    sim opamp { inp = INP; inn = INN; out = OUT; vp = VP; vn = VN; gbw = 70MHz; open_loop_gain = 112dB; }
    sim spice {
        source = "https://www.ti.com/lit/zip/SBOMB73";
        sha256 = "bee7ec13330e01d291d3e05c3b703647af276f3b174a51d40680d36905c4a0a0";
        member = "opa810_a.lib"; subckt = "OPA810"; dialect = pspice;
        terminals = INP, INN, OUT, VP, VN;
    }
}
```

(`examples/simulation/vendor_models/parts/opa810.copper`.) A unit (or a
single-unit part) may have one built-in block and one `sim spice` block:
they are its macro and vendor models, and a run uses one of them. Without
units both blocks are written without one; on a multi-unit part `sim opamp A`
and `sim spice A` are unit A's, and a unit may have only one of the two. A
unit has at most one block of each sort (`SIM017`). The pin rules hold for
the blocks of each choice on its own: every pin is a role (a terminal) or
unmodelled in the macro blocks, and in the vendor blocks with the macro
blocks of units that have no vendor model; a failure only the vendor choice
has is `SIM106`. Spice blocks share pins with the other units at any
position.

`copper sim --models` chooses ([Running benches](#running-benches)):

| `--models` | Runs |
| --- | --- |
| `default` (the default) | the built-in macro model of every unit that has one; a unit with only a `sim spice` block runs it |
| `vendor` | the `sim spice` model of every unit that has one (its file must be in the cache: `SIM077` or `SIM108` otherwise); other units their built-in model |
| `macro` | built-in models only; a part with a unit that has only a `sim spice` block is `SIM107` |

The default is the macro model because it needs no downloaded file and runs
in milliseconds, so a board's benches give the same result on every machine
and CopperLib parts can carry vendor references without making every board
that uses them depend on a download; the vendor model is a deliberate choice
per run. The results name the model each component ran with, as always.

### Vendor files registered by hand

```copper
sim spice {
    sha256 = "ea71baae252baa830fa26c0124be0123e6d734ca97edcacdc9caf55eae954dc7";   // of the file you download
    download = "ADA4817 SPICE macro model (ada4817.cir, Rev. 2.1), analog.com product page (https://www.analog.com/en/products/ada4817-1.html), downloaded by hand";
    subckt = "ADA4817"; dialect = pspice; terminals = INP, INN, VP, VN, OUT, FB, PD;
    unmodelled = NC, EP;
}
```

A vendor file that a script cannot fetch is pinned by its hash and carries a
note saying where to get it. The user downloads it and registers it:

```console
copper models add BOARD.copper ~/Downloads/ada4817.cir
```

`copper models add BOARD FILE...` reads each file, finds the part of the
board whose `sim spice` block declares its SHA-256, and copies it into the
board project's `.copper-cache/spice/<sha256>/` under its own file name (a
`source` URL model under its URL's file name, as `fetch` would). A file whose
hash no part declares is refused, and the message gives its SHA-256 and the
`.SUBCKT` cards it holds, so the block can be written from it. `copper models
list` shows a registered model with its note, `fetch` does not try to
download it. A run that needs it while it is not in the cache stops with
`SIM108`, naming the note and the command. The cache is local and
gitignored; the board builds the same everywhere the same bytes are
registered. The analyzer example's Analog Devices parts
(`examples/simulation/impedance_analyzer/parts/analog_ada4817.copper`,
`analog_ada4807.copper`, `analog_ad8130.copper`) carry such blocks for the
three Analog Devices models and describe the steps; the models load and agree
with ngspice-46 (plan I3, `docs/simulation-improvement-plan.md`).

### Checking a part's models

```console
copper sim --check-model OPA2277UA board.copper --supply 30V
copper sim --check-model OPA547T board.copper --supply 60V --tie ILIM=vn
```

`--check-model PART` runs a standard bench set on a part of the board's
library (its qualified name, its name after the namespace, or its declared
name) instead of the board's benches, on the macro model and, where the unit
has one, the vendor model, and prints one table per unit (a unit with the
same models as an earlier one is not run again):

| Kind | Circuit | Figures (declared value they are judged against) |
| --- | --- | --- |
| `opamp`, `diffamp` | supplies `+S/2` and `-S/2` (`--supply S`, default 10 V), 10 kohm load; a follower, and the open loop through 1 GH from the output to the inverting input (`fb` for a diffamp, whose `inn` and `ref` are grounded) with 1 GF from there to ground | supply current at the follower's operating point (`quiescent_current`, 5 %), output offset, open-loop gain at 1 mHz (`open_loop_gain`, 1 dB), gain-bandwidth as 100 times the frequency where the open-loop gain falls through 40 dB (`gbw`, 5 %), unity-gain frequency and phase margin, the follower's -3 dB bandwidth and peaking, the input-referred voltage noise at `max(1 kHz, 100 voltage_noise_corner)` (`voltage_noise sqrt(1 + corner / f)`, 5 %) and at 10 Hz, and the 20 to 80 % slew rate of a follower step of eight times `slew_rate / (2 pi gbw)`, at least 0.5 V and at most `0.4 S`, so that it slews over that span (`slew_rate`, 10 %); the common-mode rejection `A_OL / A_cm` (both inputs driven, the inverting one by a 0 V source with 1 V AC above the held node) and the supply rejection `A_OL / A_s` (1 V AC on one rail, the worse rail's) at 1 mHz or a hundredth of the lower corner, and at `cmrr_corner` and `psrr_corner` (the block's curve there, with its second pole, 1 dB) |
| `regulator`, `reference` | input `|output_voltage| + dropout + 1 V` (`--supply` sets its magnitude), `en` tied to `in` | input current at no load (`quiescent_current`, 5 %), output at 1 mA (`output_voltage` less the drop across `output_resistance`, 1 %), output resistance at 1 Hz and the impedance at `output_impedance_corner` (`sqrt(2)` times it), line rejection at 1 Hz and at `psrr_corner` (3 dB less), dropout at 1 mA, efficiency at 100 mA or half the current limit (`efficiency` with the `quiescent_current` drawn on top, as the model draws it, 2 points), output noise at `max(1 kHz, 100 corner)`, and the time after which the output stays above 90 % of its set point once the input ramps up from 0 V over 5 % of the run (`0.9 soft_start` or `startup_time`, 10 %) |

A figure the block does not declare is printed, not judged; for a rail model
it is left out when the macro model is ideal in it (no quiescent current, no
noise) and only the vendor model has a value. **A unit passes** when every
model it has loads (the file is read and the subcircuit expanded), every
operating point converges and every judged figure lies within its
tolerance. The vendor model's figures are not judged against the block: they
are printed beside the macro model's with their difference, and marked
`DIFFERS` beyond 25 % (3 dB, 30 degrees). A vendor file that is not in the
cache is reported as not run and leaves the verdict to the macro model; a
vendor file that does not load or converge fails the unit, and a vendor
model's transient run that fails (the solver's step collapsing in its
netlist) is reported in a note and its figure left out. A vendor
subcircuit's pins that the macro block leaves unmodelled are open unless
`--tie PIN=ROLE` ties them to a role's node (`vp`, `vn`, `out`, `in`, `gnd`,
...; repeatable or comma-separated). Transient runs are bounded by
`--tran-budget SECONDS` (default 120 s each; a run that takes longer is
reported as not finished and its figure is not judged), and `--no-tran`
leaves them out. The exit status is 1 when a unit fails, 2 when the part
cannot be checked (`SIM109`: no such part, no sim block, only a `sim spice`
block, a kind other than these four, a `--tie` of a pin the part does not
have).

#### Data-sheet figures

```copper
sim opamp A {
    inp = INA_P; inn = INA_N; out = OUTA; vp = VP; vn = VM;
    gbw = 14MHz; cmrr = 168dB; quiescent_current = 1.3mA; input_offset_voltage = 1.5uV; ...
    datasheet cmrr { min = 146dB; }                   // 7.7 EC p. 10
    datasheet input_offset_voltage { max = 5uV; }     // +/-: the magnitude is judged
    datasheet quiescent_current { max = 1.7mA; }
    datasheet follower_bandwidth { typ = 8MHz; }      // UGB at AV = 1
}
```

The block's parameters are the data sheet's typicals, and the macro model is
judged against them. `datasheet FIGURE { min = q; typ = q; max = q; }` (at
least one) states what the data sheet guarantees, so that `--check-model`
judges the part, not only the macro model against its own block: both models
are judged against `min` and `max` (columns `data sheet` and `vendor
verdict`); `typ` is shown, not judged. A `typ` for a figure the block declares
as a parameter is refused (the block's value is the typical); a figure without
a parameter (`unity_gain_frequency`, `phase_margin`, `follower_bandwidth`, a
regulator's `startup_time`) may have one. The figures, each judged on the
check's figure of the table above at the check's conditions (`--supply`, 10
kohm, 1 mA): amplifiers `quiescent_current`, `input_offset_voltage` (the
follower's output offset, by magnitude), `open_loop_gain`, `gbw`,
`unity_gain_frequency`, `phase_margin` (deg), `follower_bandwidth`,
`voltage_noise`, `slew_rate`, `cmrr`, `psrr` (DC); rail models
`quiescent_current`, `output_voltage`, `output_resistance`, `psrr`, `dropout`,
`efficiency`, `voltage_noise`, `startup_time`. A limit belongs to the
conditions the data sheet states it at; enter it only where the check
measures there.

**Verdict.** A macro figure outside a limit fails the unit. A vendor figure
outside one is marked `FAIL` in its column and listed in a note (`the vendor
model is outside the data sheet: ...`), and the unit's verdict stays the
macro model's: the vendor file is the manufacturer's and cannot be corrected
in the part, and the default run uses the macro model. Diagnostics, all
`SIM117`: an unknown figure (with a hint), a key other than `min`, `typ`,
`max`, a value of the wrong dimension (`SIM018`), `min`, `typ`, `max` that
decrease, a figure entered twice, an entry in a `sim spice` block or a kind
`--check-model` has no bench set for.

### Benches

A bench is its own document. A source file holds one document, so a board's
benches live in `.copper` files in a `benches/` directory beside the board
file (`examples/simulation/howland_pump/benches/flatness.copper`). Every bench
there names its target: the board, or a module of the board's design
([Benches for a module](#benches-for-a-module)). A bench for a board that no
`.copper` file beside `benches/` declares, and that is no module of the
board, is an error (`SIM030`); a bench for a sibling board belongs to that
board. A bench file is not a compiler entry source.

```copper
bench CurrentFlatness for HowlandPump {
    replace J_IN with source { out = J_IN.1; ref = GND; ac = 0.15V; }
    ignore J_OUT, J_PWR;
    param R_LOAD_VALUE = 1kohm;
    component R_LOAD: RESISTOR { value = R_LOAD_VALUE; }
    net J_OUT.1 { R_LOAD.1; }   // joins the board net at that pin (LOAD)
    net GND { R_LOAD.2; }       // joins the board net GND
    analysis ac { from = 1kHz; to = 1MHz; points_per_decade = 20; }
    step R_LOAD_VALUE in 100ohm, 1kohm, 10kohm;
    let i_load = I(R_LOAD);
    measure flatness = max(abs(mag(i_load) / 15uA - 1)) { max = 1%; }
    plot mag(i_load), phase(i_load);
}
```

| Statement | Meaning and checks |
| --- | --- |
| `use library "..."` | Parts for bench components, besides the board's. Package imports are not supported in benches yet (`SIM031`). |
| `use layout;` | Runs the bench with the parasitics of the routed board as well as without them ([Layout parasitics](#layout-parasitics); `SIM118`-`SIM120`). |
| `param NAME = q;` | A bench param, or an override of a board param of the same dimension (`SIM003`). An override changes the value of every board component that uses the param. |
| `param TEMP = 85degC;` | The temperature of the run (27 degC without it), steppable like any param ([Temperature](#temperature); `SIM110`). |
| `component REF: PART { ... }` | A simulation-only component (`SIM032`, `SIM033`). It needs a model: a passive with a value of its dimension, or a part with `sim` blocks (`SIM034`). Each of its pins (each role pin for a modelled part) is on one bench net (`SIM035`, `SIM036`). A capacitor of 0 F (bench or board, also a stepped or param value) is absent: no element, its pins open, so a fixture can hold an optional stray that a bench sets to 0 F. |
| `net NAME { REF.PIN; ... }` | Lists bench component pins. A net named by a board net joins it (a board bench names a net of a module instance by its path, `net AFE/E_HC { ... }`); a net named `COMPONENT.PIN` by a board pin joins the board net at that pin; any other name is a new net, which needs two or more pins (`SIM037`). Board pins are joined by naming them, never listed. Nets of one name are one net with the pins of all of them: a bench adds a pin to a fixture's net by declaring the net again with that pin. |
| `replace X with KIND { ... }` | Swaps a board component or supply for a built-in model; roles name nodes: a board net, a bench net or `COMPONENT.PIN` (`SIM038`, `SIM039`). |
| `supply NAME { voltage = q; net = NET; }` | A bench supply: an ideal DC voltage source from a net of the target to ground, an AC short; a 0 V one makes its net the ground. It takes `voltage` and `net` only (no `source`, no `external`); its name is new, its net is a net of the target (a module's port names its net) and no other supply drives it (`SIM048`). It cannot be replaced or ignored (`SIM038`). |
| `model NAME: KIND { ... }` | A built-in model the bench adds, on nodes as for `replace`: a stimulus such as `model DDS: source { out = DDS_OUT; ref = GND; ac = 0.3V; output_resistance = 200ohm; }` on a module port, or a `load`. Its name is new (`SIM049`); `I(NAME)` and `I(NAME.ROLE)` read the current into its terminals ([Expressions](#expressions)). |
| `ignore X, Y;` | Removes components or supplies; their pins are open (`SIM038`). |
| `analysis ac { from; to; points_per_decade; }`, `analysis op;` | One analysis, or several, each with its own measures and plots ([Several analyses](#several-analyses); `SIM040`, `SIM097`). `0 < from < to`; `points_per_decade` is 1 to 10000. `analysis NAME: KIND { ... }` names one of several. |
| `analysis tran { stop; start; max_step; reltol; accuracy; uic; }` | A transient run from 0 to `stop` ([Transient analysis](#transient-analysis); `SIM069`). |
| `analysis tran { ...; steady = 1kHz; }` | The run starts at `start` in the periodic steady state of that fundamental (or period, `steady = 1ms;`), found by shooting ([Periodic steady state](#periodic-steady-state); `SIM112`). |
| `analysis tran { ...; max_step = 20ns; noise = true; seed = 7; }` | Transient noise: the circuit's noise generators as seeded random currents sampled every `max_step` ([Transient noise](#transient-noise); `SIM114`). |
| `analysis dc { sweep = NAME; from; to; step; }` (or `points = N;`) | Operating points over a swept param, source or supply ([DC sweep](#dc-sweep); `SIM074`). |
| `analysis loop { from; to; points_per_decade; probe = U1.OUT; }` | The loop gain at a component pin, read through a 0 V probe in series with it ([Stability analysis](#stability-analysis); `SIM098`). |
| `analysis pz;`, `analysis pz { input = SRC; output = V(OUT); }` | The poles of the linearised circuit, and the zeros of `V(OUT)` per unit of `SRC`; the built-in measure `stable` ([Stability analysis](#stability-analysis); `SIM100`). |
| `ic V(NODE) = q;`, `ic C1 = q;`, `ic L1 = q;` | The state a transient run starts from: a node voltage, a capacitor's voltage, an inductor's current ([Transient analysis](#transient-analysis); `SIM075`). |
| `analysis noise { from; to; points_per_decade; output = V(OUT); input = SRC; }` | A noise sweep of `V(OUT)` or `V(P, N)`, or of several (`output = V(A), V(B);`), optionally referred to a source ([Noise analysis](#noise-analysis); `SIM040`, `SIM094`). |
| `tolerance TARGET = q;` | The tolerance of a param, of a passive component (overriding its own `tolerance`) or of a model parameter `COMPONENT.PARAMETER` ([Tolerances, Monte Carlo and worst case](#tolerances-monte-carlo-and-worst-case); `SIM091`). |
| `tolerance A, B = t match m;` | A matched group of passives and model parameters (`RN.resistance` is one member per unit that declares it): every member within `t`, every ratio within `m` (`SIM091`, `SIM092`). |
| `montecarlo { runs = N; seed = S; distribution = uniform; }`, `worstcase;` | Runs the bench over its tolerances: sampled boards, or the sensitivity corners (`SIM090`, `SIM092`, `SIM093`). |
| `step PARAM in a, b, c;` | Repeats the run over values of the param's dimension; several steps nest, the first outermost (`SIM041`). |
| `step PARAM from a to b by s;`, `step PARAM from a to b points n;` | A stepped range: from `a` towards `b` by `s` (with `b` itself when the steps do not land on it; `a > b` runs down), or `n` evenly spaced values with both ends, computed exactly in decimals, at most 1000 values (`SIM115`). It nests with other steps like a list; a zipped step takes lists only. |
| `step A, B in (a1, b1), (a2, b2);` | A zipped step: the params move together, one tuple per run, each tuple with one value per param (`SIM041`). It nests with other steps like a plain one. |
| `reference NAME { PARAM = q; ... }` | A reference run: at every step the bench is also solved with these params overridden (derived params that are not overridden follow them), for `reference(x, NAME)`. It models a calibration standard: `z / reference(z / z_true, CARD)` is a result calibrated on the standard (`SIM047`). |
| `let NAME = expr;` | A named expression, visible to later statements (`SIM042`). It is evaluated when a measure or plot first reads it, directly or through another let; a let that nothing reads is checked but never evaluated, so it cannot stop the run (a `0 / 0` at `t = 0` of a let a transient bench does not read). |
| `measure NAME = expr { min = q; max = q; where C and C; }` | One real value per step; the limits block is optional. Limits have the measure's dimension; a plain number or `%` is dimensionless (`SIM043`). A limit may name a param, and so differ per step. `where` scopes the limits to the steps whose params satisfy every comparison ([Limits per step](#limits-per-step); `SIM072`). |
| `plot expr, expr;` | Real values swept over the analysis axis (`SIM044`). |

A bench may start from shared setup: `bench NAME for TARGET using FIXTURE, FIXTURE { ... }`
([Fixtures](#fixtures)).

#### Limits per step

```copper
step R_SOIL in 10ohm, 100ohm, 1kohm;
measure z_error = max(abs(mag(z) / Z_DUT - 1)) { max = 1%; where R_SOIL <= 100ohm; }
```

A `where` in a measure's limits block holds comparisons (`<`, `<=`, `>`,
`>=`, `==`, `!=`) of params, numbers and quantities joined with `and`; both
sides of each are arithmetic of the same units (`+ - * /`, no probes or
functions; `SIM072`). The limits apply at the steps where every comparison
holds, evaluated at each step's own params (derived params re-derived,
equality within 1e-9 relative); at the other steps the measure is reported
without limits (`pass` null). The worst step is the covered step with the
least margin, Monte Carlo and worst-case runs judge covered steps only (the
`where` reads the step's nominal params, never a run's varied ones), and a
`where` that holds at no step is an error of the run. A measure has one
`where` and needs `min` or `max` with it. The text table shows the limits as
`max 1 % where R_SOIL <= 100ohm (2 of 3 steps)`, the results JSON adds
`where`, `covered_steps` and a per-step `covered`, and the HTML page draws
the limit only for the steps it covers. A limit that names a param (`max =
PUMP_SWING;`) is the other way to make limits differ between steps; with
either, the page draws one limit line or window per distinct limit,
labelled with the steps it applies to.

#### Fixtures

```copper
// benches/loaded_pump.copper
fixture LoadedPump for HowlandPump {
    replace J_IN with source { out = J_IN.1; ref = GND; ac = 0.15V; }
    ignore J_OUT, J_PWR;
    param R_LOAD_VALUE = 1kohm;
    component R_LOAD: RESISTOR { value = R_LOAD_VALUE; }
    net J_OUT.1 { R_LOAD.1; }
    net GND { R_LOAD.2; }
}

// benches/noise.copper
bench MeasurementNoise for HowlandPump using LoadedPump {
    replace J_IN with source { out = J_IN.1; ref = GND; ac = 0.15V; output_resistance = 50ohm; }
    analysis noise { ... }
}
```

(`examples/simulation/howland_pump/benches/`.) A fixture is a document of
its own in `benches/`, `fixture NAME for TARGET { ... }`, holding bench setup
that several benches share: `use library`, `use layout`, `param`, `component`, `net`,
`supply`, `model`, `replace`, `ignore`, `let`, `reference`, `ic` and
`tolerance`. It is not a bench and is not run; `analysis`, `step`,
`measure`, `plot`, `montecarlo` and `worstcase` belong in the bench
(`SIM073`). `bench NAME for TARGET using A, B { ... }` compiles as if the
declarations of `A`, then `B`, stood before the bench's own: every check is
the bench's, and errors name the fixture's file. A bench declaration of the
same param, `supply`, `model`, `replace` target or bench `component` as a
fixture's takes the fixture declaration's place (so params the fixture
derives from it follow the bench's value); anything else declared twice is
the usual duplicate error, except nets: a net of a fixture's net's name adds
its pins to that net. A fixture names the bench's target (the same board or
module, `SIM073`) and must be in the same `benches/` directory; an unknown
fixture is `SIM073`.

A fixture may use other fixtures, `fixture SoilWithStrays for T using Soil
{ ... }`: they come first, and its own declarations of the same keys as a
fixture it uses (directly or through another) take their places, so a
fixture can change another's param or component. Each fixture is included
once however many fixtures and the bench name it (`using Soil,
SoilWithStrays` is `Soil` then `SoilWithStrays`); two fixtures that do not use
one another still may not declare the same param. A fixture that uses itself
through others is `SIM073`. The bench JSON lists every fixture it compiled
with, in that order (`fixtures`).

Every board component must be modelled, replaced or ignored (`SIM034`): there
are no silent ideal parts. Passives (parts whose category is
`passive.resistor`, `passive.capacitor` or `passive.inductor`) are ideal
elements of their value; parts with `sim` blocks use them. Board supplies are
ideal DC voltage sources from their net to ground unless replaced or ignored;
a supply with a `source` component is driven by that component. The net of
the board's 0 V supply is the simulation ground; a bench needs exactly one
such net, and the ground supply cannot be replaced or ignored (`SIM046`).

#### Several analyses

```copper
bench Response for RC {
    replace J1 with source { out = J1.1; ref = GND; dc = 1V; ac = 1V; }
    let h = V(VOUT) / V(VIN);                 // shared: before the first analysis
    analysis op;
    measure dc_out = V(VOUT);
    analysis wide: ac { from = 10Hz; to = 100kHz; points_per_decade = 10; }
    measure corner = cross(db(h), -3.0103dB);
    plot mag(h);
    analysis narrow: ac { from = 1kHz; to = 2kHz; points_per_decade = 50; }
    measure gain_1k = mag(at(h, 1kHz));
}
```

A bench may run several analyses of one circuit. Each `analysis` starts its
section: the `let`, `measure` and `plot` statements after it, up to the next
`analysis`, belong to it. Everything else (components, nets, supplies,
models, replacements, params, steps, references, tolerances and the method)
is the bench's and applies to every section, and so are the lets before the
first analysis (fixture lets among them); a section sees the shared lets its
own statements read, directly or through other lets, so a shared let that
only another analysis can type does not stop it. A measure or plot before the
first analysis is `SIM097`, as are two analyses of one name: an analysis is
named `analysis NAME: KIND { ... }`, or by its kind when it is the only one
of that kind. `ic` statements go to the transient sections (`SIM075` when
there is none). With one analysis a bench is as before, whatever the order of
its statements.

Each section runs as a bench of its own named `BENCH.SECTION`
(`Response.op`, `Response.wide`): its own table, CSV and HTML page, and a
bench entry in the results JSON with `bench` (`Response`) and `section`
(`wide`). `copper sim --bench Response` runs every section, `--bench
Response.wide` one of them. Measure names are per section.

#### Benches for a module

`bench NAME for MODULE` simulates one module definition of the board's design
on its own: its components and nets under their local names (`U_DRV`, not
`AFE/U_DRV`), with nested module instances expanded below it, and its ports
as the nets they are on; a port whose name is not its net's names that net.
Nothing outside the module is in the circuit, so the bench needs no `ignore`
for the rest of the board. `MODULE` is the definition's own name or its
qualified name (`analog.AnalogFrontEnd`), and must name one module of the
design (`SIM030`); the bench file sits in `benches/` beside the board that
instantiates the module, and `copper sim BOARD.copper` runs it with the
board's benches.

A module declares no rails, so the bench supplies its ports: `supply` for
each rail (one of them at 0 V, whose net is the ground, `SIM046`) and `model`
for each signal source that drives a port. The module's params are the
bench's params, which the bench may override and step like a board's.

```copper
bench SoilSweep for AnalogFrontEnd {
    supply POS { voltage = 4.5V; net = VP; }
    supply NEG { voltage = -4.48V; net = VN; }
    supply MID { voltage = 1.65V; net = V_MID; }
    supply GROUND { voltage = 0V; net = GND; }
    model DDS: source { out = DDS_OUT; ref = GND; ac = 0.3V; output_resistance = 200ohm; }
    ...
}
```

A bench for a module exercises the circuit every instance of it places on
the board; what the instance's surroundings contribute (the regulators that
make the rails, the DDS, the loads on its outputs) is in the bench's own
port conditions, and the results name them (bench supplies and models are
listed with `bench` true).

### Expressions

Bench expressions are typed. Precedence, lowest first: `+` and `-`; `*` and
`/`; unary `-`; then literals, names, calls and parentheses. Operators
associate to the left. Because `-` is part of identifiers (`x-1` is one
name), subtraction needs spaces: `mag(i) / 15uA - 1`.

| Form | Type |
| --- | --- |
| `2`, `15uA`, `1%`, `4nV/rtHz` | A dimensionless number or a quantity; `%` is dimensionless. |
| `NAME` | A param (its nominal value) or an earlier `let` (`SIM062`). |
| `V(node)`, `V(a, b)` | Voltage of a node against ground, or between two nodes. A node is a board net, a bench net or `COMPONENT.PIN` (`SIM039`). |
| `I(X)`, `I(X.PIN)` | Current into a pin; `I(X)` of a two-terminal component is the current into its first pin (`SIM045`): positive when current flows from the net into the pin, so a resistor carrying current from its first pin to its second reads positive at its first pin and negative at its second. The supply pins of a built-in amplifier carry current only when its block declares `quiescent_current` ([Part `sim` blocks](#part-sim-blocks)); otherwise they read 0. |
| `I(X)`, `I(X.ROLE)` of a replaced component or bench model | The current into a terminal of the model the bench placed: `ROLE` is a role of its kind (`I(J_IN.out)`), and `I(X)` of a two-terminal kind (`source`, `load`, `diode`) is its first role's. The part's own pins are not the model's terminals: `I(J_IN.1)` of a replaced connector is `SIM045`, which names the roles to write instead. A switch's control pins carry no current, and neither do the `vp` and `vn` roles of an amplifier unless the model declares `quiescent_current` (`SIM045` otherwise). |
| `I(S)` of a supply | The current supply `S` delivers into its net: positive when it sources current (a loaded positive rail), negative when it sinks it. For a supply simulated as its DC source and for one replaced with a model (then also `I(S.ROLE)`, into a terminal of the model, as above). The ground supply, an ignored supply and one driven by a component have none (`SIM045`). |
| `a < b`, `<=`, `>`, `>=`, `==`, `!=` | A comparison of two real values of the same units; allowed only as the argument of `upto` and `downto`, as the condition of `if`, and in a limit's `where` (`SIM072`). |
| `if(a < b, x, y)` | `x` where the comparison holds and `y` where it does not, per sample when the comparison varies over the axis (equality within 1e-9 relative, as in a `where`). `x` and `y` have the same units (`SIM065`); the result is complex or swept when either is. A condition that does not vary evaluates only the branch it chooses; with one that varies, a sample of the branch not chosen there may be infinite or undefined (`if(mag(i) > 1nA, V(OUT) / i, 0ohm)`). |
| `upto(a < b)`, `downto(a < b)` | The axis value up to which the comparison (`<`, `<=`, `>`, `>=`) holds from the start of the axis, or down to which it holds from its end: the bandwidth `upto(db(H) > -3dB)`, the highest frequency at which a noise density stays below a limit (`upto(noise() < 10nV/rtHz)`), the input voltage where an amplifier leaves its linear range (`upto(V(OUT) < 4.4V)` in a dc sweep). Between the last sample where it holds and the first where it fails the margin (`b - a`, or `a - b` for `>`) is taken as linear in log frequency on a frequency axis and linear on a time or dc axis, and the crossing of zero is returned: at an RC corner sampled at 20 points per decade within 2e-4. The end of the axis when it holds everywhere (a lower bound). When it fails at the first sample the value is **never**: so is every value computed from it (`upto(...) / 2`, `at(x, upto(...))`), a measure that is never fails every limit that covers its step (the condition held nowhere), and without limits it is reported, not an error. The text table and the HTML page show `never` (`366 kHz to 1 MHz, never at 2 steps` over steps); the results JSON has `"value": null` and `"never": true` for that step; Monte Carlo and worst-case runs count a never value as outside its limits and leave it out of the minimum, maximum, mean and standard deviation (a statistic of no value is null). A plot that reads one is an error. |
| `integrate(x)`, `integrate(x, from, to)` | The integral of a real swept value over the axis, trapezoidal in the axis variable (time, frequency or the swept value), a window's ends interpolated as the windows are; its units are `x`'s times the axis's (`integrate(I(R1))` is a charge). |
| `mag`, `abs`, `re`, `im` | Real, of the argument's dimension. |
| `phase` | Real, deg; a swept phase is unwrapped along the axis, starting in (-180, 180]. `db` is real, dB: `20 log10(abs(x))` with `x` in its base unit. |
| `min`, `max`, `mean` | Reduce a real swept value over the analysis axis (`SIM066`, `SIM067`); `mean` is the mean of the samples, on the logarithmic ac axis the mean over log frequency. `max(x, from, to)` and the other windows reduce over a sub-band (or a time window, or part of a dc sweep): the samples inside it plus its two ends, interpolated as `at` interpolates (linear in log frequency on the ac and noise axes); `max(mag(H), 1kHz, 10kHz)` is the largest gain in that band. |
| `reference(x, NAME)` | `x` as the reference run `NAME` computes it, at the same step; its type is `x`'s. `x` cannot itself read a reference (`SIM047`); lets that read one are not evaluated in reference runs. A reference cannot change the analysis axis: when the reference run's axis points are not the bench's (a reference that sets a param the analysis's bounds read, or a transient run whose time steps come out otherwise), the run stops with `SIM121`, never pairing samples of different points. |
| `at(x, f)` | `x` at one frequency of the ac or noise axis (`SIM068`). At a sample, the sample; between two samples the circuit is solved at `f` itself (with the step's reference runs): `x`'s swept parts (probes, lets of them, noise densities) are evaluated there and its scalar parts (`max(...)`, other `at(...)`, params) as on the whole axis, and a phase is taken on the branch of the sweep's unwrapped phase at `f`. The result is the exact response at `f`, independent of `points_per_decade`. `f` must lie within the axis. In `analysis tran` and `analysis dc` it is interpolated, see there. |

| `noise()`, `noise(X)` | `analysis noise` only (`SIM085`): the output noise density, real and swept, V/rtHz; `noise(X)` the part of it that component or bench model `X` contributes (all of its generators, every unit of a multi-unit part; `SIM087`). With several outputs, name one (`SIM095`). |
| `noise(Q)`, `noise(Q, X)` | The noise density of quantity `Q`, and the part `X` contributes: `Q` is an output of the analysis (`noise(V(OUT))`) or any small-signal quantity built from `V(...)` probes, params, numbers, `+ - * /`, lets of those and `reference(...)` values, such as a let `z = V(A) / V(B)` (`noise(z)`; `SIM095`). Its units are `Q`'s per root hertz ([Noise analysis](#noise-analysis)). A name that is both a let and a contributor is `SIM087`. |
| `input_noise()`, `input_noise(Q)` | The output noise density referred to the analysis's `input` (`SIM086`): divided by the input's transfer to the output (to `Q`); V/rtHz for a voltage source, A/rtHz for a current source. |
| `noise_rms(x, from, to)` | The RMS of the density `x` over the band, `sqrt(integral of x^2 df)`: `noise_rms(noise(), 10Hz, 20kHz)` is a voltage (`SIM088`). |
| `noise_share(x, from, to)` | The fraction of the noise power over the band of the quantity whose noise `x` reads that `x` carries: `noise_share(noise(R1), 10Hz, 20kHz)` of the output, `noise_share(noise(V(B), R1), ...)` of output `V(B)`, dimensionless; `x` reads one quantity and has its noise units (`SIM088`). |
| `loop_gain()` | `analysis loop` only (`SIM099`): the loop gain at the probe, complex, dimensionless and swept over frequency ([Stability analysis](#stability-analysis)). |
| `phase_margin(T)`, `gain_margin(T)`, `crossover(T)`, `phase_crossover(T)` | The margins of a loop gain `T`, a dimensionless complex value swept over frequency (`loop_gain()`, or a loop broken by hand in an ac analysis; `SIM099`): `crossover` the first frequency where `abs(T)` falls through 1, `phase_margin` 180 degrees plus the phase there, `phase_crossover` the first frequency where the phase falls through -180 degrees, `gain_margin` `-20 log10 abs(T)` there, dB. The phase is unwrapped from the lowest frequency. Without such a crossing in the sweep the value is **never**, as for `upto`. |
| `stable()`, `damping()` | `analysis pz` only (`SIM100`): 1 when no pole is in the right half-plane (else 0), and the smallest damping ratio of the poles, dimensionless ([Stability analysis](#stability-analysis)). |

In `analysis ac` probes are complex and swept over frequency; in
`analysis op` they are real single values; `analysis loop` and `analysis
pz` have no `V(...)` or `I(...)` (`SIM101`); in `analysis tran` they are real
and swept over time, with the time-domain functions of
[Transient analysis](#transient-analysis); in `analysis noise` `V(...)` and
`I(...)` are the AC sweep at the noise frequencies (the transfer from the
bench's `ac` sources), as in `analysis ac`. Products and quotients combine
dimensions (`V(a) / I(R1)` is a resistance, `R * C` a time); sums of
mismatched dimensions are errors (`SIM065`). Unknown functions, wrong
argument counts and unknown units are `SIM063`, `SIM064` and `SIM061`.

### Noise analysis

```copper
bench MeasurementNoise for LowNoisePreamp {
    replace J_IN with source { out = J_IN.1; ref = GND; ac = 1mV; output_resistance = 1kohm; }
    ignore J_OUT, J_PWR;
    analysis noise {
        from = 1Hz; to = 1MHz; points_per_decade = 20;
        output = V(VOUT);
        input = J_IN;
        temperature = 27degC;
    }
    measure en_in_1khz = at(input_noise(), 1kHz) { max = 7nV/rtHz; }
    measure vn_audio = noise_rms(noise(), 10Hz, 20kHz) { max = 0.012mV; }
    measure amplifier_share = noise_share(noise(U1), 10Hz, 20kHz) { max = 25%; }
    plot noise(), input_noise(), noise(J_IN), noise(R_G), noise(U1);
}
```

(`examples/simulation/preamp/benches/noise.copper`.) `from`, `to` and
`points_per_decade` are as for `analysis ac`; `output` is a voltage probe,
`V(NODE)` or `V(P, N)`, of nodes as `V(...)` takes them, or several of them,
`output = V(V_MON_1), V(I_MON);`, each named once (`SIM094`). `input`
names a source: a bench `model` of kind `source`, or a component or supply
replaced with one (`SIM094`); without it `input_noise()` is an error.
Every generator is evaluated at the bench temperature (`param TEMP`, 27
degC without it; [Temperature](#temperature)). A bench without `TEMP` may
instead give the analysis a noise temperature of its own, `temperature =
27degC;` (`degC` or `K`, not a param): the noise of every generator is then
taken at it while the devices stay at 27 degC. With `TEMP` the analysis
declares none (`SIM110`).

With several outputs every noise probe names its quantity: `noise(V(V_MON_1))`,
`noise(V(V_MON_1), U1)`, `input_noise(V(I_MON))` (`SIM095`), and the results
have one contributor table per output (the text table one line per output).
Each output is its own transposed solve per frequency, so its numbers are
those of a bench with that output alone, to the last digit.

**Noise of a derived quantity.** `noise(Q)` of a quantity that is no output,
such as the impedance a firmware computes from two channels, `let z = V(V_MON) /
(-V(I_MON) / R_TIA);`, is `Q`'s small-signal response to every generator:
at each frequency `Q` is linearised in its voltage probes at the AC solution
(`dQ = sum of (dQ / dV_k) dV_k`, the derivatives of `+ - * /` over complex
values; params, numbers and `reference(...)` values are constants), and that
weighted sum of node voltages is the output of one more transposed solve.
Generators therefore combine with their signs before they are summed as
powers: a source that both `V(A)` and `V(B)` see moves `V(A) / V(B)` only as
far as their ratio changes (a drive's noise current that reaches the voltage
and the current channel of an impedance measurement alike cancels in the
impedance), which combining the channels' noise by hand as uncorrelated
cannot show. The density has `Q`'s units per root hertz; `noise(z) /
mag(z)` is the relative noise of `z`. Of a measured phasor `Q` with noise of
density `n`, the magnitude's relative RMS over a band and the phase's RMS in
radians are each `noise_rms(noise(Q) / mag(Q), from, to)`: each carries half
the noise power, and `mag(Q)` is the phasor's peak. `input_noise(Q)` refers
it to the analysis's input (an error when `Q` has no gain from it).

The noise generators are uncorrelated:

| Element | Noise |
| --- | --- |
| a passive resistor, a `load` resistance, a `source` output resistance | thermal, `4 k T / R` as a current across it |
| an op-amp or differential amplifier with `voltage_noise` | `e_n` in series with its `inp`, power density `e_n^2 (1 + voltage_noise_corner / f)` |
| an op-amp or differential amplifier with `current_noise` | one current from each of `inp` and `inn` to ground, each `i_n^2 (1 + current_noise_corner / f)` |
| a diode | shot noise across the junction, `2 q I` with `I` the magnitude of its operating-point current; its `series_resistance` is a resistor with thermal noise |
| a switch | thermal noise of its resistance in its operating-point state, `4 k T / R_on` or `4 k T / R_off` |

A circuit with diodes or switches is solved at its Newton operating point
first and analysed with their small-signal admittance there, as `analysis ac`
does; the shot noise uses the junction current there (without the 1 pS
`G_MIN` part), labelled `D1 shot noise` in the contributor table, and
`noise(D1)` holds it together with the series resistance's thermal noise.
The resistors inside an amplifier model (its gain and pole elements, output
resistance and input resistances) are noiseless, as are capacitors,
inductors, sources and supplies. The amplifier's voltage noise drives its
gain stage behind the input capacitances, so the `e_n` times input
capacitance current is not modelled, nor any noise of a differential
amplifier's feedback pair. The solver computes every generator's transfer
to the output with one transposed solve per frequency (the adjoint method).

`noise_rms` and `noise_share` integrate between samples as power laws (a
straight line in log-log): exact for white noise, 1/f noise and a single
pole's `1/f^2` skirt; where white and 1/f noise meet, the error is below
1e-4 at 10 points per decade and 2e-5 at 50. The band must lie inside the
analysis range. The HTML page adds a table of every contributor's RMS over
the analysis band and its share of the output noise power, ranked; the
results JSON has it per step (`noise`, see [Running benches](#running-benches)).

### Temperature

```copper
bench TemperatureSweep for LowNoisePreamp {
    ...
    param TEMP = 27degC;
    step TEMP in -40degC, 27degC, 85degC;
    analysis noise { from = 1Hz; to = 1MHz; points_per_decade = 10; output = V(VOUT); input = J_IN; }
    measure en_out_1khz = at(noise(), 1kHz) { max = 80nV/rtHz; }
}
```

(`examples/simulation/preamp/benches/temperature.copper`.) A bench runs at
27 degC unless it has a param `TEMP`, a temperature in `degC`: a bench
param, or a board or module param of that name, overridden, stepped (also
zipped), derived from other params, varied by a `tolerance` or named in a
`where` like any other param. It must be a temperature above absolute zero
at every step (`SIM110`). Kelvin is not a unit of a param (it differs from
degC by an offset). The results list `TEMP` among each step's params.

What follows the temperature `T`:

| What | At `T` |
| --- | --- |
| thermal noise | every resistor (a passive, a `load`, a source's output resistance, an ESR), a switch and the FET channels: `4 k T / R`; a noise analysis without a `temperature` of its own runs at `T`, and its header shows the temperatures of the steps |
| a resistor, capacitor or inductor component with `tempco` (and `tempco2`) | `value (1 + tempco dT + tempco2 dT^2)`, `dT = T - 27 degC` |
| `sim diode` | SPICE's diode at `T` from 27 degC with SPICE's defaults `EG = 1.11 eV`, `XTI = 3`: its saturation current, junction potential and capacitance, and `V_T = k T / q` in its junction |
| `sim opamp`, `diffamp` | the voltage noise as a thermal noise, `voltage_noise sqrt(T / 300.15 K)`; the offset `input_offset_voltage + input_offset_drift dT`; the bias and offset currents `I exp(input_bias_current_tempco dT)` (compounding: a bias current that doubles every 10 degC, as a FET or CMOS input's leakage does, is `ln 2 / 10 degC` = `69315ppm/degC`; for a bipolar input's few thousand ppm/degC it is the linear coefficient to `(tc dT)^2 / 2`); `gbw (1 + gbw_tempco dT)` and `slew_rate (1 + slew_rate_tempco dT)` (`SIM116` where `1 + tc dT` is not above zero) |
| `sim regulator`, `reference` | the output noise as `voltage_noise sqrt(T / 300.15 K)`; a reference's `output_voltage (1 + temperature_coefficient dT)` |
| `sim spice` | `TEMP` in its expressions; every diode, BJT, JFET and MOSFET with SPICE3's temperature equations from its model's `TNOM` (or `.OPTIONS TNOM`, else 27 degC), `V_T` at its temperature in every junction; `TC1`, `TC2` of `R`, `C` and `L` from `TNOM`; a model's `T_ABS` (its own temperature) and `T_REL_GLOBAL` (degrees above `T`) |

Nothing else depends on the temperature: an amplifier's current noise (the
shot noise of a bias current), its open-loop gain and quiescent current,
and, without their coefficients, its bias current, gain-bandwidth and slew
rate; a regulator's set point, sources and supplies stay as declared. A
model parameter that is not data-sheet shaped is not invented: drift exists
only as `input_offset_drift` (V/degC), the three amplifier coefficients and a
reference's `temperature_coefficient` (ppm/degC), all from 27 degC, the
temperature the built-in models' figures are taken at. A data sheet that
states only a maximum over temperature (most bias-current rows) gives no
typical coefficient.

**Passives.** A resistor, capacitor or inductor component takes its
temperature coefficients like its tolerance, as attributes, in `ppm/degC`
and `ppm/degC2`:

```copper
component R_B: RESISTOR { value = 100kohm; tolerance = 1%; tempco = 100ppm/degC; }
component C_REF: CAPACITOR { value = 10nF; tempco = -30ppm/degC; tempco2 = 0.2ppm/degC2; }
```

They change nothing at 27 degC; a tempco on a component that simulates
with its part's sim blocks, or in another unit, is `SIM111`.

A two-terminal part may declare them once for every component of it:

```copper
part RES_0603_TC50 {
    category = "passive.resistor";
    tempco = 50ppm/degC;
    pin 1 { ... } pin 2 { ... }
}
component R_B: RES_0603_TC50 { value = 100kohm; }                         // 50 ppm/degC
component R_C: RES_0603_TC50 { value = 100kohm; tempco = 25ppm/degC; }    // its own
```

Each coefficient a component does not declare is its part's. A part tempco on
a part with other than two pins, or with `sim` blocks, or in another unit is
`SIM111`; the part JSON carries it in `metadata`.

**Parasitics from the part.** A capacitor part's `esr` and `esl` (the EMI
facts of [EMI roles and switching metadata](#emi-roles-and-switching-metadata)),
or without `esl` the ESL its `self_resonance` gives,
`1 / ((2 pi f_sr)^2 C)`, and an inductor part's `esr` (its DC resistance,
as `copper emi-check` reads it) are in series with the element, behind its
second terminal: `C1` then `C1.esr` and `C1.esl` through internal nodes
`C1#esr`, `C1#esl`. `I(C1)` is the current through the chain, `noise(C1)`
includes the ESR's thermal noise, and the model list names them
(`capacitor (ESR 10 mohm, ESL 0.5 nH)`). An inductor's `esl` and
`self_resonance` and a resistor's parasitics are not modelled.

**Device temperature scaling** (`copper_sim::temperature`, SPICE3's
`diotemp`, `bjttemp`, `jfettemp`, `mos1temp` and `mos3temp`), with
`E_g(T) = 1.16 - 7.02e-4 T^2 / (T + 1108)` eV and `dT = T - T_nom`:

| Device | Equations |
| --- | --- |
| junction potential and capacitance (all devices) | `VJ(T) = VJ T/T_nom - 3 V_T ln(T/T_nom) + E_g(T) - E_g(T_nom) T/T_nom`; `CJ0(T) = CJ0 (1 + M (4e-4 (T - T_ref) - (VJ(T) - pbo) / pbo)) / (1 + M (4e-4 (T_nom - T_ref) - (VJ - pbo) / pbo))`, `pbo` the potential at `T_ref = 300.15 K` |
| diode | `IS exp((T/T_nom - 1) EG / (N V_T) + XTI / N ln(T/T_nom))` (and `ISR` with `NR`); `BV (1 + TBV1 dT + TBV2 dT^2) - TCV dT`; `RS`, `TT` with `TRS1/2`, `TTT1/2`; `IKF (1 + TIKF dT)` |
| BJT | `IS exp((T/T_nom - 1) EG / V_T + XTI ln(T/T_nom))`; `BF`, `BR` times `(T/T_nom)^XTB`; `ISE`, `ISC` times `exp(factlog / NE)` (`NC`) over it; the three junctions; `RE RB RBM RC` with their `TR1/2` |
| JFET | `IS exp((T/T_nom - 1) EG / V_T) (T/T_nom)^XTI` (SPICE3, `XTI = 0`); in the `pspice` dialect PSpice's `exp(... / (N V_T)) (T/T_nom)^(XTI/N)` with `XTI = 3`; `VTO + VTOTC dT - TCV dT`; `BETA 1.01^(BETATCE dT) (T/T_nom)^BEX`; `PB`, `CGS`, `CGD` with the grading `M` |
| MOSFET 1, 3 | `KP` (and `U0`) times `(T/T_nom)^-1.5`; `PHI(T)` as `VJ(T)`; `VTO(T) = VTO - type GAMMA sqrt(PHI) + (E_g(T_nom) - E_g(T)) / 2 + type (PHI(T) - PHI) / 2 + type GAMMA sqrt(PHI(T))`; `IS` (`JS`) times `exp(-E_g(T)/V_T(T) + E_g(T_nom)/V_T(T_nom))`; `PB` and the junction capacitances |

Where they differ from PSpice: the JFET outside the `pspice` dialect (above);
SPICE3's junction capacitance agrees with PSpice's only when `TNOM` is 27
degC; the BJT's substrate junction is scaled (as ngspice does; SPICE3f5
leaves it); a resistor model's exponential `TCE` is rejected. The process parameters a MOSFET derives from `NSUB`
(`PHI`, `VTO`) are evaluated at its `TNOM`, as SPICE3 does.

### Tolerances, Monte Carlo and worst case

A passive component declares its value tolerance, and a matched set (a
resistor network) the group it is matched in and the group's ratio tolerance:

```copper
component R_B: RESISTOR { value = 100kohm; tolerance = 1%; }
component R_G: RESISTOR { value = 1kohm; tolerance = 0.1%; match = "GAIN"; match_tolerance = 0.02%; }
component R_F: RESISTOR { value = 10kohm; tolerance = 0.1%; match = "GAIN"; match_tolerance = 0.02%; }
```

`tolerance` and `match_tolerance` are percentages above 0 and below 100;
`match` needs `match_tolerance` and `tolerance`, and `match_tolerance` is at
most `tolerance` (`SIM089`). They are stored on the compiled component and
change nothing until a bench runs over them. Members of one group need equal
tolerances and two or more simulated members (`SIM092`); a component in a
group cannot get a bench tolerance (`SIM091`).

A component that simulates with a part's `sim` blocks takes the same
attributes when its part is made of `load` blocks (a resistor network as one
part): the tolerance applies to the `resistance` of each of them, every unit
on its own, and with `match` every unit is a member of the group,
`component RN_HOW: LT5400 { tolerance = 7.5%; match = "HOWLAND"; match_tolerance = 0.0125%; }`.
Any other part model with a component tolerance is `SIM091`.

A bench adds tolerances and names one method (`SIM090`):

```copper
tolerance R_SET = 0.5%;                      // a param (not a derived one)
tolerance C1 = 10%;                          // a passive: overrides its own tolerance
tolerance U1.gbw = 30%;                      // a model parameter of a component, replacement or bench model
tolerance U1.input_offset_voltage = 60uV;    // absolute: in the parameter's own unit
montecarlo { runs = 200; seed = 1; distribution = gaussian; }   // or: worstcase;
```

A percentage is relative to the nominal value; any other value is absolute,
of the target's dimension (dB and degree parameters take absolute values
only). A model parameter must be declared by the model, except
`input_offset_voltage`, `input_bias_current` and `input_offset_current`,
whose undeclared value is zero and which take an absolute tolerance
(`SIM091`). On a multi-unit part every unit varies on its own.

A bench declares a matched group of its own with `tolerance A, B, ... = t
match m;`, percentages with `m` at most `t`: members are passive components,
model parameters `COMPONENT.PARAMETER` (one member per unit that declares
it: `tolerance RN.resistance = 7.5% match 0.0125%;` matches the four units
of a network), `COMPONENT.UNIT.PARAMETER` (one unit), and parameters of
replacements and bench models. The group needs two or more members, each
once (`SIM092`); a member cannot also have a tolerance statement or be in a
component's group (`SIM091`), and the group replaces a member's own
component tolerance. Its variables are named after the statement
(`RN.resistance common`, `RN.resistance RN.R1.resistance`). `runs` is 1
to 100000 and required; `seed` defaults to 1, `distribution` to `uniform`.
A `tolerance` statement without a method is an error, and so is a method with
nothing to vary (`SIM093`).

Every toleranced quantity is one variable `x` in `[-1, 1]` (`x = 1` at its
upper limit); a matched group is one common variable plus one per member:
member `i` is `nominal (1 + (tolerance - m) x_common + m x_i)` with
`m = match_tolerance / 2`, so every member stays within `tolerance` and the
ratio of any two within `match_tolerance`. A run sets every quantity to
`nominal (1 + relative deviations) + absolute deviations`; params first,
derived params re-derived from them, then component values and model
parameters (whose nominal values follow the run's params).

**Monte Carlo** draws run `k` from its own stream of the seed (SplitMix64):
uniform, or normal with the tolerance at three standard deviations, redrawn
outside it. The same seed gives the same runs, and run `k` does not depend on
`runs`. Run `k` is one board at every `step` (and in every `reference` run),
so it passes when every limited measure passes at every step; the yield is
the fraction of runs that pass. Per step and measure the results give the
nominal value, minimum, maximum, mean, standard deviation, the fraction of
runs within the limits and every run's value.

**Worst case** is a sensitivity-based corner search: every variable is run
at `+1` and at `-1` with the others nominal; the sign of the change of each
measure gives its direction; each measure is then run at its high corner
(every variable at the end that raises it) and its low corner. This assumes
each measure moves monotonically with each variable and that interactions
do not reverse a direction: a measure such as `max(abs(error))`, or one
with an extreme inside a variable's range, can be worse than the corners
found. The results give per measure the nominal value, both corners with
their variables, the minimum and maximum of every run evaluated, and each
variable's sensitivity (the change from its low to its high end).

With either method a measure's limits apply to its worst run: the value
shown and checked at each step is the value of the run (nominal included)
with the least margin, so `copper sim` exits 1 when any run leaves a limit.
Plots show the nominal run. The text table adds a line per measure with the
statistics at its worst step, and the HTML page a statistics table, a
histogram per measure (Monte Carlo) or the sensitivity table (worst case).

```copper
bench GainMonteCarlo for LowNoisePreamp {
    replace J_IN with source { out = J_IN.1; ref = GND; ac = 1V; }
    ignore J_OUT, J_PWR;
    param R_ADC = 10kohm;
    model ADC: load { inp = VOUT; ref = GND; resistance = R_ADC; capacitance = 20pF; }
    analysis ac { from = 100Hz; to = 1MHz; points_per_decade = 20; }
    step R_ADC in 10kohm, 1Mohm;
    tolerance U1.gbw = 30%;
    montecarlo { runs = 200; seed = 7; distribution = gaussian; }
    let h = V(OUT) / V(INP);
    measure gain_1khz = mag(at(h, 1kHz)) { min = 10.994; max = 11.006; }
}
```

### Transient analysis

```copper
bench HalfWave for PrecisionRectifier {
    replace J_IN with source {
        out = J_IN.1; ref = GND;
        waveform = sine { amplitude = 1V; frequency = 1kHz; };
    }
    ignore J_PWR;
    analysis tran { stop = 3ms; start = 0.9ms; max_step = 1us; }
    measure peak = max(V(OUT)) { min = 0.995V; max = 1.005V; }
    measure average = mean(V(OUT), 1ms, 3ms) { min = 0.313V; max = 0.3185V; }
    measure output_delay = cross(V(OUT), 10mV) - cross(V(VIN), 10mV) { max = 2us; }
    measure distortion = thd(V(OUT), 1kHz);
    plot V(VIN), V(OUT), V(AMP);
}
```

(`examples/simulation/precision_rectifier/`.) `analysis tran { stop; start;
max_step; reltol; }` runs the circuit in time from 0 to `stop` (required,
positive), recording from `start` (default 0; `0 <= start < stop`). It
starts from the operating point at `t = 0` with every source at its
waveform's value just before 0. `max_step` bounds the time step (default
`(stop - start) / 50`); `reltol` (a ratio, `0.01%` or a plain number;
default `0.01%`) is the truncation error each step may make, relative to the
largest value the node voltage or inductor current has had. Times may name
params (`stop = T_STOP;`) and step with them. Errors are `SIM069`.

`accuracy = high;` is a preset for runs whose result depends on the
integration error, such as start-up and settling benches: `reltol` 1e-6 and
`max_step` `(stop - start) / 500` where the bench gives none (an explicit
`reltol` or `max_step` wins; `accuracy = normal;` is the default, `reltol`
1e-4 and `(stop - start) / 50`). Its level follows the integration-floor
rule ([Spectra](#spectra)): with the steps left to the error control a
smooth waveform carries an error of about `0.02 sqrt(reltol)` of its range,
2e-5 at `high` against 2e-4 at the default, and 500 steps over the record
keep the trapezoidal amplitude error `(w h)^2 / 12` of a component whose
period is the whole record at 1.3e-5. Measured against runs at `reltol`
1e-9 (`crates/copper-spice/tests/reference/README.md`, "Accuracy preset"):
the linear circuits of the reference decks are within 0.6 to 2.0 times the
level; near the fast edges of transistors, diodes and slewing amplifiers the
difference at a given time is a shift of the edge, up to 4.5e-3 of the
range, 1.2 to 100 times below the default's. On the impedance analyzer's
`Startup` bench (`accuracy = high` alone against `reltol` 1e-8 and
`max_step = 0.1ms`) its voltage measures are within 75 uV (2.1 mV with the
bench's own `max_step = 1ms` at the default) and its times within 0.19 %
(0.82 %); the peak of the rail current's inrush spike is not resolved better
(0.44 %): branch currents are not in the error control. It takes 1.3 to 9
times the steps on the reference decks, and on `Startup` as many as the
bench's hand-set `max_step` (12 037 against 11 986).
`steady` ([Periodic steady state](#periodic-steady-state)), `noise` and
`seed` ([Transient noise](#transient-noise)) and `window`
([Spectra](#spectra)) are described below.

**Initial conditions.** `ic V(NODE) = q;` sets a node's voltage against
ground at `t = 0`, `ic C1 = q;` a capacitor's voltage (its first pin against
its second) and `ic L1 = q;` an inductor's current (into its first pin);
`C1` and `L1` are capacitors and inductors simulated as passives, values may
name params, and each target is set once (`SIM075`). Without `uic` the
operating point at `t = 0` is solved with every one of them held (a node by
an ideal source to ground, a capacitor by an ideal source across it, an
inductor by an ideal current source in place of its DC short) and the run
starts from it with them released. `analysis tran { ...; uic = true; }`
skips the operating point: every capacitor starts at its `ic` voltage or
0 V, every inductor at its `ic` current or 0 A, and the rest of the circuit
(other node voltages, diode junctions, op-amp outputs) is solved at `t = 0`
from those states and the sources; `ic V(NODE)` cannot be used with `uic`
(set the capacitor on the node instead). An LC tank needs `uic`: held at
1 V, its capacitor would face the inductor's DC short.

```copper
ic C1 = 1V;                                       // C1 discharges from 1 V
analysis tran { stop = 300us; }
measure at_tau = at(V(VOUT), 100us);              // 1 / e of 1 V for R C = 100 us
```

The solver (`copper_sim::transient`) integrates trapezoidally, with backward
Euler for the first two steps after the start and after every breakpoint,
and controls the step by the estimated truncation error; time points land
on every corner of every source waveform, on `start` and on `stop`. Each
time point is solved by Newton iteration. A run that cannot continue (a
Newton iteration that does not converge even with steps shortened to
`1e-12` of the run) is an error naming the nets or components that changed
most. Trapezoidal integration lowers the frequency of a lightly damped
oscillation by about `(w h)^2 / 12` (0.15 % at the default `reltol` in the
closed-form RLC check); a smaller `reltol` or `max_step` reduces it.

**Waveforms.** A `source` (in `replace` or `model`) takes
`waveform = KIND { ... };`, in the source's unit (V, or A for
`output = current`). The waveform drives transient runs only; `dc` and `ac`
remain the source's operating-point and AC values. A source without a
waveform holds its `dc` value; bench and board supplies are constant.

| Waveform | Properties |
| --- | --- |
| `sine` | `amplitude`, `frequency` (required), `offset`, `phase` (deg), `delay` (s): `offset + amplitude sin(2 pi f (t - delay) + phase)` from `delay` on |
| `pulse` | `initial`, `pulsed`, `width` (required), `delay`, `rise`, `fall` (default 0, a zero edge is a jump), `period` (none: one pulse; at least `rise + width + fall`), `cycles` (a whole number; needs `period`) |
| `pwl` | `points = t1, v1, t2, v2, ...;` with times that do not decrease; two points at one time are a jump; the first value before the first point, the last after the last |
| `step` | `final` (required), `initial`, `at`, `rise` (default 0) |

Waveform errors are `SIM020`.

**Nonlinear models.** Two more `sim` kinds, usable in part blocks and in
`replace`/`model` (both are nonlinear in every analysis: the operating
point solves them by Newton iteration, AC analysis uses their small-signal
admittance at the operating point):

| Kind | Roles | Typed parameters (all optional) |
| --- | --- | --- |
| `diode` | `anode`, `cathode` | `saturation_current` (A, default 1e-14 A), `emission_coefficient` (a plain number, default 1), `series_resistance` (ohm), `junction_capacitance` (F, at zero bias), `junction_potential` (V, default 1 V), `grading_coefficient` (a plain number below 1, default 0.5), `transit_time` (s), `breakdown_voltage` (V), `breakdown_current` (A at the breakdown voltage, default 1 mA) |
| `switch` | `a`, `b`, `ctrl`, `ctrl_ref` | `on_resistance` (ohm, default 1 ohm), `off_resistance` (default 1 Gohm), `threshold` (V, default 0), `hysteresis` (V, default 0) |

The diode is the SPICE junction at 27 degC: `I = I_S (exp(v / n V_T) - 1)`
plus, with a breakdown voltage, a reverse current that reaches
`breakdown_current` at `-breakdown_voltage` and grows exponentially beyond
it, the series resistance in front, the depletion capacitance
`C_J0 / (1 - v / V_J)^M` (linear above `V_J / 2`) and the diffusion
capacitance `transit_time dI/dv`. The switch is `on_resistance` once
`V(ctrl) - V(ctrl_ref)` rises above `threshold + hysteresis` and
`off_resistance` once it falls below `threshold - hysteresis`; it keeps its
state in between and starts off. In a transient run its state changes
between time points, located to a millionth of the run. `I(D1)` and
`I(D1.A)` read the diode current; the switch's control pins carry no current.

**Op-amp limits.** In a transient run (and its initial operating point)
the `opamp` and `diffamp` models clip their output at the supply pins less
the headroom (`output_swing_from_positive_rail` and
`output_swing_from_negative_rail`, each defaulting to
`output_swing_from_rail`, which defaults to 0: rail to rail), slew at
`slew_rate`, and deliver at most `output_current_limit` (which needs an
`output_resistance` above 0). Clipping is a stiff
clamp on the model's internal pole node (within a few millivolts for a
volt of overdrive); the slew and current limits are smooth, so a linear
demand equal to the limit gets 84 % of it. A dc sweep
([DC sweep](#dc-sweep)) clips and limits the output current the same way
(slewing has no effect at DC). The operating point, AC and
noise analyses use the linear model and list these parameters as inactive.
With a `quiescent_current` the supply pins carry the quiescent and the
output current in every analysis, also while the output clips or is held to
its current limit; without one they carry none.

**Measurements.** Probes are real and swept over time.

| Function | Value |
| --- | --- |
| `min(x)`, `max(x)` | over the recorded samples |
| `mean(x)`, `rms(x)` | over time, the record taken as linear between samples, so unevenly spaced points weigh by the time they cover |
| `pp(x)` | `max(x) - min(x)` |
| `f(x, from, to)` | `min`, `max`, `mean`, `rms` or `pp` over a window of the axis (two times; `SIM070`), interpolated at its ends |
| `at(x, t)` | `x` at time `t`, linear between samples (`SIM068`) |
| `cross(x, level)` | the first time `x` crosses `level` either way, interpolated (an error at run time if it never does); a 10 % to 90 % rise time is `cross(x, 0.9V) - cross(x, 0.1V)` with the levels written out |
| `settle(x, band)` | the time after which `x` stays within `band` (of `x`'s unit) of its last recorded value |
| `overshoot(x)` | how far `x` passes its last value, as a fraction of its step from its first value (dimensionless; zero without overshoot) |
| `harmonic(x, f0, n)` | the peak amplitude of harmonic `n` (1 the fundamental) of `f0`, over the last whole periods of `f0` in the record (resampled at 512 points per period) |
| `thd(x, f0)`, `thd(x, f0, n)` | total harmonic distortion: `sqrt(A_2^2 + ... + A_9^2) / A_1` over the same periods, or to harmonic `n` (a whole number from 2 to 255) |
| `spur(x, f0)`, `spur(x, f0, from, to)` | the largest component of `x`'s coherent spectrum ([Spectra](#spectra)) that is not a harmonic of `f0` (nor 0 Hz), peak amplitude in `x`'s unit; above 0 Hz up to `9.5 f0` (the harmonics `thd` counts), or in the band from `from` to `to` |
| `sfdr(x, f0)` | spurious-free dynamic range, dB: the fundamental against the largest other component in the same band, harmonic or not |
| `sinad(x, f0)`, `snr(x, f0)` | dB: the fundamental's power against all other power in the band, and against all but harmonics 2 to 9; both take a band `(x, f0, from, to)` too. Without transient noise they measure the integration error and the interpolation images, not the circuit |

`settle`, `overshoot`, `harmonic` and `thd` need `analysis tran`
(`SIM070`); their arguments are checked like the windows (`SIM071`); the
spectral measures and `spectrum` need it too, and their arguments are
`SIM113`. Outside
`analysis tran`, `rms` and `pp` reduce over the samples of the frequency
axis as `mean` does, the windows take frequencies, and `cross(x, level)` is
the first frequency at which `x` crosses `level` (`cross(db(H), -3dB)`).
A measure must reduce a swept value (`SIM043`); `plot` draws it against
time.

#### Periodic steady state

```copper
analysis tran { stop = 2ms; max_step = 5us; steady = 1kHz; }   // two periods of the steady state
measure distortion = thd(V(OUT), 1kHz);
```

(`examples/simulation/impedance_analyzer/benches/distortion.copper`.)
`steady = F0;` (a frequency) or `steady = PERIOD;` (a time, `1 / F0`) starts
the run at `start` (default 0) in the periodic solution of that period and
records from there to `stop`, instead of integrating from the operating
point at 0 and waiting for coupling capacitors and other slow parts to
settle. It may name a param (`steady = F_DRIVE;`) and step with it.

It is found by shooting: Newton's method on the change of the state over
one period, `F(s) = phi(s) - s`, where the state `s` is the unknowns whose
truncation error the run controls (node voltages, or with behavioural
sources the nodes of charge-storing elements, and inductor currents) and
`phi` integrates one period from it, restarted there with backward Euler as
after a breakpoint. Each Newton step solves `(M - I) d = -F(s)` by GMRES,
where the monodromy matrix `M` is applied exactly by sensitivity
integration: the linearised step map of the period's own time steps, with
the step sizes, methods and switch states held so the map is smooth, each
step's Jacobian at its solution factored once per Newton step and solved
against the change the previous step makes to its right-hand side (its
unknowns, the trapezoidal history currents and the charges). The instants at
which switches change state are held too, so near a switching event the
Jacobian is that of the held events and Newton converges more slowly, to the
same fixed point. Once the corrections are small the period itself is
evaluated on the held steps too, so the step control's choices do not keep
moving the fixed point. It stops when a correction is within the
truncation-error tolerance on every state unknown (at most 20 Newton
iterations); the operating point with the sources at `start` is the first
guess. A linear circuit converges in two iterations; the cost of each is a
period, a factorisation per step of it, and one pass of triangular solves
over the period per GMRES vector, about one per mode of the circuit that a
period does not damp. The JSON's `transient` block per step has
`steady_iterations`, `steady_periods` (adaptive and replayed periods, and one
per Jacobian product) and `steady_residual` (the last change over a period,
in tolerance units).

When the shooting method cannot proceed (a period from a corrected state
that cannot be integrated, a step Jacobian that cannot be factored, or no
convergence in 20 iterations), the run settles instead by integrating
periods from the last integrated state until the change per period,
extrapolated over the slowest mode, is within the tolerance (at most 400
periods); the text table and the JSON (`steady_fallback`) say so and why. It
fails with `SIM112` when even that does not settle, when a source's waveform
does not repeat with the period from `start` on (a sine of a whole fraction
of its frequency and a started, unending pulse train do; a `pwl`, a `step`, a
pulse with `cycles` or a sine whose `delay` lies after `start` do not), and
when the circuit has an ideal delay or transmission line (its state is its
whole delayed history). `ic`, `uic` and `noise` cannot be combined with it
(`SIM112`). Autonomous oscillators (no drive to set the period) are not
handled. Behavioural sources that read time directly are not checked for
periodicity.

Checked against closed forms and long runs: an RC low-pass with a corner at a
sixtieth of the drive (a hundred periods to settle) matches its steady state
within 9e-5 of the amplitude in 2 Newton iterations and 4 periods, about 20
times faster than a 150-period run; a diode peak detector matches a 400-period run
within 12 uV; the precision rectifier's measures match a 20-period run within
6 uV (peak, mean, turn-off kick) and its output waveform within 0.44 mV
(`copper-simulate` test `spectrum_steady_noise_runs`).

#### Spectra

```copper
plot spectrum(V(OUT), 1kHz);   // over the last whole periods of 1 kHz, in dBc
plot spectrum(V(OUT));         // the whole record, windowed, in dB relative to 1 V
measure spur = spur(V(OUT), 1kHz);
measure sfdr = sfdr(V(OUT), 1kHz, 0Hz, 20kHz);
```

`spectrum(x, f0)` is the amplitude spectrum of the last whole periods of
`f0` in the record (the periods `harmonic` and `thd` read): the record,
taken as linear between its points, is resampled uniformly at the larger of
512 points per period and its own density, and transformed (a radix-2 FFT,
or Bluestein's algorithm for other lengths). Every component periodic in
those periods falls on a bin, harmonic `n` on bin `n K` for `K` periods, so
no window is applied; a two-tone test is coherent when `f0` divides both
tones. `spectrum(x)` takes the whole record at the larger of 1024 points and
its own number of points, removes the mean (kept as the 0 Hz bin) and applies
the window `analysis tran { window = ...; }` names: `blackman_harris` (the
default, sidelobes below -92 dB), `hann`, `flat_top` (amplitude within
0.01 dB between bins) or `rectangular` (`SIM113` otherwise); amplitudes are
divided by the window's coherent gain. Amplitudes are peak values (the
0 Hz bin the mean), per bin: a noise spectrum's level depends on the bin
width, which the plot names.

`spectrum(...)` is a whole plot expression and nothing else: it has its own
frequency axis, so it is not allowed in a `let`, a measure or inside another
expression (`SIM113`). The HTML page draws a figure of its own below the time
plots: one panel per spectrum, a logarithmic axis of the harmonic number
`f / f0` (to the 50th) with levels in dB relative to the fundamental for a
coherent spectrum, drawn as stems with harmonics 2 to 9 marked and the
fundamental (0 dBc at every step) drawn once, and of
frequency with levels in dB relative to 1 of `x`'s unit for a windowed one,
drawn as a line; each step is one colour. `BENCH.spectrum.csv` has one row per
step, spectrum and bin (`frequency_hz`, `harmonic`, `amplitude`,
`level_db`), and the results JSON a `spectra` entry per plotted spectrum with
per step its fundamental, periods, window, samples, span, every bin's
frequency and amplitude, and the integration floor.

**The integration floor.** A transient record is a numerical solution, and
its small harmonics are only as good as the integration. A linear RC
low-pass driven by a sine, which has no harmonics, shows harmonics 2 to 20
of about `0.02 sqrt(reltol)` of the fundamental (2e-4, -74 dBc, at the
default `reltol`) when the step is left to the error control, and of 0.7e-7
to 2.3e-7 when `max_step` keeps every step equal (`T / 200` here) at any
`reltol` up to 1e-5: the step changes within a period make the integration
time-varying, which is what turns a sine into harmonics. The plot shades the
region below the floor, `0.02 sqrt(reltol)` or 3e-7 (-130 dBc) when at least
95 % of the record's steps are within 1 % of the longest, relative to the
fundamental (to the largest component of a windowed spectrum); a component
there is not established. A distortion bench therefore sets `max_step` to a
few hundredths of a period or less. The linear interpolation between recorded
points also shows: a sine recorded at `M` points per period has images of
about `1 / M^2` of it at harmonics `M - 1` and `M + 1`.

Measures on the coherent spectrum (`spur`, `sfdr`, `sinad`, `snr`; table
above) read the band above 0 Hz up to `9.5 f0` unless given one. Checked
against closed forms: a sine on an offset, a trapezoidal square wave's odd
harmonics `4 A / (pi n) sinc(n t_r / T)` to 2e-5 of `A`, and a two-tone signal
with a harmonic (its spur to 1e-9 V, SFDR to 1e-5 dB, SINAD and SNR to 1e-4 dB), the interpolation
of each tone taken into account; windows against their scalloping and
sidelobes (`copper-sim` test `spectrum_closed_forms`).

#### Transient noise

```copper
analysis tran { stop = 40ms; start = 0.5ms; max_step = 200ns; noise = true; seed = 7; }
measure rms = rms(V(OUT));
```

`noise = true;` runs the circuit with its noise generators, the ones the
noise analysis uses ([Noise analysis](#noise-analysis)), as random currents
beside their elements: resistor thermal noise at the run's temperature,
diode and device shot noise `2 q |I|` following the device's current, device
flicker noise `KF |I|^AF / f` likewise, amplifier and rail-model voltage and
current noise with their 1/f corners, FET channel noise at its operating
point's `g_m`. Each generator is a waveform sampled every `max_step`
(required, `SIM114`) and linear between the samples: its white part
independent normal samples of variance `S / (2 max_step)`, whose density is
`S sinc^4(f max_step)`: flat within 0.3 dB to `0.1 / max_step` and half at
`0.32 / max_step`, so `max_step` sets the noise band; its 1/f part a sum of
first-order processes with corners two per decade from a tenth of `1 / stop`
to `0.5 / max_step` (within 3 % of `1 / f` between them). The steps
land on every sample time (the error control restarts its estimate there), so
a noise run takes about `stop / max_step` steps. The sequences come from a
SplitMix64 generator seeded by `seed` (default 1): the same seed gives the
same run. The operating point at 0 is noiseless, so record from a few time
constants on. `I(X)` of a noisy resistor reads its terminal current without
the generator beside it.

Checked statistically: an RC low-pass's output RMS against the noise
analysis's integral of the same bench (kT/C) within 1.6 % (100 ohm and
100 nF, sampled every tau / 50 for 4000 tau, where the RMS scatters by about
1 %), and within 0.3 % for 1 kohm and 1 nF over 4 ms (`copper-sim` test
`steady_and_noise`, `copper-simulate` test `spectrum_steady_noise_runs`).
With noise, `snr` and `sinad` measure real noise. Steady state and noise do
not combine (`SIM112`).

### DC sweep

```copper
bench Transfer for Analog {
    replace J2 with source { out = J2.1; ref = GND; dc = 0V; }
    analysis dc { sweep = J2; from = -4V; to = 4V; step = 0.1V; }
    measure gain = at(V(OUT), 1V) / 1V;
    measure high = max(V(OUT)) { min = 4.48V; max = 4.52V; }   // clipped at 5 V less 0.5 V headroom
    measure linear_to = upto(V(OUT) < 4.4V);
    plot V(OUT);
}
```

`analysis dc { sweep = NAME; from = q; to = q; step = q; }` (or
`points = N;`, 2 to 100000, evenly spaced with both ends) solves the
operating point at every value of `NAME` from `from` to `to`: a param (not a
derived or stepped one; derived params follow it), the `dc` of a source (a
bench `model` of kind source, or a component or supply replaced with one),
or the voltage of a supply simulated as its ideal DC source. `from`, `to` and
`step` are of the swept quantity's dimension and may name params; `step` is
positive, and the last point is `to` itself when the steps do not land on
it (`SIM074`). Each point is a Newton operating point started from the
previous point's solution (continuation), falling back to the full
operating point (gmin and source stepping) where that fails; a sweep from a
higher to a lower value is solved in that order, so hysteresis shows, and
reported on the increasing axis. The op-amp's limits are active, as in a
transient run: the output clips at the rails less the headroom and is held
to its output current limit (a transfer curve clips as the part does); the
slew rate has no effect at DC. `analysis op` and AC keep the linear model,
so their results are unchanged. Capacitors are open, inductors short.

Probes are real and swept over the swept value, like time in a transient
run: `min`, `max`, `mean`, `rms`, `pp` and the windows, `at(x, v)` (a value
of the swept quantity), `cross`, `upto`, `downto` and `integrate` work on
it, linear between points; `settle`, `overshoot`, `harmonic` and `thd` do
not. `plot` draws against the swept value, named on the axis; the JSON and
CSV put it in `sweep` (SI base units) and the analysis records `sweep`,
`units`, `from`, `to` and `points`.

**Two swept quantities, and a dc sweep around an ac analysis.** `step`
gives both. A `step` around `analysis dc` is the outer loop of a nested
sweep: one curve per stepped value (`step R_LOAD from 1kohm to 3kohm points
3;` beside `analysis dc { sweep = J2; ... }`). A source whose `dc` names a
param (`replace J1 with source { ...; dc = VB; ac = 1V; }`), stepped around
`analysis ac`, is a dc sweep as the outer loop of the ac analysis: each step
solves the operating point at its bias and the small-signal response there
(a diode's gain against its bias current matches `r_d / (R + r_d)` within
2e-3 in the `copper-simulate` test `spectrum_steady_noise_runs`); a section
`analysis op;` of the same bench reads the bias per step. The swept source of
`analysis dc` overrides a stepped `dc` of the same source.

### Stability analysis

```copper
bench Stability for HowlandPump using LoadedPump {
    step R_LOAD_VALUE in 100ohm, 1kohm, 10kohm;
    analysis pump: loop { from = 1kHz; to = 10GHz; points_per_decade = 40; probe = U1.OUT; }
    measure phase_margin = phase_margin(loop_gain()) { min = 15deg; }
    measure crossover = crossover(loop_gain());
    analysis poles: pz;
    measure damping = damping();
}
```

(`examples/simulation/howland_pump/benches/stability.copper`.) An AC sweep
cannot tell whether a loop oscillates; these two analyses can.

**`analysis loop { from; to; points_per_decade; probe = COMPONENT.PIN; }`**
reads the loop gain at a pin. The simulator moves the pin off its net onto a
node of its own (named `COMPONENT.PIN`) and joins the two again with a 0 V
voltage source, the probe: the operating point does not change, and at each
frequency two solves of the closed circuit (a unit voltage across the probe,
then a unit current into the pin's side, the circuit's own AC sources at
zero) give Tian's loop gain (M. Tian et al., IEEE Circuits and Devices 17(1),
2001), `T = (Y12 + Y21) / (Y11 + Y22)` in the admittance parameters of the
circuit opened at the probe. It counts the loading of both sides of the
break, and it is the same whichever way the probe faces. `T` is positive at
low frequency for negative feedback; `1 + T = 0` marks oscillation. The probe
is a pin of a simulated board or bench component on a net: a passive's pin,
or a pin of a modelled part's `sim` block (`SIM098`); a replaced or ignored
component, a pin on no net and a missing probe are `SIM098`. `from`, `to` and
`points_per_decade` are as for `analysis ac`. `loop_gain()` is the result
(complex, dimensionless, swept); a loop section that plots nothing plots
`db(loop_gain())` above `phase(loop_gain())`, its Bode plot. `at(x, f)` solves
the loop at `f` as for ac.

Probe an amplifier's output pin. There the break is one-way (the amplifier
model's output does not feed its inputs), so `T` is the textbook loop gain,
equal to Middlebrook's double injection, of every loop that passes the pin:
at a Howland pump's amplifier output, the negative and the positive
feedback together, with every other loop closed. At a pin where signals
travel both ways around two loops (a passive between two loops, a guard
resistor) `T` is still defined but is not the return ratio of one loop, and
its margins can mislead; the poles decide (`impedance_analyzer`'s
`GuardStability` shows a case).

**`analysis pz;`** finds the poles of the circuit linearised at its operating
point: the finite roots `s` of `det(G + s C) = 0`, where `G + j w C` is the
small-signal matrix of the AC analysis. The unknowns with no dynamics of their
own are deflated first by orthogonal transformations, the remaining
eigenvalues come from the shifted QR iteration, and each pole is then refined
by Newton's method on the circuit's own matrices, which also gives the nodes
it dominates (those with the largest small-signal voltage in its mode). A pole
whose refinement does not converge (a repeated pole) keeps its QR value and
is marked unrefined. `analysis pz { input = SRC; output = V(OUT); }` (or
`V(P, N)`) adds the zeros of the transfer function from source `SRC` (a bench
model or replacement of kind source) to the output; they are QR values, not
refined, and a mode the input does not excite or the output does not see
appears as a pole and a zero at the same place. Input and output come
together (`SIM100`).

Every pole-zero section has the built-in measure `stable`, `stable() { min =
1; }`, which fails when a pole is in the right half-plane (its real part above
`1e-9` of its magnitude, `1e-6` unrefined); a measure of that name is
`SIM100`. Poles at the origin, as many as `G` has null directions (a node
reached through capacitors only, such as an electrode in air, or an ideal
integrator), are reported and do not count. `damping()` is the smallest
damping ratio `-Re(s) / abs(s)` of the poles: 1 for a real pole, between 0
and 1 for a decaying pair, negative for a growing one. A pole-zero section
has no swept values to plot (`SIM044`). The text table lists per step the
number of poles, the verdict and the poles in the right half-plane or least
damped with the nodes they dominate; the HTML page draws the poles and zeros
by natural frequency against damping, the right half-plane shaded, and
tables them; the JSON has `pole_zero`, per step `stable`, `unknowns`,
`infinite_eigenvalues`, the `poles` (`re_hz`, `im_hz`, `frequency_hz`,
`damping`, `right_half_plane`, `refined`, `real`, `origin`, `nodes`),
`transfer` and `zeros` (`null` and empty without a transfer function).

The analysis is dense, `O(n^3)` in the unknowns, and takes circuits of up to
1500 unknowns; the analyzer's front end (about 90) takes well under a second.
Checked against closed forms: an RC ladder's and an RLC's poles to `1e-12`,
the phase margin and crossover of one- and two-pole amplifiers, the gain
margin of a three-pole loop, a negative-resistance tank and an amplifier with
positive feedback found unstable, and transfer functions of stiff circuits
(1 fF to 10 uF, 1 mohm to 1 Gohm, coupled inductors, capacitor loops) rebuilt
from their poles and zeros within `7e-4` of the AC analysis.

### Layout parasitics

```copper
bench OutputImpedance for HowlandPump {
    use layout;
    replace J_IN with source { out = J_IN.1; ref = GND; ac = 0V; }
    ...
}
```

```console
copper route-board board.copper --checkpoint-dir build/run
copper sim board.copper --layout build/run
```

`use layout;` in a bench (or a fixture it uses) adds what the routed board
adds to the circuit. `copper sim --layout RUN` reads the run's
`final-board.state.json` (the routed board `route-board --checkpoint-dir`
writes, as `emi-check --run` reads it), checks that it is this design's,
fills its zones and extracts from its copper and stack-up:

- the capacitance between every two nets and from every net to the planes:
  each track, pad and via ring is cut across at stations at most 0.5 mm
  apart, and the board's cross-section along each cut (all copper the cut
  crosses, on every layer, in the declared dielectric with air above and
  below) is solved as a 2-D electrostatic field; tracks that cross on two
  layers add an overlap estimate, overlapping pours a parallel plate;
- for every net that is not a supply's, the resistance and inductance of its
  tracks between the pads they join: a network of the routed copper (a node
  per pad, via, pour and track end, chains merged), each track's DC
  resistance and its TEM self-inductance from the same cut in vacuum.

The bench then runs twice, on the schematic alone and with the layout. Each
component pin is on the node of its pad and `V(NET)` reads the pad of the
net's first pin that the board has; supply and ground nets are one node.
The measures, plots and limits are the run with the layout. The text table
adds, per measure, the schematic value beside the value with the layout
(`layout z_out_1mhz: 112.1 kohm schematic, 40.87 kohm with layout (-63.5 %)`)
and the largest extracted capacitances; the results JSON has a `layout`
object on the bench (`docs/sim-results-schema.md`), and the bench page a
Layout section.

A bench that uses layout never runs on the schematic alone: without
`--layout` it is not run (`SIM118`), as when the run has no routed board;
a routed board that places other components or joins pads to other nets than
the design, or that leaves a net's pads apart, is refused (`SIM119`). A bench
of a module on its own cannot use the board's layout (`SIM120`). Benches
without `use layout;` run exactly as before, with or without `--layout`.

Not modelled: solder mask (outer-layer capacitance is low by up to about
12 %), end and corner fields of the 2-D cuts, mutual inductance, skin effect
and via barrels (vias are ideal nodes); capacitance whose field reaches no
copper within 2.5 mm of its own is reported and left out. The tracks are
lossless apart from their DC resistance (no skin effect, no dielectric loss),
so with amplifier models that have no output resistance their inductance and
capacitance can ring far above the amplifiers' bandwidth: results of a bench
with layout above a few hundred megahertz (a pole at gigahertz) are not
established. The method and its
accuracy against closed forms are in `crates/copper-extract/src/parasitics.rs`
and `crates/copper-extract/tests/capacitance.rs`.

### Running benches

```console
copper sim examples/simulation/rc_filter.copper --out build/sim
copper sim examples/simulation/howland_pump/board.copper --bench CurrentFlatness
```

`copper sim BOARD.copper` runs every bench of the board and of its modules (`--bench NAME` one of
them), with each part's macro or vendor model as `--models` chooses
([Macro and vendor models of one part](#macro-and-vendor-models-of-one-part);
`--check-model PART` runs a part's standard bench set instead,
[Checking a part's models](#checking-a-parts-models)): the bench's analysis
once per combination of its `step` values, with
every param at that step's value (in component values, model parameters,
analysis bounds, limits and expressions; derived params re-evaluated), plus
one run per `reference` at each step. It prints, per bench, each measure's
worst step against its limits (headed `BENCH NAME (BOARD)`, or `BENCH NAME
(module MODULE of BOARD)` for a bench of a module, then the analysis at the
steps' values: a bound that differs between steps as its range, `tran 0 to
300 us..60 ms`), and writes into `--out`
(default `build/sim`): `sim-results.json` (schema `copperscript-sim/v1`,
every field described in [the results schema](sim-results-schema.md): the
solver and its version, per bench its board and module, the files written
for it, the analysis and its axis, the model fidelity of every component,
supply and bench model, every param per step with the step's axis values,
each measure per step with its limits, pass or fail and how a limit is
drawn, the plotted vectors and spectra, noise contributors, poles and zeros,
Monte Carlo or worst-case statistics, with `--timing` where the time
went, and for the checks that read the results ([Voltage limits](#voltage-limits),
`copper power-check --sim-results`) the digests of the sources they were made
from and each `op`, `dc` and `tran` step's pin voltages and supply currents;
every field is always present, `null` or empty where it does not
apply), `BENCH.csv` (the plotted vectors, SI base units),
`BENCH.spectrum.csv` (the plotted spectra, [Spectra](#spectra)) and
`BENCH.html` (the report page below). The exit status is 1 when a measure
is outside its limits or a bench cannot be solved, 2 for usage and compile
errors, 0 otherwise.

`copper sim BOARD --watch` runs the benches, then keeps watching the board's
directory (sources, parts, benches, local model files) and the project's
vendor model cache, polling every 0.3 s: once the files have been still for
0.5 s, a changed bench file reruns the benches it declares, any other change
reruns every bench, and the results document and pages hold the latest run of
every bench. A compile error is printed and the watch goes on; Ctrl-C stops
it. Files of package dependencies outside the board's directory are not
watched. Board builds run the benches with `make sim` (and `make all`) when
the board's settings set `SIM_BENCHES = yes` ([Make builds](make-builds.md)).

#### The report page

`BENCH.html` is one self-contained page: no network access, no library,
the data inline. Without scripting it shows static plots; with scripting the
same plots become interactive.

- Plots: one panel per plotted expression, magnitude-like panels above
  phase-like ones on a shared x axis, one curve per step; a measure's limit
  is drawn where it applies to a plotted quantity (lines for `min(P)` and
  `max(P)`, a window for `at(P, x)`), one per distinct limit over the steps
  it covers. Frequency axes are logarithmic. A transient bench's time axis is
  linear, except that a start-up is drawn on logarithmic time: a record with
  at least 80 % of its change in its first tenth whose curves settle (stay
  within 1 % of their range of their final values) more than a hundred times
  later than the first of them moves, from half that first move. A delayed
  step response stays on linear time. Steps whose records differ in length by more than three times are
  not squeezed onto one axis: with `steady` at every step they share an axis
  in periods of each step's own fundamental (the waveforms overlay for
  comparison), otherwise each time scale gets its own figure. A dc sweep has
  a linear axis of the swept value. Noise analyses draw positive panels on a
  logarithmic value axis. More than six panels are drawn shorter. Long
  records are drawn as the lowest and highest sample of each pixel column;
  the CSV and JSON keep every point. Dimensionless values read in percent,
  and a limit that names a param shows its nominal value,
  `max 4.4 V (PUMP_SWING)`.
- Steps: up to eight steps each get their own colour and dash. Beyond eight,
  the stepped params are grouped into factors (params that move together,
  as in a zipped step, are one), the factor with the most levels up to eight
  sets the colour, the combinations of the others (up to four) the dash, and
  the legend shows one row per encoding; a factor of more than eight levels
  and nothing smaller is drawn on a sequential colour ramp. With more than
  eight steps the measures table has one row per step.
- Loop gain (`analysis loop`): the 0 dB and -180 degree lines, each step's
  crossover and phase margin, the least margin labelled.
- Spectra: the fundamental of a coherent spectrum is drawn once (0 dBc at
  every step); the region below the integration floor is shaded.
- Poles (`analysis pz`): natural frequency against damping, half a decade
  clear of the outermost roots; the least damped poles are numbered and
  listed under the map with the nets they dominate.
- Monte Carlo: per measure a histogram with value ticks, the nominal and the
  limits, and the smallest margin when the limits lie beyond the axis.
- A bench with several analyses links its pages to each other.

Interaction (each figure): drag across a panel to zoom the x axis, shift-drag
or the arrow keys to pan, double-click or `Reset` for the whole axis; the y
axes follow the visible data. Click to place cursor A and again for cursor
B (later clicks move the nearer one): the readout lists every visible curve
at both cursors with the difference, `B - A` on the x axis and, on time
axes, `1/(B - A)`; without cursors it follows the pointer. The legend shows
or hides steps, one by one or by stepped value; `All` and `None` show or hide
every step. `x: log` switches a frequency or time axis between linear and
logarithmic, the `y:` label of a positive panel its value axis. The chart
data holds every sample of a frequency sweep and at most 6000 evenly spaced
samples per step of a time record.

#### Editor support

The language server (`copper lsp`) completes and explains benches and `sim`
blocks from the same table the checkers take their names from
(`copper_lang::sim_reference`): bench statements at the start of a statement,
analysis kinds after `analysis` (or `analysis NAME:`), each kind's options
inside its braces with their unit and meaning, model kinds after `sim`,
`replace X with` and `model NAME:`, a kind's roles and parameters inside its
block with their unit and meaning, the `montecarlo` keys, a measure's
`min`, `max` and `where`, and the functions and probes with their signatures
in a `measure`, `let` or `plot` expression. Hover shows the same text. A bench
file gets a "Run bench NAME" code lens on its header; it runs `copper sim
BOARD --bench NAME` with the pages in `build/sim` beside the board (the board
is the `.copper` file beside `benches/` that declares the bench's target) and
reports the verdict as a message, the whole output in the log.

The simulated circuit: every net of the target (the board, or the module on
its own) is a node of its name and the ground net is the reference. Passives are ideal elements of their value between their
two pins, decoupling capacitors included. A part's `sim` blocks become the
built-in models (a multi-unit part's units are `REF.UNIT`); on a device-backed
part, a unit terminal named on a net (`U1.A.INP`) is the package pin its pad is
bonded to, and a terminal bonded to no pin or to several is an error naming
it. `replace` swaps in a model on the named nodes; `ignore` leaves the pins
open. A board supply is an ideal DC voltage source from its net to ground,
which is a short at AC, unless replaced, ignored or driven by a component.
The op-amp and differential-amplifier models need `gbw` and `open_loop_gain`; their supply pins carry current with a `quiescent_current` and their outputs see the rails through a `psrr`; `input_resistance_common`
adds a resistor from each input to ground and `input_offset_current` splits
into the two inputs (operating point only). Slew rate, output swing,
output current limit and source waveforms act in tran runs only (swing and
current limit also in dc sweeps) and are listed as not used by the other runs;
noise densities and their corners are used by noise runs only and listed as
not used by the others. A circuit the solver cannot solve is reported in source terms: the
nets with no (DC) path to ground with the component pins on them, or the
components that form a loop of voltage sources.

### Simulation diagnostics

| Codes | Area |
| --- | --- |
| `SIM001`-`SIM004` | params |
| `SIM010`-`SIM021` | `sim` blocks and `replace` models: kind (`SIM011`: `sim spice` in a bench `replace` or `model`), properties, roles, pins, units, values, waveforms |
| `SIM030`-`SIM049` | benches: target, components, nets, replace and ignore, analysis, step, names, measure, plot, probes, ground, references, bench supplies (`SIM048`), bench models (`SIM049`) |
| `SIM050`, `SIM051` | expression syntax |
| `SIM060`-`SIM068` | expression types |
| `SIM069`-`SIM071` | transient: `analysis tran` properties (`SIM069`), windows and the time-domain functions outside `analysis tran` (`SIM070`), their arguments (`SIM071`) |
| `SIM072` | comparisons: where they are allowed, their units, `upto`/`downto`, a limit's `where` |
| `SIM073` | fixtures: unknown or repeated fixtures, a fixture for another target, bench statements in a fixture, a fixture that uses itself through others |
| `SIM074` | `analysis dc`: the swept name, `from`, `to`, `step`, `points` |
| `SIM075` | `ic`: the target, its analysis, `uic` |
| `SIM076` | `sim spice` properties: the model file (`file`, `source` with `sha256`, or `download` with `sha256`; `member`), `subckt`, `terminals`, `dialect` (`params`: `SIM105`) |
| `SIM077` | `sim spice` model files when a bench runs: a local file that cannot be read, a vendor file not in the cache or not matching its hash |
| `SIM078` | `sim spice` netlists when a bench runs: syntax, unsupported constructs, undefined names, encrypted files, a terminal count that differs from the subcircuit's (file, line, element and construct named) |
| `SIM085`-`SIM088` | noise expressions: `noise()` and the band functions outside `analysis noise` (`SIM085`), `input_noise()` without an input (`SIM086`), unknown contributors (`SIM087`), band arguments (`SIM088`) |
| `SIM089` | component `tolerance`, `match`, `match_tolerance` |
| `SIM090`-`SIM093` | `montecarlo` and `worstcase` (`SIM090`), `tolerance` statements (`SIM091`), matched groups (`SIM092`), nothing to vary (`SIM093`) |
| `SIM094` | `analysis noise` output, input and temperature |
| `SIM095` | noise quantities: `noise(Q)` of something that is not a small-signal quantity of voltage probes, an unnamed quantity with several outputs |
| `SIM096` | parameter sets per supply in part `sim` blocks: the span, the kind, its parameters |
| `SIM097` | several analyses in a bench: two of one name, a measure or plot before the first analysis, a bench of several analyses compiled as one |
| `SIM098` | `analysis loop`: the probe (missing, not a component pin, unknown, ignored or replaced component, a pin of no `sim` role, a pin on no net), a property that takes one value |
| `SIM099` | loop gains: `loop_gain()` outside `analysis loop`, a margin of a value that is not a dimensionless complex value swept over frequency |
| `SIM100` | `analysis pz`: its input and output, `stable()` and `damping()` outside it, a measure named `stable` |
| `SIM101` | `V(...)` and `I(...)` in `analysis loop` or `analysis pz` |
| `SIM102` | supply current and rejection: `psrr_corner` without a `psrr` (in the block or with a parameter set per supply); when a bench runs, a rail of an amplifier with a `quiescent_current` that has no DC path to ground, a rail a `psrr` is referred to that no supply, DC source or rail model sets |
| `SIM103` | `regulator` and `reference` blocks: no `output_voltage` or a zero one, `output_impedance_corner` or `output_current_limit` without an `output_resistance` above 0, `psrr_corner` without a `psrr`, `en` without `enable_threshold` or the reverse, an `efficiency` outside 0 to 100 % |
| `SIM104` | when a bench runs, a `regulator` or `reference` with a `psrr` whose input no supply, DC source or rail model sets |
| `SIM105` | `sim spice params`: not a `values { ... }` block, a value that is not a number or a quantity in a simulation unit, decibels, a name given twice |
| `SIM106` | a part with macro and vendor models: a pin rule (`SIM014` to `SIM016`) that only the blocks `--models vendor` runs break |
| `SIM107` | when a bench runs with `--models macro`: a part whose unit has only a `sim spice` block |
| `SIM108` | when a bench runs: a vendor file registered by hand (`sha256` with `download`) that is not in the cache, naming its download note and `copper models add` |
| `SIM109` | `copper sim --check-model`: no such part (or several), no sim block, a unit with only a `sim spice` block, a kind without a bench set, a `--tie` of a pin the part does not have |
| `SIM110` | `param TEMP`: not a temperature in degC, a value (nominal or stepped, or derived at a step when run) not above absolute zero, or beside a noise analysis's own `temperature` |
| `SIM111` | component or part `tempco`, `tempco2`: not in `ppm/degC` (`ppm/degC2`), on a component that simulates with its part's sim blocks, or on a part with other than two pins or with sim blocks |
| `SIM112` | `analysis tran steady`: not a time or frequency, not positive, with `uic`, `ic` or `noise`; when a bench runs, a source that does not repeat with the period, an ideal delay or transmission line, no steady state found |
| `SIM113` | spectra: `spectrum(...)` in a let, a measure or inside another expression, `spectrum`, `spur`, `sfdr`, `sinad`, `snr` outside `analysis tran` or with arguments that are not a waveform and frequencies, an unknown `window` |
| `SIM114` | transient noise: `noise` not true or false, `noise` without `max_step`, a `seed` that is not a whole number from 0 or without `noise` |
| `SIM115` | stepped ranges: no `by` or `points`, equal ends, a spacing that is not positive, more than 1000 values, `points` outside 2 to 1000 |
| `SIM116` | an amplifier's `gbw_tempco` or `slew_rate_tempco` that leaves its parameter at or below zero at the bench temperature (when the bench runs) |
| `SIM117` | `datasheet FIGURE { ... }`: an unknown figure, a key other than `min`, `typ`, `max`, none of them, values that decrease, a figure twice, a `typ` for a figure the block declares, an entry in a `sim spice` block or a kind without data-sheet figures |
| `SIM118` | `use layout;` without a routed board: no `--layout`, or a `--layout RUN` that holds no `final-board.state.json` (when the bench runs) |
| `SIM119` | `use layout;` with a routed board that is not the design's (other components, pads on other nets) or cannot be extracted (a net's pads not joined by copper, copper of two nets overlapping) |
| `SIM120` | `use layout;` in a bench of a module on its own |
| `SIM121` | `reference(x, NAME)`: the reference run's analysis axis is not the bench's (other points or another number of them; when the bench runs) |

## KiCad schematic export

Generate a KiCad 8 schematic after ERC succeeds:

```console
copper export-kicad board.copper -o board.kicad_sch
```

The generated schematic is a derived artifact, not CopperScript source. The
current backend embeds generic symbols generated from each part definition,
uses named labels for connectivity, and owns all visual placement. It emits a
single flat sheet; hierarchical component paths are preserved as hidden
`CopperScriptPath` properties. `--no-check` permits diagnostic fixtures to be
exported despite ERC errors.

## Quantities

Quantities accept compact or spaced forms (`0.25mm` or `0.25 mm`). Human-facing
engineering values use a space and the shared fixed-point quantity formatter.

| Dimension | Units |
|---|---|
| Voltage | `V`, `mV`, `uV`, `nV` |
| Resistance | `mohm`, `ohm`, `kohm`, `Mohm`, `Gohm` |
| Capacitance | `F`, `uF`, `nF`, `pF` |
| Inductance | `H`, `mH`, `uH`, `nH` |
| Length | `m`, `mm`, `um` |
| Current | `fA`, `pA`, `nA`, `uA`, `mA`, `A` |
| Frequency | `Hz`, `kHz`, `MHz`, `GHz` |
| Time | `s`, `ms`, `us`, `ns` |
| Slew rate | `V/s`, `V/us`, `kV/us`, `V/ns` |
| Ratio | `%` |
| Gain | `dB` |
| Angle | `deg` |
| Voltage noise density | `V/rtHz`, `uV/rtHz`, `nV/rtHz` |
| Current noise density | `A/rtHz`, `nA/rtHz`, `pA/rtHz`, `fA/rtHz` |
| Temperature | `degC` (kelvin differs by an offset and is no unit of it; only a noise analysis's `temperature` takes `K`) |
| Temperature coefficient | `ppm/degC` |
| Quadratic temperature coefficient | `ppm/degC2` |
| Voltage drift | `V/degC`, `mV/degC`, `uV/degC`, `nV/degC` |

Component values take the first seven dimensions; the others serve the
attributes that name them (EMI facts, `sim` blocks, bench expressions). A
compound unit is written with its slash directly after the number's unit
(`4nV/rtHz`); `mohm` is milliohm, `Mohm` megohm and `Gohm` gigaohm.

Values are normalized to SI base units (dB and deg are their own base units) in the IR while retaining their source
display unit.

## Grammar sketch

```ebnf
document       = design_document | macro_document | bench_document ;
design_document = ("board" | "module" | "part" | "device" | "board_profile"), name, "{", item*, "}" ;
bench_document = "bench", name, "for", name, "{", bench_item*, "}" ;
macro_document = "macro", name, "{", macro_definition_item*, "}" ;
(* Macro definition items, nested values and geometry blocks are specified
   in macro-definitions.md; electrical items are not permitted there. *)
item           = library | package_import | port | pin | pad | power_domain
               | part_property | peripheral | mux | route | pad_set | resource
               | unit | signal_group | mode_group | device_property
               | configuration | module_instance | component | net | supply
               | power_state | interface | constraint | mechanical | silkscreen
               | physical_macro | no_connect | build | param | sim ;
param          = "param", name, "=", scalar, ";" ;   (* boards and benches *)
sim            = "sim", name, [name], "{", (name, "=", sim_value, ";" | supply_set)*, "}" ;   (* parts; kind, then unit *)
supply_set     = "supply", quantity, sim_block ;      (* opamp and diffamp blocks *)
sim_block      = "{", (name, "=", sim_value, ";")*, "}" ;
sim_value      = scalar, (",", scalar)* | name, sim_block ;
bench_item     = library | package_import | component | bench_net | param
               | replace | ignore | analysis | step | let | measure | plot ;
bench_net      = "net", name, [".", qualified_name], "{", endpoint*, "}" ;
replace        = "replace", target_reference, "with", name, sim_block ;
ignore         = "ignore", target_reference, (",", target_reference)*, ";" ;
analysis       = "analysis", [name, ":"], name, (";" | sim_block) ;   (* noise: output = V(...), V(...) *)
tolerance      = "tolerance", target, (",", target)*, "=", scalar, ["match", scalar], ";" ;
step           = "step", name, "in", scalar, (",", scalar)*, ";" ;
let            = "let", name, "=", expression, ";" ;
measure        = "measure", name, "=", expression, (";" | sim_block) ;
plot           = "plot", expression, (",", expression)*, ";" ;
expression     = term, (("+" | "-"), term)* ;
term           = factor, (("*" | "/"), factor)* ;
factor         = ("-" | "+"), factor | primary ;
primary        = number, unit? | name | "(", expression, ")"
               | ("V" | "I"), "(", qualified_name, [",", qualified_name], ")"
               | name, "(", [expression, (",", expression)*], ")" ;
build          = "build", "{", (build_setting | build_group)*, "}" ;   (* board only, at most one *)
build_group    = ("placement" | "routing" | "planes" | "router"), "{", build_setting*, "}" ;
build_setting  = name, "=", scalar, ";" ;
silkscreen     = "silkscreen", "{", silk_item*, "}" ;
silk_item      = "branding", geometry_properties
               | ("text" | "logo" | "line" | "rectangle" | "circle" | "arc" | "polygon"), name, geometry_properties ;
geometry_properties = "{", (name, "=", (scalar | coordinate | coordinates), ";")*, "}" ;
coordinate    = "(", scalar, ",", scalar, ")" ;
coordinates   = "[", coordinate, (",", coordinate)*, "]" ;
mechanical     = "mechanical", "{", (mechanical_item | stackup)*, "}" ;
stackup        = "stackup", ("{", stackup_layer*, "}" | string, ";") ;   (* board mechanical only;
                                                           a string names a fabricator stack-up, "<fab>/<name>" *)
stackup_layer  = ("copper" | "dielectric"), qualified_name, properties ;
profile_use    = "use", qualified_name, ["as", name], properties ;
(* board_profile bodies permit imports and mechanical items, including
   profile_use and connector roles, but no electrical declarations. *)
library        = "use", "library", string, ";" ;
package_import = "import", name, string, ";" ;
port           = "port", name, ":", pin_type, ";" ;
pin            = "pin", name, properties ;
pad            = "pad", name, properties ;
power_domain   = "power_domain", name, properties ;
part_property  = name, "=", scalar, ";" ;
device_property = name, "=", scalar, ";" ;
peripheral     = "peripheral", name, ":", name, "{", signal+, "}" ;
signal         = "signal", name, ":", pin_type, (";" | properties) ;
mux            = "mux", name, ":", name, ".", name, properties ;
route          = "route", name, ".", name, properties ;
pad_set        = "pad_set", name, properties ;
unit           = "unit", name, ":", qualified_name, properties ;
signal_group   = "group", name, ":", qualified_name, properties ;
mode_group     = "mode_group", name, properties ;
resource       = "resource", name, ";" ;
configuration  = "configure", name, ".", name, "as", name, properties ;
qualified_name = name, (".", name)* ;
module_instance = "module", name, ":", qualified_name, ";" ;
physical_macro = "physical_macro", name, ":", qualified_name, ["on", instance_path],
                 "{", macro_mapping*, "}" ;
macro_mapping  = ("member" | "net"), (name | string), "=", target_reference, ";" ;
component      = "component", name, ":", qualified_name, (";" | properties) ;
net            = "net", name, "{", endpoint*, "}" ;
no_connect     = "no_connect", endpoint_ref, (",", endpoint_ref)*, (";" | properties) ;
endpoint_ref   = name, ".", qualified_name ;
endpoint       = name, ".", qualified_name, ";" ;
supply         = "supply", name, properties ;
power_state    = "power_state", name, "{", (name, "=", ("on" | "off" | "unknown"), ";")*, "}" ;
interface      = "interface", name, ":", qualified_name, "{", interface_item*, "}" ;
constraint     = "constraint", name, "(", targets, ")", properties ;
properties     = "{", (name, "=", scalar, ";")*, "}" ;
scalar         = string | boolean | name | number, unit? ;
```
