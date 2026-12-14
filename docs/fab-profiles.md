# Fabricator files

A fabricator file describes what one board manufacturer offers: its
processes (a layer count and the design rules that go with it) and its named
stack-ups. The compiler reads these files instead of holding the values in
code, so a new manufacturer or process is a data change.

A board still describes itself. Its `mechanical { stackup { ... } }` block is
the generic layer build-up and works without any fabricator, and its
`mechanical { rules { ... } }` block overrides any rule a process sets.

## Using one

```copper
build {
    fab_profile = "jlcpcb-eight-layer";
}

mechanical {
    stackup "jlcpcb/JLC08161H-2116";
}
```

- `fab_profile` is `generic` or `<fab>-<process>`. It selects the process's
  design rules and its layer count. `--fab-profile` on a command overrides it.
- `stackup "<fab>/<name>";` takes a fabricator's stack-up by name. It is
  the same as writing the layers out in a `stackup { ... }` block, and a board
  has one or the other. The stack-up's copper layer count must agree with the
  process, as for a written stack-up.
- Rules a process leaves out keep the generic defaults. The built-in JLCPCB
  processes do not set `default_via_size` or `default_via_drill`, so the
  default via stays 0.8 mm with a 0.4 mm drill until the board's `rules` block
  says otherwise. A board with fine-pitch BGAs should set both.
- A profile certifies nothing. It gives the rules the board is checked
  against; the fabricator's own review still decides.

## Built-in files

| File | Processes | Stack-ups |
| --- | --- | --- |
| [`jlcpcb.json`](../crates/copper-lang/assets/fabs/jlcpcb.json) | `four-layer`, `six-layer`, `eight-layer` | `JLC04161H-7628`, `JLC04161H-3313`, `JLC06161H-3313`, `JLC06161H-7628`, `JLC06161H-1080`, `JLC08161H-2116` |

The JLCPCB stack-ups were read from <https://jlcpcb.com/impedance> and
<https://jlcpcb.com/pcb-impedance-calculator> on 2026-12-04. Only stack-ups
whose every dielectric constant is on those pages are included. The rule
values are the ones the compiler's earlier hardcoded JLCPCB profiles used; all
three processes share them.

## Project files

`fabs/NAME.json` beside the board file adds the fabricator `NAME`, or replaces
the built-in one of that name. The file name and the `name` in the file must
agree. A file that cannot be used is reported as a warning and ignored, so a
profile it would have defined is then unknown.

```json
{
  "schema": "copperscript-fab/v1",
  "name": "acme",
  "title": "Acme Circuits",
  "sources": {
    "capabilities": { "url": "https://example.com/capabilities", "read": "2026-12-04" }
  },
  "processes": {
    "four-layer": {
      "layers": 4,
      "source": "capabilities",
      "rules": {
        "minimum_clearance": "0.1mm",
        "minimum_track_width": "0.1mm",
        "default_track_width": "0.2mm",
        "default_via_size": "0.5mm",
        "default_via_drill": "0.25mm",
        "minimum_via_size": "0.45mm",
        "minimum_via_drill": "0.2mm"
      },
      "filled_capped_vias": "option"
    }
  },
  "stackups": {
    "standard-1.6": {
      "source": "capabilities",
      "thickness": "1.6mm",
      "layers": [
        { "copper": "F.Cu", "thickness": "0.035mm" },
        { "dielectric": "PP1", "thickness": "0.2mm", "er": 4.4, "material": "7628", "type": "prepreg" },
        { "copper": "In1.Cu", "thickness": "0.0175mm" },
        { "dielectric": "CORE1", "thickness": "1.1mm", "er": 4.6, "type": "core" },
        { "copper": "In2.Cu", "thickness": "0.0175mm" },
        { "dielectric": "PP2", "thickness": "0.2mm", "er": 4.4, "material": "7628", "type": "prepreg" },
        { "copper": "B.Cu", "thickness": "0.035mm" }
      ]
    }
  }
}
```

| Key | Meaning |
| --- | --- |
| `schema` | Always `copperscript-fab/v1`. |
| `name` | Lowercase letters, digits and hyphens. The first part of every profile name. |
| `title` | The name used in messages. Defaults to `name`. |
| `sources` | Pages the values come from: `url`, and optionally the date `read` and a `note`. |
| `processes.NAME.layers` | Copper layer count, even, 2 to 32. The profile is `<fab>-NAME`. |
| `processes.NAME.rules` | Lengths with units. Keys are those of a board's `rules` block: `minimum_clearance`, `minimum_hole_clearance`, `minimum_track_width`, `default_track_width`, `default_via_size`, `default_via_drill`, `minimum_slot_width`, `minimum_via_size`, `minimum_via_drill`. |
| `processes.NAME.filled_capped_vias` | `included` or `option`. Via-in-pad permissions need one of them; `--ground-via-in-pad` and filled macro vias need `included`. |
| `stackups.NAME.layers` | Copper and dielectric rows from top to bottom, with the properties a `stackup` block takes. Checked the same way. |
| `stackups.NAME.thickness` | The nominal finished thickness the fabricator sells. Informative. |
| `source` | On a process or stack-up: a key of `sources`. |

An unknown key is an error, so a misspelt rule does not pass silently.

## Not covered

- Prices and extra-cost options, apart from filled and capped vias.
- Choosing a stack-up for a board. A profile does not apply a stack-up on its
  own: without a `stackup`, impedance checks still report missing evidence.
- Panel presets, which are separate (see [panelization](panelization.md)).
