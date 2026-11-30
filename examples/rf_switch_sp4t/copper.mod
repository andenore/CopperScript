module github.com/andenore/CopperScript/examples/rf_switch_sp4t

require github.com/KiCad/kicad-footprints 7ebfa6b23cc292a56f751b7b5f4a0e12eeef69dd
// KiCad's 3D library, read per file: only the models the board uses are fetched and locked.
require github.com/KiCad/kicad-packages3D 10.0.8
replace github.com/KiCad/kicad-packages3D => gitlab.com/kicad/libraries/kicad-packages3D 10.0.8

footprint-library Button_Switch_SMD github.com/KiCad/kicad-footprints/Button_Switch_SMD.pretty
footprint-library Capacitor_SMD github.com/KiCad/kicad-footprints/Capacitor_SMD.pretty
footprint-library Connector_PinHeader_2.54mm github.com/KiCad/kicad-footprints/Connector_PinHeader_2.54mm.pretty
footprint-library Package_TO_SOT_SMD github.com/KiCad/kicad-footprints/Package_TO_SOT_SMD.pretty
footprint-library Resistor_SMD github.com/KiCad/kicad-footprints/Resistor_SMD.pretty
