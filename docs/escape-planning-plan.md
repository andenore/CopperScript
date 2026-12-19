# Escape planning: research and integration plan

Status: accepted plan, in progress (E0–E5 implemented, E7 started; 2026-10-22; E13–E15 and the pair half of E16 unmerged on `stackup-layer-count`, 2026-12-18). Background research lives in the
Copper project notes (SOTA review Tier 2.1, D3-A fix plan); this file is the
working copy for contributors and agents in this repository.

Review of 2026-12-07: [BGA escape review](bga-escape-review.md). E2, E3, E5 and
E7 are still opt-in; E6, E10 and E12 are not started. A second BGA board
(eight layers, three ball grids) fails with the defaults in the same way on
every run, so the remaining steps are reordered around one joint plan per
package: E13 to E16 below. The `escape_capacity` certificate and the
`exact_escape` solver of the "Exact" row were part of the removed Python
implementation and have no Rust equivalent.

## Status

| Step | Branch / PR | Result |
|---|---|---|
| E0 | #24 | Diagnostics only; D3-A routing identical (93 clean). D3-B added: 7 of 10 clean. Remaining D3 failures by cause: two-end crossings 6 of 17 unrouted nets (every failing signal net on 0048, 0050, 0051), channel overflow 1 (0024). CopperProbe: 12 of 28 open nets are the ADC bus bundle (U_ADC–U_USB, 72 crossing pairs). So E3 came before E2 |
| E1 | #25 (re-landed in `claude/plan-escape-e1-e3`) | Model only; routing identical |
| E2 | `claude/plan-escape-e2-array-flow` | Opt-in (`--array-flow`). CopperProbe, unified router: 25 → 21 open nets, 522 → 496 vias. The 7 FX10 balls without a via site stay blocked (see E7) |
| E3 | #26 (re-landed in `claude/plan-escape-e1-e3`) | Opt-in (`--escape-plan`). Off: routing identical. On (CI, bias 20): no clean board lost; 0050 3 → 2 and 0051 3 → 1 unrouted; +33 vias on boards already clean |
| E4 | `claude/plan-escape-e4-router-integration` | Unified router and `route-board --escape-plan`; plan stays opt-in. Ladder: no completion change; vias both ways (cm4 84 → 69, led-ring 36 → 52). Global access bias not done |
| E5 | `claude/plan-escape-e5-bus-layers` | Layer moves opt-in (`--bus-layers`). Buses first and bus skew tuning on by default for the unified router: boards without length-match groups route identical copper (D3, small ladder); CopperProbe 24 → 21 open connections, every ADC data line routes; with a declared 1 mm amplitude the bus meets its 5 mm skew (22 open) |
| E6 | | |
| E7 | `claude/plan-escape-e7-bga-lattice` | In progress. `--via-lattice` (opt-in): FX10 58 balls sited, none blocked (7 before); the GND/supply balls N4–N10, M4–M10 beside the USB macro get no site. FX10 fast case, median open nets over five perturbed runs: base 17, lattice 20, exact raster 17, lattice + exact raster 15 — single runs vary by ±4 nets, so every comparison uses the five-run ensemble. Always open with the lattice: ACQ_EN, FX_RESET, the FX_V33/FX_VDDD/GND supplies (E11), ADC_OE, ADC_OVR and the CC nets (sealed exits, E9) |
| E8 | `claude/plan-escape-e7-bga-lattice` | Partial. `ball_field_exact` (exact raster around ball grids, **on by default** since the 2026-10-24 re-measurement on merged main: FX10 fast case 12.6 → 10.2 open nets, five-run mean; full CopperProbe 9 → 8 of 237 open connections, one run; D3 and the small ladder route identical copper, since they have no full ball arrays) and tolerant ball-grid detection (`package_patterns.ball_grid`: 2 µm rounding, depopulated grids, extra pads; D3 copper identical). Exact raster everywhere (`raster_margin_nm=0`) is not safe: D3 loses 0024, 0035, 0376; full-vertical and led-ring lose a net. Access points per ball (TritonRoute PAO) not done |
| E7/E2 re-measured | `claude/plan-escape-e7-bga-lattice` | 2026-10-24, merged main, attach fix, plane defaults. FX10 fast case five-run means: base 12.6, `array_flow` 12.6 (identical copper), exact raster 10.2, lattice 5.4, lattice + exact raster 4.6. Full CopperProbe (In4 placement checkpoint, one run each): default 9, exact raster 8, lattice + exact raster 13 of 237 open connections (14 against 7 before the merge). The lattice helps the FX10 nets the fast case routes but costs nets elsewhere (USB TX2 pair, ADC_D0/DCO, VBUS), so it stays opt-in, as does `array_flow` |
| E9 | `claude/plan-escape-e7-bga-lattice` | Tried, no gain. Exit corridors (`exit_reservation_cost` 5, 20), bus bundles, rejection marker cost and retrying failed nets every iteration all stay within ±1.5 nets of the FX10 five-run mean (16.0–16.4); retrying gives 15.2 with the lattice but 17.8 without |
| E10 | | |
| E11 | `claude/plan-escape-e7-bga-lattice` | Islands from the ball matrix (`plan_ball_grid_islands`, via `power_islands_ball_grid_only`): each via-lattice cell goes to the nearest rail, touching same-rail cells form islands, several per rail allowed, other nets' vias become holes (as the kit's PWR1). Two router defects kept every island unusable and are fixed, now on by default: zone-net plane regions use the board minimum width (`plane_fill_width`; FX_V33's 0.4 mm rule width hid every plane under the BGA) and a via the fill touches is a plane tap (`reuse_plane_vias`). Those two alone: FX10 fast case 16.0 → 12.0 (lattice) and 16.4 → 13.8 open nets; D3 identical; small ladder complete with fewer vias; full CopperProbe 22 → 11 open connections, 17 → 10 signal nets, 508 → 370 vias, completion 0.907 → 0.954. Islands on top cost about 2 nets in the what-if (FX10 rails allowed on In4): they stop at the array, so a rail's ferrite and bulk capacitor still route in by track; the kit's islands reach them. CopperProbe's rules keep In4 as ground (a consumer decision); the via lattice with these defaults gave 26 open connections in one full route Islands extended out of the array to each rail's ferrite, bulk and decoupling capacitors (corridors through the host plane): FX_USB18 covers 13 of 16 non-ball pads, FX_V33 reaches its ferrite and bulk capacitor. That is reference-like but worse: FX10 what-if mean 20.6 (12.0 without islands, 13.8 under the array only). Full CopperProbe with In4 allowed for the FX10 rails (committed locally in CopperProbe): no islands 11/237 open, identical copper; with islands 16/168, 14 signal nets (10 before), completion 0.954 → 0.905. FX_V33 then routes, but CC1/CC2, XTALIN/XTALOUT, FX_RESET and ADC_D6 fail: islands take In4 area and add tap vias in the crowded field |
| E12 | | Not started. A joint pair field plan per package (sites, inner layer and lane per pair, exact search) exists unmerged on `stackup-layer-count`; it reads no copper and plans one package at a time |
| E13 | `stackup-layer-count` (unmerged) | Diagnostics and the pair plan's fit test. `copper si-check` and the route report give each ball grid's channel between two through vias, tracks and coupled pair that pass, via balls and layers needed. On two boards (supply balls not counted): FBGA-484 at 1.0 mm with 0.30/0.15 vias 0.45 mm free, 89 of 130 signal balls on vias, 2 layers of 3 allowed; CSP-BGA-144 at 0.8 mm 0.25 mm free, 45 of 63, 2 of 3; BGA-121 at 0.8 mm, 35 of 70, 1 of 3; FX10 at 0.75 mm with 0.45/0.20 vias 0.10 mm free, 11 of 42, where no track of the common 0.15 mm width passes between two vias (8 deeper balls need a gap in the via ring or a narrower breakout, as the plan's "Exact" row found). No package is short of layers by count, so the failures are not a lack of layers. The pair plan took the via pad alone as the keep-out: with 0.30/0.15 vias it gave pairs in a 0.8 mm grid no lane (0.50 mm assumed free, 0.25 mm true, 0.30 mm of pair copper), and held too little around a planned via and against another pair's via (0.24 mm, 0.275 mm true). Measured on the pair stage only (`replay-critical` on one saved placement of the eight-layer board, 16 pairs between two ball grids, one run each): 13 pairs connect before the change (no lanes at the 0.8 mm grid), 8 with it (lanes reserved), 12 with the corrected keep-outs and lanes switched off. So the reserved lanes cost four to five pairs and the larger keep-outs about one. The lane failures are `no exact transition; onward collars blocked` and searches that stop 7–8 mm short. The earlier full runs agree: 4–7 pairs with lanes, 9 without. E15 therefore does not build on reserved straight lanes; until then the corrected test stands and the loss is known. Known limit left: the E0 ring diagnostic drops every ball as wide as the default via (`via_lands`), so it reports nothing for ball grids on boards with small vias |
| E14 | `stackup-layer-count` (unmerged) | In progress, in the sub-steps below. Baseline on the eight-layer board, saved placement, `--via-lattice` as it is today: FBGA-484 240 of 338 connected balls sited, 40 `sites taken`, 17 coupled (not planned), 41 on the surface; CSP-BGA-144 89 of 134 sited, 7 `sites taken`, 30 coupled; BGA-121 66 of 104, 3 `no legal site`. 38, 10 and 10 decoupling capacitors lie on the opposite side under the three arrays, placed before any site is chosen. E14a (located site diagnostics): `copper state escape` on the same saved placement (lattice as planned by `--via-lattice`, no array-flow surface set) answers in 1.3 to 5.7 s (debug build, text or `--json`, beside a running routing job). Every unsited ball that had candidate cells names its blockers: FBGA-484 40 of 40 `sites taken`: 66 cells (109 ball-cell refusals) refused by 30 back-side 0402 capacitors, none more than 3 cells, up to 6 balls each, and 35 cells held by other balls of the package; CSP-BGA-144 87 of 134 sited here (24 coupled, 18 on the surface without the array-flow set), 5 `sites taken`: 10 cells refused by 4 capacitors, 8 held by its own balls; BGA-121 3 `no legal site`, each ball's four cells under one capacitor. Every refusal is `via_blocked` by a capacitor pad (a via may not touch a pad of any net); no keep-out, via or track refuses a site. Baseline route on the same saved placement with `--via-lattice --array-flow --fanout-maze` (E13 binary, 6861 s): the lattice places 395 vias; `bga_fanout` afterwards 119 surface, 1 fanned, 25 blocked; critical pairs 12 of 27 connected, of the 16 between the FBGA-484 and the CSP-BGA-144 6 (13 without the lattice before E13, 8 after): coupled balls are outside the lattice, so its vias take their sites; ordinary nets 196 routed, 43 not; bypasses 15 of 99 on the surface  E14b (sites before decoupling parts): `copper state escape` on the same saved placement now also plans the lattice with the 99 movable decoupling capacitors left out: FBGA-484 280 sited (240 with them; all 40 `sites taken` gone), CSP-BGA-144 92 (87), BGA-121 69 (66); 50 capacitors refuse 98 needed sites (1.7 s, debug). That is the ceiling of the pass; what the pass reaches on this board is not measured, because no entry point re-runs the decoupling-access pass on a saved placement and a full placement was ruled out. `examples/fx10_bridge` (ladder arguments, `--stop-after placement`, debug builds before and after): before, two front-side 0402 capacitors (C_CORE3, C_CORE4) take outside cells of supply balls H2 and J8 (2 `sites taken`, 71 of 73 sited, 3 capacitors refuse 10 needed sites); after, 73 of 73 sited and no capacitor refuses a needed site, placement 78.5 s against 81.3 s. Routed from each placement with the same release build (`--reuse-placement`): the same six open nets (GND, USB_DM, USB_DP, V1V8, VCORE, VUSB18), 32 ordinary nets routed, the lattice 71 → 73 sites, vias 157 → 170, track 779.6 → 767.2 mm, 273 → 275 s; the ladder itself was not run. Synthetic grids (unit tests): a capacitor straddling a ball, or on the nearest feed pose, moves to a pose refusing no needed site and the sited count returns to the capacitor-free plan; on a dense 1.0 mm field only exact ball positions clear and only the lattice-aligned candidates find them; on a 0.8 mm field with 0.6 mm pads no pose clears and the fewest-refusals pose (2 of 4) wins. Bypass vias that `propose_crosslayer_decoupling` makes in the pass: 13 in four synthetic fields, the supply via on its ball's own lattice site in the two sparse ones, 2 on a site another ball needs in the two dense ones; left to E14d. Reference (AD-FMCOMMS4-EBZ, IPC-356 netlist): under the AD9364 (0.8 mm, 103 vias of 0.305/0.152 mm, 93 at cell centres) 30 opposite-side 0201 pads (0.356 mm) sit between vias, none with a via in the pad; 10 overlap the edge of a via of their own net, 20 clear every via, foreign via edge gap at least 0.151 mm. E14c (pairs in the same assignment), `copper state escape` on the same saved placement (debug build, 3.2 s before, 5.6 s after): FBGA-484 17 coupled balls pending before, none after: 9 pairs sited (18 pair sites, one ring-1 ball that stayed on the surface before now takes its pair's via), single balls sited 240 as before, 40 `sites taken` as before; CSP-BGA-144 24 coupled pending before, none after: 16 pairs sited (32 pair sites, of them 8 ring-1 balls that stayed on the surface before, since at 0.8 mm the pair does not pass between two balls), single balls sited 87 before and 84 after (B9, B10 and C4 now lose their last cells to pair sites beside capacitor pads; without the repair step 82), `sites taken` 5 to 8; BGA-121 unchanged (no pairs in the grid). Planned without the movable decoupling capacitors every single ball keeps its site: FBGA-484 280 single + 18 pair sites (280 before), CSP-BGA-144 92 + 32 (92 before); the capacitor refusals stay 50 capacitors and 98 sites. Pairs connected with the lattice were not measured: `copper replay-critical` has no lattice option and the saved critical inputs were made without one, and a full route was ruled out. `examples/fx10_bridge` (ladder arguments, release builds before and after): the placement checkpoint is identical (same content digest; the FX10's pairs stay on the surface) and the route from it is byte-identical (the same six open nets, 32 ordinary nets routed, 170 vias, 767.2 mm); a first version that gave a pair the lattice leaves on the surface no plan at all changed it (777.7 mm, 169 vias, the same open nets), so such a pair keeps the pair plan's own choice off the lattice's sites. `examples/rf_switch_sp4t` builds E14d (one fan-out), code and unit tests only: with `--via-lattice`, `bga_fanout`, the ordinary fan-out candidates, the cross-layer decoupling proposal and the plane contacts take a ball's via site from the lattice and keep off every site it holds for another net (pair sites until the critical stage has routed or given up the pair). Synthetic grids: the greedy fan-out no longer takes a pair site, a critical ball's site or another ball's only cell, and a sited ball gets the lattice's dogbone; a supply ball's plane contact is its lattice via where the contact search ranks another free cell first; a decoupler's supply via is its ball's lattice site where the proposal alone chose the cell along the ball row; without claims every allocator is unchanged. Defaults not flipped. Owed, not run (machine limits): the eight-layer board routed on its saved placement with the lattice (blocked balls, pairs connected, `ESCAPE-SITE-BLOCKED`), `examples/fx10_bridge`, and the ladder  E14e (inner-layer paths) is done together with E15: see the E15 row; owed for it as well: the eight-layer board's route with `--via-lattice --array-flow --fanout-maze`, `examples/fx10_bridge` and the ladder |
| E15 | `stackup-layer-count` (unmerged) | Done together with E14e as one step (field channel assignment, see [escape planning](escape-planning.md#field-channels-e14e-e15)): a per-package, per-layer channel graph of the ball field (ball positions, gaps between cell centres with the E13 room of the vias standing there, boundary gaps), pairs first (outermost first; two-unit min-cost flows to neighbouring boundary gaps, or one coupled path where the necked pair fits, ranked by the side facing the far end, layer, length, bends, length difference; every pair's copper checked exactly), single balls by one min-cost flow over all layers, two bounded repairs; the pair router takes a lattice-sited pair's planned path as its inner port and holds the other pairs' paths. `copper state escape` on the eight-layer board's saved placement (debug build, about 20 s beside a running job): before, no paths (9 and 16 pairs sited, no channel plan); after, FBGA-484 9 of 9 pairs with a path (2 coupled), 64 of 64 units; BGA-121 35 of 35 units (no pairs); CSP-BGA-144 15 of 16 pairs, 35 of 36 units. Single balls get channels in the plan but no copper. Owed, not run (machine limits): the eight-layer board routed on its saved placement with `--via-lattice --array-flow --fanout-maze` (pairs connected between the two ball grids, `ESCAPE-PATH-BLOCKED`, `field_path_*` trace counts), `examples/fx10_bridge`, and the ladder |
| E16 | `stackup-layer-count` (unmerged) | Started: pairs between two facing ball grids, see [escape planning](escape-planning.md#joint-exits-of-two-facing-ball-grids-e16-pairs). Before, the two ends of a pair agreed on the layer and the lane order only. Now a pair has a target at each package: the other end's planned exit, a pair that stays on the surface there (listed in the plan as `surface_pairs`) or its balls; leaving away from the target costs per pitch, choices that keep the order of the targets on a layer and side come first, a pair with no path under its target is planned without it, and a package whose joint plan drops a path of its own plan releases pairs from their targets (at most four plans) before it is planned on its own. Measured on the eight-layer board, one placement (2026-12-18, the same saved placement routed with the binary before and after, `--via-lattice --array-flow --fanout-maze`, 1800 s unified budget, about 78 min each): pairs between the FBGA-484 and the CSP-BGA-144 connected 5 → 10 of 16; critical groups 22 → 27 of 43; ordinary nets routed 226 → 223, unrouted 13 → 16 (two supply rails of the CSP-BGA-144, VA1P3 and VD1P3, are new); native DRC violations 120 → 145, unconnected 80 → 78; pairs with a planned path FBGA-484 9 of 9 both, CSP-BGA-144 14 → 16 of 16. The plan itself: 7 surface pairs known at the FBGA-484; of its 9 planned pairs 5 follow the other end's exit (3 within 0.4 mm, one 1.0 mm and one 3.4 mm away, both out of order), 2 were released (with their target they lost their path) and 2 have no target because the CSP-BGA-144 end leaves by a side that does not face the FBGA-484. The west side of the CSP-BGA-144 is the limit: 26 of 33 exit tracks used on its three signal layers, so three pairs leave north or south and the surface pairs' targets are missed by 1 to 7 mm there. The 6 pairs still open: 2 `both pair members require connected global guides` (surface pairs at the FBGA-484, no joint layer), 1 `coarse pair guide has no segments to offset`, 3 clearance rejections (one against another track, two against a pad of one of the two packages). `copper state escape` on the placement: 1.8 s before, 4.8 s after (release build). Unit tests on synthetic facing grids (position, order, surface pair, dropped path), mutation-checked. Ladder before and after (15 boards: the examples with `fx10_bridge`, the placement boards, CopperLedRing, CopperAssetTracker): every row and every routed board file is identical; not run: copper-probe. What the same-placement run lost, and why: (1) `AD_RX_D1` — its FPGA balls sit four rows from the south edge and left there before; the target moved the exit to the facing side, about 10 mm through the field, and the pair stage then found no route (0 search states); (2) `AD_TX_D2` — its AD9364 exit moved from In5 to B.Cu and the pair search ran out of states; (3) `VA1P3`, `VD1P3` — `AD_RX_D5` gave up its facing exit at the AD9364 and crosses the package on B.Cu with its two tracks 1.6 mm apart, which seals the breakout of two decoupling capacitors; (4) native DRC +25 is dangling vias (+15) and tracks (+5) of these unrouted nets and starved thermals (+5); clearance violations are unchanged at 16. Open from this: a target must not pull an exit further through the field than the pair's own exit, and a pair that leaves the facing side must not cross the package split. Tried and reverted (run 27, same placement): releasing a pair from its target when the joint plan leaves it worse off than the package's own plan (more than twice the channel crossings and six, or off the facing side it had). `AD_RX_D1` came back, `AD_RX_D3`, `AD_RX_D4` and `AD_DATA_CLK` were lost: 8/16 pairs, 25/43 critical groups, 220/19 ordinary nets, native DRC 141/81. A release reshuffles the other pairs' exits; the exit has to be bounded where the pair is planned, not repaired afterwards. Run 28 (same placement): a pair that takes vias at one ball grid takes them at the other too, instead of staying on the surface there and changing layer between the packages; without a free pair of sites it stays on the surface. Five of the seven pairs that stayed on the surface at the FPGA get sites and a planned exit from the AD9364's (`AD_TX_D1` has no sites; 14/14 FPGA pairs and 15/16 AD9364 pairs have a path). Result: 9/16 pairs (`AD_TX_D2` gained, `AD_TX_D5` and `AD_RX_D4` lost), 26/43 critical groups, 221/18 ordinary nets, native DRC 139/79: no gain over run 26. `AD_TX_D3` and `AD_TX_FRAME` still have no global guide: the global router generates no terminal access for their AD9364 ball, although the ball has a site and a planned path. Cause, from the code: the access search offers a differential ball no via, only a way out on the surface, and a deep ball has none. Ladder with the vias-at-both-grids change: all 15 boards identical to before. Added: the planned path as the ball's access (`planned_pair_access`, unit-tested). It does not reach the pair stage yet: that stage takes its guides from the placement's global route, which is computed before the lattice exists (run 29 stopped after the pair stage, identical to run 28). Run 30 (pair stage only): the global route made again with the lattice in use gives `AD_TX_D3`, `AD_TX_FRAME` and `AD_TX_D4` a guide; `AD_TX_D3` and `AD_TX_FRAME` then reach candidates, which are rejected for clearance against other copper between the packages. Still 9/16. Reverted: vias at both grids, the planned path as access, and the guide regeneration; the code is as at run 26 (10/16). What the three runs show: the plan and its hand-off are not what limits the six failing pairs; their copper collides in the 1.8 mm between the packages. Compared with an open layout (no manufacturer board file is public in KiCad form; ADI's FMCOMMS4 files are Gerbers behind a login): `kangyuzhe666/ZYNQ7010-7020_AD9363`, `kicad/ZYNQ7020_AD9364_V2.kicad_pcb`, Apache-2.0, four copper layers, the same 144-ball package with the 16 LVDS pairs to a 400-ball BGA; `copper view RUN --component CORE/U_RF --reference … --align CORE/U_RF:U5` fits 144 pads, RMS 0.0001 mm (the outline reader needed the pre-KiCad-7 arc form). Differences: (1) the ball fields are about 5.5 mm apart and offset sideways, not 1.8 mm face to face; (2) 14 of 16 pairs take a 0.45/0.2 mm via pair about 1.1 mm from their balls at both packages, and only the two pairs on the outer rows (`RX_D0`, `TX_D5`) stay on the surface; (3) neighbouring pairs alternate layers (`TX_D0`…`D5`: B, In1, B, In1, B, F; `RX_D5`…`D0`: B, In1, B, In1, B, F); the plan here already spreads the 16 pairs over three layers at the CSP-BGA-144 (5 In2, 6 B.Cu, 5 In5), so this is not a difference; (4) 0.127 mm tracks, 12 to 25 mm long. Not checked: the reference's stackup roles, impedance and which side each pair leaves by. Run 31 (trial, board source not kept): the CSP-BGA-144 moved 4 mm away, ball fields 5.8 mm apart, new placement, run-26 code. 9/16 pairs (run 26: 10/16), critical issues 16 = 16, ordinary nets 225/14 (223/16), native DRC 131/78 (145/78). The gap is not the limit. Of the 7 failing pairs, 6 have candidates rejected inside a ball field: tracks against rows of the package's own pads (`AD_RX_D1` along FBGA-484 column 14, `AD_TX_FRAME` along CSP-BGA-144 row K) and against the lattice's reserved sites and tracks; one (`AD_TX_D3`) has no global guide. The earlier reading that the pairs collide between the packages is withdrawn. Corrected after reading `copper issues RUN --issue ID --json` for run 26: the pair stage already offers the planned path as a port; the clearance records above belong to the first, coarse-guide candidate, not to the search. The six pairs stop for different reasons: `AD_RX_D0`, `AD_RX_D1` — the two planned ends leave with their members in opposite order (`incompatible_lane_order`, one port each, no search); `AD_TX_D2`, `AD_TX_FRAME` — B.Cu search out of states (60000); `AD_RX_FRAME` — frontier exhausted a few states from the FBGA-484 exit on B.Cu; `AD_TX_D3` — no guide, launch inside a held region. `copper state escape` now names the pairs whose members leave in the opposite order. Tried on the saved placement, plan only, not kept: (a) lane order before target order when a pair is planned — three FBGA-484 pairs leave by a side that does not face, one CSP-BGA-144 pair loses its path; (b) the same by the facing side only — the plan does not change, no such choice exists; (c) every combination of the four lane-order requests to the end planned first — none has fewer than two pairs either opposed or without a path (now: two opposed, none without). The CSP-BGA-144 field has no room to turn a pair round without sealing another in. Two more open boards with an AD9361 and a BGA FPGA, both in the single-ended CMOS mode, not LVDS (no public layout with a Cyclone V and an AD936x was found; this board's pin choice follows Nuand's bladeRF 2.0 micro, whose layout is not published): `rishivg/IO-SDR` (KiCad, CERN-OHL-S, eight layers with signal on In2 and In5 like this board, Zynq CLG400; `copper view … --align CORE/U_RF:U12` fits 144 pads, RMS 0.0 mm) and `vankxr/icyradio` (Eagle, GPL-3.0, six layers, Artix-7 FGG484 at 1.0 mm). All three reference boards agree: every interface signal takes a via within 1.1 to 1.3 mm of its ball at both packages and none leaves a ball field on the surface except the outer row; the ball fields are 5.5 mm (`kangyuzhe666`), about 8.5 mm (IO-SDR) and about 16 mm (icyradio) apart; tracks are 0.089 to 0.127 mm; icyradio runs all 49 signals on one inner layer. Here 7 pairs stay on the surface at the FBGA-484 (run 28 gave them vias; 9/16). Next: a way to swap the members of a pair where it changes layer, or fewer pairs through the facing side. Not done: single-ended buses, exchangeable pins, a planned exit for surface pairs, planning the first package from the second's capacity |
| E17 | | Not started. Proposed 2026-12-08; follows E14e/E15 (the macro's contents) and E16 (its interface) |
| Exact | `claude/plan-escape-e7-bga-lattice` | Analytical track. `escape_capacity` (certificate): CopperProbe FX10 73/73 signal balls escapable, no cut above 60 %; kit FX10 121/121, SIG1 cut 2 at 50/51; global route without overflow, so the open nets are a detailed-routing failure. `exact_escape` (CP-SAT, extra `exact`): all 62 (then 31 non-zone) FX10 signal balls escape on the real board state (OPTIMAL in about 1 min); `exact_escape_copper` makes 26 of 31 legal copper (lanes, exact local maze, lazy cuts). Fixed as copper they make the FX10 fast case worse (mean 17 against 12): the model does not yet carry net rules (width beyond breakout length: 0.15 mm ADC lines do not fit between lattice vias; via budgets) nor the ADC bus order at the array edge |

Unmerged follow-up, 2026-11-06: lattice source-launch qualification is shared
with ordinary fanout. A verified existing dogbone takes precedence over an
abstract surface preference, avoiding a second generated branch before prefix
admission. Two new regression tests, all routing unit tests (including the two
explicit prerequisite runs), and four routing integration suites pass: 613 tests
in total. CopperProbe retains all 43 inner sites and zero native gaps; dangling
findings change 23 to 22, but ADC skew worsens 24.98 to 29.37 mm. This does not
implement onward boundary access, field exclusion or optional-copper retirement,
and the experimental board is not promoted. The fresh same-profile control
reproduces the frozen production PCB byte-for-byte. All eight ladder exports are
byte-identical to control, including native-clean CopperLedRing and
CopperAssetTracker. Initial nRF52/CM4 wall-time flags do not reproduce against
fresh serial controls; startup/export variation prevents a speedup claim.
The PR-sized change remains separate from those next repairs.

Further bounded tests, 2026-11-06 (unmerged): off-face-only starts from qualified
inner dogbones apply to 19 components but reproduce the saved control PCB
byte-for-byte. A routing-only inner pad-face mask leaves ADC_D10/H1 open; it is
not adopted, and does not disprove joint boundary-channel reservation. Length
priority and frozen bus-first trials also create signal failures. With both
`buses_first=true` and `bus_length_budget=true`, seed only the matched cohort in
the same mutable negotiation frame, discard over-budget seeds, and spend the
remaining shared iteration allowance on all nets. Tune skew against all accepted
copper after negotiation. The saved CopperProbe replay routes all 76 detailed
nets; native checking leaves one D18 gap and 19 dangling findings (control:
three plane-net gaps and 24 dangling findings at this pre-final-feedback stage).
The legacy/default bus-first path remains unchanged. Length/skew limits remain
unmet; this is an opt-in candidate, not an adopted consumer layout.

Exact ownership trials on the already native-connected final board classify
16 of 22 dangling items as ordinary-prefix copper. Whole-batch deletion would
break ADC_D6's explicit partition. Per-net native trials find nine feasible
subsets; their freshly checked combination removes five whole tracks and three
vias, reducing 22 findings to 12 with zero gaps. Required local sites and original
held path edges remain guarded. The candidate is not adopted: a replacement
prefix and freshly admitted dependencies are still required. Detailed results
remain in the existing `prepared-copper-study` comparison, including rejected
trials. A fresh source-level rerun is currently blocked by its archived module's
missing `CopperProbeParts-hybrid` replacement directory; checkpoint replays do
not verify rebuilding that source.

Further unmerged follow-up, 2026-11-06: ordinary routing consumes 25 freshly
qualified retained inner-ball signal barrels as required other-layer ports.
Alternate joined-pad-tree attachments cannot bypass them; typed saved inputs
retain the constraints. The final fresh CopperProbe run preserves all 43 sites,
237/237 signal connections and zero native gaps, reduces dangling findings
22 to 17, and passes ADC matching without changing its 12.7 mm limit. SWDIO
uses its original dogbone on In2.Cu, shrinking 17.637 to 8.273 mm. Independent
native cleanup commits safe mutable subsets while keeping protected escapes.
The full other-board ladder retains its copper metrics and connection counts;
both actual consumers remain native-clean. Some per-net lengths and three
retained-track findings regress; the tradeoffs, final hashes and bounded
optional-retirement trials are recorded in the
[closure plan](rust-routing-closure-plan.md#native-dead-ends-and-retained-launch-handoff-2026-11-06).
This does not implement boundary-channel planning, field exclusion or live
optional-prefix/dependency retirement, and is not a clean native DRC certificate.

Further unmerged closure, 2026-11-06: optional ordinary-prefix retirement is
freshly admitted from the original clean source and joined to dependency renewal.
Exact existing-contact trims and provisional owned via/exposed-leg trials share
the existing four-round native limit. Full CopperProbe runs progress from 17
dangling findings (P22) to 10 (P23), seven (P24), then **zero (P25)**. P25 retains
237/237 signal connections, all 43 mandatory sites, zero hard geometry errors,
zero native gaps/islands and the unchanged passing ADC matching limit. KiCad
10.0.6 passes; track copper is 2,850.455 mm with 346 vias. All nine other ladder
exports are byte-identical to P22; both consumers remain native-clean. All 1,397
default workspace tests pass. Same-surface feed-only proofs remain distinct
from cross-layer supply/return witnesses, and unresolved local checks remain
explicit. SENSE/TX1 length warnings and electrical qualification are unfinished.
Frozen compiler/native hashes, serial timing controls and detailed limits are in
the [closure plan](rust-routing-closure-plan.md#optional-escape-retirement-and-contact-trims-2026-11-06).

Update this table when a step's PR merges with the ladder table and the
full-vertical outcome. The PCBWorld D3 benchmark was removed with the Python
implementation; earlier rows quote its clean counts as history.

## Summary

Every strong published PCB routing result comes from planning the escapes of a package's pins **jointly**: which side, which layer and in which order each pin leaves, chosen so the two ends of a group of nets do not cross. Routing graphs and search come second. The algorithms that do this are polynomial network-flow and ordering methods. They are deterministic, so they fit CopperScript's contract. ILP and SAT solvers are needed only for minimising layer count and for ordered buses.

CopperScript has the pieces around such a planner but not the planner. Today:
- fanout picks each pin's escape greedily, then repairs conflicts locally;
- the global router chooses pin access per pin, independently;
- the D3 step 3.8 repair finds crossing conflicts only after detailed routing, by trial and error.

**Proposal:** a new escape-plan stage (now `crates/copper-route/src/escape_plan.rs`), run after placement and before global routing, in six PR-sized steps (E0–E5) plus a later placement-feedback step (E6). It is advisory: every escape it suggests is still built and checked by the existing exact geometry and DRC.

**First targets:**
- D3-A boards 0048–0051, two-ended crossings at a radio header;
- the CopperProbe ADC bus at the FX10 (about 11 of its 30 open nets);
- the D3-B tier (the PCBWorld tiers were later removed with the Python implementation).

## Why escape planning

- **D3-A, 92/99 clean.** Four of the seven remaining boards fail the same way. On the MySRaspiGW boards, the nets between module U1's pin column and the 2×4 header P1 cross. Each gap between header pins holds exactly one track: 2.54 mm pitch minus a 1.727 mm pad leaves 0.813 mm, and a 0.254 mm track with 0.254 mm clearance on each side needs 0.762 mm. Routing the nets one at a time lets the first ones take the gaps the later ones need.
- **What the original designer did.** The board's own routing in PCBench escapes CE and MISO through vias, so the crossing nets move to the other layer. That is a layer assignment of crossing nets, exactly what simultaneous escape planning computes up front.
- **D3 plan step 3.8 (`_enclosure_repair` in the detailed router) is the after-the-fact version.** Its enclosure repair rips up and reroutes nets in a window. It fixed 0049 but costs minutes per board, so it is limited to boards with at most two open nets.
- **CopperProbe** (2026-10-21 routing handoff): the ADC data lines route alone, but lose the corridor south of the FX10 to other nets. The handoff names "an escape plan or corridor reservation for the bus at the FX10 south edge" as the next lever.

## State of the art

All results are as reported by the authors. Most use private industrial boards, so they are not directly comparable with each other.

| Problem | Best methods | Reported results | Fit for CopperScript |
|---|---|---|---|
| **Unordered escape**: every pin of an array to the boundary, any order | Max-flow on a pin-grid channel graph. Yan & Wong give the first model that handles 45° diagonal capacity correctly, and so the first optimal algorithm ([DAC 2009](https://doi.org/10.1145/1629911.1630001); [TCAD 2012](https://scholars.hkbu.edu.hk/en/publications/correctly-modeling-the-diagonal-capacity-in-escape-routing/)). Staggered arrays: [Ho et al.](https://ieeexplore.ieee.org/document/6105346/) | Optimal within the flow model; polynomial | **Core of E2.** Integer, exact, deterministic |
| **Layer minimisation**, multi-layer | SAT with max-flow theory: Bayless, Hoos, Hu ([ICCAD 2016](https://www.cs.ubc.ca/labs/isd/Projects/monosat/monosat_bga_iccad2016.pdf)). Three ILPs (bus direction, bus layer cubes, multilayer flow): **MORE-Router+** ([ISQED 2024](https://numbda.cs.tsinghua.edu.cn/papers/isqed24_2.pdf)) | Bayless: 22 commercial BGAs with 382–1,755 pins, never more layers than greedy (a TI TMS320C went from 5 to 3 layers). MORE-Router+: 9 cases with 222–1,602 nets and 3–12 layers, all in ≤266 s, where the previous multilayer ILP timed out at 3,600 s on 7 of 9 | Offline check or ordered buses only (E5). Too slow and solver-dependent for the default path |
| **Ordered escape**: a given order at the boundary | SAT (Luo & Wong 2008); min-cost multi-commodity flow ([Jiao & Dong, ASP-DAC 2016](https://ieeexplore.ieee.org/document/7428042)); multi-capacity MC-MCF (Gao 2023); LP relaxation plus heuristic path selection ([Chen et al., Micromachines 2025](https://pmc.ncbi.nlm.nih.gov/articles/PMC12734948)) | Chen 2025: about twice the problem scale and 17% less time than the previous multi-capacity method | E5, for buses and length-matched groups |
| **Simultaneous escape (SER)**: pins of two components escape so the orders at both ends agree, leaving the area between them crossing-free | Maximal planar subset per layer, exact and polynomial on one layer, plus a randomised scalable variant ([Ozdal & Wong, TCAD 2006](https://scholars.hkbu.edu.hk/en/publications/algorithms-for-simultaneous-escape-routing-and-layer-assignment-o/)). Optimal joint pin assignment and escape in polynomial time ([Kong, Yan, Wong, ASP-DAC 2010](https://scholars.hkbu.edu.hk/en/publications/optimal-simultaneous-pin-assignment-and-escape-routing-for-dense-/)). Boundary routing with dynamic net order and backtracking: **B-Escape** ([ISPD 2010](https://ispd.cc/ispd2026/slides/2010/2_05.pdf)). Negotiated congestion: NCER ([ISQED 2010](https://www.isqed.org/English/Archives/2010/Technical_Sessions/123.html)) | B-Escape solved 14/14 industrial cases against Allegro's 7/14, in 0.2–691 s. NCER solved 7/14, but different ones from Allegro (11/14 together). Kong: 80 buses and over 7,000 nets in under 5 minutes | **Core of E3.** The planar-subset layer assignment is what the MySRaspiGW header needs |
| **Complete escape-to-area flows** with variable rules, diff pairs and length | Simultaneous escape, then refinement, then gridless area routing ([Lin et al., DAC 2021](https://scholar.nycu.edu.tw/en/publications/a-complete-pcb-routing-methodology-with-concurrent-hierarchical-r/)). Pins projected to the boundary on a channel projection graph, matching-based hierarchical sequencing, then rip-up and length-aware detailed routing ([Chen et al., DAC 2023 / TCAD 2025](https://scholars.lib.ntu.edu.tw/handle/123456789/732753)) | Lin: 7/7 commercial boards that the commercial tool could not complete (0/7). Chen: 100% routability with no violations where Freerouting and Allegro "cannot complete escape routing". Abstracts only; no code or data | The architecture to aim for. Chen's projection to the boundary is how to handle non-grid packages (QFN, SOIC, headers) |
| **Learned fanout** | PPO with CNN and attention: FanoutNet ([AAAI 2023](https://ojs.aaai.org/index.php/AAAI/article/view/26030)) | 100% routability on industrial cases; 6.8% less wire length | Not adopted: training data and determinism |
| **Tools** | Freerouting reintroduced a `BatchFanout` pre-pass in v2.3 with multi-layer escalation and neck-down fallback ([releases](https://github.com/freerouting/freerouting/releases)) | n/a | Confirms the pre-pass pattern |

**Takeaways:**
1. Joint planning beats per-pin greedy everywhere it is measured: B-Escape against Allegro, Lin's 7/7 against 0/7, Chen against Freerouting and Allegro.
2. Agreement of order between the two ends, and assigning layers to crossing nets, is what decides completion between two parts. This is SER, not BGA fanout alone.
3. The exact core (max-flow, planar-subset dynamic programming) is polynomial and integer. Solvers are only needed for layer minimisation and ordered buses.
4. The literature is mostly about grid arrays. For general packages, Chen 2025 projects pins to the package boundary and plans on that projection. That matches CopperScript's existing `boundary_access` collar.

## What CopperScript has today

From a code survey of `main` (2026-10-21, after PR #18):

- **`fanout`** covers any dense SMD package, not only BGAs.
  - Each pin gets candidates in a cascade (interstitial vias, rays, two-leg, maze, surface).
  - Pins are reserved greedily, constrained pins first; `escape_assignment` then runs a local constraint solver (MRV with forward checking) on the exact conflict graph; then a DRC gate.
  - **There is no global objective, no flow and no channel model.**
- **`boundary_access`** has ports on a package's collar edges, with an edge and layer per port. This is the only per-pin record of escape direction.
- **`placement_escape`** has `EscapeSide`, `EscapeDemand` and `EscapeChannel`, a soft channel-capacity estimate, but it is used only by placement.
- **`package_patterns.circular_array`** detects only complete square-pitch circular arrays. `bga_fanout` places fixed quadrant dogbones with no search.
- **`critical_bundles`** orders diff pairs between the same two components physically (`_physical_order`). This is the closest existing idea to SER ordering, but only for critical pairs.
- **`layer_assignment`** relabels the layers of global runs after routing to reduce crossings, but never moves runs touching a pin access.
- **Global and detailed access are per pin** (`_pin_access_candidates`, `_access_candidates`). Net order is by pad count and span.
- **The unified router** ignores `fanout_accesses`. Pre-planned stubs reach it only as fixed copper (as the BGA dogbones do) or as reservation keepouts (`flow._plan_ordinary_escapes`).

**The gap:** nothing decides side, order and layer for all pins of a cluster together, or checks that the two ends of a set of nets agree.

## Design

`crates/copper-route/src/escape_plan.rs`, with options on `EscapePlanOptions`, off by default until a step shows no losses.

**Placement in the flow.** It runs after placement and before global routing. It produces an `EscapePlan`: for each planned pin, the escape side or exit port, the layer, the order index along the collar, an optional via site, and diagnostics. The diagnostics cover each channel's demand against its capacity, crossings that cannot be avoided, and pins the plan could not place.

**[AGENTS.md](../AGENTS.md) compliance.** It is a forward planning stage that informs routing. It is not a gate and not a recovery module; it never blocks routing.

**Model (E1):**
- **Clusters.** A cluster is the pads of one component whose neighbour spacing is under a threshold, generalising `circular_array` to:
  - grids (BGA, 2×N headers);
  - perimeter rows (QFN, QFP, SOIC);
  - irregular sets (projected to the collar, as in Chen 2025).
  A "cluster pair" is two clusters joined by at least k nets: module and header, MCU and connector.
- **Channel graph.**
  - Nodes are the gaps between neighbouring pins (rows, columns, diagonals), collar ports (from `boundary_access`) and candidate via sites (from `access_sites`).
  - Capacity per layer is ⌊(gap − s)/(w + s)⌋, using each net's own width and clearance (Chen's variable rules) and the neck-down widths from `breakout`.
  - Diagonals follow Yan & Wong's model.

**Solvers:**
- **E2, unordered escape:** integer min-cost max-flow per cluster across layers, with via costs. It is our own deterministic implementation: successive shortest paths with integer costs and sorted tie-breaks. Graphs are small (about 20 nodes for a 2×4 header, a few thousand for a 400-ball BGA). It maximises escaped pins, then minimises vias, then length.
- **E3, two-end ordering and layer assignment:**
  - The desired collar order of each cluster comes from the far end's position (the global guide direction or the target pad).
  - Each layer gets the largest non-crossing subset of nets (Ozdal & Wong). For two clusters this is a longest-increasing-subsequence problem; in general it is a dynamic program on the circle graph.
  - Remaining nets go to the next layer through a planned via, with the flow re-solved under that assignment.
- **E5, ordered buses:** multi-commodity flow for match groups. An optional exact solver may be used only offline or behind an extra, single-threaded with a fixed seed.

**Materialisation (E4).** The plan biases the routers; it does not replace their checks:
- **Global router:** planned side and layer as cost preferences on `PinAccess` candidates, not hard filters at first.
- **Legacy fanout:** plan-consistent candidates first. `EscapeConflicts` and the DRC gate stay.
- **Unified path:** planned escapes become reservation keepouts like `_plan_ordinary_escapes`. For BGAs, `bga_fanout` takes its via assignment from the plan.
- **Detailed router:** nets of a cluster pair are routed in plan order, outermost first (as `critical_bundles._physical_order` does), with the planned layer preferred.
- **Step 3.8:** stays as the last resort.

## Steps

| Step | Content | Target | Size |
|---|---|---|---|
| E0 | **Diagnostics and coverage.** Report each cluster's channel demand against capacity and its crossing count in route results and `copper issues`. Classify every remaining D3 failure and the CopperProbe open nets. Add the 10-board **D3-B** tier to the CI benchmark (Freerouting 0.78 there). | Every open net has a cause class; a D3-B baseline exists | S |
| E1 | **Cluster and channel model** (`escape_plan`), with no routing change. | Capacities match hand calculations, e.g. 1 track per MySRaspiGW header gap; Yan & Wong's diagonal counter-example handled | M |
| E2 | **Min-cost-flow escape for arrays**, feeding fanout candidate ranking and `bga_fanout` via choice. | Fewer fanout pending pads; CopperProbe FX10 opens; cm4 | M |
| E3 | **Two-end ordering and planar layer assignment** for cluster pairs. | D3-A 0048–0051; fewer 3.8 windows; time per board | M |
| E4 | **Router integration**: global access bias, detailed net order, unified reservations; then default on. | Benchmark ladder: asset-tracker, nrf52, full-vertical, cm4, led-ring, copper-probe | M |
| E5 | **Ordered and bus escape** for match groups, length-aware. | CopperProbe ADC bus (about 11 of 30 open nets) | L |
| E6 | **Placement feedback.** Channel overflow from the plan feeds `placement_escape` spacing. | Fewer placement repair trials | M |
| E7 | **Package via-site lattice, reserved first.** For every ball grid, exact-checked candidate via sites per connected ball (its four diagonals at the rule-derived offset); one site per ball chosen jointly, preferring the quadrant-to-corner pattern and keeping the outer band and the central cross free of signal vias; sites reserved for their ball before ordinary escapes, bypass reservation and critical routing. Supply and ground bypass paths use their ball's site. | FX10: no ball without a site (7 today); vias aligned with the kit pattern; FX10 fast case and CopperProbe | M |
| E8 | **Exact access near packages.** Router nodes at the package's exact via sites, land exits and channel centrelines, checked when built, instead of the bounded exact maze per trapped pin. | FX10 fast case with default options in minutes (the maze is about 85% of its time today); no exact-commit rejections at the FX10 | M–L |
| E9 | **Hard escape corridors.** A planned exit (surface track or via site and its first channel) is closed to other nets for the first negotiation rounds, then costly; a sealed planned net rips up its blockers, not itself. Replaces E4's soft bias for package exits. | No sealed planned exits (FX10 E1 ADC_OVR) | M |
| E10 | **Ring capacity and layer assignment.** Per layer, the capacity of each via-ring cut (gaps × tracks per gap minus blocked gaps) against the signal balls inside; balls assigned to layers by ring (outer two on the surface, then one ring per inner signal layer), checked by the E2 flow per layer with existing copper as removed capacity; overflow reported as a located issue. | Inner-layer share under the FX10 (half of F.Cu/B.Cu today); kit ring-to-layer map | M |
| E11 | **Bypass parts and supplies around the lattice.** Decoupling parts under an array only in via-free channels or on shared supply vias (at most two balls per via); supply tracks never cross a via-site column on a layer that uses it as an escape channel. | No cap pad on a via site; FX10 supply nets routed | M |
| E12 | **Fanout before critical routing.** Critical pairs at a package route through the reserved plan (paired boundary escape) instead of before it. | USB pair rules still met; FX10 blocked balls 0 with critical routes present | M |
| E13 | **Through-via channel capacity and a layer estimate, diagnostics only.** Per ball grid: tracks that pass between two neighbouring through vias on an inner layer, from the true keep-out (the larger of pad plus clearance and drill plus hole clearance), for a single track and for a coupled pair; rows that escape per layer by the vendor counting rule; signal layers needed against the layers the nets may use; reported in the route report and `copper issues`. The pair field plan's channel-fit test uses the same keep-out. | Capacities match hand calculations for 0.8 mm and 1.0 mm grids with 0.45/0.20 and 0.30/0.15 vias; no routing change except pairs the checker would reject | S |
| E14 | **One owner of a package's via sites and inner-layer escape.** The lattice plans every connected ball's site, supplies first, with pair sites and decoupler contacts taken from the same plan (replacing the separate choices of `bga_fanout`, the pair field plan and the plane and decoupler contacts). Buses are assigned to layers, then a flow per layer gives each ball a path to the field boundary with the fixed vias as removed capacity on every layer (E10 on inner layers). On by default once the ladder shows no losses. | `examples/fx10_bridge` completes; blocked balls 0 on the FX10 and on an eight-layer board with three ball grids; decoupling capacitors under an array connected | L |
| E15 | **Pairs as units of the plan.** A differential pair is one unit in the per-layer flow, in one of two patterns chosen by fit: coupled and necked through one channel (the edge ball's track may first run inward to meet its partner), or split across two neighbouring channels and re-paired outside the field. Completes E12. | CopperProbe routes its USB pairs without the hand-made macro; the AD9364 field matches the AD-FMCOMMS4-EBZ structure | M–L |
| E16 | **Two planned ends and exchangeable pins.** For a bus between two planned packages the exit order per layer agrees at both ends (E3 on inner layers). A part may declare groups of exchangeable pins (bank, pair type, clock-capable); the plan chooses among them and reports the choice. Fixed parts whose bus leaves by the far edge are reported. | Crossing pairs between two ball grids near zero on the planned layers; a reported pin table for the exchangeable end | L |
| E17 | **Generated package escape macros.** The planned escape of one ball grid (via sites, dogbones, the decoupling parts under it, inner-layer paths to the field boundary) is solved on its own from the package, the rules, the stackup and a boundary contract: per signal the side, layer and order at which it leaves (from E16 and a coarse placement), per supply ball the plane layer its via reaches. The result is frozen as a generated hard macro with ports at the boundary. It is cached by its inputs, so a move or a quarter turn of the part reuses it and a changed side plan or pin exchange rebuilds it; packages are solved in parallel; fine placement moves the part with its capacitors and copper as one rigid body; the routers connect ports. Order of work: coarse placement, side plan, macros, fine placement. Needs the pair plan and site claims passed as values instead of per-thread state. | Same copper as the in-line plan on the ladder's ball-grid boards; a second run with unchanged inputs builds no macro; wall time of the package stages against the counters of the run before | L |

E14 sub-steps, each measured on its own:

| Sub-step | Content | Target |
|---|---|---|
| E14a | **Located site diagnostics and a fast loop.** For every ball left without a site the lattice records, per candidate cell, why it was refused and by which object (a pad of which part, a via, a keep-out, the stub). `copper state escape FILE` prints the escape diagnostics and the lattice coverage of the board in any placement or routing checkpoint, without routing; the route report and `copper issues` carry the same. | Every unsited ball of the eight-layer board names its blocker; the command answers in seconds on a saved placement |
| E14b | **Sites before decoupling parts.** Decoupling parts on the opposite side under a ball grid take poses derived from the lattice: each pad on a site of its own net's supply ball (shared via) or clear of every site a ball needs. The lattice plans supplies first. | No ball loses its site to a decoupling pad; decoupling parts under an array connected  Done on `stackup-layer-count` (unmerged), see [escape planning](escape-planning.md#sites-before-decoupling-parts-e14b): the pass plans the lattice with the movable capacitors left out and ranks poses first by the needed sites they refuse (zero first, else fewest), with poses on the target grid's ball positions and cell centres added; the shared-via pose and supplies first are not done (a pad on its own net's via is refused by `can_via` unless a via-in-pad rule allows it). |
| E14c | **Pairs in the same assignment.** Coupled balls take their sites in the lattice's assignment (today they are skipped and planned apart); the pair plan reads its sites from it. | No `coupled launch qualification unsupported`; no site held twice  Done on `stackup-layer-count` (unmerged), see [escape planning](escape-planning.md#pairs-in-the-lattices-assignment-e14c): a pair is a unit of two neighbouring cells (split and re-pair; coupled on the surface only where both balls may stay there and the pair passes between two pads or both lie on the outer ring), assigned before the single balls by an exact search with a one-pair repair (a flow cannot express a unit of two cells; a pair is never left out to site more single balls), held in the plan without copper; with `--via-lattice` the pair plan takes those sites (no lane). The eight-layer board: no coupled ball pending (41 before), 25 pairs sited, 3 single balls fewer where capacitors already refuse cells, none fewer without them. Not done: the pairs-connected measure (no lattice in `replay-critical`) |
| E14d | **One fan-out.** `bga_fanout`, ordinary fan-out candidates and plane contacts take a ball's site from the lattice; the lattice is on by default. | Ladder without losses; blocked balls 0 on the FX10 and the eight-layer board  Code done on `stackup-layer-count` (unmerged), see [escape planning](escape-planning.md#one-fan-out-e14d): with `--via-lattice` the route tail puts the lattice's sites in use (`SiteClaims`); a sited ball launches to its site only (greedy fan-out, ordinary candidates, cross-layer decoupling, plane contact) and no other net's via or added track comes within clearance of a site still held (released once the critical stage has routed or given up its net). The default is **not** flipped and nothing is measured on boards: the route of the eight-layer board on its saved placement, `examples/fx10_bridge` and the ladder are owed (the ladder's fx10-bridge and copper-probe entries use the lattice, so they change with this step). The flip is `via_lattice` (and `array_flow`) in `EscapePlanOptions::default` (`escape_plan.rs`; `route-board` now reads its flag defaults from there) and `retain_escape_copper` in `UnifiedRouterOptions::default` (`unified_router/options.rs`). Not covered: the E14b placement pass proposes without the claims |
| E14e | **Inner-layer paths.** Buses assigned to layers, then a flow per layer from each site to the field boundary with every via as removed capacity (E10 on inner layers). | A located report of balls without a path; `examples/fx10_bridge` completes  Done with E15 as one step on `stackup-layer-count` (unmerged), see [escape planning](escape-planning.md#field-channels-e14e-e15) and the E15 row: every lattice-sited signal ball and pair gets a path to the field boundary or a located reason (`ESCAPE-PATH-BLOCKED`). Not done: buses are not assigned to layers as a whole (layer order and capacity decide); single balls get no copper. `examples/fx10_bridge` not run |

E13–E16 come from the [review of 2026-12-07](bga-escape-review.md): the
opt-in pieces above each choose via sites on their own and commit in turn, no
step models inner-layer channels between through vias, and a bus between two
ball grids is planned at neither end. E14 absorbs the open parts of E7, E10
and E11; E15 completes E12.

E7–E12 come from the FX10 comparison and the BGA research of 2026-10-22: the
Infineon KIT_FX10_FMC_001 layout reserves one dogbone via per connected ball
in a quadrant-to-corner lattice before anything else, keeps rings 0–1 and a
central cross via-free (bypass parts sit there) and escapes rings 0–1 on the
top layer, ring 3 on the first inner signal layer and rings 4–5 on the second.
Every vendor flow found fans out before general routing (Altium Situs, Siemens
Xpedition: power/ground first); PAO plans exact pin access points jointly
before routing. Escape-flow models (Yan & Wong) take existing copper only as
removed capacity, so the site choice of E7 comes first.

**Open BGA benchmark (2026-10-23).** ULX3S (caBGA-381, 0.8 mm, 4 layers), Antmicro sdi-mipi-bridge (0.65 and 1.0 mm grids) and lpddr4-testbed (0.8 x 0.65 mm), prepared from their official repositories with routing stripped; the originals are the reference layouts. Every reference reserves one dogbone per connected ball in the outer rings, escapes rings 0–1 on the top layer and puts decoupling parts on the bottom inside the array. ULX3S routes 122 of 287 nets with the unified router; its failures are board-wide (power nets that cannot reach their planes, no terminal access), not only the BGA. lpddr4 and sdi-mipi-bridge exceed 35 minutes. OrangeCrab does not import (thermal_bridge_angle 90 pads).

**FX10 fast case.** `route-board --unified-save-inputs STATE` (also saves the
ball-grid fanout, `STATE.bga.json`) on CopperProbe, then
`copper replay-unified STATE --component U_USB [--refanout] [--set ...]`
routes only the FX10's nets (53) against the saved board. With
`--set local_escape_radius_nm=0` it takes about 4 minutes (17 open nets,
the same count as with the exact maze, which takes 26 minutes); E8 makes
the default fast. One run is not a measurement: a 0.05 change of
`present_factor` or `history_increment` moves the open count between 12
and 20, so each variant runs five times (`present_factor` 0.55, 0.6,
0.65; `history_increment` 0.75, 0.85) and is compared by median and
spread, and nets that fail in every run are the structural targets.
Report per variant: open nets, balls without a site,
sealed planned exits, exact-commit rejections near the package, seconds.

**Verification for every step** (see "How to carry out a step" below):
- unit tests that fail with the change removed;
- the benchmark ladder, compared board by board against the baseline, with no complete board lost (the D3-A and D3-B PCBWorld tiers used for the earlier steps were removed with the Python implementation);
- the full-vertical result, with copper identical while the option is off and every change explained when it turns on;
- run time per board;
- docs in a new `docs/escape-planning.md` describing the implemented contract (this plan stays the plan).

## How to carry out a step

1. Branch from current `main` as `claude/plan-escape-<step>-<topic>`.
2. Read only what the step needs: this plan and the modules it names.
3. Add the option to `EscapePlanOptions` (off by default) and unit tests that
   fail with the change removed (mutation-check them).
4. Before spending CI time, route the target boards locally with
   `copper bench bench/ladder.json --out <dir> --only <board>` (or
   `copper route-board`) and compare opens, vias, length and seconds with
   `main`.
5. Run the full ladder (`copper bench bench/ladder.json --out <dir> --baseline
   bench/ladder-baseline.json`, or the `ladder` job in
   `.github/workflows/rust.yml`) and record it.
6. Open a PR with the numbers. After merge, refresh
   `bench/ladder-baseline.json` if the ladder changed, and this file's status
   table.

## Risks and open questions

- **Model against real geometry.** Rotated parts, octilinear routes and irregular pads may not match the channel graph. The plan is advisory, and every stub still passes `checked_access_path` and DRC. Unplannable pins fall back to today's per-pin path and are reported.
- **Over-constraining the routers.** Start with cost biases and measure before any hard reservation.
- **Defining cluster pairs.** Module plus header is clear; a pin cluster with nets spread to many parts is not. E0's classification decides the threshold.
- **Unified router per-land gap.** Closed on 2026-10-22: the unified router routes every separate land of a pad number, as the legacy router does. MySRaspiGW (D3-A 0049) is still open with the unified router: its header gaps fit one track only on the exact pad midline (±0.025 mm), which the 0.25 mm grid never reaches, so it needs E1's channel model.
- **Solver dependency.** E2 and E3 need none. E5 may want an exact solver; keep it optional and offline-checkable.
- **Expected gain is unmeasured** on CopperScript's own boards. E0 decides the order of E2 and E3: E3 first if two-end crossings dominate, as the D3 evidence suggests.

## Sources

- [Yan & Wong, "A correct network flow model for escape routing", DAC 2009](https://doi.org/10.1145/1629911.1630001)
- [Yan & Wong, "Correctly modeling the diagonal capacity in escape routing", IEEE TCAD 2012](https://scholars.hkbu.edu.hk/en/publications/correctly-modeling-the-diagonal-capacity-in-escape-routing/)
- [Ho et al., "Escape routing for staggered-pin-array PCBs", ICCAD 2011](https://ieeexplore.ieee.org/document/6105346/)
- [Bayless, Hoos, Hu, SAT-based multi-layer escape routing, ICCAD 2016](https://www.cs.ubc.ca/labs/isd/Projects/monosat/monosat_bga_iccad2016.pdf)
- [Gao, Dong, Cheng, Yu, "MORE-Router+", ISQED 2024](https://numbda.cs.tsinghua.edu.cn/papers/isqed24_2.pdf)
- [Jiao & Dong, ordered escape routing by min-cost multi-commodity flow, ASP-DAC 2016](https://ieeexplore.ieee.org/document/7428042)
- [Chen, Lin, Liu, Lin, "A High-Performance Ordered Routing Algorithm for Large-Scale WLCSP with Multi-Capacity", Micromachines 2025](https://pmc.ncbi.nlm.nih.gov/articles/PMC12734948)
- [Ozdal & Wong, "Algorithms for simultaneous escape routing and layer assignment of dense PCBs", IEEE TCAD 2006](https://scholars.hkbu.edu.hk/en/publications/algorithms-for-simultaneous-escape-routing-and-layer-assignment-o/)
- [Kong, Yan, Wong, "Optimal simultaneous pin assignment and escape routing for dense PCBs", ASP-DAC 2010](https://scholars.hkbu.edu.hk/en/publications/optimal-simultaneous-pin-assignment-and-escape-routing-for-dense-/)
- [Luo, Yan, Ma, Wong, Shibuya, "B-Escape", ISPD 2010](https://ispd.cc/ispd2026/slides/2010/2_05.pdf) ([abstract](https://scholars.hkbu.edu.hk/en/publications/b-escape-a-simultaneous-escape-routing-algorithm-based-on-boundar/))
- [Ma, Yan, Wong, "A Negotiated Congestion based Router for Simultaneous Escape Routing", ISQED 2010](https://www.isqed.org/English/Archives/2010/Technical_Sessions/123.html)
- [Lin, Wang, Kuo, Chen, Li, "A Complete PCB Routing Methodology with Concurrent Hierarchical Routing", DAC 2021](https://scholar.nycu.edu.tw/en/publications/a-complete-pcb-routing-methodology-with-concurrent-hierarchical-r/)
- [Chen et al., "A Matching-Based Escape Routing Algorithm With Variable Design Rules and Multiple Constraints", DAC 2023 / IEEE TCAD 2025](https://scholars.lib.ntu.edu.tw/handle/123456789/732753)
- [Li, Zhang, Xu, Liu, "FanoutNet", AAAI 2023](https://ojs.aaai.org/index.php/AAAI/article/view/26030)
- [Freerouting release notes (v2.3 BatchFanout)](https://github.com/freerouting/freerouting/releases)
- [Kahng, Wang, Xu, "The Tao of PAO: Anatomy of a Pin Access Oracle", DAC 2020](https://vlsicad.ucsd.edu/Publications/Conferences/377/c377.pdf)
- [Xu et al., "PARR: Pin-Access Planning and Regular Routing", TODAES 2016](https://www.cerc.utexas.edu/utda/publications/C178.pdf)
- [Yan, Wu, Ma, Wong, "On the escape routing of differential pairs", ICCAD 2010](https://scholars.hkbu.edu.hk/en/publications/on-the-escape-routing-of-differential-pairs/)
- [Ho, Shih, Chang, Cheng, "Layer minimization in escape routing for staggered-pin-array PCBs", ASP-DAC 2013](https://www.aspdac.com/aspdac2013/archive/program/2D_abst.html)
- [TI SPRABV2, "PCB design guidelines for BGA packages" (via sharing, decoupling under the array), 2019](https://ti.com/lit/pdf/SPRABV2)
- [AMD UG1099, BGA device design rules (layer count per ring)](https://docs.amd.com/r/en-US/ug1099-bga-device-design-rules/Layer-Count-Optimization)
- [Altium, fanout control (quadrant diagonals, away from centre)](https://www.altium.com/documentation/cstu/fanout-control?version=5)
- [Siemens, layout automation part 3 (fanout order)](https://blogs.sw.siemens.com/electronic-systems-design/2019/10/08/layout-automation-using-advanced-pcb-design-techniques-part-3/)
- Infineon KIT_FX10_FMC_001 PCB design data, measured in CopperProbeParts `evidence/fx10-kit-escape/`
