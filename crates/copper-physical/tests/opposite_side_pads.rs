use copper_physical::kicad_mod::parse_kicad_mod;

fn import(layers: &str) -> Result<copper_physical::footprint::PhysicalFootprint, String> {
    let text = format!(
        "(footprint \"EDGE\" (version 20240108) (generator \"test\") (layer \"F.Cu\")\n\
         (pad \"1\" smd rect (at 0 0) (size 1 2) (layers \"F.Cu\" \"F.Paste\" \"F.Mask\"))\n\
         (pad \"2\" smd rect (at 2 0) (size 1 2) (layers {layers})))"
    );
    parse_kicad_mod(&text, "edge.kicad_mod", true).map(|r| r.footprint).map_err(|e| e.to_string())
}

#[test]
fn a_back_copper_pad_is_a_land_on_the_opposite_side() {
    let footprint = import(r#""B.Cu" "B.Mask""#).unwrap();
    let flags: Vec<_> =
        footprint.pads.iter().map(|p| (p.opposite_side, p.has_solder_mask, p.has_solder_paste)).collect();
    assert_eq!(flags, [(false, true, true), (true, true, false)]);
}

#[test]
fn a_surface_pad_with_layers_of_both_sides_is_rejected() {
    for layers in [r#""F.Cu" "B.Cu""#, r#""B.Cu" "F.Mask""#, r#""B.Mask""#] {
        assert!(import(layers).unwrap_err().contains("unsupported"), "{layers}");
    }
}
