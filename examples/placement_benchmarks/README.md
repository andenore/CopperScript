# Placement benchmark boards

Synthetic boards written for measuring the automatic placer's structure
features (channel replication, density spreading, row structure; see the
[placement structure plan](../../docs/placement-structure-plan.md)). Every part
that a feature acts on is movable. None of them is a qualified circuit: the
parts in `parts/` are generic pin contracts and the land patterns in
`footprints/` are synthetic, written for these boards, with no orderable
selection behind them.

They need no package cache: parts are imported from `./parts` and every
footprint is a local `.kicad_mod` file, so `copper check`, `plan-layout` and
`route-board` work with `--locked --offline`. With a release build each plans
in under 20 s and routes in under a minute with the bounded options of its
entry in [`bench/ladder.json`](../../bench/ladder.json) (tag `placement`).

| Source | Exercises | Parts (movable) | Nets | Channels |
| --- | --- | ---: | ---: | --- |
| `free_channels.copper` | repeated channels with no fixed member, hanging off a 20-pin driver and a shared output header | 38 (36) | 37 | 8 x 4 parts, free |
| `anchored_channels.copper` | repeated channels anchored by a fixed connector each on one board edge | 45 (36) | 37 | 8 x 5 parts, anchored |
| `mixed_constraints.copper` | anchored channels with an extra fixed member in two channels, a region-bound member, a keepout across the copies' space, a placement group with a row candidate | 35 (26) | 31 | 6 x 5 parts, anchored |
| `irregular_outline.copper` | a U-shaped outline with an internal cutout, connectors on four edges at 0, 90, 180 and 270 degrees, nets restricted to F.Cu | 45 (36) | 37 | 8 x 5 parts, anchored |
| `dense_cluster.copper` | local congestion: a 0.5 mm pitch QFN-32 with sixteen input RC filters and five decouplers next to open area | 43 (40) | 43 | 16 x 2 parts, free |
| `swapped_pads.copper` | free channels whose series resistor is wired end for end in three of eight channels | 29 (28) | 36 | 8 x 3 parts, free |

Channels are what the repeat inference finds (`structure.repeats` in the
`plan-layout` report); hubs (the drivers, the front end and the shared
headers) are not channel members.

Every board passes `copper check` without warnings. `irregular_outline.copper`
first restricted the control inputs to B.Cu; with SMD pads on F.Cu only, the
global router found those nets unreachable whatever the placement, so they are
F.Cu-only like the outputs.

Run the ablation table (each feature off singly and all three off, through
`plan-layout` and `route-board`) with
[`bench/placement_ablation.py`](../../bench/placement_ablation.py); the
measured results are in the placement structure plan,
[ablation on synthetic benchmark boards](../../docs/placement-structure-plan.md#ablation-on-synthetic-benchmark-boards).
