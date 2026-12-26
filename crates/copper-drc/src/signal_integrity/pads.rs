//! Pads on controlled-impedance nets: a land much wider than its line is a shunt capacitor to the plane under it.
//!
//! Each land is taken as a short microstrip as wide as the land's narrow side, over the nearest declared plane that
//! reaches under its centre (a zone outline not removed there by a copper keepout). Its capacitance beyond a line of
//! the target impedance reflects a part `w C Z0 / 2` of the wave; the frequency at which that is 10 % (20 dB return
//! loss) says whether the land matters to the signal it carries.

use std::f64::consts::PI;

use copper_pcb::transform::transformed_pad_position;
use copper_physical::board::BoardSide;
use copper_physical::footprint::PadKind;
use copper_physical::geometry::point_in_polygon;

use super::*;

pub(super) const SI_PAD_IMPEDANCE: &str = "SI-PAD-IMPEDANCE";

/// Lands usable to this frequency are left out of the report.
const REPORT_BELOW_HZ: f64 = 6e9;
/// Lands that reflect 10 % below this frequency are warnings.
const WARN_BELOW_HZ: f64 = 1e9;
const REFLECTION: f64 = 0.1;
const LIGHT_NM_PER_S: f64 = 299_792_458e9;

#[derive(Clone, Debug)]
pub struct PadDiscontinuity {
    pub net: String,
    pub pads: Vec<String>,
    pub layer: CopperLayer,
    pub width_nm: i64,
    pub length_nm: i64,
    pub reference: CopperLayer,
    pub height_nm: i64,
    pub target_ohms: f64,
    pub pad_ohms: f64,
    pub excess_farads: f64,
    /// Frequency at which the land alone reflects 10 % of the wave.
    pub limit_hz: f64,
}

/// The nearest plane under `at`, with the dielectric height to it and
/// the thickness-weighted permittivity of the layers between.
fn plane_below(board: &PhysicalBoard, layer: CopperLayer, at: Point, net: &str) -> Option<(CopperLayer, i64, f64)> {
    let layers = &board.stackup.physical_layers;
    let start = layers.iter().position(|item| item.copper_layer == Some(layer))?;
    let inward: Vec<&StackupLayer> = if board.stackup.copper_layers.first() == Some(&layer) {
        layers[start + 1..].iter().collect()
    } else {
        layers[..start].iter().rev().collect()
    };
    let (mut height, mut weighted) = (0_i64, 0.0);
    for item in inward {
        if let Some(copper) = item.copper_layer {
            let removed = board.copper_keepouts.iter().any(|keepout| {
                keepout.block_zones && keepout.layers.contains(&copper) && point_in_polygon(at, &keepout.vertices)
            });
            let covered = board.zones.iter().any(|zone| {
                zone.net != net
                    && zone.layers.contains(&copper)
                    && point_in_polygon(at, &zone.outer)
                    && !zone.holes.iter().any(|hole| point_in_polygon(at, hole))
            });
            if covered && !removed {
                return (height > 0).then(|| (copper, height, weighted / height as f64));
            }
            // Where the copper is absent, resin fills its thickness; the last permittivity stands for it.
            let er = if height > 0 { weighted / height as f64 } else { return None };
            height += item.thickness_nm;
            weighted += er * item.thickness_nm as f64;
        } else {
            let er = dielectric(item).map(to_float)?;
            height += item.thickness_nm;
            weighted += er * item.thickness_nm as f64;
        }
    }
    None
}

/// Surface lands of nets with an impedance target whose capacitance shows below 6 GHz, the worst first.
pub fn pad_discontinuities(board: &PhysicalBoard) -> Vec<PadDiscontinuity> {
    let mut found: Vec<PadDiscontinuity> = Vec::new();
    for rule in &board.net_routing_rules {
        let pair = differential(rule.kind);
        let single = rule.target_single_ended_ohms.filter(|t| *t > 0).map(|t| t as f64);
        let declared = rule.target_impedance_ohms.filter(|t| *t > 0).map(|t| t as f64);
        let Some(target) = single.or(declared.map(|t| if pair { t / 2.0 } else { t })) else { continue };
        let Some(net) = board.nets.iter().find(|net| net.name == rule.net) else { continue };
        for reference in &net.pads {
            let Some(placement) = board.placements.iter().find(|p| p.reference == reference.component) else {
                continue;
            };
            let footprint = &board.footprints[&placement.footprint];
            let Some(pad) = footprint.pads.iter().find(|p| p.number == reference.pad && p.kind == PadKind::Smd) else {
                continue;
            };
            let layer = if placement.side == BoardSide::Back { CopperLayer::Back } else { CopperLayer::Front };
            let Ok(at) = transformed_pad_position(board, placement, &pad.number) else { continue };
            let Some((plane, height_nm, er)) = plane_below(board, layer, at, &rule.net) else { continue };
            let (width_nm, length_nm) =
                (pad.size.width_nm.min(pad.size.height_nm), pad.size.width_nm.max(pad.size.height_nm));
            let thickness = board
                .stackup
                .physical_layers
                .iter()
                .find(|item| item.copper_layer == Some(layer))
                .map_or(35_000, |item| item.thickness_nm);
            let Ok(er) = Decimal::parse(&format!("{er:.6}")) else { continue };
            let Ok((ohms, effective)) = hammerstad_microstrip(width_nm, thickness, height_nm, &er) else { continue };
            let delay = length_nm as f64 * effective.sqrt() / LIGHT_NM_PER_S;
            let excess = delay / ohms - delay * ohms / (target * target);
            if excess <= 0.0 {
                continue;
            }
            let limit_hz = REFLECTION / (2.0 * PI * excess * target / 2.0);
            if limit_hz >= REPORT_BELOW_HZ {
                continue;
            }
            let name = format!("{}.{}", reference.component, reference.pad);
            let same = found.iter_mut().find(|item| {
                item.net == rule.net
                    && (item.layer, item.reference, item.width_nm, item.length_nm)
                        == (layer, plane, width_nm, length_nm)
            });
            if let Some(same) = same {
                if !same.pads.contains(&name) {
                    same.pads.push(name);
                }
                continue;
            }
            found.push(PadDiscontinuity {
                net: rule.net.clone(),
                pads: vec![name],
                layer,
                width_nm,
                length_nm,
                reference: plane,
                height_nm,
                target_ohms: target,
                pad_ohms: ohms,
                excess_farads: excess,
                limit_hz,
            });
        }
    }
    found.sort_by(|a, b| a.limit_hz.total_cmp(&b.limit_hz).then_with(|| a.net.cmp(&b.net)));
    found
}

impl PadDiscontinuity {
    pub fn warns(&self) -> bool {
        self.limit_hz < WARN_BELOW_HZ
    }

    pub fn line(&self) -> String {
        format!(
            "PAD {} {}: {} x {} mm land on {}, {} mm over {}: about {:.0} ohm on a {:.0} ohm line, {:.2} pF too much; \
             reflects 10 % at {:.2} GHz",
            self.net,
            self.pads.join(","),
            mm(self.width_nm),
            mm(self.length_nm),
            self.layer.value(),
            mm(self.height_nm),
            self.reference.value(),
            self.pad_ohms,
            self.target_ohms,
            self.excess_farads * 1e12,
            self.limit_hz / 1e9,
        )
    }

    pub(super) fn warning(&self) -> Warning {
        let message = format!(
            "{}; if the signal reaches that frequency, clear the planes under the land (copper_keepout with \
             block_zones) down to one that brings it near the target, and see the part's launch advice",
            self.line()
        );
        let layers = vec![self.layer.value().to_owned(), self.reference.value().to_owned()];
        Warning::new(SI_PAD_IMPEDANCE, message, std::slice::from_ref(&self.net), layers)
    }

    pub fn to_value(&self) -> Value {
        let round = |value: f64, digits: i32| (value * 10f64.powi(digits)).round() / 10f64.powi(digits);
        let mut item = Object::new();
        item.insert("net".into(), Value::from(self.net.as_str()));
        item.insert("pads".into(), strings(&self.pads));
        item.insert("layer".into(), Value::from(self.layer.value()));
        item.insert("width_nm".into(), Value::from(self.width_nm));
        item.insert("length_nm".into(), Value::from(self.length_nm));
        item.insert("reference_layer".into(), Value::from(self.reference.value()));
        item.insert("height_nm".into(), Value::from(self.height_nm));
        item.insert("target_ohms".into(), Value::from(round(self.target_ohms, 1)));
        item.insert("pad_ohms".into(), Value::from(round(self.pad_ohms, 1)));
        item.insert("excess_picofarads".into(), Value::from(round(self.excess_farads * 1e12, 3)));
        item.insert("ten_percent_reflection_ghz".into(), Value::from(round(self.limit_hz / 1e9, 3)));
        Value::Object(item)
    }
}
