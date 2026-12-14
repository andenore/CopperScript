//! Escape planning (`pcbir.escape_plan`): which side, layer and order package
//! pins leave by.
//!
//! Diagnostics (E0: channel load and two-end crossings), the channel model of
//! pad fields, gaps and tiles (E1), array escapes by min-cost max-flow (E2)
//! and the two-end plan of crossing bundles (E3, E5). Diagnostics never
//! change routing; every number is computed from integer pad geometry with
//! deterministic tie-breaks.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use indexmap::{IndexMap, IndexSet};
use num_bigint::BigInt;
use num_integer::{Integer, Roots};
use num_traits::{Signed, ToPrimitive};

use copper_json::Value;
use copper_pcb::board::{NetRoutingRule, PadReference, PhysicalBoard, Placement, RouteKind};
use copper_pcb::transform::{placed_pad_shape, transformed_local_point};
use copper_pcb::zones::{distribution_zone_nets, routing_layers};
use copper_pcb::{Error, Result};
use copper_physical::footprint::{FootprintPad, PadKind};
use copper_physical::geometry::{
    Bounds, RoundedConvexShape, bounds, orientation, point_on_segment, shape_distance_squared,
};
use copper_physical::pyfloat::float_mod;
use copper_physical::{BoardSide, CopperLayer, Point};

use crate::routing_costs::LayerBias;
use crate::routing_lattice::true_div;

fn fail<T>(message: &str) -> Result<T> {
    Err(Error::Value(message.to_owned()))
}

fn int(value: i64) -> Value {
    Value::Int(value.into())
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
}

fn strings<'s>(values: impl IntoIterator<Item = &'s str>) -> Value {
    Value::Array(values.into_iter().map(text).collect())
}

/// `_pad_text`.
fn pad_text(pad: &PadReference) -> String {
    format!("{}.{}", pad.component, pad.pad)
}

/// Total order on floats that never meet NaN (Python compares them plainly).
fn float_cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).expect("finite escape geometry")
}

/// `EscapePlanOptions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EscapePlanOptions {
    pub cluster_pair_minimum_nets: i64,
    pub maximum_pair_nets: i64,
    pub field_spacing_factor: i64,
    pub field_spacing_minimum_nm: i64,
    pub two_end_order: bool,
    pub corridor_margin_nm: i64,
    pub layer_bias_rate: i64,
    pub array_flow: bool,
    pub bus_layers: bool,
    pub via_lattice: bool,
    pub lattice_band_rings: i64,
}

impl Default for EscapePlanOptions {
    fn default() -> Self {
        EscapePlanOptions {
            cluster_pair_minimum_nets: 2,
            maximum_pair_nets: 256,
            field_spacing_factor: 3,
            field_spacing_minimum_nm: 3_000_000,
            two_end_order: false,
            corridor_margin_nm: 1_000_000,
            layer_bias_rate: 20,
            array_flow: false,
            bus_layers: false,
            via_lattice: false,
            lattice_band_rings: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterPin {
    pub pad: PadReference,
    pub net: Option<String>,
    pub position: Point,
    pub layers: Vec<CopperLayer>,
    pub outer: bool,
}

/// Signal pins inside a pad field's outer ring against the tracks its gaps hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelLoad {
    pub layer: CopperLayer,
    pub demand: i64,
    pub capacity: i64,
    pub gaps: i64,
}

impl ChannelLoad {
    pub fn overflow(&self) -> i64 {
        0.max(self.demand - self.capacity)
    }
}

/// Through-via escape capacity of a ball grid by the vendor counting rules
/// (E13). An estimate for diagnostics: it never gates routing.
///
/// Balls in the outer `surface_rings` leave on the mounting layer. Every
/// deeper signal ball takes a through via. The first ring of vias leaves on
/// any other layer without passing between vias; each deeper ball needs a
/// channel between two vias of that ring, which holds `tracks_between_vias`
/// tracks on each layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViaEscape {
    /// The smaller lattice pitch.
    pub pitch_nm: i64,
    /// Keep-out radius of a default through via for foreign copper ([`through_via_keepout_nm`]).
    pub via_keepout_nm: i64,
    /// Free copper width between two neighbouring vias ([`via_channel_nm`]).
    pub via_channel_nm: i64,
    pub tracks_between_vias: i64,
    /// Tracks the narrowest row or column gap between two balls holds.
    pub tracks_between_pads: i64,
    /// Copper width of the field's widest coupled pair at its breakout rules.
    pub pair_copper_nm: Option<i64>,
    pub pair_between_vias: Option<bool>,
    pub pair_between_pads: Option<bool>,
    /// Signal balls per ring, outermost first.
    pub signal_rings: Vec<i64>,
    pub surface_rings: i64,
    /// Signal balls deeper than the surface rings: one through via each.
    pub via_balls: i64,
    /// Of those, the balls deeper than the first ring of vias.
    pub channel_balls: i64,
    /// Channels between neighbouring vias around the first ring of vias.
    pub channels: i64,
    /// Layers the field's signal nets may use besides the mounting layer.
    pub via_layers: Vec<CopperLayer>,
    /// Layers the via balls need; `None` when balls deeper than the first ring
    /// of vias exist and no track passes between two vias.
    pub via_layers_needed: Option<i64>,
}

impl ViaEscape {
    /// Layers missing by the estimate. Zero when no track passes between two
    /// vias: the deeper balls then need a gap in the via ring or a narrower
    /// breakout, which a layer count does not express.
    pub fn shortfall(&self) -> i64 {
        self.via_layers_needed.map_or(0, |needed| 0.max(needed - self.via_layers.len() as i64))
    }

    pub fn report(&self) -> Value {
        let flag = |value: Option<bool>| value.map_or(Value::Null, Value::Bool);
        object(vec![
            ("pitch_nm", int(self.pitch_nm)),
            ("via_keepout_nm", int(self.via_keepout_nm)),
            ("via_channel_nm", int(self.via_channel_nm)),
            ("tracks_between_vias", int(self.tracks_between_vias)),
            ("tracks_between_pads", int(self.tracks_between_pads)),
            ("pair_copper_nm", self.pair_copper_nm.map_or(Value::Null, int)),
            ("pair_between_vias", flag(self.pair_between_vias)),
            ("pair_between_pads", flag(self.pair_between_pads)),
            ("signal_rings", Value::Array(self.signal_rings.iter().map(|count| int(*count)).collect())),
            ("surface_rings", int(self.surface_rings)),
            ("via_balls", int(self.via_balls)),
            ("channel_balls", int(self.channel_balls)),
            ("channels", int(self.channels)),
            ("via_layers", strings(self.via_layers.iter().map(|layer| layer.value()))),
            ("via_layers_needed", self.via_layers_needed.map_or(Value::Null, int)),
            ("shortfall", int(self.shortfall())),
        ])
    }
}

/// Keep-out radius of a default through via for foreign copper on a layer it
/// spans: the pad with the copper clearance or the drill with the hole
/// clearance, whichever reaches further.
pub fn through_via_keepout_nm(board: &PhysicalBoard, clearance_nm: i64) -> i64 {
    let rules = &board.rules;
    ((rules.default_via_size_nm + 1).div_euclid(2) + clearance_nm.max(rules.minimum_clearance_nm))
        .max((rules.default_via_drill_nm + 1).div_euclid(2) + rules.minimum_hole_clearance_nm)
}

/// The copper width of a coupled pair (two tracks and the gap, at the
/// breakout width and gap where the rule declares a breakout length) and the
/// clearance it keeps.
pub(crate) fn pair_copper(board: &PhysicalBoard, rule: &NetRoutingRule) -> (i64, i64) {
    let (track, spacing) = channel_rules(board, &rule.net, Some(rule));
    let gap = rule.breakout_gap_nm.filter(|_| rule.breakout_length_nm.is_some()).or(rule.pair_gap_nm);
    (2 * track + gap.unwrap_or(spacing), spacing)
}

/// Whether the coupled pair of `rule` passes as a pair through a gap of
/// `pad_gap_nm` between two pads, at its own clearance (E13).
pub(crate) fn pair_between_pads(board: &PhysicalBoard, rule: &NetRoutingRule, pad_gap_nm: i64) -> bool {
    let (copper, spacing) = pair_copper(board, rule);
    copper <= pad_gap_nm - 2 * spacing
}

/// Free copper width between two default through vias `pitch_nm` apart.
pub fn via_channel_nm(board: &PhysicalBoard, pitch_nm: i64, clearance_nm: i64) -> i64 {
    0.max(pitch_nm - 2 * through_via_keepout_nm(board, clearance_nm))
}

/// Tracks of `width_nm` side by side at `clearance_nm` in `free_nm` of copper width.
fn tracks_in(free_nm: i64, width_nm: i64, clearance_nm: i64) -> i64 {
    if width_nm + clearance_nm <= 0 {
        return 0;
    }
    0.max((free_nm + clearance_nm).div_euclid(width_nm + clearance_nm))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterEscape {
    pub component: String,
    pub pins: Vec<ClusterPin>,
    pub bounds: Bounds,
    pub inner_signal_pins: Vec<PadReference>,
    pub channels: Vec<ChannelLoad>,
    pub fields: Vec<PadField>,
    /// Escape track width and clearance of the component's signal nets (the widest).
    pub rules: (i64, i64),
    /// The through-via estimate of the component's largest ball grid with a signal ball.
    pub via_escape: Option<ViaEscape>,
}

impl ClusterEscape {
    /// Inner signal pins the ring gaps cannot pass: surface pins on their
    /// layer, through-hole pins on any.
    pub fn overflow(&self) -> i64 {
        let mut spare: IndexMap<CopperLayer, i64> = self.channels.iter().map(|c| (c.layer, c.capacity)).collect();
        let layers: IndexMap<&PadReference, &Vec<CopperLayer>> =
            self.pins.iter().map(|pin| (&pin.pad, &pin.layers)).collect();
        let mut short = 0;
        for (layer, capacity) in spare.iter_mut() {
            let surface = self.inner_signal_pins.iter().filter(|pad| layers[pad].as_slice() == [*layer]).count() as i64;
            short += 0.max(surface - *capacity);
            *capacity = 0.max(*capacity - surface);
        }
        let through = self.inner_signal_pins.iter().filter(|pad| layers[pad].len() > 1).count() as i64;
        short + 0.max(through - spare.values().sum::<i64>())
    }

    pub fn report(&self) -> Value {
        let mut entries = vec![
            ("component", text(&self.component)),
            ("pins", int(self.pins.len() as i64)),
            ("inner_signal_pins", Value::Array(self.inner_signal_pins.iter().map(|p| text(&pad_text(p))).collect())),
            (
                "channels",
                Value::Array(
                    self.channels
                        .iter()
                        .map(|item| {
                            object(vec![
                                ("layer", text(item.layer.value())),
                                ("demand", int(item.demand)),
                                ("capacity", int(item.capacity)),
                                ("gaps", int(item.gaps)),
                                ("overflow", int(item.overflow())),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("overflow", int(self.overflow())),
            ("fields", Value::Array(self.fields.iter().map(|f| f.report(self.rules.0, self.rules.1)).collect())),
        ];
        if let Some(via_escape) = &self.via_escape {
            entries.push(("via_escape", via_escape.report()));
        }
        object(entries)
    }
}

/// A place along a cluster boundary: (angle, squared reach, pad).
pub type BoundaryPlace = (f64, f64, PadReference);

fn place_cmp(a: &BoundaryPlace, b: &BoundaryPlace) -> Ordering {
    float_cmp(a.0, b.0).then(float_cmp(a.1, b.1)).then_with(|| a.2.cmp(&b.2))
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClusterPairEscape {
    pub first: String,
    pub second: String,
    pub nets: Vec<String>,
    /// Net pairs whose boundary orders disagree: they cross on one layer.
    pub crossing_pairs: i64,
    pub crossing_nets: Vec<String>,
    /// Nets outside one largest non-crossing subset: another layer or a detour.
    pub layer_moves: Vec<String>,
    pub analysed: bool,
    /// The bundle along the first component's boundary, from its far side.
    pub order: Vec<String>,
    /// Each net of `order`'s place along the second component's boundary.
    pub second_keys: Vec<BoundaryPlace>,
}

impl ClusterPairEscape {
    pub fn report(&self) -> Value {
        object(vec![
            ("components", strings([self.first.as_str(), self.second.as_str()])),
            ("nets", strings(self.nets.iter().map(String::as_str))),
            ("crossing_pairs", int(self.crossing_pairs)),
            ("crossing_nets", strings(self.crossing_nets.iter().map(String::as_str))),
            ("layer_moves", strings(self.layer_moves.iter().map(String::as_str))),
            ("analysed", Value::Bool(self.analysed)),
        ])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EscapeDiagnostics {
    pub clusters: Vec<ClusterEscape>,
    pub pairs: Vec<ClusterPairEscape>,
}

impl EscapeDiagnostics {
    /// Clusters with a channel load or overflow, and every cluster pair.
    pub fn report(&self) -> Value {
        let mut overflowing: Vec<&str> =
            self.clusters.iter().filter(|c| c.overflow() != 0).map(|c| c.component.as_str()).collect();
        overflowing.sort_unstable();
        object(vec![
            ("schema", text("copperscript.escape-diagnostics/v0.1")),
            (
                "clusters",
                Value::Array(
                    self.clusters
                        .iter()
                        .filter(|c| !c.inner_signal_pins.is_empty() || c.via_escape.is_some())
                        .map(|c| c.report())
                        .collect(),
                ),
            ),
            ("pairs", Value::Array(self.pairs.iter().map(|p| p.report()).collect())),
            ("overflow_clusters", strings(overflowing)),
            ("crossing_pairs", int(self.pairs.iter().map(|p| p.crossing_pairs).sum())),
        ])
    }

    /// Escape causes per net: `two_end_crossing` and `channel_overflow`.
    ///
    /// Every net of a bundle with a crossing is tagged, not only the crossing
    /// ones: whichever nets route first take the gaps the others need.
    pub fn net_causes(&self) -> BTreeMap<String, Vec<String>> {
        let mut causes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut add = |net: &str, cause: &str| {
            let entry = causes.entry(net.to_owned()).or_default();
            if !entry.iter().any(|c| c == cause) {
                entry.push(cause.to_owned());
                entry.sort();
            }
        };
        for pair in &self.pairs {
            if pair.crossing_pairs != 0 {
                for net in &pair.nets {
                    add(net, "two_end_crossing");
                }
            }
        }
        let pin_nets: IndexMap<&PadReference, &Option<String>> =
            self.clusters.iter().flat_map(|c| c.pins.iter().map(|pin| (&pin.pad, &pin.net))).collect();
        for cluster in &self.clusters {
            if cluster.overflow() != 0 {
                for pad in &cluster.inner_signal_pins {
                    // Inner signal pins always carry a net.
                    if let Some(net) = pin_nets[pad] {
                        add(net, "channel_overflow");
                    }
                }
            }
        }
        causes
    }
}

/// Pads of nets with at least two pads, by pad (a later net wins, as in Python).
fn pad_net_map(board: &PhysicalBoard) -> IndexMap<PadReference, String> {
    let mut pad_nets = IndexMap::new();
    for net in board.nets.iter().filter(|net| net.pads.len() >= 2) {
        for pad in &net.pads {
            pad_nets.insert(pad.clone(), net.name.clone());
        }
    }
    pad_nets
}

/// `escape_diagnostics`.
pub fn escape_diagnostics(board: &PhysicalBoard, options: &EscapePlanOptions) -> Result<EscapeDiagnostics> {
    if options.cluster_pair_minimum_nets < 1 || options.maximum_pair_nets < 1 {
        return fail("escape plan bounds must be positive");
    }
    let zone_nets = distribution_zone_nets(board);
    let pad_nets = pad_net_map(board);
    let signal: IndexSet<String> = pad_nets.values().filter(|net| !zone_nets.contains(*net)).cloned().collect();
    let mut placements: Vec<&Placement> = board.placements.iter().collect();
    placements.sort_by(|a, b| a.reference.cmp(&b.reference));
    let supplies = ball_grid_supply_nets(board)?;
    let mut clusters = Vec::new();
    for placement in placements {
        if let Some(cluster) = cluster(board, placement, &pad_nets, &signal, &supplies, options)? {
            clusters.push(cluster);
        }
    }
    let by_component: IndexMap<&str, &ClusterEscape> = clusters.iter().map(|c| (c.component.as_str(), c)).collect();
    // A bundle is the signal nets whose pads all lie on the two components;
    // nets reaching further parts are trees, free to leave the pair elsewhere.
    let mut shared: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for net in &board.nets {
        let mut components: Vec<&str> = net.pads.iter().map(|pad| pad.component.as_str()).collect();
        components.sort_unstable();
        components.dedup();
        if signal.contains(&net.name)
            && components.len() == 2
            && components.iter().all(|c| by_component.contains_key(c))
        {
            let nets = shared.entry((components[0].to_owned(), components[1].to_owned())).or_default();
            if !nets.contains(&net.name) {
                nets.push(net.name.clone());
            }
        }
    }
    let mut pairs = Vec::new();
    for ((first, second), mut nets) in shared {
        if (nets.len() as i64) < options.cluster_pair_minimum_nets {
            continue;
        }
        nets.sort();
        pairs.push(pair(by_component[first.as_str()], by_component[second.as_str()], nets, options));
    }
    Ok(EscapeDiagnostics { clusters, pairs })
}

// --------------------------------------------------------------------------- clusters

/// `(pad, world position, copper layers, placed shape)` of a copper pad.
type PlacedPad<'b> = (&'b FootprintPad, Point, Vec<CopperLayer>, RoundedConvexShape);

fn cluster(
    board: &PhysicalBoard,
    placement: &Placement,
    pad_nets: &IndexMap<PadReference, String>,
    signal: &IndexSet<String>,
    supplies: &IndexSet<String>,
    options: &EscapePlanOptions,
) -> Result<Option<ClusterEscape>> {
    let placed = placed_pads(board, placement);
    if placed.is_empty() {
        return Ok(None);
    }
    let hull = hull(&placed.iter().map(|item| item.1).collect::<Vec<_>>());
    let reference =
        |pad: &FootprintPad| PadReference { component: placement.reference.clone(), pad: pad.number.clone() };
    let pins: Vec<ClusterPin> = placed
        .iter()
        .map(|(pad, position, layers, _)| {
            let pad = reference(pad);
            ClusterPin {
                net: pad_nets.get(&pad).cloned(),
                pad,
                position: *position,
                layers: layers.clone(),
                outer: on_boundary(*position, &hull),
            }
        })
        .collect();
    // A surface land wide enough for a via (an exposed pad) leaves through its own via, not the ring.
    let via_lands: Vec<PadReference> = placed
        .iter()
        .filter(|(pad, _, layers, _)| {
            layers.len() == 1 && pad.size.width_nm.min(pad.size.height_nm) >= board.rules.default_via_size_nm
        })
        .map(|(pad, ..)| reference(pad))
        .collect();
    let is_signal = |net: &Option<String>| net.as_ref().is_some_and(|net| signal.contains(net));
    let inner: Vec<PadReference> = pins
        .iter()
        .filter(|pin| !pin.outer && is_signal(&pin.net) && !via_lands.contains(&pin.pad))
        .map(|pin| pin.pad.clone())
        .collect();
    let channels = if inner.is_empty() { Vec::new() } else { channels(board, &placed, &pins, &inner, pad_nets) };
    let nets: IndexSet<&str> =
        pins.iter().filter(|pin| is_signal(&pin.net)).map(|pin| pin.net.as_deref().unwrap()).collect();
    let rules = if nets.is_empty() { channel_rules(board, "", None) } else { net_rules(board, nets) };
    let positions: Vec<Point> = pins.iter().map(|pin| pin.position).collect();
    let fields = pad_fields_of(board, placement, &placed, options)?;
    // Every signal ball counts here (a ball as wide as a small via is still no
    // via land), but no supply ball: its via goes to a plane, not out of the field.
    let signal_pads: IndexSet<&str> = pins
        .iter()
        .filter(|pin| is_signal(&pin.net) && pin.net.as_ref().is_some_and(|net| !supplies.contains(net)))
        .map(|pin| pin.pad.pad.as_str())
        .collect();
    let via_escape = fields
        .iter()
        .filter(|field| field.kind == "lattice")
        .find_map(|field| via_escape(board, placement, &placed, field, &signal_pads, pad_nets));
    Ok(Some(ClusterEscape {
        component: placement.reference.clone(),
        bounds: bounds(&positions),
        pins,
        inner_signal_pins: inner,
        channels,
        fields,
        rules,
        via_escape,
    }))
}

/// The through-via estimate of one lattice field of surface balls; None when
/// no signal ball of it needs a via. Supply balls are not signal balls here.
///
/// Track width and clearance are the most common rule among the nets of the
/// signal balls inside the outer ring (the wider on a tie): a ball of the outer ring leaves
/// without passing a channel, and a few wide nets do not set what the rest
/// can do. The pair measure takes the widest pair there.
fn via_escape(
    board: &PhysicalBoard,
    placement: &Placement,
    placed: &[PlacedPad<'_>],
    field: &PadField,
    signal_pads: &IndexSet<&str>,
    pad_nets: &IndexMap<PadReference, String>,
) -> Option<ViaEscape> {
    let (pitch_x, pitch_y) = field.pitch_nm?;
    let members: IndexSet<&str> = field.pads.iter().map(|pad| pad.pad.as_str()).collect();
    let balls: Vec<&PlacedPad<'_>> =
        placed.iter().filter(|item| members.contains(item.0.number.as_str()) && item.2.len() == 1).collect();
    if balls.len() != field.pads.len() {
        return None; // Through-hole grids have no via to place.
    }
    let (min_x, min_y) =
        (balls.iter().map(|b| b.0.position.x_nm).min()?, balls.iter().map(|b| b.0.position.y_nm).min()?);
    let step = |value: i64, origin: i64, pitch: i64| (2 * (value - origin) + pitch).div_euclid(2 * pitch);
    let depth = |ball: &PlacedPad<'_>| -> i64 {
        let (column, row) = (step(ball.0.position.x_nm, min_x, pitch_x), step(ball.0.position.y_nm, min_y, pitch_y));
        column.min(row).min(field.columns - 1 - column).min(field.rows - 1 - row).max(0)
    };
    let rings = ((field.columns.min(field.rows) + 1).div_euclid(2)).max(1) as usize;
    let mut signal_rings = vec![0i64; rings];
    let mut inner: IndexSet<&str> = IndexSet::new();
    for ball in &balls {
        if signal_pads.contains(ball.0.number.as_str()) {
            signal_rings[(depth(ball) as usize).min(rings - 1)] += 1;
            if depth(ball) > 0 {
                let pad = PadReference { component: placement.reference.clone(), pad: ball.0.number.clone() };
                inner.extend(pad_nets.get(&pad).map(String::as_str));
            }
        }
    }
    if inner.is_empty() {
        return None;
    }
    let rules: IndexMap<&str, &NetRoutingRule> =
        board.net_routing_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let mut common: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for net in &inner {
        *common.entry(channel_rules(board, net, rules.get(net).copied())).or_insert(0) += 1;
    }
    let (width, clearance) = common.iter().max_by_key(|(rule, count)| (**count, **rule)).map(|(rule, _)| *rule)?;
    while signal_rings.last() == Some(&0) {
        signal_rings.pop();
    }
    let pitch = pitch_x.abs().min(pitch_y.abs());
    let via_keepout_nm = through_via_keepout_nm(board, clearance);
    let via_channel_nm = via_channel_nm(board, pitch, clearance);
    let tracks_between_vias = tracks_in(via_channel_nm, width, clearance);
    let pad_gap = field.gaps.iter().filter(|gap| gap.kind != "diagonal").map(|gap| gap.gap_nm).min()?;
    let tracks_between_pads = tracks_in(pad_gap - 2 * clearance, width, clearance);
    // The widest coupled pair with a ball inside the outer ring, with its own
    // clearance: breakout width and gap where the rule declares a breakout.
    let pair = inner
        .iter()
        .filter_map(|net| rules.get(net))
        .filter(|rule| rule.kind == RouteKind::Differential && rule.differential_partner.is_some())
        .map(|rule| pair_copper(board, rule))
        .max();
    let pair_copper_nm = pair.map(|(copper, _)| copper);
    let surface_rings = tracks_between_pads + 1;
    let beyond = |ring: i64| -> i64 { signal_rings.iter().skip(ring.max(0) as usize).sum() };
    let (via_balls, channel_balls) = (beyond(surface_rings), beyond(surface_rings + 1));
    if via_balls == 0 {
        return None;
    }
    let side = |count: i64| 0.max(count - 2 * surface_rings - 1);
    let channels = 2 * (side(field.columns) + side(field.rows));
    let mounted = if placement.side == BoardSide::Front { CopperLayer::Front } else { CopperLayer::Back };
    let mut via_layers: Vec<CopperLayer> = Vec::new();
    for pad in &field.pads {
        let Some(net) = pad_nets.get(pad).filter(|_| signal_pads.contains(pad.pad.as_str())) else { continue };
        for layer in routing_layers(board, net, rules.get(net.as_str()).copied()) {
            if layer != mounted && !via_layers.contains(&layer) {
                via_layers.push(layer);
            }
        }
    }
    via_layers.sort_by_key(|layer| layer_rank(*layer));
    let via_layers_needed = if channel_balls == 0 {
        Some(1)
    } else if tracks_between_vias * channels == 0 {
        None
    } else {
        Some(1.max((channel_balls + tracks_between_vias * channels - 1).div_euclid(tracks_between_vias * channels)))
    };
    Some(ViaEscape {
        pitch_nm: pitch,
        via_keepout_nm,
        via_channel_nm,
        tracks_between_vias,
        tracks_between_pads,
        pair_copper_nm,
        pair_between_vias: pair.map(|(copper, spacing)| copper <= self::via_channel_nm(board, pitch, spacing)),
        pair_between_pads: pair.map(|(copper, spacing)| copper <= pad_gap - 2 * spacing),
        signal_rings,
        surface_rings,
        via_balls,
        channel_balls,
        channels,
        via_layers,
        via_layers_needed,
    })
}

/// The through-via estimates of every ball grid with a signal ball, by component.
///
/// Reads footprints, nets and rules only, so it holds before placement.
pub fn via_escapes(board: &PhysicalBoard, options: &EscapePlanOptions) -> Result<Vec<(String, ViaEscape)>> {
    let zone_nets = distribution_zone_nets(board);
    let pad_nets = pad_net_map(board);
    let signal: IndexSet<String> = pad_nets.values().filter(|net| !zone_nets.contains(*net)).cloned().collect();
    let mut placements: Vec<&Placement> = board.placements.iter().collect();
    placements.sort_by(|a, b| a.reference.cmp(&b.reference));
    let supplies = ball_grid_supply_nets(board)?;
    let mut result = Vec::new();
    for placement in placements {
        let found = cluster(board, placement, &pad_nets, &signal, &supplies, options)?.and_then(|c| c.via_escape);
        if let Some(found) = found {
            result.push((placement.reference.clone(), found));
        }
    }
    Ok(result)
}

/// Ring gaps on each layer the inner pins reach, against the inner pins there.
fn channels(
    board: &PhysicalBoard,
    placed: &[PlacedPad<'_>],
    pins: &[ClusterPin],
    inner: &[PadReference],
    pad_nets: &IndexMap<PadReference, String>,
) -> Vec<ChannelLoad> {
    let (width, clearance) = net_rules(board, inner.iter().map(|pad| pad_nets[pad].as_str()));
    let centre = centre(&pins.iter().map(|pin| pin.position).collect::<Vec<_>>());
    let mut ring: Vec<usize> = (0..pins.len()).filter(|index| pins[*index].outer).collect();
    ring.sort_by(|a, b| {
        float_cmp(angle(pins[*a].position, centre, 0.0, 1.0), angle(pins[*b].position, centre, 0.0, 1.0))
            .then_with(|| pins[*a].pad.cmp(&pins[*b].pad))
    });
    let inner_layers: IndexMap<&PadReference, &Vec<CopperLayer>> =
        pins.iter().map(|pin| (&pin.pad, &pin.layers)).collect();
    let mut layers: Vec<CopperLayer> = Vec::new();
    for pad in inner {
        for layer in inner_layers[pad] {
            if !layers.contains(layer) {
                layers.push(*layer);
            }
        }
    }
    layers.sort_by_key(|layer| layer_rank(*layer));
    let mut result = Vec::new();
    for layer in layers {
        let demand = inner.iter().filter(|pad| inner_layers[pad].contains(&layer)).count() as i64;
        let on_layer: Vec<usize> = ring.iter().copied().filter(|index| pins[*index].layers.contains(&layer)).collect();
        let (mut capacity, mut gaps) = (0, 0);
        if on_layer.len() >= 2 {
            for (position, index) in on_layer.iter().enumerate() {
                let following = on_layer[(position + 1) % on_layer.len()];
                if following == *index || (on_layer.len() == 2 && position == 1) {
                    continue;
                }
                let gap = edge_gap(&placed[*index].3, &placed[following].3);
                capacity += 0.max((gap - clearance).div_euclid(width + clearance));
                gaps += 1;
            }
        }
        result.push(ChannelLoad { layer, demand, capacity, gaps });
    }
    result
}

/// The widest escape track and largest escape clearance among `nets` (see [`channel_rules`]).
fn net_rules<'n>(board: &PhysicalBoard, nets: impl IntoIterator<Item = &'n str>) -> (i64, i64) {
    let rules: IndexMap<&str, &NetRoutingRule> =
        board.net_routing_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let mut nets: Vec<&str> = nets.into_iter().collect();
    nets.sort_unstable();
    nets.dedup();
    let values: Vec<(i64, i64)> = nets.iter().map(|net| channel_rules(board, net, rules.get(net).copied())).collect();
    (values.iter().map(|v| v.0).max().expect("nets"), values.iter().map(|v| v.1).max().expect("nets"))
}

/// Track width and clearance of `net` between a pad field's pins.
///
/// A net with breakout properties necks down there, as the routers do inside
/// its terminal regions; any other net uses its own rule, else the board
/// default, never below the board minimums.
pub fn channel_rules(board: &PhysicalBoard, _net: &str, rule: Option<&NetRoutingRule>) -> (i64, i64) {
    let breakout = rule.is_some_and(|r| r.breakout_length_nm.is_some());
    let width = match rule.and_then(|r| r.breakout_width_nm).filter(|_| breakout) {
        Some(width) => width,
        None => board.rules.minimum_track_width_nm.max(match rule.and_then(|r| r.width_nm) {
            Some(width) if width != 0 => width,
            _ => board.rules.default_track_width_nm,
        }),
    };
    let clearance = match rule.and_then(|r| r.breakout_clearance_nm).filter(|_| breakout) {
        Some(clearance) => clearance,
        None => rule.map_or(0, |r| r.clearance_nm.unwrap_or(0)),
    };
    (width, board.rules.minimum_clearance_nm.max(clearance))
}

fn edge_gap(first: &RoundedConvexShape, second: &RoundedConvexShape) -> i64 {
    let squared = shape_distance_squared(first, second);
    // `int(Fraction)` truncates; the squared distance is never negative.
    let whole: BigInt = squared.numer().abs().div_floor(&squared.denom().abs());
    let distance = whole.sqrt().to_i64().expect("board-sized distance");
    0.max(distance - first.radius_nm - second.radius_nm)
}

// --------------------------------------------------------------------------- channel model (E1)

/// The copper gap between two neighbouring pins of a pad field, on the layers both lands occupy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub first: PadReference,
    pub second: PadReference,
    /// "row", "column" or "diagonal" in a lattice; "ring" along any other field's outline.
    pub kind: String,
    pub gap_nm: i64,
    pub layers: Vec<CopperLayer>,
}

impl Gap {
    /// Tracks of `width_nm` side by side at `clearance_nm`: ⌊(gap − s)/(w + s)⌋.
    pub fn capacity(&self, width_nm: i64, clearance_nm: i64) -> i64 {
        0.max((self.gap_nm - clearance_nm).div_euclid(width_nm + clearance_nm))
    }
}

pub const TILE_SIDES: [&str; 4] = ["W", "N", "E", "S"];
pub const TILE_CORNERS: [&str; 4] = ["NW", "NE", "SE", "SW"];
/// Each diagonal of a tile splits its terminals into two halves; a track
/// joining the halves passes between the diagonal's two pins.
const DIAGONAL_HALVES: [([&str; 3], [&str; 3]); 2] =
    [(["N", "E", "NE"], ["W", "S", "SW"]), (["W", "N", "NW"], ["E", "S", "SE"])];

/// The cell between four neighbouring lattice positions (footprint frame:
/// x to the east, y to the south). A missing pin leaves its corner `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub column: i64,
    pub row: i64,
    pub corners: [Option<PadReference>; 4],
    /// W, N, E, S.
    pub sides: [Option<Gap>; 4],
    /// NW–SE, NE–SW.
    pub diagonals: [Option<Gap>; 2],
    pub centre: Point,
    /// The board's default via fits at the centre, clear of every corner land.
    pub via_site: bool,
}

impl Tile {
    /// Whether tracks between the given terminals fit through the tile on `layer`.
    pub fn admits(
        &self,
        flows: &[((&str, &str), i64)],
        layer: CopperLayer,
        width_nm: i64,
        clearance_nm: i64,
    ) -> Result<bool> {
        let terminals: Vec<&str> = TILE_SIDES.iter().chain(TILE_CORNERS.iter()).copied().collect();
        let mut use_: IndexMap<&str, i64> = terminals.iter().map(|t| (*t, 0)).collect();
        for ((first, second), count) in flows {
            if *count < 0 || first == second || !use_.contains_key(first) || !use_.contains_key(second) {
                return Err(Error::Value(format!("invalid tile flow {first}->{second}: {count}")));
            }
            use_[first] += count;
            use_[second] += count;
        }
        for (index, corner) in TILE_CORNERS.iter().enumerate() {
            if use_[corner] > i64::from(self.corners[index].is_some()) {
                return Ok(false);
            }
        }
        for (index, side) in TILE_SIDES.iter().enumerate() {
            if let Some(gap) = &self.sides[index]
                && gap.layers.contains(&layer)
                && use_[side] > gap.capacity(width_nm, clearance_nm)
            {
                return Ok(false);
            }
        }
        for (gap, (one, other)) in self.diagonals.iter().zip(DIAGONAL_HALVES.iter()) {
            let Some(gap) = gap.as_ref().filter(|gap| gap.layers.contains(&layer)) else { continue };
            let crossing: i64 = flows
                .iter()
                .filter(|((first, second), _)| {
                    (one.contains(first) && other.contains(second)) || (other.contains(first) && one.contains(second))
                })
                .map(|(_, count)| count)
                .sum();
            if crossing > gap.capacity(width_nm, clearance_nm) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Pads of one component that escape together, with their channel graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PadField {
    pub component: String,
    pub pads: Vec<PadReference>,
    /// "lattice", "row", "perimeter" or "irregular".
    pub kind: String,
    /// Lattice positions per row (0 unless a lattice).
    pub columns: i64,
    pub rows: i64,
    /// Lattice (x, y) pitch in the footprint frame.
    pub pitch_nm: Option<(i64, i64)>,
    pub gaps: Vec<Gap>,
    pub tiles: Vec<Tile>,
}

impl PadField {
    /// Counts and the narrowest gap of each kind, in tracks at the given rules.
    pub fn report(&self, width_nm: i64, clearance_nm: i64) -> Value {
        let mut kinds: Vec<&str> = self.gaps.iter().map(|g| g.kind.as_str()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        let mut entries = vec![("pads", int(self.pads.len() as i64)), ("kind", text(&self.kind))];
        if let Some((x, y)) = self.pitch_nm {
            entries.push(("columns", int(self.columns)));
            entries.push(("rows", int(self.rows)));
            entries.push(("pitch_nm", Value::Array(vec![int(x), int(y)])));
        }
        let of_kind = |kind: &str| -> Vec<&Gap> { self.gaps.iter().filter(|g| g.kind == kind).collect() };
        entries.push((
            "gaps",
            Value::Object(kinds.iter().map(|k| ((*k).to_owned(), int(of_kind(k).len() as i64))).collect()),
        ));
        entries.push((
            "minimum_capacity",
            Value::Object(
                kinds
                    .iter()
                    .map(|k| {
                        let minimum = of_kind(k).iter().map(|g| g.capacity(width_nm, clearance_nm)).min().expect("gap");
                        ((*k).to_owned(), int(minimum))
                    })
                    .collect(),
            ),
        ));
        entries.push(("tiles", int(self.tiles.len() as i64)));
        entries.push(("via_sites", int(self.tiles.iter().filter(|t| t.via_site).count() as i64)));
        object(entries)
    }
}

/// `pad_fields`: the pad fields of a placed component, largest first.
pub fn pad_fields(board: &PhysicalBoard, component: &str, options: &EscapePlanOptions) -> Result<Vec<PadField>> {
    let Some(placement) = board.placements.iter().find(|item| item.reference == component) else {
        return Err(Error::Value(format!("unknown component {}", copper_json::python_str_repr(component))));
    };
    pad_fields_of(board, placement, &placed_pads(board, placement), options)
}

/// `_placed_pads`: every copper pad of a placement.
fn placed_pads<'b>(board: &'b PhysicalBoard, placement: &Placement) -> Vec<PlacedPad<'b>> {
    let surface = if placement.side == BoardSide::Front { CopperLayer::Front } else { CopperLayer::Back };
    board.footprints[&placement.footprint]
        .pads
        .iter()
        .filter(|pad| !matches!(pad.kind, PadKind::NonPlatedThroughHole | PadKind::Aperture))
        .map(|pad| {
            let position = transformed_local_point(placement, pad.position);
            let layers = if pad.kind == PadKind::Smd { vec![surface] } else { board.stackup.copper_layers.clone() };
            (pad, position, layers, placed_pad_shape(position, pad, placement))
        })
        .collect()
}

fn pad_fields_of(
    board: &PhysicalBoard,
    placement: &Placement,
    placed: &[PlacedPad<'_>],
    options: &EscapePlanOptions,
) -> Result<Vec<PadField>> {
    if options.field_spacing_factor < 1 || options.field_spacing_minimum_nm < 0 {
        return fail("pad field spacing must be positive");
    }
    let groups = spacing_groups(&placed.iter().map(|item| item.0.position).collect::<Vec<_>>(), options);
    Ok(groups
        .into_iter()
        .map(|group| {
            let members: Vec<PlacedPad<'_>> = group.into_iter().map(|index| placed[index].clone()).collect();
            pad_field(board, placement, &members)
        })
        .collect())
}

/// Single-linkage groups of footprint-local pad centres, largest first.
fn spacing_groups(points: &[Point], options: &EscapePlanOptions) -> Vec<Vec<usize>> {
    if points.len() <= 1 {
        // A part with no copper pads has no field.
        return if points.is_empty() { Vec::new() } else { vec![vec![0]] };
    }
    let squared = |a: Point, b: Point| -> i128 {
        let (dx, dy) = ((a.x_nm - b.x_nm) as i128, (a.y_nm - b.y_nm) as i128);
        dx * dx + dy * dy
    };
    let mut nearest: Vec<i128> = (0..points.len())
        .map(|i| (0..points.len()).filter(|j| *j != i).map(|j| squared(points[i], points[j])).min().unwrap())
        .collect();
    nearest.sort_unstable();
    let median_low = nearest[(nearest.len() - 1) / 2];
    let link = (options.field_spacing_factor as i128 * median_low.sqrt()).max(options.field_spacing_minimum_nm as i128);
    let mut parent: Vec<usize> = (0..points.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..points.len() {
        for j in i + 1..points.len() {
            if squared(points[i], points[j]) <= link * link {
                // Python evaluates `parent[root(i)] = root(j)` right side first.
                let b = root(&mut parent, j);
                let a = root(&mut parent, i);
                parent[a] = b;
            }
        }
    }
    let mut groups: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for index in 0..points.len() {
        let key = root(&mut parent, index);
        groups.entry(key).or_default().push(index);
    }
    let mut groups: Vec<Vec<usize>> = groups.into_values().collect();
    groups.sort_by_key(|group| (Reverse(group.len()), group[0]));
    groups
}

fn pad_field(board: &PhysicalBoard, placement: &Placement, placed: &[PlacedPad<'_>]) -> PadField {
    let reference = &placement.reference;
    let pads: Vec<PadReference> =
        placed.iter().map(|item| PadReference { component: reference.clone(), pad: item.0.number.clone() }).collect();
    if let Some((xs, ys)) = lattice(&placed.iter().map(|item| item.0.position).collect::<Vec<_>>()) {
        return lattice_field(board, placement, placed, pads, xs, ys);
    }
    let positions: Vec<Point> = placed.iter().map(|item| item.1).collect();
    let hull = hull(&positions);
    let outer: Vec<usize> = (0..placed.len()).filter(|index| on_boundary(placed[*index].1, &hull)).collect();
    let kind = if hull.len() <= 2 {
        "row"
    } else if outer.len() == placed.len() {
        "perimeter"
    } else {
        "irregular"
    };
    let links: Vec<(usize, usize)> = if kind == "row" {
        // Neighbours along the line, which runs between the hull's two ends.
        let start = hull[0];
        let mut ring: Vec<usize> = (0..placed.len()).collect();
        ring.sort_by(|a, b| {
            let reach = |index: usize| {
                let (dx, dy) =
                    ((placed[index].1.x_nm - start.x_nm) as i128, (placed[index].1.y_nm - start.y_nm) as i128);
                dx * dx + dy * dy
            };
            reach(*a).cmp(&reach(*b)).then_with(|| pads[*a].cmp(&pads[*b]))
        });
        ring.windows(2).map(|w| (w[0], w[1])).collect()
    } else {
        let centre = centre(&positions);
        let mut ring = outer;
        ring.sort_by(|a, b| {
            float_cmp(angle(placed[*a].1, centre, 0.0, 1.0), angle(placed[*b].1, centre, 0.0, 1.0))
                .then_with(|| pads[*a].cmp(&pads[*b]))
        });
        (0..ring.len()).map(|position| (ring[position], ring[(position + 1) % ring.len()])).collect()
    };
    let gaps = links.into_iter().map(|(first, second)| gap(placed, &pads, first, second, "ring")).collect();
    PadField {
        component: reference.clone(),
        pads,
        kind: kind.to_owned(),
        columns: 0,
        rows: 0,
        pitch_nm: None,
        gaps,
        tiles: Vec::new(),
    }
}

/// Footprint coordinates within this of a uniform pitch still form a lattice.
const LATTICE_TOLERANCE_NM: i64 = 1_000;

/// Uniform footprint-frame columns and rows holding at least half their positions, else None.
fn lattice(points: &[Point]) -> Option<(Vec<i64>, Vec<i64>)> {
    let mut xs: Vec<i64> = points.iter().map(|p| p.x_nm).collect();
    let mut ys: Vec<i64> = points.iter().map(|p| p.y_nm).collect();
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    let mut unique: Vec<(i64, i64)> = points.iter().map(|p| (p.x_nm, p.y_nm)).collect();
    unique.sort_unstable();
    unique.dedup();
    if xs.len() < 2 || ys.len() < 2 || unique.len() != points.len() {
        return None;
    }
    if 2 * points.len() < xs.len() * ys.len() {
        return None;
    }
    for values in [&xs, &ys] {
        let steps: Vec<i64> = values.windows(2).map(|w| w[1] - w[0]).collect();
        if steps.iter().max().unwrap() - steps.iter().min().unwrap() > LATTICE_TOLERANCE_NM {
            return None;
        }
    }
    Some((xs, ys))
}

type Spot = (i64, i64);

fn lattice_field(
    board: &PhysicalBoard,
    placement: &Placement,
    placed: &[PlacedPad<'_>],
    pads: Vec<PadReference>,
    xs: Vec<i64>,
    ys: Vec<i64>,
) -> PadField {
    let index_of = |values: &[i64], value: i64| values.iter().position(|v| *v == value).expect("lattice value") as i64;
    let mut at: BTreeMap<Spot, usize> = BTreeMap::new();
    for (index, item) in placed.iter().enumerate() {
        at.insert((index_of(&xs, item.0.position.x_nm), index_of(&ys, item.0.position.y_nm)), index);
    }
    let mut gaps: BTreeMap<(Spot, Spot), Gap> = BTreeMap::new();
    for (&(column, row), &index) in &at {
        for ((dx, dy), kind) in [((1, 0), "row"), ((0, 1), "column"), ((1, 1), "diagonal"), ((1, -1), "diagonal")] {
            let neighbour = (column + dx, row + dy);
            if let Some(&other) = at.get(&neighbour) {
                gaps.insert(((column, row), neighbour), gap(placed, &pads, index, other, kind));
            }
        }
    }
    let find = |a: Spot, b: Spot| gaps.get(&(a, b)).or_else(|| gaps.get(&(b, a))).cloned();
    let via_keepout = through_via_keepout_nm(board, board.rules.minimum_clearance_nm);
    let mut tiles = Vec::new();
    for column in 0..xs.len() as i64 - 1 {
        for row in 0..ys.len() as i64 - 1 {
            let (nw, ne, se, sw) = ((column, row), (column + 1, row), (column + 1, row + 1), (column, row + 1));
            let corners = [nw, ne, se, sw].map(|spot| at.get(&spot).map(|index| pads[*index].clone()));
            let (c, r) = (column as usize, row as usize);
            let centre = transformed_local_point(
                placement,
                Point::new((xs[c] + xs[c + 1]).div_euclid(2), (ys[r] + ys[r + 1]).div_euclid(2)),
            );
            let point = RoundedConvexShape::new(vec![centre], 0).expect("point shape");
            let via_site = [nw, ne, se, sw]
                .iter()
                .filter_map(|spot| at.get(spot))
                .all(|index| edge_gap(&point, &placed[*index].3) >= via_keepout);
            tiles.push(Tile {
                column,
                row,
                corners,
                sides: [find(nw, sw), find(nw, ne), find(ne, se), find(sw, se)],
                diagonals: [find(nw, se), find(ne, sw)],
                centre,
                via_site,
            });
        }
    }
    PadField {
        component: placement.reference.clone(),
        pads,
        kind: "lattice".to_owned(),
        columns: xs.len() as i64,
        rows: ys.len() as i64,
        pitch_nm: Some((xs[1] - xs[0], ys[1] - ys[0])),
        gaps: gaps.into_values().collect(),
        tiles,
    }
}

fn gap(placed: &[PlacedPad<'_>], pads: &[PadReference], first: usize, second: usize, kind: &str) -> Gap {
    let layers = placed[first].2.iter().copied().filter(|layer| placed[second].2.contains(layer)).collect();
    Gap {
        first: pads[first].clone(),
        second: pads[second].clone(),
        kind: kind.to_owned(),
        gap_nm: edge_gap(&placed[first].3, &placed[second].3),
        layers,
    }
}

// --------------------------------------------------------------------------- pairs

fn pair(
    first: &ClusterEscape,
    second: &ClusterEscape,
    nets: Vec<String>,
    options: &EscapePlanOptions,
) -> ClusterPairEscape {
    if nets.len() as i64 > options.maximum_pair_nets {
        return ClusterPairEscape {
            first: first.component.clone(),
            second: second.component.clone(),
            nets,
            crossing_pairs: 0,
            crossing_nets: Vec::new(),
            layer_moves: Vec::new(),
            analysed: false,
            order: Vec::new(),
            second_keys: Vec::new(),
        };
    }
    let first_centre = centre(&first.pins.iter().map(|pin| pin.position).collect::<Vec<_>>());
    let second_centre = centre(&second.pins.iter().map(|pin| pin.position).collect::<Vec<_>>());
    // Each boundary is cut on its far side; the second is read in the opposite
    // sense, so a crossing-free bundle has the same order at both ends.
    let first_order = boundary_order(first, &nets, first_centre, second_centre, 1.0);
    let second_order = boundary_order(second, &nets, second_centre, first_centre, -1.0);
    let mut ranked: Vec<&String> = nets.iter().collect();
    ranked.sort_by(|a, b| {
        place_cmp(&first_order[*a], &first_order[*b])
            .then_with(|| place_cmp(&second_order[*a], &second_order[*b]))
            .then_with(|| a.cmp(b))
    });
    let mut crossing_nets: Vec<String> = Vec::new();
    let mut crossings = 0;
    for (index, net) in ranked.iter().enumerate() {
        for other in &ranked[index + 1..] {
            if place_cmp(&first_order[*net], &first_order[*other]) == Ordering::Less
                && place_cmp(&second_order[*net], &second_order[*other]) == Ordering::Greater
            {
                crossings += 1;
                for name in [*net, *other] {
                    if !crossing_nets.contains(name) {
                        crossing_nets.push(name.clone());
                    }
                }
            }
        }
    }
    crossing_nets.sort();
    let ranked: Vec<String> = ranked.into_iter().cloned().collect();
    let kept = longest_chain(&ranked, &second_order);
    let layer_moves = nets.iter().filter(|net| !kept.contains(*net)).cloned().collect();
    let second_keys = ranked.iter().map(|net| second_order[net].clone()).collect();
    ClusterPairEscape {
        first: first.component.clone(),
        second: second.component.clone(),
        nets,
        crossing_pairs: crossings,
        crossing_nets,
        layer_moves,
        analysed: true,
        order: ranked,
        second_keys,
    }
}

/// A single row is seen from this far behind its centre.
const BEHIND_NM: f64 = 1_000_000.0;

/// Each net's place along the cluster boundary, starting on the side away from `far`.
///
/// Seen from the centre, angle order is perimeter order. A single row is seen
/// from just behind its centre. A net with several pins in the cluster is
/// placed at the pin nearest `far`.
fn boundary_order(
    cluster: &ClusterEscape,
    nets: &[String],
    centre: (f64, f64),
    far: (f64, f64),
    sense: f64,
) -> IndexMap<String, BoundaryPlace> {
    let away = (centre.0 - far.0, centre.1 - far.1);
    let length = (away.0.powi(2) + away.1.powi(2)).powf(0.5);
    let length = if length == 0.0 { 1.0 } else { length };
    let away = (away.0 / length, away.1 / length);
    let mut view = centre;
    if hull(&cluster.pins.iter().map(|pin| pin.position).collect::<Vec<_>>()).len() <= 2 {
        view = (centre.0 + away.0 * BEHIND_NM, centre.1 + away.1 * BEHIND_NM);
    }
    let cut = away.1.atan2(away.0);
    let mut pins: Vec<&ClusterPin> = cluster.pins.iter().collect();
    pins.sort_by(|a, b| a.pad.cmp(&b.pad));
    let mut order: IndexMap<String, (f64, BoundaryPlace)> = IndexMap::new();
    for pin in pins {
        let Some(net) = pin.net.as_ref().filter(|net| nets.contains(net)) else { continue };
        let reach = (pin.position.x_nm as f64 - view.0).powi(2) + (pin.position.y_nm as f64 - view.1).powi(2);
        let place = (angle(pin.position, view, cut, sense), reach, pin.pad.clone());
        let distance = (pin.position.x_nm as f64 - far.0).powi(2) + (pin.position.y_nm as f64 - far.1).powi(2);
        match order.get_mut(net) {
            Some(best) if distance < best.0 => *best = (distance, place),
            Some(_) => {}
            None => {
                order.insert(net.clone(), (distance, place));
            }
        }
    }
    order.into_iter().map(|(net, (_, place))| (net, place)).collect()
}

/// Nets of one longest subsequence of `ranked` that also increases in `second_order`.
fn longest_chain(ranked: &[String], second_order: &IndexMap<String, BoundaryPlace>) -> Vec<String> {
    let mut tails: Vec<&BoundaryPlace> = Vec::new();
    let mut tail_index: Vec<usize> = Vec::new();
    let mut previous: Vec<Option<usize>> = Vec::new();
    for (index, net) in ranked.iter().enumerate() {
        let value = &second_order[net];
        let slot = tails.partition_point(|tail| place_cmp(tail, value) != Ordering::Greater);
        if slot == tails.len() {
            tails.push(value);
            tail_index.push(index);
        } else {
            tails[slot] = value;
            tail_index[slot] = index;
        }
        previous.push(if slot > 0 { Some(tail_index[slot - 1]) } else { None });
    }
    let mut kept = Vec::new();
    let mut index = tail_index.last().copied();
    while let Some(current) = index {
        kept.push(ranked[current].clone());
        index = previous[current];
    }
    kept
}

// --------------------------------------------------------------------------- two-end plan (E3)

/// Layer assignment and route order of one crossing bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairPlan {
    pub first: String,
    pub second: String,
    pub planar_layer: CopperLayer,
    /// On the planar layer, in boundary order.
    pub kept: Vec<String>,
    /// To another layer through a via.
    pub moved: Vec<(String, CopperLayer)>,
    /// Outside the planar subset, but with no other legal layer.
    pub unmoved: Vec<String>,
    pub corridor: Bounds,
}

impl PairPlan {
    pub fn report(&self) -> Value {
        let c = &self.corridor;
        object(vec![
            ("components", strings([self.first.as_str(), self.second.as_str()])),
            ("planar_layer", text(self.planar_layer.value())),
            ("kept", strings(self.kept.iter().map(String::as_str))),
            (
                "moved",
                Value::Object(self.moved.iter().map(|(net, layer)| (net.clone(), text(layer.value()))).collect()),
            ),
            ("unmoved", strings(self.unmoved.iter().map(String::as_str))),
            ("corridor_nm", Value::Array(vec![int(c.min_x), int(c.min_y), int(c.max_x), int(c.max_y)])),
        ])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EscapePlan {
    pub pairs: Vec<PairPlan>,
    /// Nets to route first, in this order: each bundle's moved nets, then its kept nets outermost first.
    pub net_order: Vec<String>,
    pub layer_biases: Vec<LayerBias>,
    /// Surface pins of kept nets: they escape on their surface, without a dogbone via.
    pub surface_pads: IndexSet<PadReference>,
}

impl EscapePlan {
    pub fn report(&self) -> Value {
        let mut surface: Vec<String> = self.surface_pads.iter().map(pad_text).collect();
        surface.sort();
        object(vec![
            ("pairs", Value::Array(self.pairs.iter().map(PairPlan::report).collect())),
            ("net_order", strings(self.net_order.iter().map(String::as_str))),
            ("surface_pads", strings(surface.iter().map(String::as_str))),
        ])
    }
}

/// `plan_two_end_escapes`: planar layer assignment and route order for every
/// crossing bundle (Ozdal & Wong). See the Python docstring for the policy.
pub fn plan_two_end_escapes(
    board: &PhysicalBoard,
    options: &EscapePlanOptions,
    diagnostics: Option<&EscapeDiagnostics>,
) -> Result<EscapePlan> {
    if options.corridor_margin_nm < 0 || options.layer_bias_rate < 0 {
        return fail("escape plan corridor margin and layer bias must not be negative");
    }
    let owned;
    let diagnostics = match diagnostics {
        Some(diagnostics) => diagnostics,
        None => {
            owned = escape_diagnostics(board, options)?;
            &owned
        }
    };
    let clusters: IndexMap<&str, &ClusterEscape> =
        diagnostics.clusters.iter().map(|c| (c.component.as_str(), c)).collect();
    let rules: IndexMap<&str, &NetRoutingRule> =
        board.net_routing_rules.iter().map(|rule| (rule.net.as_str(), rule)).collect();
    let stack = &board.stackup.copper_layers;
    let position = |layer: CopperLayer| stack.iter().position(|l| *l == layer).expect("stackup layer") as i64;
    let (mut pairs, mut order, mut biases) = (Vec::new(), Vec::<String>::new(), Vec::new());
    let mut surface_pads: IndexSet<PadReference> = IndexSet::new();
    let zone_nets = distribution_zone_nets(board);
    for crossing in &diagnostics.pairs {
        if !crossing.analysed || crossing.crossing_pairs == 0 {
            continue;
        }
        // Every signal net joining the two parts, rails and other trees included.
        let net_set = |component: &str| -> IndexSet<String> {
            clusters[component].pins.iter().filter_map(|pin| pin.net.clone()).collect()
        };
        let second_nets = net_set(&crossing.second);
        let mut nets: Vec<String> = net_set(&crossing.first)
            .into_iter()
            .filter(|net| second_nets.contains(net) && !zone_nets.contains(net))
            .collect();
        nets.sort();
        let pair = pair(clusters[crossing.first.as_str()], clusters[crossing.second.as_str()], nets, options);
        if !pair.analysed {
            continue;
        }
        let pins: Vec<&ClusterPin> = [&pair.first, &pair.second]
            .iter()
            .flat_map(|component| clusters[component.as_str()].pins.iter())
            .filter(|pin| pin.net.as_ref().is_some_and(|net| pair.nets.contains(net)))
            .collect();
        let allowed: IndexMap<&str, Vec<CopperLayer>> = pair
            .nets
            .iter()
            .map(|net| (net.as_str(), routing_layers(board, net, rules.get(net.as_str()).copied())))
            .collect();
        let mut surfaces: Vec<CopperLayer> = Vec::new();
        for pin in pins.iter().filter(|pin| pin.layers.len() == 1) {
            if !surfaces.contains(&pin.layers[0]) {
                surfaces.push(pin.layers[0]);
            }
        }
        let shared: Vec<CopperLayer> =
            stack.iter().copied().filter(|layer| allowed.values().all(|layers| layers.contains(layer))).collect();
        if surfaces.len() > 1 || shared.is_empty() || surfaces.first().is_some_and(|s| !shared.contains(s)) {
            continue; // bundle pins on both outer layers, or no common layer: nothing planar to keep
        }
        let planar = surfaces.first().copied().unwrap_or(shared[0]);
        let kept: Vec<String> = pair.order.iter().filter(|net| !pair.layer_moves.contains(net)).cloned().collect();
        let (mut moved, mut unmoved): (Vec<(String, CopperLayer)>, Vec<String>) = (Vec::new(), Vec::new());
        if options.bus_layers {
            (moved, unmoved) = layered_moves(&pair, &kept, planar, &allowed, &rules, &pins, stack);
        } else {
            for net in pair.order.iter().filter(|net| pair.layer_moves.contains(net)) {
                let others: Vec<CopperLayer> =
                    allowed[net.as_str()].iter().copied().filter(|layer| *layer != planar).collect();
                match others.iter().min_by_key(|layer| (position(**layer) - position(planar)).abs()) {
                    Some(layer) => moved.push((net.clone(), *layer)),
                    None => unmoved.push(net.clone()),
                }
            }
        }
        let corridor =
            bounds(&pins.iter().map(|pin| pin.position).collect::<Vec<_>>()).expanded(options.corridor_margin_nm);
        let mut moved_layers: Vec<CopperLayer> = Vec::new();
        for (_, layer) in &moved {
            if !moved_layers.contains(layer) {
                moved_layers.push(*layer);
            }
        }
        let mut sequence: Vec<String> = Vec::new();
        for layer in &moved_layers {
            let group: Vec<String> = moved.iter().filter(|(_, l)| l == layer).map(|(n, _)| n.clone()).collect();
            sequence.extend(outside_in(&group));
        }
        sequence.extend(outside_in(&kept));
        sequence.extend(unmoved.iter().cloned());
        for net in sequence {
            if !order.contains(&net) {
                order.push(net);
            }
        }
        let mut sorted_moves = moved.clone();
        sorted_moves.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.value().cmp(b.1.value())));
        for (net, layer) in &sorted_moves {
            for other in allowed[net.as_str()].iter().filter(|other| *other != layer) {
                biases.push(LayerBias {
                    net: net.clone(),
                    layer: *other,
                    area: corridor,
                    rate: options.layer_bias_rate,
                });
            }
        }
        // Only nets running purely between the two parts escape on the surface;
        // a rail or other tree keeps its dogbone towards its further pads.
        for pin in &pins {
            let net = pin.net.as_ref().expect("bundle pin net");
            if kept.contains(net) && crossing.nets.contains(net) && pin.layers.as_slice() == [planar] {
                surface_pads.insert(pin.pad.clone());
            }
        }
        pairs.push(PairPlan {
            first: pair.first.clone(),
            second: pair.second.clone(),
            planar_layer: planar,
            kept,
            moved,
            unmoved,
            corridor,
        });
    }
    Ok(EscapePlan { pairs, net_order: order, layer_biases: biases, surface_pads })
}

/// A bundle's nets from both outer edges towards the middle.
fn outside_in(nets: &[String]) -> Vec<String> {
    (0..nets.len())
        .map(|index| if index % 2 == 0 { nets[index / 2].clone() } else { nets[nets.len() - 1 - index / 2].clone() })
        .collect()
}

/// Moved nets over successive layers, each a largest non-crossing subset.
fn layered_moves(
    pair: &ClusterPairEscape,
    kept: &[String],
    planar: CopperLayer,
    allowed: &IndexMap<&str, Vec<CopperLayer>>,
    rules: &IndexMap<&str, &NetRoutingRule>,
    pins: &[&ClusterPin],
    stack: &[CopperLayer],
) -> (Vec<(String, CopperLayer)>, Vec<String>) {
    let second: IndexMap<String, BoundaryPlace> =
        pair.order.iter().cloned().zip(pair.second_keys.iter().cloned()).collect();
    let mut remaining: Vec<String> = pair.order.iter().filter(|net| !kept.contains(net)).cloned().collect();
    let surface_ends: IndexMap<String, Vec<CopperLayer>> = remaining
        .iter()
        .map(|net| {
            let ends = pins
                .iter()
                .filter(|pin| pin.net.as_ref() == Some(net) && pin.layers.len() == 1)
                .map(|pin| pin.layers[0])
                .collect();
            (net.clone(), ends)
        })
        .collect();
    let fits = |net: &str, layer: CopperLayer| -> bool {
        let changes = surface_ends[net].iter().filter(|end| **end != layer).count() as i64;
        allowed[net].contains(&layer)
            && rules.get(net).is_none_or(|rule| rule.max_vias.is_none_or(|max| changes <= max))
    };
    let position = |layer: CopperLayer| stack.iter().position(|l| *l == layer).expect("stackup layer") as i64;
    let mut layers: Vec<CopperLayer> = stack.iter().copied().filter(|layer| *layer != planar).collect();
    layers.sort_by_key(|layer| ((position(*layer) - position(planar)).abs(), position(*layer)));
    let mut moved = Vec::new();
    for layer in layers {
        let candidates: Vec<String> = remaining.iter().filter(|net| fits(net, layer)).cloned().collect();
        let chain = longest_chain(&candidates, &second);
        moved.extend(candidates.iter().filter(|net| chain.contains(net)).map(|net| (net.clone(), layer)));
        remaining.retain(|net| !chain.contains(net));
    }
    (moved, remaining)
}

// --------------------------------------------------------------------------- array escape (E2)

/// Which signal balls of a surface ball grid escape on its surface layer (min-cost max-flow).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArrayEscape {
    pub component: String,
    pub layer: CopperLayer,
    pub surface: Vec<PadReference>,
    pub vias: Vec<PadReference>,
    /// Planned surface tracks through each tile ((column, row) in the footprint frame).
    pub tile_load: BTreeMap<(i64, i64), i64>,
    /// Unit paths in the abstract capacity graph, not physically verified copper.
    pub abstract_paths: Vec<AbstractArrayEscapePath>,
    /// Selected surface pads for which abstract path reconstruction failed.
    pub abstract_unrepresented_pads: Vec<PadReference>,
    pub abstract_path_errors: Vec<String>,
    /// Positive original-forward flow left after path extraction, including
    /// circulations. Units count edge-flow units, not additional escaping pads.
    pub remaining_flow_edges: usize,
    pub remaining_flow_units: i64,
}

const REPORT_PATH_LIMIT: usize = 32;
const REPORT_TILE_LIMIT: usize = 32;

/// One abstract surface-flow path. No lane geometry, exact obstacle check or
/// pad-to-boundary copper connectivity is implied by this record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbstractArrayEscapePath {
    pub pad: PadReference,
    pub layer: CopperLayer,
    /// Ordered tile crossings in the footprint frame; empty for an edge ball.
    pub tiles: Vec<(i64, i64)>,
    /// W, N, E or S in the footprint frame, independent of package rotation.
    pub boundary_side: String,
    /// Twice the row (W/E) or column (N/S); tile midpoints have odd coordinates.
    pub boundary_coordinate: i64,
    /// Zero-based within the side: W/E north-to-south, N/S west-to-east.
    /// This is abstract ordering, not an allocated physical lane or port.
    pub boundary_order: usize,
}

impl AbstractArrayEscapePath {
    fn report(&self) -> Value {
        object(vec![
            ("pad", text(&self.pad.to_string())),
            ("layer", text(self.layer.value())),
            ("tiles_total", int(self.tiles.len() as i64)),
            ("tiles_omitted", int(self.tiles.len().saturating_sub(REPORT_TILE_LIMIT) as i64)),
            (
                "tiles",
                Value::Array(
                    self.tiles
                        .iter()
                        .take(REPORT_TILE_LIMIT)
                        .map(|(x, y)| Value::Array(vec![int(*x), int(*y)]))
                        .collect(),
                ),
            ),
            ("boundary_side", text(&self.boundary_side)),
            ("boundary_coordinate", int(self.boundary_coordinate)),
            ("boundary_order", int(self.boundary_order as i64)),
        ])
    }
}

impl ArrayEscape {
    pub fn report(&self) -> Value {
        object(vec![
            ("component", text(&self.component)),
            ("layer", text(self.layer.value())),
            ("surface", int(self.surface.len() as i64)),
            ("vias", int(self.vias.len() as i64)),
            ("loaded_tiles", int(self.tile_load.values().filter(|load| **load != 0).count() as i64)),
            ("abstract_paths_total", int(self.abstract_paths.len() as i64)),
            ("abstract_paths_omitted", int(self.abstract_paths.len().saturating_sub(REPORT_PATH_LIMIT) as i64)),
            (
                "abstract_paths",
                Value::Array(
                    self.abstract_paths.iter().take(REPORT_PATH_LIMIT).map(AbstractArrayEscapePath::report).collect(),
                ),
            ),
            ("abstract_unrepresented_pads_total", int(self.abstract_unrepresented_pads.len() as i64)),
            (
                "abstract_unrepresented_pads_omitted",
                int(self.abstract_unrepresented_pads.len().saturating_sub(REPORT_PATH_LIMIT) as i64),
            ),
            (
                "abstract_unrepresented_pads",
                Value::Array(
                    self.abstract_unrepresented_pads
                        .iter()
                        .take(REPORT_PATH_LIMIT)
                        .map(|pad| text(&pad.to_string()))
                        .collect(),
                ),
            ),
            ("abstract_path_errors_total", int(self.abstract_path_errors.len() as i64)),
            (
                "abstract_path_errors_omitted",
                int(self.abstract_path_errors.len().saturating_sub(REPORT_PATH_LIMIT) as i64),
            ),
            (
                "abstract_path_errors",
                Value::Array(
                    self.abstract_path_errors.iter().take(REPORT_PATH_LIMIT).map(|error| text(error)).collect(),
                ),
            ),
            ("remaining_flow_edges", int(self.remaining_flow_edges as i64)),
            ("remaining_flow_units", int(self.remaining_flow_units)),
            ("boundary_order_scope", text("abstract_decomposition_only")),
            ("physical_verification", text("not_performed")),
        ])
    }
}

/// A side or diagonal through a missing pin is unbounded; this many tracks stands in for it.
const OPEN_CAPACITY: i64 = 1_000;

/// Shared source roles for ball-grid flow and physical site allocation.
/// This classifies obligations; it does not prove a plane or return connection.
pub(crate) fn ball_grid_supply_nets(board: &PhysicalBoard) -> Result<IndexSet<String>> {
    let mut supplies = copper_pcb::zones::deferred_zone_nets(board)?;
    supplies.extend(distribution_zone_nets(board));
    for rule in &board.net_routing_rules {
        if rule.kind == RouteKind::Power {
            supplies.insert(rule.net.clone());
        }
        if rule.require_return_vias
            && let Some(net) = &rule.return_via_net
        {
            supplies.insert(net.clone());
        }
    }
    for link in &board.decoupling_links {
        supplies.insert(link.net.clone());
        supplies.insert(link.return_net.clone());
    }
    Ok(supplies)
}

/// `plan_array_escapes`: surface escapes of every surface-mount ball grid, by
/// integer min-cost max-flow (Yan & Wong).
pub fn plan_array_escapes(board: &PhysicalBoard, options: &EscapePlanOptions) -> Result<Vec<ArrayEscape>> {
    let zone_nets = ball_grid_supply_nets(board)?;
    let pad_nets = pad_net_map(board);
    let mut placements: Vec<&Placement> = board.placements.iter().collect();
    placements.sort_by(|a, b| a.reference.cmp(&b.reference));
    let mut result = Vec::new();
    for placement in placements {
        let placed = placed_pads(board, placement);
        for field in pad_fields_of(board, placement, &placed, options)? {
            if field.kind != "lattice" || field.tiles.is_empty() {
                continue;
            }
            let mut layers: Vec<&Vec<CopperLayer>> = Vec::new();
            for item in &placed {
                let pad = PadReference { component: placement.reference.clone(), pad: item.0.number.clone() };
                if field.pads.contains(&pad) && !layers.contains(&&item.2) {
                    layers.push(&item.2);
                }
            }
            if layers.len() != 1 || layers[0].len() != 1 {
                continue; // through-hole or mixed fields escape on every layer
            }
            let layer = layers[0][0];
            let signal: Vec<PadReference> = field
                .pads
                .iter()
                .filter(|pad| pad_nets.get(*pad).is_some_and(|net| !zone_nets.contains(net)))
                .cloned()
                .collect();
            if signal.is_empty() {
                continue;
            }
            let (width, clearance) = net_rules(board, signal.iter().map(|pad| pad_nets[pad].as_str()));
            result.push(array_flow(&placement.reference, &field, layer, &signal, width, clearance));
        }
    }
    Ok(result)
}

fn array_flow(
    component: &str,
    field: &PadField,
    layer: CopperLayer,
    signal: &[PadReference],
    width: i64,
    clearance: i64,
) -> ArrayEscape {
    let capacity = |gap: &Option<Gap>| match gap {
        Some(gap) if gap.layers.contains(&layer) => gap.capacity(width, clearance),
        _ => OPEN_CAPACITY,
    };
    let tiles: BTreeMap<(i64, i64), &Tile> = field.tiles.iter().map(|t| ((t.column, t.row), t)).collect();
    let (columns, rows) = (field.columns, field.rows);
    let mut balls: IndexMap<PadReference, (i64, i64)> = IndexMap::new();
    for (&(column, row), tile) in &tiles {
        for (corner, (dx, dy)) in tile.corners.iter().zip([(0, 0), (1, 0), (1, 1), (0, 1)]) {
            if let Some(corner) = corner {
                balls.insert(corner.clone(), (column + dx, row + dy));
            }
        }
    }
    let mut ordered_balls: Vec<&PadReference> = balls.keys().filter(|pad| signal.contains(pad)).collect();
    ordered_balls.sort();
    let ordered_tiles: Vec<(i64, i64)> = tiles.keys().copied().collect();
    let (source, sink) = (0usize, 1usize);
    let ball_node: IndexMap<&PadReference, usize> =
        ordered_balls.iter().enumerate().map(|(index, pad)| (*pad, 2 + index)).collect();
    let tile_in: BTreeMap<(i64, i64), usize> =
        ordered_tiles.iter().enumerate().map(|(index, key)| (*key, 2 + ordered_balls.len() + 2 * index)).collect();
    let mut flow = MinCostFlow::new(2 + ordered_balls.len() + 2 * ordered_tiles.len());
    let mut boundary_edges: BTreeMap<(usize, usize), (&str, i64)> = BTreeMap::new();
    for pad in &ordered_balls {
        let (column, row) = balls[*pad];
        let node = ball_node[pad];
        flow.add(source, node, 1, 0);
        if column == 0 || column == columns - 1 || row == 0 || row == rows - 1 {
            // The existing direct edge has no side choice. Record a stable
            // footprint-frame tie-break without changing the flow graph.
            let side = if column == 0 {
                "W"
            } else if row == 0 {
                "N"
            } else if column == columns - 1 {
                "E"
            } else {
                "S"
            };
            let coordinate = if side == "W" || side == "E" { row } else { column };
            boundary_edges.insert((node, flow.add(node, sink, 1, 0)), (side, 2 * coordinate));
        }
        for key in [(column - 1, row - 1), (column, row - 1), (column - 1, row), (column, row)] {
            if let Some(tile) = tile_in.get(&key) {
                flow.add(node, *tile, 1, 0);
            }
        }
    }
    let mut through: BTreeMap<(i64, i64), usize> = BTreeMap::new();
    for key in &ordered_tiles {
        let tile = tiles[key];
        let diagonal = tile.diagonals.iter().map(capacity).min().expect("two diagonals");
        through.insert(*key, flow.add(tile_in[key], tile_in[key] + 1, diagonal, 0));
        let (column, row) = *key;
        // W, N, E, S: the neighbouring tile across each side, or the outside of the field.
        for (index, (side, neighbour)) in tile
            .sides
            .iter()
            .zip([(column - 1, row), (column, row - 1), (column + 1, row), (column, row + 1)])
            .enumerate()
        {
            let target = tile_in.get(&neighbour).copied().unwrap_or(sink);
            let start = tile_in[key] + 1;
            let edge = flow.add(start, target, capacity(side), 1);
            if target == sink {
                let coordinate = if index == 0 || index == 2 { row } else { column };
                boundary_edges.insert((start, edge), (TILE_SIDES[index], 2 * coordinate + 1));
            }
        }
    }
    flow.run(source, sink);
    let surface: Vec<PadReference> =
        ordered_balls.iter().filter(|pad| flow.used(source, ball_node[**pad])).map(|pad| (*pad).clone()).collect();
    let vias = ordered_balls.iter().filter(|pad| !surface.contains(pad)).map(|pad| (*pad).clone()).collect();
    let tile_load = ordered_tiles.iter().map(|key| (*key, flow.edge_flow(tile_in[key], through[key]))).collect();
    let tile_nodes: BTreeMap<usize, (i64, i64)> = tile_in.iter().map(|(key, node)| (*node, *key)).collect();
    let ball_pads: BTreeMap<usize, &PadReference> = ball_node.iter().map(|(pad, node)| (*node, *pad)).collect();
    let decomposition = flow.unit_paths(source, sink);
    let mut abstract_path_errors = Vec::new();
    let mut abstract_paths: Vec<AbstractArrayEscapePath> = decomposition
        .paths
        .into_iter()
        .filter_map(|path| {
            let Some(first) = path.first() else {
                abstract_path_errors.push("empty abstract flow path".to_owned());
                return None;
            };
            let Some(pad) = ball_pads.get(&(flow.graph[first.0][first.1][0] as usize)) else {
                abstract_path_errors.push("abstract flow path has no source pad".to_owned());
                return None;
            };
            let tiles = path.iter().filter_map(|(node, _)| tile_nodes.get(node).copied()).collect();
            let Some(&(side, coordinate)) = path.last().and_then(|edge| boundary_edges.get(edge)) else {
                abstract_path_errors.push(format!("abstract flow path for {pad} has no boundary edge"));
                return None;
            };
            Some(AbstractArrayEscapePath {
                pad: (*pad).clone(),
                layer,
                tiles,
                boundary_side: side.to_owned(),
                boundary_coordinate: coordinate,
                boundary_order: 0,
            })
        })
        .collect();
    for side in TILE_SIDES {
        let mut order: Vec<usize> =
            (0..abstract_paths.len()).filter(|i| abstract_paths[*i].boundary_side == side).collect();
        order.sort_by(|a, b| {
            (abstract_paths[*a].boundary_coordinate, &abstract_paths[*a].pad)
                .cmp(&(abstract_paths[*b].boundary_coordinate, &abstract_paths[*b].pad))
        });
        for (rank, index) in order.into_iter().enumerate() {
            abstract_paths[index].boundary_order = rank;
        }
    }
    abstract_paths.sort_by(|a, b| a.pad.cmp(&b.pad));
    let abstract_unrepresented_pads =
        surface.iter().filter(|pad| !abstract_paths.iter().any(|path| path.pad == **pad)).cloned().collect();
    ArrayEscape {
        component: component.to_owned(),
        layer,
        surface,
        vias,
        tile_load,
        abstract_paths,
        abstract_unrepresented_pads,
        abstract_path_errors,
        remaining_flow_edges: decomposition.remaining_edges,
        remaining_flow_units: decomposition.remaining_units,
    }
}

/// An edge: (end, residual, cost, reverse index, capacity).
type FlowEdge = [i64; 5];

/// Integer min-cost max-flow by successive shortest paths (Dijkstra with
/// potentials). Deterministic: edges are kept in insertion order and ties go
/// to the lower node.
pub(crate) struct MinCostFlow {
    graph: Vec<Vec<FlowEdge>>,
}

struct UnitFlowDecomposition {
    paths: Vec<Vec<(usize, usize)>>,
    remaining_edges: usize,
    remaining_units: i64,
}

impl MinCostFlow {
    pub(crate) fn new(nodes: usize) -> Self {
        MinCostFlow { graph: vec![Vec::new(); nodes] }
    }

    /// Add an edge; returns its index in `start`'s list.
    pub(crate) fn add(&mut self, start: usize, end: usize, capacity: i64, cost: i64) -> usize {
        let reverse = self.graph[end].len() as i64;
        self.graph[start].push([end as i64, capacity, cost, reverse, capacity]);
        let forward = self.graph[start].len() as i64 - 1;
        self.graph[end].push([start as i64, 0, -cost, forward, 0]);
        self.graph[start].len() - 1
    }

    pub(crate) fn edge_flow(&self, start: usize, index: usize) -> i64 {
        let edge = self.graph[start][index];
        edge[4] - edge[1]
    }

    /// Decompose positive original-forward flow into deterministic unit paths.
    /// Edge identities preserve parallel edges and shared capacities. Work on a
    /// copy: diagnostics must not change the selected flow. Circulations are
    /// ignored, and visited nodes prevent following a cycle as a path.
    fn unit_paths(&self, source: usize, sink: usize) -> UnitFlowDecomposition {
        let mut remaining: Vec<Vec<i64>> = self
            .graph
            .iter()
            .map(|edges| edges.iter().map(|edge| if edge[4] > 0 { (edge[4] - edge[1]).max(0) } else { 0 }).collect())
            .collect();
        let mut paths = Vec::new();
        loop {
            if source == sink {
                break;
            }
            let mut seen = vec![false; self.graph.len()];
            let mut parent = vec![None; self.graph.len()];
            let mut queue = VecDeque::from([source]);
            seen[source] = true;
            while let Some(node) = queue.pop_front() {
                if node == sink {
                    break;
                }
                for (index, edge) in self.graph[node].iter().enumerate() {
                    let target = edge[0] as usize;
                    if remaining[node][index] > 0 && !seen[target] {
                        seen[target] = true;
                        parent[target] = Some((node, index));
                        queue.push_back(target);
                    }
                }
            }
            if !seen[sink] {
                break;
            }
            let mut path = Vec::new();
            let mut target = sink;
            while target != source {
                let edge = parent[target].expect("visited flow node has a parent");
                remaining[edge.0][edge.1] -= 1;
                path.push(edge);
                target = edge.0;
            }
            path.reverse();
            paths.push(path);
        }
        UnitFlowDecomposition {
            paths,
            remaining_edges: remaining.iter().flatten().filter(|units| **units > 0).count(),
            remaining_units: remaining.iter().flatten().sum(),
        }
    }

    fn used(&self, start: usize, end: usize) -> bool {
        self.graph[start].iter().any(|edge| edge[0] == end as i64 && edge[4] != 0 && edge[1] == 0)
    }

    pub(crate) fn run(&mut self, source: usize, sink: usize) -> (i64, i64) {
        let size = self.graph.len();
        let mut potential = vec![0i64; size];
        let (mut total_flow, mut total_cost) = (0, 0);
        loop {
            let mut distance: Vec<Option<i64>> = vec![None; size];
            let mut parent: Vec<Option<(usize, usize)>> = vec![None; size];
            distance[source] = Some(0);
            let mut heap = BinaryHeap::from([Reverse((0i64, source))]);
            while let Some(Reverse((cost, node))) = heap.pop() {
                if cost > distance[node].expect("reached") {
                    continue;
                }
                for (index, &[end, residual, edge_cost, _, _]) in self.graph[node].iter().enumerate() {
                    if residual <= 0 {
                        continue;
                    }
                    let end = end as usize;
                    let candidate = cost + edge_cost + potential[node] - potential[end];
                    if distance[end].is_none_or(|current| candidate < current) {
                        distance[end] = Some(candidate);
                        parent[end] = Some((node, index));
                        heap.push(Reverse((candidate, end)));
                    }
                }
            }
            if distance[sink].is_none() {
                return (total_flow, total_cost);
            }
            for node in 0..size {
                if let Some(d) = distance[node] {
                    potential[node] += d;
                }
            }
            let mut push: Option<i64> = None;
            let mut node = sink;
            while node != source {
                let (previous, index) = parent[node].expect("path");
                let residual = self.graph[previous][index][1];
                push = Some(push.map_or(residual, |p| p.min(residual)));
                node = previous;
            }
            let push = push.expect("augmenting path");
            node = sink;
            while node != source {
                let (previous, index) = parent[node].expect("path");
                let edge = self.graph[previous][index];
                self.graph[previous][index][1] -= push;
                self.graph[node][edge[3] as usize][1] += push;
                total_cost += push * edge[2];
                node = previous;
            }
            total_flow += push;
        }
    }
}

// --------------------------------------------------------------------------- geometry

/// Strict convex hull, counter-clockwise in board coordinates.
fn hull(points: &[Point]) -> Vec<Point> {
    let mut unique: Vec<Point> = points.to_vec();
    unique.sort_by_key(|p| (p.x_nm, p.y_nm));
    unique.dedup();
    if unique.len() <= 2 {
        return unique;
    }
    let half = |sequence: &mut dyn Iterator<Item = Point>| -> Vec<Point> {
        let mut chain: Vec<Point> = Vec::new();
        for point in sequence {
            while chain.len() >= 2 && orientation(chain[chain.len() - 2], chain[chain.len() - 1], point) <= 0 {
                chain.pop();
            }
            chain.push(point);
        }
        chain.pop();
        chain
    };
    let mut result = half(&mut unique.iter().copied());
    result.extend(half(&mut unique.iter().rev().copied()));
    result
}

fn on_boundary(point: Point, hull: &[Point]) -> bool {
    if hull.len() <= 2 {
        return true;
    }
    (0..hull.len()).any(|index| point_on_segment(point, hull[index], hull[(index + 1) % hull.len()]))
}

/// Mean pin position: inside the pins' convex hull.
fn centre(points: &[Point]) -> (f64, f64) {
    let count = points.len() as i128;
    (
        true_div(points.iter().map(|p| p.x_nm as i128).sum(), count),
        true_div(points.iter().map(|p| p.y_nm as i128).sum(), count),
    )
}

/// Python's `round(value, 9)`: the correctly rounded decimal, read back.
fn round9(value: f64) -> f64 {
    format!("{value:.9}").parse().expect("formatted float")
}

/// Angle of `point` around `centre` from `cut`, in [0, 2π), increasing in `sense`.
fn angle(point: Point, centre: (f64, f64), cut: f64, sense: f64) -> f64 {
    let tau = 2.0 * std::f64::consts::PI;
    let value = sense * ((point.y_nm as f64 - centre.1).atan2(point.x_nm as f64 - centre.0) - cut);
    // Rounded so pins in one column of a rotated part keep a stable order.
    float_mod(round9(float_mod(value, tau)), round9(tau))
}

fn layer_rank(layer: CopperLayer) -> i64 {
    match layer {
        CopperLayer::Front => 0,
        CopperLayer::Back => 99,
        other => {
            let value = other.value();
            value[2..value.len() - 3].parse().expect("inner layer number")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_flow_uses_declared_power_and_return_roles_before_islands_exist() {
        use crate::test_support_planes::support_planes as scene;
        let mut board = scene::ball_grid(6, 0.45, &[]);
        board.nets.retain(|net| ["N15", "N16", "N21"].contains(&net.name.as_str()));
        board.nets.iter_mut().find(|net| net.name == "N16").unwrap().name = "GND".to_owned();
        board.net_routing_rules = vec![
            NetRoutingRule {
                require_return_vias: true,
                return_via_net: Some("GND".to_owned()),
                maximum_return_via_distance_nm: Some(750_000),
                ..scene::rule("N15")
            },
            NetRoutingRule { kind: RouteKind::Power, ..scene::rule("N21") },
        ];
        let plans = plan_array_escapes(&board, &EscapePlanOptions::default()).unwrap();
        assert!(!plans.is_empty());
        let selected: IndexSet<PadReference> =
            plans.iter().flat_map(|plan| plan.surface.iter().chain(&plan.vias)).cloned().collect();
        assert!(selected.contains(&PadReference::new("U", "15")));
        assert!(!selected.contains(&PadReference::new("U", "16")));
        assert!(!selected.contains(&PadReference::new("U", "21")));
    }
    use crate::test_support_routers::*;

    #[test]
    fn abstract_flow_decomposition_consumes_parallel_and_shared_capacity_without_mutation() {
        let mut flow = MinCostFlow::new(5);
        flow.add(0, 2, 2, 0);
        flow.add(0, 3, 1, 0);
        flow.add(2, 4, 2, 0);
        flow.add(3, 4, 1, 0);
        let first_exit = flow.add(4, 1, 2, 0);
        let second_exit = flow.add(4, 1, 1, 0);
        assert_eq!(flow.run(0, 1), (3, 0));
        let original = flow.graph.clone();
        let result = flow.unit_paths(0, 1);
        assert_eq!(result.paths.len(), 3);
        assert_eq!(result.paths[0], vec![(0, 0), (2, 1), (4, first_exit)]);
        assert_eq!(result.paths[1], result.paths[0]); // two distinct units, not one duplicated claim
        assert_eq!(result.paths[2], vec![(0, 1), (3, 1), (4, second_exit)]);
        assert_eq!((result.remaining_edges, result.remaining_units), (0, 0));
        let mut used = BTreeMap::new();
        for path in &result.paths {
            for edge in path {
                *used.entry(*edge).or_insert(0) += 1;
            }
        }
        for (start, edges) in flow.graph.iter().enumerate() {
            for (index, edge) in edges.iter().enumerate().filter(|(_, edge)| edge[4] > 0) {
                assert_eq!(used.get(&(start, index)).copied().unwrap_or(0), edge[4] - edge[1]);
            }
        }
        assert_eq!(flow.graph, original);
        assert_eq!(flow.unit_paths(0, 1).paths, result.paths);
    }

    fn add_flow_unit(flow: &mut MinCostFlow, start: usize, end: usize) -> usize {
        let index = flow.add(start, end, 1, 0);
        let reverse = flow.graph[start][index][3] as usize;
        flow.graph[start][index][1] = 0;
        flow.graph[end][reverse][1] = 1;
        index
    }

    #[test]
    fn abstract_flow_decomposition_reports_circulations_and_unreachable_units() {
        let mut flow = MinCostFlow::new(5);
        let first = add_flow_unit(&mut flow, 0, 2);
        add_flow_unit(&mut flow, 2, 3);
        add_flow_unit(&mut flow, 3, 2);
        let exit = add_flow_unit(&mut flow, 2, 1);
        let original = flow.graph.clone();
        let result = flow.unit_paths(0, 1);
        assert_eq!(result.paths, vec![vec![(0, first), (2, exit)]]);
        assert_eq!((result.remaining_edges, result.remaining_units), (2, 2));
        assert_eq!(flow.graph, original);
        // A graph with no sink path must report remaining flow rather than
        // consume a dead end or turn a reverse/cyclic arc into an escape.
        let result = flow.unit_paths(0, 4);
        assert!(result.paths.is_empty());
        assert_eq!((result.remaining_edges, result.remaining_units), (4, 4));
        assert!(flow.unit_paths(0, 0).paths.is_empty());
    }

    fn abstract_grid_plan(side: usize) -> ArrayEscape {
        let count = side * side;
        let bga = footprint(
            "bga",
            (0..count)
                .map(|i| ball(&(i + 1).to_string(), 0.8 * (i % side) as f64, 0.8 * (i / side) as f64, 0.45))
                .collect(),
            8.0,
            8.0,
        );
        let nets = (1..=count).map(|n| net(&format!("N{n}"), &[("U", &n.to_string())])).collect();
        let mut board = board("bga", 60.0, 40.0, vec![bga], vec![placement("U", "bga", 10.0, 10.0)], nets);
        board.rules.minimum_clearance_nm = 100_000;
        board.rules.minimum_track_width_nm = 100_000;
        board.rules.default_track_width_nm = 100_000;
        let fields = pad_fields(&board, "U", &EscapePlanOptions::default()).expect("fields");
        array_flow("U", &fields[0], CopperLayer::Front, &fields[0].pads, 100_000, 100_000)
    }

    #[test]
    fn abstract_flow_paths_preserve_selection_tile_load_and_boundary_order() {
        let plan = abstract_grid_plan(8);
        // Existing E2 selection remains authoritative: 28 edge balls plus
        // 28 through the boundary gaps, with eight inner balls left for vias.
        assert_eq!((plan.surface.len(), plan.vias.len()), (56, 8));
        assert_eq!(plan.abstract_paths.iter().map(|path| path.pad.clone()).collect::<Vec<_>>(), plan.surface);
        assert!(plan.abstract_unrepresented_pads.is_empty());
        assert!(plan.abstract_path_errors.is_empty());
        assert_eq!((plan.remaining_flow_edges, plan.remaining_flow_units), (0, 0));
        let mut loads = BTreeMap::new();
        for path in &plan.abstract_paths {
            assert_eq!(path.layer, CopperLayer::Front);
            assert_eq!(path.tiles.iter().collect::<IndexSet<_>>().len(), path.tiles.len());
            for tile in &path.tiles {
                *loads.entry(*tile).or_insert(0) += 1;
            }
            if let Some(&(x, y)) = path.tiles.last() {
                match path.boundary_side.as_str() {
                    "W" => assert_eq!((x, path.boundary_coordinate), (0, 2 * y + 1)),
                    "N" => assert_eq!((y, path.boundary_coordinate), (0, 2 * x + 1)),
                    "E" => assert_eq!((x, path.boundary_coordinate), (6, 2 * y + 1)),
                    "S" => assert_eq!((y, path.boundary_coordinate), (6, 2 * x + 1)),
                    other => panic!("unexpected boundary side {other}"),
                }
            }
        }
        for (tile, expected) in &plan.tile_load {
            assert_eq!(loads.get(tile).copied().unwrap_or(0), *expected);
        }
        for side in TILE_SIDES {
            let mut paths: Vec<_> = plan.abstract_paths.iter().filter(|path| path.boundary_side == side).collect();
            paths.sort_by_key(|path| path.boundary_order);
            assert_eq!(
                paths.iter().map(|path| path.boundary_order).collect::<Vec<_>>(),
                (0..paths.len()).collect::<Vec<_>>()
            );
            assert!(paths.windows(2).all(|pair| {
                (pair[0].boundary_coordinate, &pair[0].pad) < (pair[1].boundary_coordinate, &pair[1].pad)
            }));
        }
        assert_eq!(plan, abstract_grid_plan(8));
    }

    #[test]
    fn abstract_flow_report_bounds_paths_tiles_and_failure_details_without_losing_internal_data() {
        let mut plan = abstract_grid_plan(8);
        let count = plan.abstract_paths.len();
        plan.abstract_paths[0].tiles = vec![(1, 2); REPORT_TILE_LIMIT + 3];
        plan.abstract_unrepresented_pads = plan.surface.clone();
        plan.abstract_path_errors = vec!["unreconstructed test path".to_owned(); REPORT_PATH_LIMIT + 2];
        let report = plan.report();
        let paths = report.get("abstract_paths").and_then(Value::as_array).expect("paths");
        assert_eq!(paths.len(), REPORT_PATH_LIMIT);
        assert_eq!(report.get("abstract_paths_total"), Some(&int(count as i64)));
        assert_eq!(report.get("abstract_paths_omitted"), Some(&int((count - REPORT_PATH_LIMIT) as i64)));
        assert_eq!(paths[0].get("tiles").and_then(Value::as_array).expect("tiles").len(), REPORT_TILE_LIMIT);
        assert_eq!(paths[0].get("tiles_omitted"), Some(&int(3)));
        assert_eq!(report.get("abstract_unrepresented_pads_omitted"), Some(&int((count - REPORT_PATH_LIMIT) as i64)));
        assert_eq!(report.get("abstract_path_errors_omitted"), Some(&int(2)));
        assert_eq!(report.get("physical_verification"), Some(&text("not_performed")));
        assert_eq!(report.get("boundary_order_scope"), Some(&text("abstract_decomposition_only")));
        assert_eq!(plan.abstract_paths.len(), count);
        assert_eq!(plan.abstract_paths[0].tiles.len(), REPORT_TILE_LIMIT + 3);
    }

    /// `tests/test_escape_plan.py::test_closed_tile_diagonals_stop_inner_balls_even_through_open_side_gaps`:
    /// a 4x4 0.8 mm grid of 0.45 mm balls on 0.1 mm rules.
    #[test]
    fn closed_tile_diagonals_stop_inner_balls_even_through_open_side_gaps() {
        let bga = footprint(
            "bga",
            (0..16).map(|i| ball(&(i + 1).to_string(), 0.8 * (i % 4) as f64, 0.8 * (i / 4) as f64, 0.45)).collect(),
            8.0,
            8.0,
        );
        let nets = (1..=16).map(|n| net(&format!("N{n}"), &[("U", &n.to_string())])).collect();
        let mut board = board("bga", 60.0, 40.0, vec![bga], vec![placement("U", "bga", 10.0, 10.0)], nets);
        board.rules.minimum_clearance_nm = 100_000;
        board.rules.minimum_track_width_nm = 100_000;
        board.rules.default_track_width_nm = 100_000;
        board.rules.default_via_size_nm = 450_000;
        board.rules.default_via_drill_nm = 200_000;
        let fields = pad_fields(&board, "U", &EscapePlanOptions::default()).expect("fields");
        assert_eq!(fields.len(), 1);
        let field = &fields[0];
        let closed = Gap {
            first: PadReference::new("U", "1"),
            second: PadReference::new("U", "6"),
            kind: "diagonal".to_owned(),
            gap_nm: 0,
            layers: vec![CopperLayer::Front],
        };
        let mut blocked = field.clone();
        for tile in &mut blocked.tiles {
            tile.diagonals = [Some(closed.clone()), Some(closed.clone())];
        }
        let signal = field.pads.clone();
        let flow =
            |field: &PadField| array_flow("U", field, CopperLayer::Front, &signal, 100_000, 100_000).surface.len();
        assert_eq!(flow(field), 16);
        assert_eq!(flow(&blocked), 12);
    }
}
