# Four-way RF switch

One SMA jack on the left edge, switched to one of four SMA jacks on the right
edge by a pSemi PE42542 (SP4T, 9 kHz to 18 GHz). A rotary coded switch sets
the two control lines directly, so there is no firmware; a TPS7A2030 makes
3.0 V from the 3.3 V to 6 V on the header. The board is 50 x 54 mm on a
four-layer 1.6 mm stack-up.

![3D render](render-3d.png)

![Routed top layer](routed-top.png)

The example shows two routing properties on the five RF nets:

```copper
constraint routing(RF_1) {
    kind = rf_feed; width = 0.34mm; clearance = 0.2mm; allowed_layers = "F.Cu"; max_vias = 0;
    target_impedance_ohms = 50;
    breakout_length = 0.6mm; breakout_width = 0.3mm; breakout_clearance = 0.1mm;
    corner_style = "arc"; corner_radius = 10mm;
    via_fence_pitch = 1mm;
}
```

- `corner_style = "arc"` rounds every corner. The outer lines turn through one
  10 mm arc; the inner lines have 4.6 mm between the switch and their row, so
  their radius comes down to what fits.
- `via_fence_pitch = 1mm` puts a row of ground vias along both sides of each
  line, 0.25 mm from the track edge, following the arcs. Ground is poured on
  all four layers (`copper_zone(GND)`), which is what the fence vias join.
  `stitch_pitch = 2.5mm` on the zone adds the grid over the rest of the board.

## Build

From this directory:

```sh
copper build board.copper --locked
```

The run of 2026-11-30 routed all nets and passed the native fill and DRC
(0 violations, 0 unconnected). Its route report gives, per fenced net:

| Net | Line length | Fence vias added | Ground vias already on a side | Longest stretch of a side without a via |
|---|---|---|---|---|
| RF_COM | 7.4 mm | 8 | 2 | 1.42 mm |
| RF_1 | 36.8 mm | 64 | 1 | 1.17 mm |
| RF_2 | 36.8 mm | 63 | 2 | 1.67 mm |
| RF_3 | 49.1 mm | 89 | 1 | 1.03 mm |
| RF_4 | 49.1 mm | 90 | 0 | 1.03 mm |

A tenth of a wavelength at 10 GHz in this FR-4 is about 1.4 mm.

`copper view RUN --window 0,0,50,54 --layers F.Cu --filled -o top.svg` draws
the routed picture from a run directory, and
`kicad-cli pcb render --perspective --rotate "-40,0,-25" RUN/board.kicad_pcb`
the 3D one. The SMA jacks, the rotary switch, the regulator, the header and
the passives use models from KiCad's 3D library, locked per file in
`copper.lock`; the RF switch has a generated body.

## Around the switch

![Switch area](routed-switch.png)

The layout follows the manufacturer's evaluation board (data sheet Figure 19)
where the two-sided connector arrangement allows:

- each of the four centre ground lands carries a 2 x 2 array of filled and
  capped vias (`via_in_pad` with `rows` and `columns`), the switch's ground
  return to the planes. This is a paid option on JLCPCB's four-layer process;
- a second ground zone around the package stitches the pour at 0.9 mm, so the
  ground between neighbouring RF lines is tied down up to the package;
- ground vias the router placed beside the package count as part of the fences,
  which leaves no stretch longer than 1.7 mm without a via;
- supply and control leave on the side opposite RFC and stay inside the wedge
  between the two inner RF lines. The rotary switch's upper lands sit close
  to the RF2 fence on purpose: with that strip open the router may run RF2
  through the wedge instead of along its row.

The evaluation board runs its RF lines straight out of the package at an
angle on 32 mil Rogers 4360; here they leave square to the package and arc to
the right edge on FR-4.

## Circuit

SW1 is a Nidec Copal SH-7010 (10 positions, real code). Its common is on the
3.0 V rail and its 1 and 2 terminals drive V1 and V2, each with a 100 kohm
pull-down; the 4 and 8 terminals are not connected.

| Position | V1 | V2 | Common connects to |
|---|---|---|---|
| 0, 4, 8 | 0 | 0 | RF1 |
| 1, 5, 9 | 1 | 0 | RF2 |
| 2, 6 | 0 | 1 | RF3 |
| 3, 7 | 1 | 1 | RF4 |

The data sheet does not say whether the contacts short between positions, so
another port can be selected for a moment while the rotor turns. The header
carries VIN (pin 1) and GND (pin 2).

VSS_EXT is tied to ground, so the switch runs its internal negative-voltage
generator. The RF pins need no blocking capacitors while the connected
equipment holds them at 0 V DC; anything with a DC level on its port needs an
external block.

The parts are local to the example (`parts/`), each with its data-sheet
source. The PE42542 land pattern was drawn from Figure 22 of its data sheet.

## What is not established

This is routed geometry that passes ERC and DRC. It is not a qualified RF
design:

- The line impedance is screened as microstrip (50.5 ohm for 0.34 mm over
  0.21 mm of prepreg). The grounded-coplanar geometry with its 0.2 mm gaps is
  not modelled, so the requirement stays `blocked` in the report. The side
  grounds lower the impedance by a few ohms.
- The SMA centre lands are 1.5 mm wide over a ground plane 0.21 mm below:
  a low-impedance section about 5 mm long that will dominate the return loss
  towards 10 GHz. A real board needs the inner-layer ground opened under each
  land (the language has no copper keep-out for that yet) and a field solve of
  the launch.
- Standard FR-4 is lossy at 10 GHz (loss tangent assumed 0.02) and its
  permittivity varies; a low-loss laminate is the usual choice.
- Isolation between the lines and the effect of the fences were not simulated
  or measured. The switch alone gives 38 dB typical from 7.5 GHz to 10 GHz.
- The land patterns of the switch and the jack must be checked against the
  manufacturers' drawings before ordering.
