//! The electrical intermediate representation (`pcbir.model`).
//!
//! Data only: the compiler builds it, ERC and the backends read it. Maps keep
//! insertion order like Python dicts (and compare without regard to order, as
//! Python's do); Python frozensets are `BTreeSet`s and are sorted by their
//! text wherever they are written out.

use std::collections::BTreeSet;
use std::fmt;

use copper_units::{Decimal, Dimension, Quantity};
use indexmap::IndexMap;
use num_bigint::BigInt;

use crate::syntax::{Location, MacroMappingDecl};

/// A Python `str` enum: variants with their `value` text.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// Python's `.value`.
            pub fn value(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }

            /// Python's `Enum(value)`, or `None` for an unknown value.
            pub fn parse(text: &str) -> Option<$name> {
                match text { $($text => Some($name::$variant),)+ _ => None }
            }

            /// Python's error for an unknown value: `"'x' is not a valid Name"`.
            pub fn invalid(text: &str) -> String {
                format!("{} is not a valid {}", copper_json::python_str_repr(text), stringify!($name))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.value())
            }
        }
    };
}

text_enum!(PinType {
    Passive = "passive",
    Input = "input",
    Output = "output",
    Bidirectional = "bidirectional",
    OpenDrain = "open_drain",
    PowerIn = "power_in",
    PowerOut = "power_out",
});

text_enum!(SignalDomain {
    Digital = "digital",
    Analog = "analog",
    Power = "power",
    Ground = "ground",
    Clock = "clock",
    Rf = "rf",
});

text_enum!(Direction { Input = "input", Output = "output", Bidirectional = "bidirectional", Passive = "passive" });

text_enum!(DriveMode { PushPull = "push_pull", OpenDrain = "open_drain", HighImpedance = "high_impedance" });

text_enum!(Pull { Up = "up", Down = "down" });

text_enum!(UnpoweredBehavior {
    Unknown = "unknown",
    HighImpedance = "high_impedance",
    Clamped = "clamped",
    Tolerant = "tolerant",
});

text_enum!(SelectionUsage { Exclusive = "exclusive", FirmwareManaged = "firmware_managed" });

text_enum!(PowerRailState { On = "on", Off = "off", Unknown = "unknown" });

text_enum!(ConnectionPolicy {
    Normal = "normal",
    Required = "required",
    DoNotConnect = "do_not_connect",
    Optional = "optional",
});

text_enum!(ConstraintKind {
    MaxDistance = "max_distance",
    MinDistance = "min_distance",
    PlacementRegion = "placement_region",
    CourtyardGap = "courtyard_gap",
    FixedPlacement = "fixed_placement",
    AllowedOrientations = "allowed_orientations",
    Align = "align",
    PlacementGroup = "placement_group",
    Keepout = "keepout",
    Note = "note",
    Routing = "routing",
    CopperZone = "copper_zone",
    ViaInPad = "via_in_pad",
    LengthMatch = "length_match",
    HoleClearance = "hole_clearance",
    PadClearance = "pad_clearance",
    Antenna = "antenna",
    Emission = "emission",
    EmiAccept = "emi_accept",
});

/// The ownership metadata every constraint accepts; `lower::constraint` strips it before any kind sees the rest.
pub const CONSTRAINT_METADATA: [&str; 4] = ["id", "mode", "consumers", "verifier"];

/// `routing`: every name `copper_pcb::physicalize::lower_routing_rule` reads into a `NetRoutingRule`.
pub const ROUTING_PARAMETERS: [&str; 36] = [
    "kind",
    "priority",
    "width",
    "clearance",
    "allowed_layers",
    "max_vias",
    "max_length",
    "partner",
    "pair_gap",
    "max_skew",
    "topology",
    "target_impedance_ohms",
    "maximum_uncoupled_length",
    "maximum_stub_length",
    "tuning_amplitude_limit",
    "require_return_vias",
    "reserve_corridor",
    "return_via_net",
    "maximum_return_via_distance",
    "impedance_evidence_digest",
    "return_via_policy",
    "shared_reference_layer",
    "target_single_ended_ohms",
    "impedance_tolerance_percent",
    "layer_group",
    "breakout_length",
    "breakout_width",
    "breakout_gap",
    "breakout_clearance",
    "tuning_style",
    "tuning_spacing",
    "tuning_group",
    "corner_style",
    "corner_radius",
    "via_fence_pitch",
    "via_fence_gap",
];

/// `copper_zone`: the zone settings and one boundary form (rectangle, `polygon_mm` or a named `region`).
pub const COPPER_ZONE_PARAMETERS: [&str; 18] = [
    "layers",
    "stitch_pitch",
    "inset",
    "pad_connection",
    "thermal_gap",
    "thermal_spoke_width",
    "clearance",
    "minimum_width",
    "island_policy",
    "region",
    "polygon_mm",
    "x",
    "y",
    "width",
    "height",
    "priority",
    "reserve_routing",
    "allow_same_net_hard_macro_overlap",
];

impl ConstraintKind {
    /// Every parameter a declaration of this kind accepts besides [`CONSTRAINT_METADATA`]: the one list the
    /// compiler checks (`copper check` rejects any other name) and the physical lowering reads from. `None` for
    /// `note`, whose parameters are free metadata that nothing reads.
    pub fn parameters(self) -> Option<&'static [&'static str]> {
        Some(match self {
            ConstraintKind::MaxDistance | ConstraintKind::MinDistance => &["distance", "weight", "priority"],
            ConstraintKind::PlacementRegion => {
                &["name", "x", "y", "width", "height", "polygon_mm", "side", "courtyard_gap"]
            }
            ConstraintKind::CourtyardGap => &["additional"],
            ConstraintKind::FixedPlacement => &["x", "y", "rotation", "side", "edge_clearance", "priority"],
            ConstraintKind::AllowedOrientations => &["values"],
            ConstraintKind::Align => &["axis", "tolerance", "weight"],
            ConstraintKind::PlacementGroup => &["name", "anchor", "priority"],
            ConstraintKind::Keepout => &["name", "x", "y", "width", "height", "side", "maximum_height"],
            ConstraintKind::Note => return None,
            ConstraintKind::Routing => &ROUTING_PARAMETERS,
            ConstraintKind::CopperZone => &COPPER_ZONE_PARAMETERS,
            ConstraintKind::ViaInPad => &["process", "rows", "columns", "pitch"],
            ConstraintKind::LengthMatch => &["max_skew"],
            ConstraintKind::HoleClearance | ConstraintKind::PadClearance => &["clearance", "reason"],
            ConstraintKind::Antenna => &crate::antenna::PARAMETERS,
            ConstraintKind::Emission => &["standard", "cable_length"],
            ConstraintKind::EmiAccept => &["code", "reason"],
        })
    }
}

text_enum!(
    /// A pin's part in a switching cell (aggressor roles) or its sensitivity (victim roles).
    EmiRole {
        Switch = "switch",
        HotSupply = "hot_supply",
        HotReturn = "hot_return",
        Bootstrap = "bootstrap",
        GateDrive = "gate_drive",
        Feedback = "feedback",
        Sense = "sense",
        Shield = "shield",
    }
);

impl EmiRole {
    /// Whether the role makes the pin a noise source (otherwise a victim). `shield` marks a connector pin bonded to
    /// the cable's shield or shell: a victim-side role, never an aggressor.
    pub fn is_aggressor(self) -> bool {
        !matches!(self, EmiRole::Feedback | EmiRole::Sense | EmiRole::Shield)
    }
}

text_enum!(
    /// Converter topology, from `topology` or implied by the part category.
    Topology {
        Buck = "buck",
        Boost = "boost",
        BuckBoost = "buck_boost",
        Inverting = "inverting",
        Flyback = "flyback",
        ChargePump = "charge_pump",
    }
);

text_enum!(Shielding { Shielded = "shielded", SemiShielded = "semi_shielded", Unshielded = "unshielded" });

/// Accepted `standard` values of an `emission` constraint.
pub const EMISSION_STANDARDS: [&str; 5] =
    ["cispr32_class_a", "cispr32_class_b", "cispr25_class_5", "fcc15_class_a", "fcc15_class_b"];

text_enum!(ConstraintMode { Require = "require", Target = "target", Prefer = "prefer", Assume = "assume", External = "external" });

pub const DIFFERENTIAL_PAIR: &str = "differential_pair";

/// A voltage limit that follows the supply on another pad of the same part,
/// optionally capped by a fixed limit (the tighter one applies).
#[derive(Clone, Debug, PartialEq)]
pub struct RelativeVoltage {
    pub reference: String,
    pub offset: Quantity,
    pub limit: Option<Quantity>,
}

/// `_plain_voltage`: `format(value.normalize(), 'f')` and the unit.
fn plain_voltage(voltage: &Quantity) -> String {
    let value = voltage.value().normalize().expect("a voltage normalizes within the context");
    format!("{} {}", value.to_fixed_string(), voltage.display_unit())
}

impl fmt::Display for RelativeVoltage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = self.reference.clone();
        let offset = self.offset.base_value();
        if !offset.is_zero() {
            let sign = if offset.is_negative() { "-" } else { "+" };
            let magnitude = Quantity::from_base(Dimension::Voltage, offset.abs(), self.offset.display_unit())
                .expect("a voltage offset keeps a voltage unit");
            text = format!("{text}{sign}{}", plain_voltage(&magnitude));
        }
        match &self.limit {
            None => formatter.write_str(&text),
            Some(limit) => write!(formatter, "{text}, {}", plain_voltage(limit)),
        }
    }
}

/// A logic threshold that follows the I/O rail: `scale * REF + offset`.
#[derive(Clone, Debug, PartialEq)]
pub struct RailLevel {
    pub reference: String,
    pub scale: Decimal,
    pub offset: Quantity,
}

impl RailLevel {
    /// The threshold for a rail at `reference` volts.
    pub fn resolve(&self, reference: &Quantity) -> Quantity {
        let scaled = reference.base_value().mul(&self.scale).expect("voltages scale within the context");
        let base = scaled.add(self.offset.base_value()).expect("voltages add within the context");
        Quantity::from_base(Dimension::Voltage, base, "V").expect("volts")
    }
}

impl fmt::Display for RailLevel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = if self.scale == Decimal::from_i64(1) {
            self.reference.clone()
        } else {
            format!("{}*{}", self.scale.normalize().expect("a scale normalizes").to_fixed_string(), self.reference)
        };
        let offset = self.offset.base_value();
        if !offset.is_zero() {
            let sign = if offset.is_negative() { "-" } else { "+" };
            let magnitude = Quantity::from_base(Dimension::Voltage, offset.abs(), self.offset.display_unit())
                .expect("a voltage offset keeps a voltage unit");
            text = format!("{text}{sign}{}", plain_voltage(&magnitude));
        }
        formatter.write_str(&text)
    }
}

/// One logic threshold: a fixed voltage or a rail-relative level.
#[derive(Clone, Debug, PartialEq)]
pub enum LogicLevel {
    Fixed(Quantity),
    Rail(RailLevel),
}

/// Optional logic thresholds of a pin or pad: input-high minimum, input-low
/// maximum, output-high minimum and output-low maximum.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogicLevels {
    pub vih: Option<LogicLevel>,
    pub vil: Option<LogicLevel>,
    pub voh: Option<LogicLevel>,
    pub vol: Option<LogicLevel>,
}

impl LogicLevels {
    pub fn is_empty(&self) -> bool {
        self.vih.is_none() && self.vil.is_none() && self.voh.is_none() && self.vol.is_none()
    }

    /// Every declared threshold with its property name.
    pub fn declared(&self) -> impl Iterator<Item = (&'static str, &LogicLevel)> {
        [("vih", &self.vih), ("vil", &self.vil), ("voh", &self.voh), ("vol", &self.vol)]
            .into_iter()
            .filter_map(|(name, level)| level.as_ref().map(|level| (name, level)))
    }
}

/// One bound of a quantity range.
#[derive(Clone, Debug, PartialEq)]
pub enum Bound {
    Fixed(Quantity),
    Relative(RelativeVoltage),
}

impl Bound {
    pub fn fixed(&self) -> Option<&Quantity> {
        match self {
            Bound::Fixed(quantity) => Some(quantity),
            Bound::Relative(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuantityRange {
    pub minimum: Option<Bound>,
    pub typical: Option<Bound>,
    pub maximum: Option<Bound>,
    pub rating: String,
    pub when: Option<Condition>,
}

impl QuantityRange {
    pub fn new(minimum: Option<Bound>, maximum: Option<Bound>, rating: &str) -> Self {
        QuantityRange { minimum, typical: None, maximum, rating: rating.to_owned(), when: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ElectricalProfile {
    pub domains: BTreeSet<SignalDomain>,
    pub directions: BTreeSet<Direction>,
    pub drive_modes: BTreeSet<DriveMode>,
    pub traits: BTreeSet<String>,
    pub voltage: Option<QuantityRange>,
    pub current: Option<QuantityRange>,
    /// Absolute-maximum ratings; `voltage` stays the operating range.
    pub absolute_voltage: Option<QuantityRange>,
    /// The pin or pad of the same part or device whose supply is this pin's I/O rail.
    pub io_supply: Option<String>,
    /// Logic thresholds; `None` when none is declared.
    pub logic_levels: Option<LogicLevels>,
    /// The datasheet demands an external pull resistor in this direction.
    pub requires_pull: Option<Pull>,
    /// Built-in or firmware-selectable pulls.
    pub internal_pull: BTreeSet<Pull>,
    /// EMI role and edge data; `None` when none is declared.
    pub emi: Option<EmiProfile>,
}

/// Declared EMI facts of a pin or pad. `fall_time` is stored as declared; see
/// [`EmiProfile::fall`] for the default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EmiProfile {
    pub role: Option<EmiRole>,
    pub rise_time: Option<Quantity>,
    pub fall_time: Option<Quantity>,
    /// Switch-node dv/dt (datasheet or measured); classifies the device and gives the edge when no time is declared.
    pub slew_rate: Option<Quantity>,
    pub current_peak: Option<Quantity>,
    /// 10-90 % time of the current commutation of the switch (di/dt), distinct from the voltage edge.
    pub current_rise_time: Option<Quantity>,
    pub current_fall_time: Option<Quantity>,
    /// Bits per second of the pin's signal (NRZ assumed).
    pub data_rate: Option<Quantity>,
    /// Fundamental of a clock output.
    pub clock_frequency: Option<Quantity>,
    /// Loaded signal voltage at the pin: single-ended swing, or differential peak-to-peak.
    pub signal_swing: Option<Quantity>,
    /// Down-spread fraction of a spread clock; recorded, not modelled.
    pub spread_spectrum: Option<Quantity>,
    /// Output impedance of a driver pin, used only with `open_circuit_swing` (the Thevenin representation of the
    /// source); `signal_swing` is the loaded pin voltage and needs none.
    pub output_impedance: Option<Quantity>,
    /// Open-circuit swing of a driver pin behind `output_impedance` (the Thevenin representation; exclusive with
    /// `signal_swing`).
    pub open_circuit_swing: Option<Quantity>,
}

impl EmiProfile {
    pub fn is_empty(&self) -> bool {
        self.role.is_none()
            && self.rise_time.is_none()
            && self.fall_time.is_none()
            && self.slew_rate.is_none()
            && self.current_peak.is_none()
            && self.current_rise_time.is_none()
            && self.current_fall_time.is_none()
            && self.data_rate.is_none()
            && self.clock_frequency.is_none()
            && self.signal_swing.is_none()
            && self.spread_spectrum.is_none()
            && self.output_impedance.is_none()
            && self.open_circuit_swing.is_none()
    }

    /// The fall time, which defaults to the rise time.
    pub fn fall(&self) -> Option<&Quantity> {
        self.fall_time.as_ref().or(self.rise_time.as_ref())
    }

    /// The rise time, which defaults to the fall time.
    pub fn rise(&self) -> Option<&Quantity> {
        self.rise_time.as_ref().or(self.fall_time.as_ref())
    }
}

/// A converter's switching frequency: one value, or the adjustable range.
#[derive(Clone, Debug, PartialEq)]
pub enum SwitchingFrequency {
    Fixed(Quantity),
    Range { minimum: Option<Quantity>, maximum: Option<Quantity> },
}

impl SwitchingFrequency {
    /// Whether `frequency` lies inside the range (a fixed value is its own range).
    pub fn contains(&self, frequency: &Quantity) -> bool {
        match self {
            SwitchingFrequency::Fixed(value) => value == frequency,
            SwitchingFrequency::Range { minimum, maximum } => {
                minimum.as_ref().is_none_or(|low| low.base_value() <= frequency.base_value())
                    && maximum.as_ref().is_none_or(|high| frequency.base_value() <= high.base_value())
            }
        }
    }
}

/// Part-level EMI facts; every field is optional.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartEmi {
    pub switching_frequency: Option<SwitchingFrequency>,
    pub topology: Option<Topology>,
    pub shielding: Option<Shielding>,
    pub esl: Option<Quantity>,
    pub esr: Option<Quantity>,
    pub self_resonance: Option<Quantity>,
    pub output_capacitance: Option<Quantity>,
    pub external_cable: Option<bool>,
    /// The cable the connector takes is shielded (`cable_shielded`).
    pub cable_shielded: Option<bool>,
    /// The common-mode impedance the cable presents at the connector (`cable_common_mode_impedance`); absent: the
    /// cable is taken as matched to the channel's common-mode reference.
    pub cable_common_mode_impedance: Option<Quantity>,
    /// The common-mode impedance of a choke or ferrite at the declared frequencies (`common_mode_impedance` with
    /// `common_mode_impedance_frequency`), in increasing frequency; empty when none is declared.
    pub common_mode_impedance: Vec<CommonModePoint>,
}

/// One declared point of a part's common-mode impedance.
#[derive(Clone, Debug, PartialEq)]
pub struct CommonModePoint {
    pub frequency: Quantity,
    pub impedance: CommonModeValue,
}

/// A declared common-mode impedance: a magnitude only (no phase), or a complex value `R + jX`.
#[derive(Clone, Debug, PartialEq)]
pub enum CommonModeValue {
    /// `|Z|` in ohms, the phase unknown.
    Magnitude(Quantity),
    /// Resistance (not negative) and reactance (signed, inductive positive), ohms.
    Complex { resistance: Quantity, reactance: Quantity },
}

impl PartEmi {
    pub fn is_empty(&self) -> bool {
        *self == PartEmi::default()
    }
}

impl ElectricalProfile {
    pub fn simple(domains: &[SignalDomain], directions: &[Direction], drive_modes: &[DriveMode]) -> Self {
        ElectricalProfile {
            domains: domains.iter().copied().collect(),
            directions: directions.iter().copied().collect(),
            drive_modes: drive_modes.iter().copied().collect(),
            traits: BTreeSet::new(),
            voltage: None,
            current: None,
            absolute_voltage: None,
            emi: None,
            io_supply: None,
            logic_levels: None,
            requires_pull: None,
            internal_pull: BTreeSet::new(),
        }
    }

    /// Whether this profile provides everything `required` asks for.
    pub fn satisfies(&self, required: &ElectricalProfile) -> bool {
        let mut provided = self.directions.clone();
        if provided.contains(&Direction::Bidirectional) {
            provided.insert(Direction::Input);
            provided.insert(Direction::Output);
        }
        required.domains.is_subset(&self.domains)
            && required.directions.is_subset(&provided)
            && required.drive_modes.is_subset(&self.drive_modes)
            && required.traits.is_subset(&self.traits)
    }
}

/// Mode selections that must all hold (`GROUP=CHOICE`).
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub selections: IndexMap<String, String>,
}

impl Condition {
    pub fn matches(&self, selected: &IndexMap<String, String>) -> bool {
        self.selections.iter().all(|(group, choice)| selected.get(group) == Some(choice))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceReference {
    pub document: Option<String>,
    pub revision: Option<String>,
    pub location: Option<String>,
    pub url: Option<String>,
    pub checksum: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DevicePadDefinition {
    pub name: String,
    pub profile: ElectricalProfile,
    pub power_domain: Option<String>,
    pub unpowered_behavior: UnpoweredBehavior,
    pub when: Option<Condition>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BondDefinition {
    pub pad: String,
    pub when: Option<Condition>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PackagePinDefinition {
    pub name: String,
    pub number: String,
    pub profile: Option<ElectricalProfile>,
    pub bonds: Vec<BondDefinition>,
    pub connection_policy: ConnectionPolicy,
    pub required_net_traits: BTreeSet<String>,
    /// A manufacturer-permitted external power-output tie for this instance.
    pub parallel_power_group: Option<String>,
    /// The pin of the same part this pin passes a signal to (`passes_to`), for parts with more than two pins.
    pub passes_to: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PowerDomainDefinition {
    pub name: String,
    pub supply_pads: Vec<String>,
    pub voltage: Option<QuantityRange>,
    pub requires: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeripheralSignalDefinition {
    pub name: String,
    pub profile: ElectricalProfile,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeripheralDefinition {
    pub name: String,
    pub kind: String,
    pub signals: IndexMap<String, PeripheralSignalDefinition>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MuxOption {
    pub pad: String,
    pub peripheral: String,
    pub signal: String,
    pub selector: String,
    pub resource: Option<String>,
    pub setting: Option<String>,
    pub when: Option<Condition>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TerminalBinding {
    pub pad: String,
    pub profile: Option<ElectricalProfile>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionalUnitDefinition {
    pub name: String,
    pub kind: String,
    pub terminals: IndexMap<String, TerminalBinding>,
    pub shared: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SignalGroupDefinition {
    pub name: String,
    pub kind: String,
    pub members: IndexMap<String, String>,
    pub profile: Option<ElectricalProfile>,
    pub when: Option<Condition>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModeGroupDefinition {
    pub name: String,
    pub choices: Vec<String>,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PadSetDefinition {
    pub name: String,
    pub pads: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectorScheme {
    pub kind: String,
    pub parameters: IndexMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouteRule {
    pub peripheral: String,
    pub signal: String,
    pub pad_set: String,
    pub selector: SelectorScheme,
    pub when: Option<Condition>,
}

/// Package-independent silicon capabilities and pin-mux choices.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceDefinition {
    pub name: String,
    pub pads: IndexMap<String, DevicePadDefinition>,
    pub peripherals: IndexMap<String, PeripheralDefinition>,
    pub mux_options: Vec<MuxOption>,
    pub power_domains: IndexMap<String, PowerDomainDefinition>,
    pub units: IndexMap<String, FunctionalUnitDefinition>,
    pub signal_groups: IndexMap<String, SignalGroupDefinition>,
    pub mode_groups: IndexMap<String, ModeGroupDefinition>,
    pub pad_sets: IndexMap<String, PadSetDefinition>,
    pub route_rules: Vec<RouteRule>,
    pub resources: Vec<String>,
    pub metadata: IndexMap<String, String>,
    pub source: Option<SourceReference>,
}

/// An always-conductive join of package lands (numbers kept sorted).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct InternalPadGroup {
    pub numbers: Vec<String>,
}

impl InternalPadGroup {
    /// `InternalPadGroup(numbers)` with its validation.
    pub fn new(numbers: Vec<String>) -> Result<Self, String> {
        let invalid = numbers.is_empty()
            || numbers
                .iter()
                .any(|n| n.is_empty() || n.chars().any(|c| copper_json::python_isspace(c) || c == ',' || c == ';'));
        if invalid {
            return Err("internal pad groups require nonempty pad numbers".to_owned());
        }
        let mut sorted = numbers.clone();
        sorted.sort();
        sorted.dedup();
        if sorted.len() != numbers.len() {
            return Err("internal pad group repeats a pad number".to_owned());
        }
        Ok(InternalPadGroup { numbers: sorted })
    }
}

/// `validate_internal_pad_groups`: known numbers, no overlap, sorted.
pub fn validate_internal_pad_groups(
    groups: Vec<InternalPadGroup>,
    known: &[String],
) -> Result<Vec<InternalPadGroup>, String> {
    let mut seen: BTreeSet<&String> = BTreeSet::new();
    for group in &groups {
        if group.numbers.iter().any(|number| !known.contains(number)) {
            return Err("internal pad group references unknown pad number".to_owned());
        }
        if group.numbers.iter().any(|number| seen.contains(number)) {
            return Err("internal pad groups overlap".to_owned());
        }
        seen.extend(group.numbers.iter());
    }
    let mut groups = groups;
    groups.sort();
    Ok(groups)
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartDefinition {
    pub name: String,
    pub pins: IndexMap<String, PackagePinDefinition>,
    pub category: String,
    pub traits: BTreeSet<String>,
    pub footprints: Vec<String>,
    pub manufacturer: Option<String>,
    pub assembled: bool,
    pub device: Option<String>,
    pub source: Option<SourceReference>,
    pub metadata: IndexMap<String, String>,
    pub internal_pad_groups: Vec<InternalPadGroup>,
    pub dc_power_path: Vec<String>,
    /// Declared EMI facts; `None` when none is declared.
    pub emi: Option<PartEmi>,
    /// The part's `sim` blocks; empty when it declares none.
    pub sim: Vec<crate::simulation::PartSimModel>,
}

impl PartDefinition {
    pub fn new(name: &str, pins: IndexMap<String, PackagePinDefinition>) -> Self {
        PartDefinition {
            name: name.to_owned(),
            pins,
            category: "component.generic".to_owned(),
            traits: BTreeSet::new(),
            footprints: Vec::new(),
            manufacturer: None,
            assembled: true,
            device: None,
            source: None,
            metadata: IndexMap::new(),
            internal_pad_groups: Vec::new(),
            dc_power_path: Vec::new(),
            emi: None,
            sim: Vec::new(),
        }
    }

    /// `PartDefinition.__post_init__`'s `dc_power_path` rule.
    pub fn validate_dc_power_path(&self) -> Result<(), String> {
        let path = &self.dc_power_path;
        if path.is_empty() {
            return Ok(());
        }
        if path.len() != 2 || path[0] == path[1] || path.iter().any(|name| !self.pins.contains_key(name)) {
            return Err("dc_power_path requires two distinct declared pin names".to_owned());
        }
        let passive_power = |name: &String| {
            let pin = &self.pins[name];
            pin.profile.as_ref().is_some_and(|profile| {
                profile.domains == BTreeSet::from([SignalDomain::Power])
                    && profile.directions == BTreeSet::from([Direction::Passive])
            }) && pin.connection_policy != ConnectionPolicy::DoNotConnect
        };
        if self.device.is_some() || !path.iter().all(passive_power) {
            return Err("dc_power_path requires standalone passive power-only pins".to_owned());
        }
        Ok(())
    }
}

/// A component's `value`: a quantity or free text.
#[derive(Clone, Debug, PartialEq)]
pub enum ComponentValue {
    Quantity(Quantity),
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentInstance {
    pub reference: String,
    pub part: String,
    pub value: Option<ComponentValue>,
    pub footprint: Option<String>,
    pub properties: IndexMap<String, String>,
    pub modes: IndexMap<String, String>,
}

/// `COMPONENT.PIN`; ordered like the Python dataclass (component, then pin).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Endpoint {
    pub component: String,
    pub pin: String,
}

impl Endpoint {
    pub fn new(component: &str, pin: &str) -> Self {
        Endpoint { component: component.to_owned(), pin: pin.to_owned() }
    }

    /// `Endpoint.parse`: split at the first dot.
    pub fn parse(text: &str) -> Result<Endpoint, String> {
        match text.split_once('.') {
            Some((component, pin)) if !component.is_empty() && !pin.is_empty() => Ok(Endpoint::new(component, pin)),
            _ => Err(format!("endpoint must look like COMPONENT.PIN, got {}", copper_json::python_str_repr(text))),
        }
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.component, self.pin)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    pub name: String,
    pub endpoints: Vec<Endpoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoConnect {
    pub endpoint: Endpoint,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Supply {
    pub name: String,
    pub voltage: Quantity,
    pub net: String,
    pub source: Option<Endpoint>,
    pub externally_driven: bool,
    /// The rail's current budget (`current_max`): the most current the supply may deliver on average, and at
    /// any instant unless `current_peak_max` says otherwise. Judged only against simulation results.
    pub current_max: Option<Quantity>,
    /// The budget for the rail's peak current (`current_peak_max`); `current_max` without it.
    pub current_peak_max: Option<Quantity>,
    /// The rail's expected mean load (`load_current`): the board's estimate of what its consumers draw in normal
    /// operation. A switching converter whose output this supply is takes it as its operating point when the
    /// converter's component declares none (EMI screening input, never a budget or a pass).
    pub load_current: Option<Quantity>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub name: String,
    pub type_name: String,
    pub signals: IndexMap<String, String>,
    pub bindings: IndexMap<String, IndexMap<String, String>>,
    pub pullup_supply: Option<String>,
}

/// A constraint parameter: Python keeps quantities, text, ints, floats and
/// (because `bool` is an `int`) booleans.
#[derive(Clone, Debug, PartialEq)]
pub enum ParameterValue {
    Quantity(Quantity),
    Text(String),
    Int(BigInt),
    Float(f64),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Constraint {
    pub kind: ConstraintKind,
    pub targets: Vec<String>,
    pub parameters: IndexMap<String, ParameterValue>,
    pub constraint_id: Option<String>,
    pub mode: ConstraintMode,
    pub consumers: Vec<String>,
    pub verifier: Option<String>,
    pub origins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleInstance {
    pub reference: String,
    pub module: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeripheralSignalSelection {
    pub pin: String,
    pub pad: Option<String>,
    pub selector: Option<String>,
    pub resource: Option<String>,
    pub setting: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeripheralSelection {
    pub component: String,
    pub peripheral: String,
    pub name: String,
    pub signals: IndexMap<String, PeripheralSignalSelection>,
    pub usage: SelectionUsage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PowerState {
    pub name: String,
    pub rails: IndexMap<String, PowerRailState>,
}

/// Resolved source-package provenance.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dependency {
    pub import_path: String,
    pub module_path: String,
    pub version: String,
    pub checksum: String,
}

/// A physical macro asset import (`pcbir.macro_bindings.MacroAssetReference`).
#[derive(Clone, Debug, PartialEq)]
pub struct MacroAssetReference {
    pub asset: String,
    pub base_directory: String,
    pub location: Location,
    pub locked: bool,
    pub offline: bool,
    pub symbol: String,
}

/// A source-selected physical realization of existing circuitry.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroBinding {
    pub name: String,
    pub asset: MacroAssetReference,
    pub scope: String,
    pub mappings: Vec<MacroMappingDecl>,
    pub location: Location,
}

/// A reusable hierarchical design with typed boundary ports.
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleDefinition {
    pub name: String,
    pub ports: IndexMap<String, PinType>,
    pub library: IndexMap<String, PartDefinition>,
    pub components: Vec<ComponentInstance>,
    pub module_instances: Vec<ModuleInstance>,
    pub nets: Vec<Net>,
    pub supplies: Vec<Supply>,
    pub interfaces: Vec<Interface>,
    pub constraints: Vec<Constraint>,
    pub devices: IndexMap<String, DeviceDefinition>,
    pub peripheral_selections: Vec<PeripheralSelection>,
    pub physical_macros: Vec<MacroBinding>,
    pub no_connects: Vec<NoConnect>,
    /// The module's `param` values, in source order; empty when it declares none.
    /// They are the module's own named values; a bench for the module may override them.
    pub params: IndexMap<String, crate::simulation::Param>,
}

/// The authoritative hierarchical electrical design.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub name: String,
    pub library: IndexMap<String, PartDefinition>,
    pub components: Vec<ComponentInstance>,
    pub nets: Vec<Net>,
    pub supplies: Vec<Supply>,
    pub interfaces: Vec<Interface>,
    pub constraints: Vec<Constraint>,
    pub module_instances: Vec<ModuleInstance>,
    pub module_definitions: IndexMap<String, ModuleDefinition>,
    pub dependencies: Vec<Dependency>,
    pub devices: IndexMap<String, DeviceDefinition>,
    pub peripheral_selections: Vec<PeripheralSelection>,
    pub power_states: Vec<PowerState>,
    pub physical_macros: Vec<MacroBinding>,
    pub no_connects: Vec<NoConnect>,
    /// Where the board's own components, nets and supplies are declared.
    pub sources: SourceLocations,
    /// The board's `param` values, in source order; empty when it declares none.
    pub params: IndexMap<String, crate::simulation::Param>,
}

/// The line and column (both 1-based) of each top-level declaration of a
/// board, so a reviewer can open the declaration without searching for it.
/// Every such declaration is in the board's own file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceLocations {
    /// The board file's name, without its directory.
    pub file: String,
    pub components: IndexMap<String, (usize, usize)>,
    pub nets: IndexMap<String, (usize, usize)>,
    pub supplies: IndexMap<String, (usize, usize)>,
}

/// Module provenance in a flat view.
#[derive(Clone, Debug, PartialEq)]
pub struct ElaboratedModuleInstance {
    pub path: String,
    pub module: String,
    pub ports: IndexMap<String, PinType>,
    pub connections: IndexMap<String, String>,
}

/// The derived flat view ERC and backends use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlatElectricalView {
    pub name: String,
    pub library: IndexMap<String, PartDefinition>,
    pub components: Vec<ComponentInstance>,
    pub nets: Vec<Net>,
    pub supplies: Vec<Supply>,
    pub interfaces: Vec<Interface>,
    pub constraints: Vec<Constraint>,
    pub module_instances: Vec<ElaboratedModuleInstance>,
    pub devices: IndexMap<String, DeviceDefinition>,
    pub peripheral_selections: Vec<PeripheralSelection>,
    pub power_states: Vec<PowerState>,
    pub physical_macros: Vec<MacroBinding>,
    pub net_aliases: IndexMap<String, String>,
    pub no_connects: Vec<NoConnect>,
}

/// A decimal written as Python's `str(Decimal)` would, for messages.
pub fn decimal_str(value: &Decimal) -> String {
    value.to_sci_string()
}
