# Escape planning

The implemented contract of `crates/copper-route/src/escape_plan.rs`. The steps, research and
open questions are in the [escape planning plan](escape-planning-plan.md);
this page describes only what exists.

Status: steps E0 (diagnostics), E1 (pad fields and channel model), E2
(ball-grid escape by min-cost flow), E3 (two-end ordering and layer
assignment) and E4 (the unified router and `route-board`). Diagnostics never change routing;
the E3 plan does only when `EscapePlanOptions(two_end_order=True)` is passed
(off by default).

## Escape diagnostics

`escape_diagnostics(board, EscapePlanOptions())` reads the placed board and
returns an `EscapeDiagnostics` with one `ClusterEscape` per component and one
`ClusterPairEscape` per cluster pair. It is deterministic, integer-based where
it measures copper, and never raises for a valid board.

### Clusters and channel load

A component's cluster is its copper pads (non-plated holes and apertures
excluded). A pin is **outer** when it lies on the convex hull of the pad
centres, otherwise **inner**. Only inner pins on signal nets (nets with at
least two pads that are not distribution-zone nets) create demand: their
tracks must pass between outer pins. A surface land at least as wide as the
board's default via (an exposed pad) is not demand: it leaves through a via
in its own land.

For each copper layer an inner pin reaches (its surface for SMD pads, every
layer for through-hole pads), the channel load compares:

- **demand**: inner signal pins on that layer;
- **capacity**: the sum over consecutive outer pins on that layer, in order
  around the cluster, of ⌊(gap − s)/(w + s)⌋, where gap is the copper edge
  distance between the two pads, w the widest track and s the largest
  clearance among the inner pins' escape rules (`channel_rules`, below).

`overflow` counts the inner pins the ring cannot pass: surface pins against
their own layer's capacity, through-hole pins against what is left on any
layer. Example: 2.54 mm header pitch with
1.7272 mm lands leaves 0.8128 mm gaps, which hold one 0.254 mm track at
0.254 mm clearance.

The channel load is a whole-ring estimate; the pad-field channel model below
holds the gap-by-gap geometry the escape solvers use.

### Cluster pairs and two-end crossings

A **bundle** is the signal nets whose pads all lie on the same two
components. Two components with at least `cluster_pair_minimum_nets` (2)
bundle nets form a cluster pair; nets that also reach a third part are trees
and are left out. Pairs with more than `maximum_pair_nets` (256) nets are
listed with `analysed: false`.

Each net is placed at its pin nearest the other component and ordered along
its component's boundary: by angle around the cluster's mean pin position,
starting from the direction away from the other component. The second
component is read in the opposite sense, so a bundle that does not cross has
the same order at both ends. A single row of pins has no inside and is seen
from 1 mm behind its centre, so the row reads as the face toward the other
part.

- `crossing_pairs`: net pairs whose orders disagree, so they cross between
  the two parts on one layer.
- `crossing_nets`: every net in such a pair.
- `layer_moves`: the nets outside one longest non-crossing subset (a longest
  non-decreasing subsequence, as in Ozdal & Wong). They need another layer
  or a detour around a part.

### Net causes

`EscapeDiagnostics.net_causes()` maps a net to `two_end_crossing` (it belongs
to a bundle with at least one crossing pair: whichever nets route first take
the gaps the others need) and `channel_overflow` (it has an inner pin of a
cluster that overflows).

## Pad fields and the channel model

`pad_fields(board, component)` splits a placed component's copper pads into
**pad fields**, the pads that escape together, largest first. Pads join a field
when their footprint-frame centres are within the larger of
`field_spacing_factor` (3) times the component's median nearest-neighbour
distance and `field_spacing_minimum_nm` (3 mm), so a module's opposite edges
are separate fields and a package's rows are one.

Each field has a kind and its gaps:

| Kind | Detected when | Gaps |
|---|---|---|
| `lattice` | Pad centres lie on uniform columns and rows (in the footprint frame, within 1 µm) filling at least half the positions: BGAs, 2×N headers, pin grids, with missing pins allowed | `row` and `column` gaps between orthogonal neighbours, `diagonal` gaps between diagonal neighbours |
| `row` | All centres on one line | `ring` gaps between neighbours along the line |
| `perimeter` | Every pad on the convex hull: QFN, QFP, SOIC | `ring` gaps between neighbours around the outline |
| `irregular` | Anything else | `ring` gaps around the outline |

A `Gap` holds the copper edge distance between its two lands and the layers
both occupy (a surface land is on its side's outer layer, a through-hole land
on every layer). `Gap.capacity(w, s)` is ⌊(gap − s)/(w + s)⌋. Example, a
2.54 mm header with 1.7272 mm square lands at 0.254 mm track and clearance:
orthogonal gaps of 0.8128 mm hold 1 track, and the corner-to-corner diagonal
gap of 1.1495 mm also holds 1; round lands leave a 1.8649 mm diagonal that
holds 3.

### Tiles

A lattice field has a `Tile` for every cell between four neighbouring
positions, in the footprint's own frame (x east, y south): its corner pins
(NW, NE, SE, SW; `None` where a pin is missing), its side gaps (W, N, E, S)
and its two diagonal gaps (NW–SE, NE–SW). A side or diagonal through a
missing pin is unbounded. `via_site` says whether the board's default via
fits at the tile centre with the board's minimum clearance to every corner
land.

`Tile.admits(flows, layer, w, s)` checks tracks through the tile on one
layer, given as counts per pair of terminals (sides and corner pins):

- each side gap bounds the tracks through it;
- each pin starts at most one track, a missing pin none;
- each diagonal gap bounds the tracks that join its two halves. The NW–SE
  diagonal separates {N, E, NE} from {W, S, SW}; the NE–SW diagonal separates
  {W, N, NW} from {E, S, SE}; a corner pin on a diagonal belongs to neither
  of its halves.

This is the diagonal-capacity condition of Yan & Wong. A model that ignores
diagonal gaps admits tracks that cannot pass: W→N and S→E both squeeze
between the NW and SE pins. A model that caps the whole tile at one
diagonal's capacity refuses tracks that can: W→N and W→S use different
diagonals.

### Escape rules

`channel_rules(board, net, rule)` is a net's track width and clearance
between a field's pins. A net with breakout properties (`breakout_length`)
uses its breakout width and breakout clearance there, as the routers do
inside its terminal regions; any other net uses its own width and clearance,
else the board defaults. Widths never fall below the board minimum unless a
breakout width says so; clearances never fall below the board minimum.

Cluster reports in `escape` carry a summary per field: kind, lattice size
and pitch, gap counts and the narrowest gap of each kind in tracks at the
cluster's widest escape rule, tiles and via sites.

## Array escape (E2)

`plan_array_escapes(board, options)` decides, for every surface-mount ball
grid (a `lattice` pad field on one surface layer), which signal balls escape
on that layer and which need a via. It solves an integer min-cost max-flow on
the field's channel graph:

- every signal ball is a source of one track; plane (zone) balls do not
  count, they take a via to their plane;
- an edge ball (on the lattice's outer columns or rows) leaves directly;
- an inner ball enters one of its four tiles; a track crosses from tile to
  tile through a side gap, at most the gap's capacity, and leaves the field
  through an outer side gap;
- a tile passes at most as many tracks as its narrower diagonal holds. That
  is exact for straight tracks and conservative for turning ones: Yan & Wong
  couple the two diagonals exactly, which a plain flow cannot;
- each tile step costs one, so the flow keeps the most balls on the surface
  and, among those, the shortest escapes.

The solver is successive shortest paths with potentials, deterministic
(edges in insertion order, ties to the lower node), with no solver
dependency. Example: an 8×8 grid at one track per gap has 28 outer gaps, so
28 of its 36 inner balls escape on the surface and exactly 8 need vias; the
ring rule below fans out 16.

`ArrayEscape` lists `surface` and `vias` balls and `tile_load`, the planned
surface tracks per tile. With `EscapePlanOptions(array_flow=True)`
(`route-board --array-flow`, `bench route --array-flow`):

- the unified path's BGA fanout (`plan_bga_fanouts(..., array_plans=...)`)
  fans out exactly the plan's `vias` balls (and plane balls) instead of every
  ball deeper than two rings, and puts each via preferably in a cell no
  planned surface track crosses;
- the ordinary path's fanout tries a checked surface escape first for the
  plan's `surface` balls (`FanoutOptions.surface_pads`).

## Two-end plan

`plan_two_end_escapes(board, options)` plans every cluster pair whose bundle
crosses (`crossing_pairs > 0`). It covers every signal net joining the two
parts, rails and other trees included: they cross the bundle too, and an
unplanned net routed last finds its lane taken.

- **Planar layer**: the surface of the part whose bundle pins are all
  surface lands (the end that needs a via to change layer), else the first
  layer all the nets may use. A bundle with surface pins on both outer
  layers, or with no common layer, is not planned.
- **Kept nets**: one largest non-crossing subset (the LIS of the boundary
  orders) stays on the planar layer.
- **Moved nets**: the rest move to the legal layer nearest the planar layer
  in the stackup; a net with no other legal layer is listed as `unmoved`.
- **Corridor**: the box of both parts' bundle pins, grown by
  `corridor_margin_nm` (1 mm).

An `EscapePlan` carries what the routers use:

| Field | Used by | Effect |
|---|---|---|
| `surface_pads` | Fanout (`FanoutOptions.surface_pads`), for the ordinary path and the unified router's escape reservations | A kept net's surface pin tries a checked surface escape before a dogbone via, so the bundle's channel is not walled by vias; a moved net keeps its dogbone, which is its layer change |
| `net_order` | Unified router (`UnifiedRouterOptions.escape_net_order`) | Planned nets route first in the unified router's negotiation order. Moved nets, then kept nets from the outside of the bundle in, then unmoved nets |
| `layer_biases` | Unified router (`UnifiedRouterOptions.escape_layer_biases`) | Inside the corridor a moved net pays `layer_bias_rate` per mm on any layer but its own: `rate/10` is added to those nodes' history while that net searches |

`layer_bias_rate` is 20 by default. A weaker bias leaves a moved net on the
planar layer, where it takes the gap a kept net needs: with rates 0, 5 and
10, D3 board 0049 loses 3 nets and led-ring 1 (rate 0), while at 20 both
route completely. The price is a via where a planar detour existed: on D3,
rate 20 added 33 vias to boards that were already clean (0035: 0 → 9,
0060: 0 → 6).

### Bus layers (E5)

With `EscapePlanOptions(bus_layers=True)` (`route-board --bus-layers`,
`bench route --bus-layers`; it implies the two-end plan) the nets outside the
planar subset are not all moved to one layer, where they may still cross each
other. Following Ozdal & Wong, each further layer takes a largest
non-crossing subset of the nets still left, nearest the planar layer first:

- a net joins a layer only if its rule allows the layer and its `max_vias`
  covers the layer changes at its surface lands (a through-hole land changes
  layer for free);
- nets that fit no layer stay `unmoved`;
- each layer's group routes together, outside-in, before the kept nets.

Every layer then carries a crossing-free part of the bundle. Example: a fully
reversed bundle of four on four layers keeps one net on F.Cu and puts one on
each of In1.Cu, In2.Cu and B.Cu; the single-layer move puts three crossing
nets on In1.Cu.

### Bus skew (E5, unified router)

A length-match group (a bus) routed by the unified router (`buses_first`,
on by default) negotiates among its own members first, so it keeps a shared corridor
instead of losing it piece by piece to other nets. On CopperProbe this
leaves 3 of 12 ADC nets open instead of 12. Its members then still differ in
length: routed alone on their shortest paths, the ADC members span 26.5 to
32.4 mm against a 5 mm `max_skew`, so no route order or detour control can
meet the limit; the short members must be lengthened.

With `bus_skew_tuning` (on by default; `route-board --unified-set
bus_skew_tuning=false` turns it off), once every member of a group has copper, each
member shorter than the longest minus `max_skew` is lengthened with checked
bumps or serpentines (`critical_tuning.UnitTuner`) against all other copper:
to the longest when that fits, else by the least that meets the limit,
never past its own `max_length`. As in the critical router, only a net that
declares `tuning_amplitude_limit` is tuned: the amplitude is a design
contract, not a router choice. Every member left over the limit is listed,
with its reason, in the routed board's `bus_skew` metadata; DRC reports the
skew itself.

CopperProbe's ADC rules declare no amplitude, so its bus stays 8.0 mm over
5 mm and `bus_skew` names each short member. With a hypothetical 1 mm
amplitude (an experiment, not a design fact), every short member was tuned
and the skew came to 5.0 mm (limit 5.0). A board without length-match
groups is unaffected by either option: D3 and the small ladder boards route
identical copper with both on.

Kept nets carry no layer bias: they start on the planar layer anyway, and at
a through-hole end every layer is theirs. Holding them to one layer there
squeezes the bundle through that layer's gaps. Biases are penalties, never
discounts, so the search heuristic stays admissible.

`run_routing_pipeline(..., escape_plan_options=...)` plans once on the
placed board before package access, then gives escape generation and the
ordinary or unified router the plan; detailed-feedback trials re-plan their
moved board. `copper route-board --escape-plan` turns it on and adds the plan
to the report as `escape_plan`. The global router does not read the plan:
global routing runs inside placement, before the placed board exists to plan
from. The PCBWorld benchmark runner that recorded the plan per board
(`escape_plan`, `moved_on_layer`) was removed with the Python implementation.

## Through-via estimate of a ball grid (E13)

`ViaEscape` in `escape_plan.rs` estimates, for a component's largest lattice of
surface balls with a signal ball that needs a via, whether its signal balls
can leave through vias on the layers their nets may use. Supply balls (zone
nets, power rules, decoupling and return nets) are not counted: their vias go
to a plane. It reads footprints, nets and rules only, so it holds
before placement. It is a diagnostic: nothing routes differently because of it.

- **Keep-out of a through via** for foreign copper on any layer it spans
  (`through_via_keepout_nm`): the larger of half the pad plus the clearance and
  half the drill plus `minimum_hole_clearance`. With a 0.30/0.15 mm via, a
  0.09 mm clearance and a 0.2 mm hole clearance the drill term is the larger
  (0.275 mm against 0.24 mm).
- **Channel between two vias** (`via_channel_nm`): the pitch minus twice the
  keep-out. `tracks_between_vias` is the tracks of the field's rule that fit
  in it side by side.
- **Rule.** Width and clearance are the most common escape rule
  (`channel_rules`) among the nets of the signal balls inside the outer ring,
  the wider on a tie. A few wide nets on the outer ring do not set the count.
- **Pairs.** `pair_copper_nm` is the copper width of the widest coupled pair
  inside the outer ring (two tracks and the gap, at the breakout width and gap
  where the rule declares a breakout length). `pair_between_vias` and
  `pair_between_pads` say whether it passes one channel as a pair at its own
  clearance.
- **Counting rule** (the vendor rule of thumb): the outer
  `tracks_between_pads + 1` rings leave on the mounting layer
  (`surface_rings`); every deeper signal ball takes a via (`via_balls`). The
  first ring of vias leaves on any other layer without passing between vias.
  The deeper balls (`channel_balls`) share the `channels` between neighbouring
  vias of that ring, `tracks_between_vias` each on every layer. So
  `via_layers_needed` is `ceil(channel_balls / (channels × tracks_between_vias))`,
  1 when there are no deeper balls, and null when there are and no track
  passes between two vias.
- **Layers.** `via_layers` are the layers the field's signal nets may use
  besides the mounting layer (dedicated plane layers excluded). `shortfall` is
  the layers missing. A null count is no shortfall: the deeper balls then need
  a gap in the via ring or a narrower breakout, and `si-check` says so.

The estimate assumes every via layer is free for this package and that balls
spread over all four sides. A bus that leaves by one side needs more than it
says. The pair field plan uses the same keep-out to decide whether a coupled
pair passes between two vias without a lane of its own, for the area it holds
around a planned via site, and for a lane against another pair's site; a ball
grid's cell centre is a via site only where the keep-out clears the balls.

## Located site diagnostics (E14a)

`plan_via_lattices` in `via_lattice.rs` records why each ball it leaves
without a site lost each of its candidate cells. The records are diagnostics:
the sites, stubs and vias the lattice chooses do not depend on them.

A ball that enters the candidate loop has up to four candidate cells. Each
refused cell gives a `CellRejection`: the cell, the site position, a reason
and the objects that refused it.

| Reason | Meaning | Blockers |
|---|---|---|
| `signal_outside_array` | A signal ball does not take a cell outside the array; it leaves on the surface | none |
| `via_present` | An existing via sits on the site | that via (`via NET`) |
| `outside_board` | The via does not fit inside the board | `board edge` |
| `via_blocked` | The exact via check (`can_via`) fails | pads (`REF.PAD` and net), vias and tracks (net and position), keep-outs and macro regions (id), the board edge |
| `stub_blocked` | The dogbone stub from the ball to the site fails | the same, plus zone routing reservations (id) and `minimum track width` |
| `return_via` | A required existing return via is missing | none |
| `site_taken` | The cell was a candidate; another ball holds it in the assignment | that ball (`REF.PAD`) |
| `no_partner_site` | A ball of a pair: the cell is legal, but no legal free cell of its partner lies beside it (E14c) | none |

The blockers come from `via_site_blockers` and `track_site_blockers` in
`routing_clearance.rs`. They repeat the checks of `can_via` and `can_track`
with the same clearances and change nothing those accept. Routing never calls
them.

Only balls that end without a site (`Pending`) keep records. A ball that had
candidates and lost them all in the assignment ("sites taken") also lists the
`site_taken` cells. A ball of a pair left without sites lists its refused
cells and each legal cell as `site_taken` or `no_partner_site` (E14c). A
ball held back before the candidate loop (an excluded layer, a pair whose
partner cannot take a via) has none.

Each coverage entry of the lattice report has `rejections`. Each package has
`site_blockers`: one row per blocking component, `keep-out ID`, `via NET`,
`balls of REF` (cells held by the package's own balls) and so on, with the
distinct candidate `cells` it refused and the unsited `balls` it touches,
sorted by cells (descending), then name.

`copper state escape FILE [--json] [--array-flow]` (with `--array-flow` for a build that has it: its surface balls get no via site, which can change the whole lane plan) decodes the board of any checkpoint that
holds one: a final-board state (`PhysicalBoard`), a placement checkpoint
(`placement.state.json`) or saved critical or unified inputs. It prints the
escape diagnostics and the lattice plan of that board without routing. The
lattice is planned as `route-board --via-lattice` plans it: hard macros
materialised on the frame, two surface rings, the default band rings, no
array-flow surface set. The text lists, per ball grid, the ball counts, the
pending reasons, the through-via estimate, the ten largest site blockers and
the first ten unsited balls with their cells, then the decoupling-capacitor
lines of E14b (below). `--json` prints the reports as one object with sorted
keys. Any other kind of state is a `STATE ERROR`.

`route-board --via-lattice` puts the same lattice report in the route report
under `via_lattice`. `copper issues` turns each package with located unsited
balls into an advisory `ESCAPE-SITE-BLOCKED` issue: count and objects are those
balls, the title names the largest site blockers with their cells.

## Sites before decoupling parts (E14b)

The decoupling-access placement pass (`improve_decoupling_placement` in
`decoupling.rs`) poses decoupling capacitors after the via sites the ball
grids need are known.

- **Needed sites.** Once per pass, the lattice is planned as `copper state
  escape` plans it (`plan_board_lattices_without`), with the pads of every
  movable decoupling capacitor left out of the obstacles: not fixed, not bound
  to a hard macro, SMD only. Its allocated sites, each via with its dogbone
  stub, are the needed sites (`NeededSites` in `via_lattice.rs`). A board
  without a ball grid has none, and the pass ranks as before.
- **Refusal.** A pose refuses a needed site where one of its pads would make
  `can_via` or `can_track` reject it: contact with the via (any net), the
  clearance to a via or stub of another net, the hole clearance to the drill,
  or a pad drill too close. `RoutingClearanceIndex::via_clears_pads` and
  `track_clears_pads` repeat those checks for pads that are not on the board;
  no rule is relaxed, and no via is placed in a pad unless a via-in-pad rule
  already allows it.
- **Ranking.** The count of needed sites a pose refuses leads the pose rank
  (zero first), ahead of same side, the outward half-cone and the feed
  distance. A current pose that refuses one is therefore not kept while a
  better-ranked pose has access; where no pose can clear (a pad wider than
  the space between sites), the pose refusing the fewest wins and
  `ESCAPE-SITE-BLOCKED` still names it. When the sides are interleaved for a
  capacitor without access, the interleaving stays within one refusal count.
- **Lattice-aligned candidates.** For a capacitor whose current pose refuses
  a needed site or has no access, poses with a pad (or the body origin) on a
  lattice point of the target ball's grid within three pitches are added, in
  every allowed orientation and side: ball positions (the points farthest
  from the cell centres; a 0402 land there clears all four at 1.0 mm pitch
  with 0.30/0.15 mm vias) and cell centres (clear where the plan leaves a cell
  free, as in its central cross). The trial budget, the legality checks, the
  witnesses and the rollback are unchanged.

Why the capacitor-free assignment is the criterion: the lattice's
assignment is a min-cost max-flow. A cell it did not use can become
unavailable without changing the optimum's size or cost, so a pose that
refuses none of the allocated sites leaves that whole assignment feasible
and optimal, and the plan with the capacitors sites as many balls as the plan
without them. The solver may still return another optimal assignment with
the same count and cost, so the identity of the sites (not their number) can
change; the sequential checks after the assignment (site conflicts, via and
length budgets) run on it unchanged.

`copper state escape` reports, per package, the sited balls without the
movable decoupling capacitors, and lists the capacitors whose pads refuse
needed sites (`decoupler_sites` in `--json`). On a placement the pass has
posed, a ball grid that sites fewer balls than that plan and a capacitor in
the list show where the pass could not clear.

The vias that `propose_crosslayer_decoupling` makes while the pass checks
access are its own choice: in four synthetic fields 2 of its 13 vias landed
on a site another ball needs, both in the two dense ones (see the plan's E14b
row). They are disposable
proposals (the pass outputs poses only); `route-board --via-lattice` plans
the lattice before bypasses route, so routed bypasses see its vias, and with
E14d a routed bypass takes the supply ball's lattice site (below). The pass
itself still proposes without the site claims; see the E14d section.

## Pairs in the lattice's assignment (E14c)

`plan_via_lattices` sites the two balls of a differential pair in the same
plan as every other ball of the package, and the pair plan takes those sites
from it. Before, coupled balls were left out of the lattice (`coupled launch
qualification unsupported`) and the pair plan chose its own sites, which the
lattice's vias could already hold.

- **Pairs.** Two balls of one grid whose nets name each other as
  `differential_partner` (with several balls on a net, the nearest one). A
  pair stays on the mounting layer, the reference pattern "coupled through one
  channel", only when both balls may (outside the two surface rings or in the
  array-flow surface set) and either both lie on the outer ring or the pair's
  copper passes between two pads at its own clearance (the E13 test,
  `pair_between_pads`, per pair). Otherwise both balls take a via: "split and
  re-pair". A ball whose partner cannot take a via is pending with the
  partner's reason (`coupled partner REF.PAD cannot take a via: ...`), a ball
  whose partner net has no ball in the grid is pending `coupled partner has no
  plannable ball in this grid`, and a differential net without a declared
  partner keeps `coupled launch qualification unsupported`.
- **Options.** Each ball's candidate cells are found and checked exactly as a
  single ball's. A pair option is a cell of each ball, distinct and
  neighbouring (side by side or diagonal), whose vias and stubs keep clear of
  each other by the checks of `can_via` and `can_track` (`members_clear`). Its
  cost is the two cells' costs as for single balls (outward diagonal, band),
  +1 for diagonal neighbours, +2 for one site behind the other along the
  pair's way out (unequal member lengths), +1 per single ball that can use a
  cell and +8 per single ball whose only candidate it is.
- **Assignment.** A pair needs two cells at once, which one unit of flow per
  ball cannot express, so pairs go first: an exact search over the package's
  pairs (most pairs given an option, then least total cost, no cell twice,
  at most 200 000 tried assignments). A repair follows: a pair that holds a
  cell an unsited single ball could use moves to another of its options when
  that sites more single balls (at most 256 flows per package). The pairs are
  then accepted in order with exact checks against the copper accepted so
  far (an option that fails gives way to the next on free cells), and the
  other balls share the remaining cells by the min-cost flow as before. What
  is lost against one joint optimum: a pair is never left out to site more
  single balls, and the repair moves one pair at a time.
- **No copper.** A pair site holds its cell, via and stub while the lattice
  plans (later sites are checked against them) but emits no copper: the pair
  router makes the pair's escape. Its coverage status is `pair_site` with
  `pair_partner`; each package lists `pair_sites` (`PairSite`, via and stub
  included).
- **The pair plan.** `route-board --via-lattice` puts the lattice's pair sites
  in use for the pipeline tail and each congestion trial (`use_lattice_pairs`
  in `pair_vias/field_plan.rs`). At every package the lattice planned, a
  pair's planned sites are the lattice's, with no lane and no search, and
  they bind the pair router (`FieldPairPlan::fixed`): off the surface the
  pair changes layer by per-ball dogbones to those two sites only, never by
  its matched-via patterns or another site pair, since every other cell of
  the grid is another ball's. A pair
  the lattice left pending has no plan; a pair it left on the surface keeps
  the pair plan's own search, limited to choices on no site the lattice holds
  and clear of the lattice's pair sites (so a pair plan clear of the lattice
  is unchanged). The pair halos (`pair_field_halos`), the holds while another
  pair is searched and the planned transitions therefore never cover a site
  the lattice gave another ball. Packages without a lattice, and runs without
  `--via-lattice`, plan pairs as before. `copper replay-critical` has no lattice: it replays without one.
- **Located reasons.** A pair left without sites gives each ball `no legal
  site` (its own cells refused), `coupled partner REF.PAD has no legal site`,
  `no legal pair of neighbouring sites`, `pair sites taken` (by other pairs)
  or `conflicts with another site`, with the cell records of E14a.
- **Decoupling.** `NeededSites` includes the pair sites, so the E14b pass
  keeps capacitors off them. The pass does not know the route options, so
  this holds with or without `--via-lattice` on a board with pairs inside a
  ball grid.
- **Retained escape copper.** The retention census counts a pair site as
  pending (`pair_site_held_for_pair_router`): nothing is retained for it.

`copper state escape` prints, per package, `pair sites N (M pairs)` beside
the sited balls, and the unsited pair balls with their cells.

## One fan-out (E14d)

With `--via-lattice`, a ball's via site inside a planned ball grid comes from
the lattice and from no other allocator. The route tail puts the lattice's
sites in use (`SiteClaims` and `use_site_claims` in `via_lattice.rs`): every
allocated site and every pair site, with its owner ball, net, via and stub,
from the lattice as planned (before the critical stage leaves out the
critical nets' dogbones). Without `--via-lattice` nothing is in use and every
allocator chooses as before; a board without a ball grid has no claims.

- **Two rules** (`SiteClaims::admits_via`, `admits_track`). A via launched
  from the land of a ball that has a site stands on that site and nowhere
  else (the lattice's via, or the same position within 1 µm). Any other via,
  and any track the allocators below add, keeps the clearance (and the hole
  clearance to the drill) from every site and stub held for another net. A
  same-net site is not refused: it is that net's via.
- **Holding.** A site holds against other nets until its net's router has
  finished: after the critical stage the sites of every net it routed or gave
  up are released (`SiteClaims::released`). A pair's sites therefore hold
  through ordinary escape planning, bypass planning and the critical stage;
  sites whose copper is on the board are refused by the board itself. In the
  direct pipeline (no critical stage) nothing is released.
- **`bga_fanout`** (`plan_bga_fanouts_with`). A ball the lattice sited and
  that has no copper yet gets the lattice's via and stub, checked again, or
  is reported blocked; a ball of a pair is the pair router's (`lattice_held`
  in the report). Any other ball tries its cells as before, but only cells
  `admits_via` accepts, with stubs `admits_track` accepts. A ball that finds
  none stays blocked; it is not given a cell another ball needs.
- **Ordinary fan-out candidates** (`fanout::legal_choices`, `maze_choices`).
  Every via endpoint, from the diagonal cells, rays, two-leg, refined,
  geometry and maze candidates, passes `admits_via` from the pad it serves,
  and every launch path `admits_track`. A sited ball's only via candidate is
  its site; its surface escapes are unchanged.
- **Cross-layer decoupling** (`propose_crosslayer_decoupling` through
  `connections`, `existing_launches`, `cell_maze_launches`). The same
  `legal_choices` and checks: a supply or return ball with a site launches to
  it (an existing via there is reused, no other same-net via is), and the
  capacitor's own vias keep off every site held for another net. Tails to the
  capacitor are not checked against the claims.
- **Plane contacts** (`plane::stitch_zone_pads`). A ball with a site of its
  own net gets that site as its contact (`lattice_contact`): the via already
  there and the surface path to it, or a new via there if it is legal; if
  neither, the ball is pending (no other cell is tried). Every other contact
  candidate (cell centres, frontiers, rings, the maze, a ground via in pad,
  an existing via's zone tail) passes the two rules. The contact-radius
  search adds surface tracks to same-net anchors and never a via; its paths
  pass `admits_track`. So `planes.contact_radius = 0` is no longer needed to
  keep vias out of a planned ball field; the default stays 5 mm.

Not covered: the decoupling-access placement pass (E14b) proposes without
the claims, because it runs on every board with a ball grid whether or not
the route uses the lattice; the unified router's own vias are not
allocators of ball sites and are not restricted; a final plane stitch the
`copper route-board` command runs after routing (outside the route tail) has
no claims; `copper replay-unified --refanout` fans out without a lattice.

## Field channels (E14e, E15)

`plan_field_channels` in `field_channels.rs` gives each ball the lattice
sited a way from its via to the edge of the ball field on an inner layer,
and each pair a planned path the pair router takes. It runs where a lattice
is planned (`route-board --via-lattice`, `copper state escape`); without one
nothing is planned and every router behaves as before.

- **Graph.** Per package and per layer a net may use (`routing_layers`, not
  the mounted side, within the via's span): a node at every ball position
  (on an inner layer nothing stands there), an edge between two orthogonally
  neighbouring positions across the gap between two cell centres, and a
  boundary gap beyond every outermost position, leading to the point one
  pitch beyond the outermost ball line. A grid whose ball lines are not on
  the board axes is not planned (`skipped`).
- **Capacity.** A gap's room is the pitch less the keep-outs of the vias
  standing on its two cell centres on that layer (lattice sites, pair sites,
  existing vias; the E13 keep-out with the field's largest clearance), plus
  one spacing; an empty centre gives its room back to half a spacing. A
  single track takes its breakout width plus the spacing, so a gap carries
  `room / (width + spacing)` single balls. Pair copper runs centred on the
  ball line, so for a pair the room is measured from the larger of the two
  keep-outs (`centred`). A ball position carries what the smaller of its two
  diagonals between corner vias allows. A via standing off the cell centres
  inside the field closes its ball position. A straight probe along each
  gap's ball line at the narrowest unit width (no net) is checked with
  `can_track`; a gap it fails is closed and names the blocker (back-side
  pads, keep-outs, existing tracks, planes).
- **Units.** Each pair site pair of the lattice (both members, first net
  first) and each allocated site of a signal ball; supply and plane nets are
  left out. A pair's layers are those both members may use.
- **Far end.** The centroid of the unit's nets' pads on other components;
  the package's four sides are ranked by how directly they face it.
- **Pairs first, outermost first** (ring, then pad). A pair beside the
  field's edge has few ways out and a deeper pair can bend around it, not the
  reverse; on the eight-layer board's CSP-BGA-144 deepest first gave 10 of 16
  pairs a path, outermost first 15 (`copper state escape`, saved placement). Per layer, the members'
  shortest distances to every boundary gap bound each pair of neighbouring
  boundary gaps on one side; in that order a two-unit min-cost flow (vertex-
  disjoint: every gap and ball position carries one member) to exactly those
  two gaps is run, at most 64 per pair and three without two disjoint paths
  per layer and side (after which that side of that layer is given up), until
  four choices are found that no further bound can beat. Where the pair's necked copper fits gaps centred
  on the ball line (the E13 pair copper), one coupled path from a ball
  position both vias are corners of, leaving it by a side that puts one via
  on each side of the pair, is a choice too (up to four). Cost, in order:
  the side's rank against the far end, the layer's place in the pair's
  layer list, then length, bends and the members' length difference.
- **Geometry and the exact check.** A member's copper is its via, the ball
  positions and the exit point, every right-angle corner cut at 45 degrees
  where the corner via's keep-out allows (else square), then the pair
  router's convergence beyond the field: a 45-degree turn onto the pair pitch
  and a 0.3 mm coupled tail. A coupled path offsets the members half the
  necked pitch either side of the ball line, each joined to its via by one
  octilinear corner. Both members are cut at breakout regions as the pair
  router cuts them and checked with `pair_search::illegal_reason` against
  the board, the pair sites' vias and the pairs accepted so far. The cheapest
  choice that passes is taken; a choice that fails is not used, and a pair
  whose choices all fail has no path (`exact check failed: ...`).
- **Sealing.** A choice that leaves pairs still to be planned, with a via
  beside the choice's ball positions, without the two disjoint ways they had
  (at most two flows per layer and side) is taken only when every choice that
  passes does, and then the one that seals the fewest.
- **Pair repair.** A pair left without a path whose closing gaps another pair
  holds gets one when that pair moves to another of its choices (copper
  checked again, the others' use respected) and both then have a path; at
  most 32 moves tried per package.
- **Exclusive pair copper.** Every gap and ball position a pair's path takes
  is closed to every other unit: all copper runs through the ball positions,
  so two paths in one position would touch.
- **Single balls** share what the pairs left in one min-cost max-flow over
  all layers (source, a node per ball, a via node per allowed layer costing
  the layer's place, the ball positions around the via, gaps, boundary gaps,
  sink). They are interchangeable for an escape: where two of their paths
  meet inside a ball position they can exchange tails without changing any
  load, so the reported per-ball paths are one decomposition of the flow.
  Their side against the far end is not part of the flow (one commodity
  cannot carry a per-ball preference). Each routed single's copper (same
  construction, its own width) is checked against the board and the pairs'
  copper, not against other single balls.
- **Single repair.** While single balls are left without a path, a pair holding a
  gap that closes one of them in moves to another of its choices (its
  copper checked again, the others' use respected) when that gives more
  single balls a path; at most eight single-ball flows per package.
- **Located reasons.** A unit without a path gets the region it reaches
  through open gaps on each of its layers and the gaps that close it: full
  ones with the units holding them, closed ones with why (`no room between
  REF.PAD and via NET`, a probe's blocker), at most eight per layer.
  `every way out is full or closed`, `ball positions on the way are full on
  LAYER`, `no disjoint ways to two neighbouring boundary gaps`, `exact check
  failed: REASON by BLOCKER`, `no routing layer besides the mounted side`.

What optimality is given up: pairs are planned one at a time (outermost
first), each the cheapest of its few choices, with no backtracking beyond
the sealing guard and the two repairs; pairs are planned without the single
balls, which only the repair weighs; the single balls' flow carries no side
preference; a ball position's capacity is the smaller diagonal for every
unit; a pair takes its gaps and positions whole even where a coarse pitch
would leave room for another track; a pair's two members must reach
neighbouring gaps of one side (no re-pairing inside the field).

**The pair router.** With `--via-lattice` the route tail hands the planned
paths to the pair plan (`LatticePairs::with_paths`, `FieldPairPlan::path`).
In the transition search a lattice-sited pair with a path offers, on the
path's layer, the path itself as the inner port (`field_path_planned`);
other layers offer nothing (`field_path_other_layer`). If the path's copper
is illegal on the board at that moment, the straight lanes of
`field_lane_ports` stand in (`field_path_illegal_REASON`,
`field_path_fallback_to_lanes`). While another pair is searched, a planned
path is held (`pair-field-path-N:NET` in `pair_field_halos` and
`pending_pair_holds`): on its layer closed to tracks and vias, on the other
layers to vias, half the pair's width plus the clearance either side of each
member. A pair without a path keeps the E14c behaviour.

**Single balls are not routed by the plan.** Their channels are part of the
assignment and the report, so pairs do not take the only way out of a deep
ball, but no copper is emitted and nothing is reserved. Handing them to the
ordinary router would need: per-ball routes in that router's access form
(`RoutingAccess` from the via along the planned polyline to the exit point),
one track per gap where a gap carries several (offsets across the gap, as a
coupled pair's members), a check of the single balls against each other,
and holds for the routes while the critical stage runs, released per net as
the site claims are.

`copper state escape` prints, per package, the units and pairs with a path
(coupled pairs, pairs the repair moved), per layer the units and pairs with
a path and per board side the tracks leaving against what the boundary gaps
carry, then the units without a path with their reasons and full or closed
channels. `--json` and the route report's `via_lattice` section carry
`channels`: per package `units`, `with_path`, `pairs`, `pairs_with_path`,
`coupled_pairs`, `repairs`, `layers` (with `exits`), `without_path` (with
`full_channels`) and `paths` (each unit's `path` or `pair_path`).
`copper issues` gives `ESCAPE-PATH-BLOCKED` per package with units without
a path: the balls, their nets and the units holding the channels that close
them in.

## Joint exits of two facing ball grids (E16, pairs)

A pair between two ball grids has a unit in two packages' plans. The
packages are planned in turn (finest pitch first), and a pair's two ends
agree on more than the layer and the lane order:

- **Ends.** Before any package is planned, every pair's ends are listed by
  the pair's first net: per package the middle of its two balls and the
  side facing its far end. Pairs with lattice sites and pairs that stay on
  the surface (the lattice's surface policy for both balls) are both listed.
  A surface pair has no via site and no unit; the package's plan carries it
  as `surface_pairs`, so its place along the boundary is known.
- **Facing.** A pair gets a target at a package when its other end is at
  another planned ball grid and the heading out of that end is opposite to
  the side that faces it here: the other end's planned exit once that
  package is planned (`planned exit`), else where the pair lies there
  (`surface pair`, `balls`). The target is the place along the boundary the
  two packages share: the board coordinate across the exit heading.
- **Position.** Leaving the facing side one pitch from the target costs
  three steps for a planned exit or a surface pair (more than the two
  members' steps to get there inside the field, so the pair bends in the
  field rather than between the packages) and less than one step for
  `balls` (the package planned first leaves beside its own balls and takes
  the far end's direction only between choices of equal length).
- **Order.** A choice is in order when its exit lies on the same side of
  every planned pair on its layer and side (with a target from the same
  package) as its target lies of theirs. The search goes on past the
  cheapest choices until it has some in order. Choices with the lane order
  the other end needs are tried first, because the pair router cannot join
  two ends of the same lane order; within those, choices in order. A pair
  with no legal choice in order takes any other, so the order never costs a
  pair its path, and it is reported (`in_order: false`). The two repairs
  move a targeted pair only to a choice in order.
- **Release and refusal.** A pair with no path under its target is planned
  again without it, as it is on its own. A package with targets is also
  planned on its own, against the board and the packages planned before it.
  While a unit with a path in the own plan has none in the joint plan, one
  more pair is released from its target and the package planned again: the
  lost pair itself, else a pair holding the channels that close the lost
  unit in, else the pair furthest from its target; after four such plans
  the own plan is used and the package reports `joint.refused` with the
  unit and its reason. Released pairs are listed (`joint.released`).
- **Other layers.** The package planned first also chooses each pair's layer,
  before anything is known of the other end. While the finished plan leaves
  faults between two packages, it is made again with one change at a time: a
  pair asked for the other lane order, a pair moved to another layer its rule
  allows, or that with a pair of that layer moved back in exchange. The faults
  are pairs without a path at an end or with ends of the same lane order
  (these count double), pairs whose packages face each other but which leave
  one of them by another side, two pairs that cross on their layer, and a path
  led round its field (which counts half). The search goes on from the best plan so far, and also
  from plans up to two crossings worse, because taking out one fault may first
  add another. The plan with the fewest faults wins, and every unit that had a
  path still has one; at most 1536 plans are tried. A plan without faults is
  left as it is.

The report gives per pair unit `joint` (`with`, `basis`, `target_nm`,
`offset_nm`, `in_order`), per package `joint` (`pairs`, `in_order`,
`released`, `refused`) and `surface_pairs` (`pads`, `nets`, `facing`, `at_nm`);
`copper state escape` prints a line per joint exit and surface pair.

Not done: a surface pair's own exit is not planned or checked (its place is
the middle of its balls); a pair that leaves the first package by another
side than the facing one gives the second no target; single-ended buses
between two grids are not ordered; exchangeable pins (the other half of
E16) are not started.

## Where diagnostics appear

| Consumer | What it shows |
|---|---|
| `copper si-check BOARD` | Before routing: a "Ball grid escape" line per ball grid with a ball that needs a via, and `ball_grid_escape` in `--json` |
| `copper route-board` report | `escape`: clusters with inner signal pins or a through-via estimate (`via_escape`), every cluster pair, `overflow_clusters`, total `crossing_pairs` |
| `copper route-board --via-lattice` report | `via_lattice`: per package the sites, coverage with each unsited ball's `rejections`, and `site_blockers`; `channels`: the field channel assignment (E15) |
| `copper issues RUN` | Advisory `X` ids: `ESCAPE-CROSSING` per crossing pair (names the nets to move and the unrouted ones among them), `ESCAPE-CHANNEL-OVERFLOW` per overflowing cluster, `ESCAPE-LAYER-ESTIMATE` per ball grid whose estimate is short, `ESCAPE-SITE-BLOCKED` per ball grid whose lattice left balls without a site (names the objects that took the sites), `ESCAPE-PATH-BLOCKED` per ball grid whose channel assignment left balls or pairs without a path (names the units holding the channels) |
| `copper state escape FILE` | Without routing, from any checkpoint that holds a board: the escape diagnostics, the lattice plan with its rejections and site blockers, the field channel assignment, and per package the sites without the movable decoupling capacitors with the capacitors that refuse them (`--json`: `escape`, `via_lattice` with `channels`, `decoupler_sites`) |

## Cause classes of unrouted nets

The removed PCBWorld benchmark runner gave each unrouted net its classes,
primary first, with escape classes first (a failed search is usually their
symptom). The Rust binary keeps the two escape classes:
`EscapeDiagnostics::net_causes` in `escape_plan.rs` tags each net of a
crossing bundle `two_end_crossing` and each net of an overflowing cluster
`channel_overflow`. The full classifier, listed below as history, was removed
with the Python implementation.

| Class | Source |
|---|---|
| `two_end_crossing` | Escape diagnostics: the net is in a bundle whose two ends' orders disagree |
| `channel_overflow` | Escape diagnostics: the net's inner pin is in an overflowing pad field |
| `search_budget` | The detailed search ran out of budget |
| `no_path` | The detailed search found no path |
| `other` | A router diagnostic that fits none of the above |
| `unlocated` | No router diagnostic |
