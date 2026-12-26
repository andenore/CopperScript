# Checklist for a dense board

What to decide, and in which order, before and during routing of a board with ball grids, fast pairs, RF and
several supplies. The remarks in italics are experience from routing such boards with CopperScript. They concern
reaching a clean layout, not proven hardware.

`copper agent-guide` gives agents the same steps, with the criteria for each decision, in its topics `planning`,
`layout`, `diagnosis` and `release`. Commands are in [LLM workflow](llm-workflow.md) and
[CLI workflow](cli-workflow.md).

## The short version

1. Get reference layouts for every hard part **before** the floorplan.
2. Settle what is on the board, the layer count and the width of every controlled line **before** routing.
3. Write only limits that a chip, a standard or the maker needs, each with its source.
4. Copy the reference placement for RF, decoupling and regulators, and hold it.
5. Choose exchangeable pins from the escape plan, not from the schematic.
6. Draw the supply copper and count its vias before routing signals.
7. Read the escape plan of the saved placement (minutes) before each full route.
8. Change one thing per run, on a saved placement.

## What costs iterations

| Cause | Avoided by |
|---|---|
| Pins that make pairs cross or reverse | Gate 5 |
| Too few layers | Gate 2 |
| Supply copper that cuts off another supply, or a regulator away from its copper | Gate 6 |
| RF parts, capacitors and connectors placed without the reference | Gate 4 |
| Limits tighter than needed, or missing rules | Gate 3 |
| Track widths set before the impedance was checked | Gate 2 |
| Several changes in one run, or a new placement for each run | Gate 7 |
| Router faults | A small case that shows the fault, fixed in CopperScript |

## Gate 1: scope and references

- [ ] List every interface and ask whether this revision needs it. *An unused slot shapes the whole
      placement through its pairs, regulator and floor space until someone removes it.*
- [ ] Decide which connectors have a fixed position (enclosure) and which may move. *Connectors that may move can
      shorten the RF part.*
- [ ] For each ball grid, RF part, fast connector and regulator, collect the maker's reference design and at least
      one working open board with the same part. Ask the user early for files behind a login.
- [ ] Record what each reference does: layer count and roles, via size, track widths, distance between packages,
      layer per bus, capacitor positions, supply shapes, matching parts.
- [ ] Note where no reference exists. *For an exact pair of parts there is often none; use each
      part's own reference.*
- [ ] Check that parts can be bought and assembled before placing them.
- [ ] Run `copper query BOARD obligations` and settle every item: in the source, as an open point, or as not needed
      with the reason. Repeat after adding a part. *A connector's note asked for cleared ground under its land and
      for lands on the back; nobody read it until the board was routed.*

**Done when** each hard part has a reference, or a written note that there is none.

## Gate 2: board maker, layers and widths

- [ ] Choose the maker's actual stackup, by its name, with its via and mask limits.
- [ ] Estimate signal layers from the hardest ball grid ([channel arithmetic](bga-escape-review.md#channel-arithmetic-with-through-vias))
      and compare with the reference boards. *Going from 8 to 12 layers halved the vias of one
      wide bus, but did not by itself connect more pairs.*
- [ ] Give every layer a role: which are ground, which carry supplies, which carry which bus.
- [ ] Get the width for each impedance target from the maker's calculator, and set it before the first route.
      *Widths set by habit left most of the controlled length more than 10 % off target on one board.*
- [ ] Choose via sizes that fit the ball pitch.
- [ ] Read the `PAD` lines of `copper si-check`: wide lands of connectors, transformers and capacitors on controlled
      lines need cleared planes below them, which changes the layout. *A track at the right width can still end on a
      10 ohm land.*
- [ ] Decide how impedance is judged: before routing by the quick estimate, after routing on the final copper with
      solder mask. *For one 0.10 mm outer line these gave 58 and 51 ohm.*

**Decision for the owner:** layer count, against board cost.

## Gate 3: rules and limits

For every limit, fill in this table before routing:

| Net group | Limit | Value | Who needs it (data sheet, standard, maker) | Can the chip correct it? |
|---|---|---|---|---|

- [ ] Drop or widen any limit without a source. *Receivers with adjustable
      delay often allow far more between pairs than habit does.*
- [ ] Keep a limit that is cheap to meet and helps. *With the limit inside a pair at 2 mm instead of 0.5 mm,
      three pairs kept 1.9 to 2.0 mm of difference that had been tuned out before: the router stops at the limit.*
- [ ] Look for freedom the parts give: polarity correction (USB 3 receivers), pair swap (Ethernet), delay
      adjustment in the receiver, exchangeable balun sides.
- [ ] Give every fast pair a pair rule, also at its connector. *Without one its members are routed
      as separate tracks.*
- [ ] Declare RF and reference nets with more than two pads as `topology = "tree"`.
- [ ] Allow enough vias for a layer change at both ends, and extra where a connector doubles its pads.
- [ ] Use `pad_clearance` where a part's own pads are closer than the net's isolation distance, and confirm the
      gap with the maker.
- [ ] Set the routing order: the pairs with fewest ways out first.

**Decision for the owner:** each relaxed limit, polarity swap and pair swap.

## Gate 4: placement

- [ ] Place in signal order, with the fast chain straight and short. Put slow headers, LEDs and switches outside it.
- [ ] Turn each package so its bus faces the other end. Leave room between two ball grids. *References often leave
      5 to 16 mm. More room alone does not repair crossed pins.*
- [ ] Copy the RF placement from the reference, and keep it as close as the reference does.
- [ ] Put each capacitor beside the ball it serves. *Moving them there can also close open supply links.*
- [ ] Keep back-side parts off the via sites of the pairs.
- [ ] Reserve space in front of RF balls so no other net puts a via there.
- [ ] Place each regulator with its parts as one block, next to the copper it feeds.
- [ ] Once a group is good, give it fixed positions in the source. *When 74 capacitors under the two grids
      moved, the escape plan changed and one pair's route nearly doubled in length.*
- [ ] Check rotations of back-side parts in a view. *A wrong 180 degrees costs a whole run.*

**Decision for the owner:** connector moves, tight part spacing.

## Gate 5: pins and escape plan

- [ ] List the pins that may be exchanged and the rules they must keep (bank, pair type, clock-capable).
- [ ] Save a placement and read its plan, with the options the build will use:

```console
copper route-board BOARD --stop-after placement --checkpoint-dir CK -o RUN/board.kicad_pcb --report RUN/route-report.json
copper state escape CK/placement.state.json --array-flow
```

- [ ] Every pair has a path at both ends.
- [ ] No pairs cross on a layer, and no pair leaves with its members in opposite order at the two ends.
- [ ] No pair leaves by a side that faces away, or takes a long detour.
- [ ] If not, exchange pins or turn a package, and read the plan again. *A new choice of pins alone raised one bus
      from 10 to 13 of 16 pairs.*
- [ ] Update the firmware or gateware pin file in the same change.

A clean plan is needed but is no promise: some clean plans still lost pairs in routing.

**Decision for the owner:** every pin change.

## Gate 6: supplies and ground

- [ ] For each supply list its current, source, loads and the layer that carries it.
- [ ] Draw each area to cover its loads and reach its regulator, and look for one area cutting off another. *A core
      supply area drawn larger than its balls cut off its neighbour; shrinking it closed 20 open links.*
- [ ] Join regulator outputs to their supply layer with groups of vias.
- [ ] Give each fast layer a neighbouring ground layer.
- [ ] Set thermal gaps and spokes for the small pads.
- [ ] Define isolation areas (PoE, mains) and keep all layers out of them.

## Gate 7: routing

- [ ] Write the exact command, options and `copper` version into the project before the first run. *Options
      that live only in someone's shell history are lost.*
- [ ] Run `copper check` and `copper si-check`, then the escape plan, then the full route.
- [ ] Keep one line per run: what changed, pairs, missing links, violations, vias, length, time.
- [ ] Change one thing per run, on a saved placement. *Small changes with fresh placements gave
      13 to 15 of 16 pairs, more spread than the changes themselves explain.*
- [ ] Fix in this order: missing pairs, missing supply links, other missing links, violations, length matching,
      impedance. Match lengths after all routing.
- [ ] For a failure read `copper issues RUN --issue ID --json`, then repeat only that net with
      `copper replay-critical`. *Seconds instead of a full route.*
- [ ] Tell a search that ran out of budget from one that found no way: the first needs more states or a better
      search, the second a change to the board.
- [ ] Treat a first explanation as a guess until a test confirms it. *Plausible first explanations are often
      wrong.*
- [ ] After three runs without progress, stop and compare with the references again.

## Gate 8: before ordering

- [ ] No missing links and no violations, with every relaxation listed and accepted.
- [ ] Impedance on the final copper: `copper si-check BOARD --run CK --solder-mask 0.015,0.03,3.8` (use the
      maker's mask values).
- [ ] Return paths and switching loops: `copper emi-check`.
- [ ] RF matching and layout compared with the reference by a person.
- [ ] A second rule check in another tool, such as KiCad.
- [ ] Maker confirms stackup, widths and narrow mask strips; assembler confirms part spacing.
- [ ] README, pin file, tool version and build command match the routed board.

A clean rule check does not show that the board works electrically, at RF or thermally.

## Decisions to collect in one sitting

Ask the owner these together, before the floorplan:

1. Which interfaces does this revision need?
2. Which connector positions, board size and height are fixed?
3. Which maker and stackup, and how many layers may it cost?
4. Which pins, polarities and pairs may be exchanged, and who updates the firmware?
5. Which limits are hard, and which are only habits?
6. How closely should RF and power follow the reference design?
7. How tight may parts be placed, and who assembles them?
8. What must pass before ordering?
