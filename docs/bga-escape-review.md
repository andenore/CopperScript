# BGA escape review, 2026-12

Status: research note (2026-12-07). It records why ball-grid packages still
fail to route, what the literature and vendor practice say, and the direction
the [escape planning plan](escape-planning-plan.md) takes from here (steps
E13–E16 there). It is not a description of implemented behaviour; that is
[escape planning](escape-planning.md).

## Summary

The failures are not specific to one board's rotation, via size or pin-out.
The tool has no single plan for a package's escape. Several stages hand out
the same cell-centre via sites one after another, each seeing the others only
in part, and nothing models how many tracks pass between through vias on an
inner layer. The one BGA board that routes does so with four opt-in options
and a hand-made pair macro.

The direction: one escape plan per package, made before any copper is
committed, that owns the via sites of every ball (signal, pair, supply),
assigns each signal ball a layer and a path to the package boundary by a
per-layer flow with true channel capacities, treats a differential pair as one
unit, and agrees the exit order of a bus with the package at its other end.

## Evidence

Measured from existing run outputs with `copper issues` and the run logs; no
new routing was done for this note.

| Board | Array packages | Layers | Result |
|---|---|---|---|
| CopperSDR | FBGA-484 1.0 mm, CSP-BGA-144 0.8 mm, BGA-121 0.8 mm | 8 | Fails: 78–153 of 683 signal connections open over three runs |
| CopperProbe | FCA169 0.75 mm | 6 | Routes with `array_flow`, `via_lattice`, `fanout_maze`, `retain_escape_copper`, `contact_radius = 0` and a hard macro for the USB pairs |
| `examples/fx10_bridge` | 121-ball 0.8 mm | 6 | Fails in the ladder baseline (USB pair open) |
| CopperLightgun, CopperAssetTracker | LGA modules | 4–6 | Route |

CopperSDR, two runs that differ in the transceiver's rotation (90° and 180°):

| Cause | Run A | Run B |
|---|---|---|
| Balls `bga_fanout` reports blocked (fanned out) | 154 (42) | 150 (48) |
| Nets rejected at the exact commit check, blocked by another array net | 46 | 47 |
| Array bypass links ending `bounded_supply_return_candidates_exhausted` | 51 | 57 |
| Decoupling capacitors connected on the surface, of 99 | 7 | 13 |
| Supply-net opens at array balls | 22 | 28 |
| Pair lane rejections `field_lane_blocked_by_keepout…` | 127 | 112 |
| Differential pairs open of 16 between the two BGAs | 9 | 12 |
| `ESCAPE-CROSSING` pairs, FPGA to transceiver | 710 | 666 |
| Inner pins against surface ring capacity, FBGA-484 | 157/84 | 157/84 |

Points that follow from it:

- The blocked-ball count, the bypass exhaustion and the ring overflow are the
  same in every run. Rotation, via size and pin-out move the pair count by a
  few pairs on top of that.
- Total capacity is not the limit. By the vendor counting rule below, each
  package needs 1.5 to 2 signal layers and the board has four. The demand is
  concentrated at one corner of the FPGA and one side of the transceiver.
- Supply balls and decoupling lose the same contest on both BGA boards (the
  same reason code appears on CopperProbe).
- A fixed part or a decoupling capacitor in a pair's exit corridor recurs on
  both boards (`FIXED_PART_IN_PAIR_CORRIDOR`).

## Why it happens

From a read of `crates/copper-route/src` on 2026-12-07.

1. **Five allocators of the same via sites.** `via_lattice` (min-cost flow,
   opt-in), `bga_fanout` (greedy, inner balls first), the pair field plan
   (`pair_vias/field_plan.rs`), ordinary `fanout` candidates, and the plane
   and decoupler contacts. They commit in turn. The lattice is planned
   without the pair halos; the pair plan reads no copper at all; `bga_fanout`
   fills what is left and reports the rest blocked.
2. **No inner-layer channel model.** Pad-gap capacity exists for the surface
   (`escape_plan.rs`), and the E2 flow is surface only. Nothing counts tracks
   between through vias per inner layer, assigns rings to layers (E10) or says
   before routing that a package cannot escape on the layers it has.
3. **The pair plan is per package and has one pattern.** A dogbone via pair
   and a straight lane away from the package centre. It has no far end, so the
   lane does not head for the other package, and it cannot produce the two
   patterns the references use (below).
4. **Both ends of a bus are coordinated only on the surface** (critical
   bundles for pairs on one side, the opt-in E3 plan). Between two BGAs every
   deep net goes through a via, so neither applies.
5. **Order of commitment.** Ordinary fan-out reservations and decouplers
   commit before critical routing; critical nets win by releasing them; the
   greedy fan-out runs after. Each stage can box in the next.
6. **Channel fit used the via pad only.** The pair plan's test that a coupled
   pair fits between two vias ignored the drill-to-copper rule. With a
   0.30/0.15 mm via and a 0.2 mm hole clearance the drill rule sets the
   keep-out. In a 0.8 mm grid the test took 0.50 mm as free where 0.25 mm is,
   so a necked pair (0.30 mm of copper) was planned without a lane (corrected
   with this review, step E13).

## Channel arithmetic with through vias

Keep-out radius around a via for foreign copper on any spanned layer:
`max(pad/2 + clearance, drill/2 + hole clearance)`. Free copper width between
two neighbouring vias is the pitch minus twice that.

| Pitch | Via 0.45/0.20 | Via 0.30/0.15 | Fits |
|---|---|---|---|
| 0.8 mm | 0.17 mm | 0.25 mm | one 0.14 mm track; no pair |
| 1.0 mm | 0.37 mm | 0.45 mm | two 0.14 mm tracks (0.37 mm); a coupled pair only necked (0.10/0.10 needs 0.30 mm; 0.14/0.20 needs 0.48 mm) |

(0.09 mm clearance, 0.2 mm hole clearance.) Between ball pads on the surface:
0.44 mm at 0.8 mm pitch with 0.356 mm pads (one track), 0.62 mm at 1.0 mm
pitch with 0.38 mm pads (a necked pair, 0.48 mm with its clearances).

Vendor counting rule (Pulliam; AMD UG1099; TI SLDA021B): rows that escape on
the top layer are the tracks between pads plus one; the first via layer takes
the tracks between vias plus one, and each further layer the tracks between
vias. UG1099's estimate of signal layers is about
`0.6 × balls / (4 × (balls per side − 1) × tracks per channel)`, read off its
table (the equation there is an image).

## Two pair patterns from references

- **Coupled through one channel** (Infineon KIT_FX10_FMC_001, kept as the
  `fx10_usb_escape` macro in CopperProbe). The two balls of a pair sit one
  behind the other at the package edge. The edge ball's track first runs
  inward to meet its partner's in the row gap; both turn into one column gap
  and leave together between two edge balls, necked to 0.12 mm with a 0.10 mm
  gap, on the top layer with no via.
- **Split and re-pair** (Analog Devices AD-FMCOMMS4-EBZ at the AD9364, 0.8 mm).
  Every ball takes a dogbone to a 0.305/0.152 mm cell-centre via; the members
  run alone, one track per via channel, on one inner layer per direction (RX
  on one, TX on another), and pair up outside the field. Capacitors occupy the
  opposite side under the field; no pair uses that layer.

Which applies is decided by the channel: a necked pair where it fits, split
members where it does not.

## After the vias: what the pair router does and what the reference does (2026-12-08)

Read from `pair_vias.rs`, `pair_vias/field_plan.rs` and the AD-FMCOMMS4-EBZ
inner signal layers at the AD9364 (0.8 mm).

What the router does once a pair has its two dogbone vias:

- Each member gets a **straight lane**: a diagonal from its via to the ball
  line half a pitch on, straight along that ball line to one pitch beyond the
  outermost ball line, then the two converge (`field_lane_ports`). Four
  headings, the one out of the package first. Where no lane is planned it
  also tries a coupled run from between the two vias.
- Without a lattice the pair plan assigns site pair, layer and lane for all
  pairs of a package together and reserves the lanes. With a lattice the
  sites are the lattice's and **no lane or layer is assigned**: each pair
  takes whatever straight lane is still free when its turn comes.
- A lane holds a whole ball line from the via to the edge on one layer, so a
  pair deeper on the same line needs another heading or layer. The lattice
  chooses sites without regard to that.
- The 13 pairs that connected with no lanes (E13 row of the plan) did so by
  running coupled through a field that had no other vias yet; with the
  lattice's vias present that route does not exist (0.25 mm free, 0.30 mm of
  pair copper).

What the reference does on the same package:

- Members leave their vias one per channel and **bend**: staircases between
  the via rows, around vias, through several channels in turn. None follows
  one ball line to the edge.
- They head for the side the pair's destination is on, and re-pair where
  room opens, often still inside the field or right at its edge.
- Receive and transmit pairs are on different inner layers, and cells beside
  a pair's path carry no via.

So the remaining defect is the shape of the exit, not the choice of sites.
A straight lane is one of many legal member paths, and the joint plan can
only choose among straight ones. What replaces it is a per-layer assignment
on the channel graph of the field: every via site that needs the layer is a
source, every gap in the field boundary a sink, a channel between two vias
carries the tracks the E13 arithmetic allows (one at 0.8 mm), an occupied
cell centre carries none, and the two members of a pair must reach
neighbouring boundary gaps on the side facing the far end. That is E14e and
E15 as one step, with single-ended deep balls in the same assignment.

## State of the art

Additions to the table in the plan. Access level: the vendor notes, Pfeil, the
B-Escape slides and the Bayless thesis were read in full; the other papers as
abstracts.

| Topic | Method | Relevance |
|---|---|---|
| Through vias across layers | Bayless, Hoos, Hu: SAT with max-flow, vias block every layer; the thesis states that multi-layer escape is not a pure max-flow problem. One to two layers fewer than a greedy layer-by-layer max-flow, in 1 minute to 2 hours | With the via sites fixed first, each layer is a flow problem again. The greedy layer-by-layer flow is the practical baseline |
| Layer lower bounds | Wang, Shi, Cheng (ICCAD 2006) | Assumes blind vias; not applicable |
| Bus layer assignment | Yan, Kong, Wong (ICCAD 2009): minimum layers for escaping buses; Kong et al. (ICCAD 2007): bus sequencing | Assign whole buses to layers before the per-layer flow |
| Pin assignment with escape | Kong, Yan, Wong (ASP-DAC 2010): optimal and polynomial for bus terminals; Lei, Mak (TCAD 2013): FPGA pins on through-via boards with pairs and bank standards | Swappable FPGA pins are chosen from the escape, not before it |
| Pairs | Yan, Wu, Ma, Wong (ICCAD 2010); B-Escape orders the two members next to each other | A pair is one unit of width two, or two adjacent units |
| Practice | Pulliam, UG1099, SLDA021B, Pfeil: quadrant dogbones, no vias in the outer rows, every supply ball its own via first, rows assigned to layers by count | The template comes first; search fills in what the template leaves open |
| Tools | Altium: quadrant fan-out, pairs first as an option, a report of pads it could not escape | Failing with a located report is normal behaviour |

Limits: the published models are mostly single-layer and ignore neck-down, pad
entry, pairs and decoupling. Earlier trials here confirm the cost of an
incomplete model: escapes fixed as copper from the exact solver made the FX10
case worse because the model carried neither net width beyond the breakout nor
the bus order at the array edge (plan status, row "Exact").

## Direction

One plan per package, in this order:

1. **Sites.** Every connected supply ball and every signal ball that cannot
   leave on the surface gets a cell-centre via from a quadrant template, with
   the outer rows left free. Decoupling parts on the opposite side are posed
   against the supply vias in the same step. (E7 and E11, with supplies
   first.)
2. **Capacities.** Per layer and per channel, from the true keep-out, for
   single tracks and for a necked pair. (E13.)
3. **Layers and paths.** Buses are assigned to layers; a per-layer flow gives
   each ball a path to the boundary, with the fixed vias as removed capacity
   on every layer. A ball that cannot escape is named, with the layers
   missing. (E10, extended to inner layers: E14.)
4. **Pairs.** A pair is a unit in that flow, coupled through one channel or
   split across two neighbouring channels, by fit. Pairs and ordinary nets are
   planned together. (E12, E15.)
5. **Two ends.** For a bus between two planned packages the exit order on
   each layer agrees at both ends. Where a part declares pins that may be
   exchanged, the plan chooses them. (E16.)
6. **Routing.** The routers join boundary exits. The plan's copper is checked
   by the exact geometry as today; a plan that fails the check is a defect of
   the model, reported with its location.

The plan stays a forward stage: it never blocks routing, and a package it
cannot plan falls back to the present path with a diagnostic.

Open risks:

- The model must carry net rules (full width after the breakout length, via
  budgets, pair gap) or its copper makes results worse, as measured before.
- The lattice helped the package's own nets and cost nets elsewhere when it
  was planned without the other consumers of the same sites. E14 only pays
  off once the plan is the single owner.
- Swap groups need part data (bank, pair type, clock-capable pins) and a way
  to hand the chosen pins back to the gateware pin file.

## Sources

- [Yan, Wong, "A correct network flow model for escape routing", DAC 2009](https://scholars.hkbu.edu.hk/en/publications/a-correct-network-flow-model-for-escape-routing/)
- [Wang, Shi, Cheng, "Layer minimization of escape routing in area array packaging", ICCAD 2006](https://www.cecs.uci.edu/~papers/iccad06/papers/10C_3.pdf)
- [Bayless, "SAT Modulo Monotonic Theories", thesis, 2017 (chapter 6.2)](https://www.cs.ubc.ca/labs/isd/Projects/monosat/sam_bayless_thesis_2017.pdf)
- [Luo, Yan, Ma, Wong, Shibuya, "B-Escape", ISPD 2010 (slides)](https://ispd.cc/ispd2026/slides/2010/2_05.pdf)
- [Ozdal, Wong, "Simultaneous escape routing and layer assignment for dense PCBs", ICCAD 2004](https://scholars.hkbu.edu.hk/en/publications/simultaneous-escape-routing-and-layer-assignment-for-dense-pcbs/)
- [Kong, Yan, Wong, Ozdal, "Optimal bus sequencing for escape routing in dense PCBs", ICCAD 2007](https://scholars.hkbu.edu.hk/en/publications/optimal-bus-sequencing-for-escape-routing-in-dense-pcbs/)
- [Yan, Kong, Wong, "Optimal layer assignment for escape routing of buses", ICCAD 2009](https://scholars.hkbu.edu.hk/en/publications/optimal-layer-assignment-for-escape-routing-of-buses/)
- [Kong, Yan, Wong, "Optimal simultaneous pin assignment and escape routing for dense PCBs", ASP-DAC 2010](https://scholars.hkbu.edu.hk/en/publications/optimal-simultaneous-pin-assignment-and-escape-routing-for-dense-/)
- [Lei, Mak, FPGA pin assignment with escape routing on through-via boards, IEEE TCAD 2013](https://dblp.dagstuhl.de/rec/journals/tcad/LeiM13.html)
- [Yan, Wu, Ma, Wong, "On the escape routing of differential pairs", ICCAD 2010](https://scholars.hkbu.edu.hk/en/publications/on-the-escape-routing-of-differential-pairs/)
- [AMD UG1099, layer count estimation](https://docs.amd.com/r/en-US/ug1099-bga-device-design-rules/Layer-Count-Estimation-and-Optimization)
- [AMD UG1099, recommended pad, via and trace dimensions](https://docs.amd.com/r/en-US/ug1099-bga-device-design-rules/Recommended-BGA-Ball-Pad-Via-and-Trace-Dimensions-for-1.0-mm-0.92-mm-0.8-mm-and-0.5-mm-Devices)
- [Pulliam, "Designing with BGAs"](https://www.jlab.org/eng/eecad/pdf/044bgapackages.pdf)
- [TI SLDA021B, PCB layer count for standard BGA arrays](https://www.ti.com/document-viewer/lit/html/SLDA021B/pcb-layer-count-for-standard-bga-arrays-slda0219863)
- [Pfeil, "Fanout Patterns", parts 1–4, 2008](https://pcdandf.com/pcdesign/index.php/2008-archive-articles/3555-fanout-patterns-parts-1-2-3-and-4)
- [Altium, fanout and escape routes](https://altium.com/documentation/altium-designer/pcb-fanout-escape-routes?version=22)
- Infineon KIT_FX10_FMC_001 and Analog Devices AD-FMCOMMS4-EBZ design files, measured in the consumer projects.
