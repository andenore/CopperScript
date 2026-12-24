//! Lowering of parts, devices and unit declarations (`pcbir.compiler`).
//!
//! Every check, its order and its diagnostic follow the Python compiler, so
//! the first error a source produces is the same in both implementations.

use std::collections::{BTreeMap, BTreeSet};

use copper_json::{python_isspace, python_str_repr as repr};
use copper_units::{Decimal, Dimension, Quantity, Rounding};
use indexmap::IndexMap;

use crate::error::CopperScriptError;
use crate::model::*;
use crate::suggest::close_matches;
use crate::syntax::*;

pub type Result<T> = std::result::Result<T, CopperScriptError>;

pub fn error(code: &str, message: impl Into<String>, location: &Location) -> CopperScriptError {
    CopperScriptError::new(code, message, location.clone())
}

/// `QUANTITY_TYPES`: the units a source quantity may use. `ohm` resolves to
/// resistance, as the later dict entry wins in Python.
pub fn quantity_dimension(unit: &str) -> Option<Dimension> {
    [
        Dimension::Voltage,
        Dimension::Resistance,
        Dimension::Capacitance,
        Dimension::Inductance,
        Dimension::Length,
        Dimension::Current,
        Dimension::Frequency,
    ]
    .into_iter()
    .find(|dimension| dimension.units().iter().any(|(name, _)| *name == unit))
}

fn quantity_units() -> Vec<&'static str> {
    let mut units: Vec<&str> = [
        Dimension::Voltage,
        Dimension::Resistance,
        Dimension::Capacitance,
        Dimension::Inductance,
        Dimension::Length,
        Dimension::Current,
        Dimension::Frequency,
    ]
    .iter()
    .flat_map(|dimension| dimension.units().iter().map(|(name, _)| *name))
    .collect();
    units.sort();
    units.dedup();
    units
}

/// `Kind.of(text, unit)` for a known dimension.
pub fn quantity_of(dimension: Dimension, value: &str, unit: &str) -> Quantity {
    let number = Decimal::parse(value).expect("source numbers are valid decimals");
    Quantity::of(dimension, &number, unit).expect("the unit belongs to the dimension")
}

/// `_quantity`.
pub fn quantity(value: &Scalar, location: &Location) -> Result<Quantity> {
    let Scalar::Quantity { value, unit } = value else {
        return Err(error("CMP015", "expected a quantity with a unit", location));
    };
    let Some(dimension) = quantity_dimension(unit) else {
        return Err(error(
            "CMP016",
            format!("unknown unit {}; expected one of: {}", repr(unit), quantity_units().join(", ")),
            location,
        ));
    };
    Ok(quantity_of(dimension, value, unit))
}

pub fn is_length(quantity: &Quantity) -> bool {
    quantity.dimension() == Dimension::Length
}

pub fn is_voltage(quantity: &Quantity) -> bool {
    quantity.dimension() == Dimension::Voltage
}

/// `_string_value`.
pub fn string_value<'a>(value: &'a Scalar, label: &str, location: &Location) -> Result<&'a str> {
    match value {
        Scalar::Str(text) => Ok(text),
        _ => Err(error("CMP086", format!("{label} must be a string or identifier"), location)),
    }
}

fn optional_string(value: Option<&Scalar>, label: &str, location: &Location) -> Result<Option<String>> {
    value.map(|value| string_value(value, label, location).map(str::to_owned)).transpose()
}

/// `_csv_names`.
pub fn csv_names(value: &Scalar, label: &str, location: &Location) -> Result<Vec<String>> {
    let text = string_value(value, label, location)?;
    if text.chars().all(python_isspace) {
        return Ok(Vec::new());
    }
    let names: Vec<String> = text
        .split(',')
        .map(|item| item.trim_matches(python_isspace))
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect();
    let unique: BTreeSet<&String> = names.iter().collect();
    if unique.len() != names.len() {
        return Err(error("CMP085", format!("{label} contains a duplicate name"), location));
    }
    Ok(names)
}

fn empty() -> Scalar {
    Scalar::Str(String::new())
}

/// `_key_values`: `NAME=VALUE` entries.
pub fn key_values(value: &Scalar, label: &str, location: &Location) -> Result<IndexMap<String, String>> {
    let mut result = IndexMap::new();
    for item in csv_names(value, label, location)? {
        let (key, selected) = item.split_once('=').unwrap_or((&item, ""));
        if !item.contains('=') || key.is_empty() || selected.is_empty() {
            return Err(error("CMP101", format!("{label} entries must use NAME=VALUE"), location));
        }
        if result.contains_key(key) {
            return Err(error("CMP101", format!("{label} contains duplicate key {}", repr(key)), location));
        }
        result.insert(key.to_owned(), selected.to_owned());
    }
    Ok(result)
}

pub fn condition(value: Option<&Scalar>, location: &Location) -> Result<Option<Condition>> {
    value.map(|value| key_values(value, "condition", location).map(|selections| Condition { selections })).transpose()
}

/// `_required`.
pub fn required<'a>(attributes: &'a Attributes, name: &str, location: &Location) -> Result<&'a Scalar> {
    attributes.get(name).ok_or_else(|| error("CMP017", format!("missing required property {}", repr(name)), location))
}

/// `_reject_unknown_attributes`, with a "did you mean" or the allowed list.
pub fn reject_unknown<K: AsRef<str>>(
    keys: impl IntoIterator<Item = K>,
    allowed: &[&str],
    location: &Location,
) -> Result<()> {
    let mut unknown: Vec<String> =
        keys.into_iter().map(|key| key.as_ref().to_owned()).filter(|key| !allowed.contains(&key.as_str())).collect();
    unknown.sort();
    let Some(first) = unknown.first() else { return Ok(()) };
    let mut sorted: Vec<&str> = allowed.to_vec();
    sorted.sort();
    sorted.dedup();
    let suggestion = close_matches(first, &sorted, 1, 0.6).into_iter().next();
    let mut failure = error("CMP018", format!("unknown property {}", repr(first)), location);
    failure.hint = match suggestion {
        Some(word) => Some(format!("did you mean {}?", repr(&word))),
        None if sorted.len() <= 12 => Some(format!("allowed: {}", sorted.join(", "))),
        None => None,
    };
    Err(failure)
}

fn optional_voltage(value: Option<&Scalar>, location: &Location) -> Result<Option<Quantity>> {
    let Some(value) = value else { return Ok(None) };
    let compiled = quantity(value, location)?;
    if !is_voltage(&compiled) {
        return Err(error("CMP051", "pin voltage limits must use V or mV", location));
    }
    Ok(Some(compiled))
}

/// `_voltage_range`.
pub fn voltage_range(attributes: &Attributes, location: &Location) -> Result<Option<QuantityRange>> {
    let minimum = optional_voltage(attributes.get("voltage_min"), location)?;
    let maximum = optional_voltage(attributes.get("voltage_max"), location)?;
    if minimum.is_none() && maximum.is_none() {
        return Ok(None);
    }
    Ok(Some(QuantityRange::new(minimum.map(Bound::Fixed), maximum.map(Bound::Fixed), "operating")))
}

fn trim_space(text: &str) -> &str {
    text.trim_matches(python_isspace)
}

/// `[+-]?\d+(?:\.\d+)?` at the start of `text`: (number, rest).
fn leading_number(text: &str, signed: bool) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut index = 0;
    if signed && matches!(bytes.first(), Some(b'+' | b'-')) {
        index = 1;
    }
    let digits_start = index;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == digits_start {
        return None;
    }
    if bytes.get(index) == Some(&b'.') && bytes.get(index + 1).is_some_and(u8::is_ascii_digit) {
        index += 1;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
    }
    Some((&text[..index], &text[index..]))
}

/// `\s*(?P<number>[+-]?\d+(?:\.\d+)?)\s*(?P<unit>[A-Za-z]+)\s*` (fullmatch).
fn fixed_limit(term: &str) -> Option<(String, String)> {
    let (number, rest) = leading_number(trim_space(term), true)?;
    let unit = rest.trim_start_matches(python_isspace);
    (!unit.is_empty() && unit.bytes().all(|b| b.is_ascii_alphabetic())).then(|| (number.to_owned(), unit.to_owned()))
}

/// A relative limit's signed offset: (sign, number, unit).
type Offset = (char, String, String);

/// The optional `[+-] number unit` tail of a relative limit.
fn relative_tail(rest: &str) -> Option<Option<Offset>> {
    let rest = trim_space(rest);
    if rest.is_empty() {
        return Some(None);
    }
    let sign = rest.chars().next()?;
    if sign != '+' && sign != '-' {
        return None;
    }
    let (number, after) = leading_number(rest[1..].trim_start_matches(python_isspace), false)?;
    let unit = after.trim_start_matches(python_isspace);
    (!unit.is_empty() && unit.bytes().all(|b| b.is_ascii_alphabetic()))
        .then(|| Some((sign, number.to_owned(), unit.to_owned())))
}

/// `_RELATIVE_LIMIT`: the shortest pad reference whose remainder is a valid tail.
fn relative_limit(term: &str) -> Option<(String, Option<Offset>)> {
    let text = term.trim_start_matches(python_isspace);
    let mut characters = text.char_indices();
    let (_, first) = characters.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut end = first.len_utf8();
    loop {
        if let Some(tail) = relative_tail(&text[end..]) {
            return Some((text[..end].to_owned(), tail));
        }
        match text[end..].chars().next() {
            Some(next) if next.is_ascii_alphanumeric() || next == '_' || next == '-' => end += next.len_utf8(),
            _ => return None,
        }
    }
}

/// The signed voltage offset of a relative limit; absent means zero.
fn offset_quantity(tail: Option<Offset>, label: &str, location: &Location) -> Result<Quantity> {
    match tail {
        None => Ok(quantity_of(Dimension::Voltage, "0", "V")),
        Some((sign, number, unit)) => {
            if !Dimension::Voltage.units().iter().any(|(name, _)| *name == unit) {
                return Err(error("CMP120", format!("{label} offset must use V or mV"), location));
            }
            let signed = if sign == '+' { number } else { format!("-{number}") };
            Ok(quantity_of(Dimension::Voltage, &signed, &unit))
        }
    }
}

/// `_voltage_limit`: a fixed voltage or `"PAD[+|-]OFFSET"`, optionally capped.
fn voltage_limit(value: Option<&Scalar>, label: &str, location: &Location) -> Result<Option<Bound>> {
    let Some(value) = value else { return Ok(None) };
    if let Scalar::Quantity { .. } = value {
        let compiled = quantity(value, location)?;
        if !is_voltage(&compiled) {
            return Err(error("CMP120", format!("{label} must use V or mV"), location));
        }
        return Ok(Some(Bound::Fixed(compiled)));
    }
    let usage = format!(
        "{label} must be a voltage such as 1.35V or a pad-relative limit such as \"VTERM+0.1V\", optionally capped as \"VTERM+0.1V, 1.36V\""
    );
    let Scalar::Str(text) = value else { return Err(error("CMP120", usage, location)) };
    let terms: Vec<&str> = text.split(',').collect();
    if terms.len() > 2 {
        return Err(error("CMP120", usage, location));
    }
    let mut relative: Option<(String, Quantity)> = None;
    let mut fixed: Option<Quantity> = None;
    for term in terms {
        if let Some((number, unit)) = fixed_limit(term) {
            if fixed.is_some() || !Dimension::Voltage.units().iter().any(|(name, _)| *name == unit) {
                return Err(error("CMP120", usage, location));
            }
            fixed = Some(quantity_of(Dimension::Voltage, &number, &unit));
        } else if let Some((reference, tail)) = relative_limit(term) {
            if relative.is_some() {
                return Err(error("CMP120", usage, location));
            }
            relative = Some((reference, offset_quantity(tail, label, location)?));
        } else {
            return Err(error("CMP120", usage, location));
        }
    }
    Ok(match relative {
        None => fixed.map(Bound::Fixed),
        Some((reference, offset)) => Some(Bound::Relative(RelativeVoltage { reference, offset, limit: fixed })),
    })
}

/// `_absolute_voltage_range`.
fn absolute_voltage_range(
    attributes: &Attributes,
    operating: Option<&QuantityRange>,
    location: &Location,
) -> Result<Option<QuantityRange>> {
    let minimum = voltage_limit(attributes.get("absolute_min"), "absolute_min", location)?;
    let maximum = voltage_limit(attributes.get("absolute_max"), "absolute_max", location)?;
    if minimum.is_none() && maximum.is_none() {
        return Ok(None);
    }
    let fixed = |bound: &Option<Bound>| match bound {
        Some(Bound::Fixed(quantity)) => Some(quantity.clone()),
        Some(Bound::Relative(relative)) => relative.limit.clone(),
        None => None,
    };
    let (fixed_minimum, fixed_maximum) = (fixed(&minimum), fixed(&maximum));
    if let (Some(low), Some(high)) = (&fixed_minimum, &fixed_maximum)
        && high.base_value() < low.base_value()
    {
        return Err(error("CMP121", format!("absolute_min {low} exceeds absolute_max {high}"), location));
    }
    if let Some(operating) = operating {
        if let (Some(low), Some(Bound::Fixed(minimum))) = (&fixed_minimum, &operating.minimum)
            && minimum.base_value() < low.base_value()
        {
            return Err(error("CMP121", format!("voltage_min {minimum} is below absolute_min {low}"), location));
        }
        if let (Some(high), Some(Bound::Fixed(maximum))) = (&fixed_maximum, &operating.maximum)
            && high.base_value() < maximum.base_value()
        {
            return Err(error("CMP121", format!("voltage_max {maximum} exceeds absolute_max {high}"), location));
        }
    }
    Ok(Some(QuantityRange::new(minimum, maximum, "absolute")))
}

/// One logic threshold: a fixed voltage, or a quoted `"[SCALE*]PAD[+|-]OFFSET"`.
fn logic_level(value: Option<&Scalar>, label: &str, location: &Location) -> Result<Option<LogicLevel>> {
    let Some(value) = value else { return Ok(None) };
    if let Scalar::Quantity { .. } = value {
        let compiled = quantity(value, location)?;
        if !is_voltage(&compiled) {
            return Err(error("CMP120", format!("{label} must use V or mV"), location));
        }
        return Ok(Some(LogicLevel::Fixed(compiled)));
    }
    let usage = format!(
        "{label} must be a voltage such as 2.0V or a rail-relative level such as \"0.7*VDD\", \"VDD-0.4V\" or \"VDD\""
    );
    let Scalar::Str(text) = value else { return Err(error("CMP120", usage, location)) };
    let text = trim_space(text);
    if let Some((number, unit)) = fixed_limit(text) {
        if !Dimension::Voltage.units().iter().any(|(name, _)| *name == unit) {
            return Err(error("CMP120", usage, location));
        }
        return Ok(Some(LogicLevel::Fixed(quantity_of(Dimension::Voltage, &number, &unit))));
    }
    let (scale, rest) = match leading_number(text, false) {
        Some((number, after)) => {
            let Some(rest) = trim_space(after).strip_prefix('*') else { return Err(error("CMP120", usage, location)) };
            (Decimal::parse(number).expect("source numbers are valid decimals"), rest)
        }
        None => (Decimal::from_i64(1), text),
    };
    if scale.is_zero() {
        return Err(error("CMP120", format!("{label} scale must be greater than zero"), location));
    }
    let Some((reference, tail)) = relative_limit(rest) else { return Err(error("CMP120", usage, location)) };
    let offset = offset_quantity(tail, label, location)?;
    Ok(Some(LogicLevel::Rail(RailLevel { reference, scale, offset })))
}

/// `vih`, `vil`, `voh` and `vol`; `None` when none is declared.
fn logic_levels(attributes: &Attributes, location: &Location) -> Result<Option<LogicLevels>> {
    let levels = LogicLevels {
        vih: logic_level(attributes.get("vih"), "vih", location)?,
        vil: logic_level(attributes.get("vil"), "vil", location)?,
        voh: logic_level(attributes.get("voh"), "voh", location)?,
        vol: logic_level(attributes.get("vol"), "vol", location)?,
    };
    if let (Some(LogicLevel::Fixed(low)), Some(LogicLevel::Fixed(high))) = (&levels.vil, &levels.vih)
        && high.base_value() < low.base_value()
    {
        return Err(error("CMP121", format!("vil {low} exceeds vih {high}"), location));
    }
    Ok((!levels.is_empty()).then_some(levels))
}

/// Pins and pads that `io_supply` and rail-relative logic levels name.
pub fn logic_level_references(profile: Option<&ElectricalProfile>) -> Vec<String> {
    let Some(profile) = profile else { return Vec::new() };
    let mut references: Vec<String> = profile.io_supply.iter().cloned().collect();
    if let Some(levels) = &profile.logic_levels {
        references.extend(levels.declared().filter_map(|(_, level)| match level {
            LogicLevel::Rail(rail) => Some(rail.reference.clone()),
            LogicLevel::Fixed(_) => None,
        }));
    }
    references
}

pub fn relative_limit_references(profile: Option<&ElectricalProfile>) -> Vec<String> {
    let Some(absolute) = profile.and_then(|profile| profile.absolute_voltage.as_ref()) else { return Vec::new() };
    [&absolute.minimum, &absolute.maximum]
        .into_iter()
        .filter_map(|bound| match bound {
            Some(Bound::Relative(relative)) => Some(relative.reference.clone()),
            _ => None,
        })
        .collect()
}

fn parse_enum<T>(
    names: &[String],
    parse: fn(&str) -> Option<T>,
    invalid: fn(&str) -> String,
) -> std::result::Result<Vec<T>, String> {
    names.iter().map(|name| parse(name).ok_or_else(|| invalid(name))).collect()
}

/// `_electrical_profile`.
pub fn electrical_profile(attributes: &Attributes, location: &Location) -> Result<ElectricalProfile> {
    let enums = (|| -> Result<std::result::Result<_, String>> {
        let domains = csv_names(required(attributes, "domains", location)?, "signal domains", location)?;
        let domains = match parse_enum(&domains, SignalDomain::parse, SignalDomain::invalid) {
            Ok(values) => values,
            Err(message) => return Ok(Err(message)),
        };
        let directions = csv_names(required(attributes, "directions", location)?, "directions", location)?;
        let directions = match parse_enum(&directions, Direction::parse, Direction::invalid) {
            Ok(values) => values,
            Err(message) => return Ok(Err(message)),
        };
        let drive = csv_names(attributes.get("drive_modes").unwrap_or(&empty()), "drive modes", location)?;
        let drive = match parse_enum(&drive, DriveMode::parse, DriveMode::invalid) {
            Ok(values) => values,
            Err(message) => return Ok(Err(message)),
        };
        Ok(Ok((domains, directions, drive)))
    })()?;
    let (domains, directions, drive_modes) = enums.map_err(|message| error("CMP084", message, location))?;
    let operating = voltage_range(attributes, location)?;
    let traits = csv_names(attributes.get("traits").unwrap_or(&empty()), "electrical traits", location)?;
    let absolute_voltage = absolute_voltage_range(attributes, operating.as_ref(), location)?;
    let emi = emi_profile(attributes, location)?;
    let io_supply = optional_string(attributes.get("io_supply"), "io_supply", location)?;
    let logic_levels = logic_levels(attributes, location)?;
    let requires_pull = match attributes.get("requires_pull") {
        None => None,
        Some(value) => {
            let text = string_value(value, "requires_pull", location)?;
            match Pull::parse(text) {
                Some(pull) => Some(pull),
                None => {
                    return Err(error(
                        "CMP120",
                        format!("requires_pull must be up or down, not {}", repr(text)),
                        location,
                    ));
                }
            }
        }
    };
    let internal_pull = csv_names(attributes.get("internal_pull").unwrap_or(&empty()), "internal pulls", location)?;
    let internal_pull = internal_pull
        .iter()
        .map(|name| {
            Pull::parse(name).ok_or_else(|| {
                error("CMP120", format!("internal_pull must list up and down, not {}", repr(name)), location)
            })
        })
        .collect::<Result<BTreeSet<Pull>>>()?;
    Ok(ElectricalProfile {
        domains: domains.into_iter().collect(),
        directions: directions.into_iter().collect(),
        drive_modes: drive_modes.into_iter().collect(),
        traits: traits.into_iter().collect(),
        voltage: operating,
        current: attributes
            .get("current_max")
            .map(|value| positive_quantity("CMP213", value, Dimension::Current, "current_max", location))
            .transpose()?
            .map(|limit| QuantityRange::new(None, Some(Bound::Fixed(limit)), "rated")),
        absolute_voltage,
        emi,
        io_supply,
        logic_levels,
        requires_pull,
        internal_pull,
    })
}

/// A positive quantity of `dimension` for an EMI attribute (`CMP130`).
fn emi_quantity(value: &Scalar, dimension: Dimension, label: &str, location: &Location) -> Result<Quantity> {
    emi_quantity_coded("CMP130", value, dimension, label, location)
}

/// [`emi_quantity`] reporting under `code`.
fn emi_quantity_coded(
    code: &str,
    value: &Scalar,
    dimension: Dimension,
    label: &str,
    location: &Location,
) -> Result<Quantity> {
    let units: Vec<&str> = dimension.units().iter().map(|(name, _)| *name).collect();
    let usage = format!("{label} must be a positive {} in {}", dimension.name().to_lowercase(), units.join(", "));
    let Scalar::Quantity { value, unit } = value else { return Err(error(code, usage, location)) };
    if !units.contains(&unit.as_str()) {
        return Err(error(code, usage, location));
    }
    let Ok(number) = Decimal::parse(value) else { return Err(error(code, usage, location)) };
    let Ok(compiled) = Quantity::of(dimension, &number, unit) else { return Err(error(code, usage, location)) };
    if compiled.base_value() <= &Decimal::zero() {
        return Err(error(code, usage, location));
    }
    Ok(compiled)
}

/// A name from a closed list for an EMI attribute (`CMP130`).
fn emi_name<T>(
    value: &Scalar,
    label: &str,
    parse: fn(&str) -> Option<T>,
    names: Vec<&str>,
    location: &Location,
) -> Result<T> {
    let Scalar::Str(text) = value else {
        return Err(error("CMP130", format!("{label} must be one of: {}", names.join(", ")), location));
    };
    parse(text).ok_or_else(|| {
        error("CMP130", format!("unknown {label} {}; expected: {}", repr(text), names.join(", ")), location)
    })
}

/// `emi_role`, `rise_time`, `fall_time`, `slew_rate`, `current_peak`, `current_rise_time`, `current_fall_time`,
/// `data_rate`, `clock_frequency`, `signal_swing` and `spread_spectrum`; `None` when none is declared.
fn emi_profile(attributes: &Attributes, location: &Location) -> Result<Option<EmiProfile>> {
    let role = attributes
        .get("emi_role")
        .map(|value| {
            emi_name(
                value,
                "emi_role",
                EmiRole::parse,
                EmiRole::ALL.iter().map(|item| item.value()).collect(),
                location,
            )
        })
        .transpose()?;
    let quantity_of = |name: &str, dimension: Dimension| {
        attributes.get(name).map(|value| emi_quantity(value, dimension, name, location)).transpose()
    };
    let profile = EmiProfile {
        role,
        rise_time: quantity_of("rise_time", Dimension::Time)?,
        fall_time: quantity_of("fall_time", Dimension::Time)?,
        slew_rate: quantity_of("slew_rate", Dimension::SlewRate)?,
        current_peak: quantity_of("current_peak", Dimension::Current)?,
        current_rise_time: quantity_of("current_rise_time", Dimension::Time)?,
        current_fall_time: quantity_of("current_fall_time", Dimension::Time)?,
        data_rate: quantity_of("data_rate", Dimension::DataRate)?,
        clock_frequency: quantity_of("clock_frequency", Dimension::Frequency)?,
        signal_swing: quantity_of("signal_swing", Dimension::Voltage)?,
        spread_spectrum: quantity_of("spread_spectrum", Dimension::Ratio)?,
        output_impedance: quantity_of("output_impedance", Dimension::Impedance)?,
        open_circuit_swing: quantity_of("open_circuit_swing", Dimension::Voltage)?,
    };
    // The Thevenin representation of a source needs both numbers and excludes the loaded pin voltage: the source
    // impedance would be applied twice (the pin voltage already contains its loading).
    match (&profile.output_impedance, &profile.open_circuit_swing) {
        (Some(_), None) => {
            return Err(error(
                "CMP130",
                "output_impedance is for the Thevenin representation of a source and needs open_circuit_swing; signal_swing is the loaded pin voltage and takes no output impedance",
                location,
            ));
        }
        (None, Some(_)) => {
            return Err(error(
                "CMP130",
                "open_circuit_swing needs output_impedance (the source impedance behind the open-circuit voltage)",
                location,
            ));
        }
        _ => {}
    }
    if profile.open_circuit_swing.is_some() && profile.signal_swing.is_some() {
        return Err(error(
            "CMP130",
            "open_circuit_swing and signal_swing are exclusive: declare the source once, either as the loaded pin voltage (signal_swing) or as a Thevenin source (open_circuit_swing with output_impedance)",
            location,
        ));
    }
    Ok((!profile.is_empty()).then_some(profile))
}

/// One entry of a list of impedances: `120 ohm` (a magnitude) or `60+j104 ohm` / `60-j20 ohm` (complex, inductive
/// reactance positive). Zero is accepted (a zero-impedance element changes nothing).
fn impedance_entry(text: &str, label: &str, location: &Location) -> Result<CommonModeValue> {
    let usage =
        format!("{label} entries must be `<number> <unit>` or `<resistance>+j<reactance> <unit>` in ohm, kohm or Mohm");
    let units: Vec<&str> = Dimension::Impedance.units().iter().map(|(name, _)| *name).collect();
    let bad = || error("CMP130", usage.clone(), location);
    let (number, unit) = text.trim_matches(python_isspace).rsplit_once(python_isspace).ok_or_else(bad)?;
    let (number, unit) = (number.trim_matches(python_isspace), unit.trim_matches(python_isspace));
    if !units.contains(&unit) {
        return Err(bad());
    }
    let make = |part: &str| -> Result<Quantity> {
        let value = Decimal::parse(part).map_err(|_| bad())?;
        Quantity::of(Dimension::Impedance, &value, unit).map_err(|_| bad())
    };
    // A complex entry has the imaginary marker after the real part: `+j` or `-j` (a leading sign belongs to the real
    // part).
    let marker = number.char_indices().skip(1).find(|(index, c)| {
        (*c == '+' || *c == '-') && number[index + 1..].starts_with('j') && !number[..*index].ends_with(['e', 'E'])
    });
    match marker {
        None => {
            let magnitude = make(number)?;
            if magnitude.base_value().is_negative() {
                return Err(error("CMP130", format!("{label} must not be negative"), location));
            }
            Ok(CommonModeValue::Magnitude(magnitude))
        }
        Some((index, sign)) => {
            let resistance = make(&number[..index])?;
            if resistance.base_value().is_negative() {
                return Err(error(
                    "CMP130",
                    format!("{label}: the resistance of a complex entry must not be negative"),
                    location,
                ));
            }
            let digits = &number[index + 2..];
            let reactance = make(&format!("{}{digits}", if sign == '-' { "-" } else { "" }))?;
            Ok(CommonModeValue::Complex { resistance, reactance })
        }
    }
}

/// `common_mode_impedance` with `common_mode_impedance_frequency`: one declared point (two quantities), or several
/// (two quoted lists of equal length, the frequencies strictly increasing). Empty when neither is declared.
fn common_mode_points(properties: &IndexMap<String, Scalar>, location: &Location) -> Result<Vec<CommonModePoint>> {
    let (impedance, frequency) =
        (properties.get("common_mode_impedance"), properties.get("common_mode_impedance_frequency"));
    let (impedance, frequency) = match (impedance, frequency) {
        (None, None) => return Ok(Vec::new()),
        (Some(_), None) => {
            return Err(error(
                "CMP130",
                "common_mode_impedance needs common_mode_impedance_frequency: an impedance is declared at a frequency",
                location,
            ));
        }
        (None, Some(_)) => {
            return Err(error(
                "CMP130",
                "common_mode_impedance_frequency is declared without common_mode_impedance",
                location,
            ));
        }
        (Some(impedance), Some(frequency)) => (impedance, frequency),
    };
    let frequency_usage =
        "common_mode_impedance_frequency must be a positive frequency in Hz, kHz, MHz, GHz, or a quoted list of them";
    let one_frequency = |text: &str| -> Result<Quantity> {
        let bad = || error("CMP130", frequency_usage, location);
        let (number, unit) = text.trim_matches(python_isspace).rsplit_once(python_isspace).ok_or_else(bad)?;
        let value = Decimal::parse(number.trim_matches(python_isspace)).map_err(|_| bad())?;
        let quantity =
            Quantity::of(Dimension::Frequency, &value, unit.trim_matches(python_isspace)).map_err(|_| bad())?;
        if quantity.base_value() <= &Decimal::zero() {
            return Err(bad());
        }
        Ok(quantity)
    };
    let frequencies: Vec<Quantity> = match frequency {
        Scalar::Quantity { .. } => {
            vec![emi_quantity(frequency, Dimension::Frequency, "common_mode_impedance_frequency", location)?]
        }
        Scalar::Str(text) => text.split(',').map(one_frequency).collect::<Result<Vec<_>>>()?,
        _ => return Err(error("CMP130", frequency_usage, location)),
    };
    let values: Vec<CommonModeValue> = match impedance {
        Scalar::Quantity { value, unit } => {
            vec![impedance_entry(&format!("{value} {unit}"), "common_mode_impedance", location)?]
        }
        Scalar::Str(text) => text
            .split(',')
            .map(|item| impedance_entry(item, "common_mode_impedance", location))
            .collect::<Result<Vec<_>>>()?,
        _ => {
            return Err(error(
                "CMP130",
                "common_mode_impedance must be an impedance (120ohm) or a quoted list of impedances (\"60 ohm, 120 ohm\")",
                location,
            ));
        }
    };
    if values.len() != frequencies.len() {
        return Err(error(
            "CMP130",
            format!(
                "common_mode_impedance has {} value(s) but common_mode_impedance_frequency has {}: one frequency per impedance",
                values.len(),
                frequencies.len()
            ),
            location,
        ));
    }
    if frequencies.windows(2).any(|pair| pair[0].base_value() >= pair[1].base_value()) {
        return Err(error("CMP130", "common_mode_impedance_frequency must be strictly increasing", location));
    }
    Ok(frequencies
        .into_iter()
        .zip(values)
        .map(|(frequency, impedance)| CommonModePoint { frequency, impedance })
        .collect())
}

/// The component property holding a board-chosen switching frequency.
pub const SWITCHING_FREQUENCY: &str = "switching_frequency";
/// The component property holding the load current of a switching converter (its operating point).
pub const LOAD_CURRENT: &str = "load_current";
/// The component property holding a capacitor's effective capacitance at the DC bias the board applies.
pub const CAPACITANCE_AT_BIAS: &str = "capacitance_at_bias";

/// The part-level EMI attributes (`switching_frequency`, `topology`, ...); `None` when none is declared.
fn part_emi(properties: &IndexMap<String, Scalar>, location: &Location) -> Result<Option<PartEmi>> {
    let quantity_of = |name: &str, dimension: Dimension| {
        properties.get(name).map(|value| emi_quantity(value, dimension, name, location)).transpose()
    };
    let fixed = quantity_of(SWITCHING_FREQUENCY, Dimension::Frequency)?;
    let minimum = quantity_of("switching_frequency_min", Dimension::Frequency)?;
    let maximum = quantity_of("switching_frequency_max", Dimension::Frequency)?;
    let switching_frequency = match (fixed, minimum, maximum) {
        (None, None, None) => None,
        (Some(value), None, None) => Some(SwitchingFrequency::Fixed(value)),
        (Some(_), _, _) => {
            return Err(error(
                "CMP130",
                "switching_frequency is exclusive with switching_frequency_min and switching_frequency_max",
                location,
            ));
        }
        (None, minimum, maximum) => {
            if let (Some(low), Some(high)) = (&minimum, &maximum)
                && low.base_value() > high.base_value()
            {
                return Err(error(
                    "CMP130",
                    format!("switching_frequency_min {low} exceeds switching_frequency_max {high}"),
                    location,
                ));
            }
            Some(SwitchingFrequency::Range { minimum, maximum })
        }
    };
    let topology = properties
        .get("topology")
        .map(|value| {
            emi_name(
                value,
                "topology",
                Topology::parse,
                Topology::ALL.iter().map(|item| item.value()).collect(),
                location,
            )
        })
        .transpose()?;
    let shielding = properties
        .get("shielding")
        .map(|value| {
            emi_name(
                value,
                "shielding",
                Shielding::parse,
                Shielding::ALL.iter().map(|item| item.value()).collect(),
                location,
            )
        })
        .transpose()?;
    let external_cable = match properties.get("external_cable") {
        None => None,
        Some(Scalar::Bool(flag)) => Some(*flag),
        Some(_) => return Err(error("CMP130", "external_cable must be true or false", location)),
    };
    let cable_shielded = match properties.get("cable_shielded") {
        None => None,
        Some(Scalar::Bool(flag)) => Some(*flag),
        Some(_) => return Err(error("CMP130", "cable_shielded must be true or false", location)),
    };
    let emi = PartEmi {
        switching_frequency,
        topology,
        shielding,
        esl: quantity_of("esl", Dimension::Inductance)?,
        esr: quantity_of("esr", Dimension::Resistance)?,
        self_resonance: quantity_of("self_resonance", Dimension::Frequency)?,
        output_capacitance: quantity_of("output_capacitance", Dimension::Capacitance)?,
        external_cable,
        cable_shielded,
        cable_common_mode_impedance: quantity_of("cable_common_mode_impedance", Dimension::Impedance)?,
        common_mode_impedance: common_mode_points(properties, location)?,
    };
    Ok((!emi.is_empty()).then_some(emi))
}

/// Inverse of a quantity's display text (`500 kHz`).
pub fn parse_quantity_text(text: &str, dimension: Dimension) -> Option<Quantity> {
    let (number, unit) = text.split_once(' ')?;
    Quantity::of(dimension, &Decimal::parse(number).ok()?, unit).ok()
}

/// A component's `switching_frequency` must lie inside its part's declared range (`CMP130`).
pub fn check_component_frequency(
    component: &ComponentInstance,
    part: Option<&PartDefinition>,
    location: &Location,
) -> Result<()> {
    let Some(text) = component.properties.get(SWITCHING_FREQUENCY) else { return Ok(()) };
    let declared = part.and_then(|part| part.emi.as_ref()).and_then(|emi| emi.switching_frequency.as_ref());
    let (Some(declared), Some(frequency)) = (declared, parse_quantity_text(text, Dimension::Frequency)) else {
        return Ok(());
    };
    if !declared.contains(&frequency) {
        return Err(error(
            "CMP130",
            format!(
                "switching_frequency {frequency} of {} is outside its part's declared switching frequency",
                component.reference
            ),
            location,
        ));
    }
    Ok(())
}

/// A component's `load_current` (CMP133): a switching converter whose topology is a buck (the only
/// operating mode the conducted model supports), at most the switch pin's declared `current_peak`.
pub fn check_component_operating_point(
    component: &ComponentInstance,
    part: Option<&PartDefinition>,
    location: &Location,
) -> Result<()> {
    let Some(text) = component.properties.get(LOAD_CURRENT) else { return Ok(()) };
    let (Some(part), Some(current)) = (part, parse_quantity_text(text, Dimension::Current)) else { return Ok(()) };
    let topology = part.emi.as_ref().and_then(|emi| emi.topology).or_else(|| {
        let kind = part.category.strip_prefix("power.regulator.")?.split('.').next()?;
        Topology::parse(kind)
    });
    if let Some(topology) = topology
        && topology != Topology::Buck
    {
        return Err(error(
            "CMP133",
            format!(
                "{LOAD_CURRENT} of {} is declared for a {} converter; the operating point is defined for buck converters only",
                component.reference,
                topology.value()
            ),
            location,
        ));
    }
    let limit = part
        .pins
        .values()
        .filter_map(|pin| pin.profile.as_ref().and_then(|profile| profile.emi.as_ref()))
        .filter(|emi| emi.role == Some(EmiRole::Switch))
        .find_map(|emi| emi.current_peak.clone());
    if let Some(limit) = limit
        && current.base_value() > limit.base_value()
    {
        return Err(error(
            "CMP133",
            format!(
                "{LOAD_CURRENT} {current} of {} exceeds the switch current limit {limit} (current_peak) of its part",
                component.reference
            ),
            location,
        ));
    }
    Ok(())
}

/// `_profile_for_pin_type`.
fn profile_for_pin_type(value: &str, location: &Location) -> Result<ElectricalProfile> {
    use {Direction as D, DriveMode as M, SignalDomain as S};
    Ok(match PinType::parse(value) {
        Some(PinType::Passive) => ElectricalProfile::simple(&[S::Analog], &[D::Passive], &[]),
        Some(PinType::Input) => ElectricalProfile::simple(&[S::Digital], &[D::Input], &[]),
        Some(PinType::Output) => ElectricalProfile::simple(&[S::Digital], &[D::Output], &[M::PushPull]),
        Some(PinType::Bidirectional) => ElectricalProfile::simple(&[S::Digital], &[D::Bidirectional], &[M::PushPull]),
        Some(PinType::OpenDrain) => ElectricalProfile::simple(&[S::Digital], &[D::Bidirectional], &[M::OpenDrain]),
        Some(PinType::PowerIn) => ElectricalProfile::simple(&[S::Power], &[D::Input], &[]),
        Some(PinType::PowerOut) => ElectricalProfile::simple(&[S::Power], &[D::Output], &[]),
        None => return Err(error("CMP060", format!("unknown signal electrical profile {}", repr(value)), location)),
    })
}

/// `_source_reference` from `source_*` properties.
fn source_reference(properties: &IndexMap<String, Scalar>, location: &Location) -> Result<Option<SourceReference>> {
    let fields = ["document", "revision", "location", "url", "checksum"];
    let values: Vec<Option<&Scalar>> = fields.iter().map(|field| properties.get(&format!("source_{field}"))).collect();
    if values.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut texts = Vec::new();
    for (field, value) in fields.iter().zip(values) {
        texts.push(optional_string(value, &format!("source_{field}"), location)?);
    }
    let mut texts = texts.into_iter();
    Ok(Some(SourceReference {
        document: texts.next().flatten(),
        revision: texts.next().flatten(),
        location: texts.next().flatten(),
        url: texts.next().flatten(),
        checksum: texts.next().flatten(),
    }))
}

/// `_compile_device`.
pub fn compile_device(document: &Document, qualified_name: &str) -> Result<DeviceDefinition> {
    let mut properties: IndexMap<String, String> = IndexMap::new();
    let mut raw_properties: IndexMap<String, Scalar> = IndexMap::new();
    let mut pads: IndexMap<String, DevicePadDefinition> = IndexMap::new();
    let mut power_domains: IndexMap<String, PowerDomainDefinition> = IndexMap::new();
    let mut peripherals: IndexMap<String, PeripheralDefinition> = IndexMap::new();
    let mut resources: Vec<String> = Vec::new();
    let mut mux_options: Vec<MuxOption> = Vec::new();
    let mut units: IndexMap<String, FunctionalUnitDefinition> = IndexMap::new();
    let mut groups: IndexMap<String, SignalGroupDefinition> = IndexMap::new();
    let mut mode_groups: IndexMap<String, ModeGroupDefinition> = IndexMap::new();
    let mut pad_sets: IndexMap<String, PadSetDefinition> = IndexMap::new();
    let mut route_rules: Vec<RouteRule> = Vec::new();
    for declaration in &document.declarations {
        match declaration {
            Declaration::DeviceProperty(property) => {
                if properties.contains_key(&property.name) {
                    return Err(error(
                        "CMP054",
                        format!("duplicate device property {}", repr(&property.name)),
                        &property.location,
                    ));
                }
                let Scalar::Str(text) = &property.value else {
                    return Err(error(
                        "CMP055",
                        "device metadata values must be strings or identifiers",
                        &property.location,
                    ));
                };
                properties.insert(property.name.clone(), text.clone());
                raw_properties.insert(property.name.clone(), property.value.clone());
            }
            Declaration::Pad(pad) => {
                let location = &pad.location;
                if pads.contains_key(&pad.name) {
                    return Err(error("CMP073", format!("duplicate device pad {}", repr(&pad.name)), location));
                }
                reject_unknown(
                    pad.attributes.keys(),
                    &[
                        "domains",
                        "directions",
                        "drive_modes",
                        "traits",
                        "power_domain",
                        "unpowered",
                        "voltage_min",
                        "voltage_max",
                        "absolute_min",
                        "absolute_max",
                        "current_max",
                        "emi_role",
                        "rise_time",
                        "fall_time",
                        "slew_rate",
                        "current_peak",
                        "current_rise_time",
                        "current_fall_time",
                        "data_rate",
                        "clock_frequency",
                        "signal_swing",
                        "spread_spectrum",
                        "output_impedance",
                        "open_circuit_swing",
                        "io_supply",
                        "vih",
                        "vil",
                        "voh",
                        "vol",
                        "requires_pull",
                        "internal_pull",
                        "when",
                    ],
                    location,
                )?;
                let profile = electrical_profile(&pad.attributes, location)?;
                let power_domain = optional_string(pad.attributes.get("power_domain"), "pad power_domain", location)?;
                let default = Scalar::Str(UnpoweredBehavior::Unknown.value().to_owned());
                let raw = string_value(
                    pad.attributes.get("unpowered").unwrap_or(&default),
                    "pad unpowered behavior",
                    location,
                )?;
                let Some(unpowered) = UnpoweredBehavior::parse(raw) else {
                    let allowed: Vec<&str> = UnpoweredBehavior::ALL.iter().map(|item| item.value()).collect();
                    return Err(error(
                        "CMP074",
                        format!("unknown unpowered behavior {}; expected: {}", repr(raw), allowed.join(", ")),
                        location,
                    ));
                };
                let when = condition(pad.attributes.get("when"), location)?;
                pads.insert(
                    pad.name.clone(),
                    DevicePadDefinition {
                        name: pad.name.clone(),
                        profile,
                        power_domain,
                        unpowered_behavior: unpowered,
                        when,
                    },
                );
            }
            Declaration::PowerDomain(domain) => {
                let location = &domain.location;
                if power_domains.contains_key(&domain.name) {
                    return Err(error("CMP075", format!("duplicate power domain {}", repr(&domain.name)), location));
                }
                reject_unknown(
                    domain.attributes.keys(),
                    &["supply_pads", "voltage_min", "voltage_max", "requires"],
                    location,
                )?;
                let supply_pads = csv_names(
                    required(&domain.attributes, "supply_pads", location)?,
                    "power-domain supply_pads",
                    location,
                )?;
                let voltage = voltage_range(&domain.attributes, location)?;
                let requires =
                    csv_names(domain.attributes.get("requires").unwrap_or(&empty()), "domain requirements", location)?;
                power_domains.insert(
                    domain.name.clone(),
                    PowerDomainDefinition { name: domain.name.clone(), supply_pads, voltage, requires },
                );
            }
            Declaration::Resource(resource) => {
                if resources.contains(&resource.name) {
                    return Err(error(
                        "CMP056",
                        format!("duplicate device resource {}", repr(&resource.name)),
                        &resource.location,
                    ));
                }
                resources.push(resource.name.clone());
            }
            Declaration::Peripheral(peripheral) => {
                if peripherals.contains_key(&peripheral.name) {
                    return Err(error(
                        "CMP057",
                        format!("duplicate peripheral {}", repr(&peripheral.name)),
                        &peripheral.location,
                    ));
                }
                let mut signals = IndexMap::new();
                for signal in &peripheral.signals {
                    if signals.contains_key(&signal.name) {
                        return Err(error(
                            "CMP058",
                            format!("duplicate peripheral signal {}", repr(&signal.name)),
                            &signal.location,
                        ));
                    }
                    reject_unknown(signal.attributes.keys(), &["required"], &signal.location)?;
                    let required = match signal.attributes.get("required") {
                        None => true,
                        Some(Scalar::Bool(flag)) => *flag,
                        Some(_) => {
                            return Err(error(
                                "CMP059",
                                "signal required property must be true or false",
                                &signal.location,
                            ));
                        }
                    };
                    let profile = profile_for_pin_type(&signal.pin_type, &signal.location)?;
                    signals.insert(
                        signal.name.clone(),
                        PeripheralSignalDefinition { name: signal.name.clone(), profile, required },
                    );
                }
                if signals.is_empty() {
                    return Err(error("CMP061", "peripheral must declare at least one signal", &peripheral.location));
                }
                peripherals.insert(
                    peripheral.name.clone(),
                    PeripheralDefinition { name: peripheral.name.clone(), kind: peripheral.kind.clone(), signals },
                );
            }
            Declaration::Mux(mux) => {
                let location = &mux.location;
                reject_unknown(mux.attributes.keys(), &["selector", "resource", "setting", "when"], location)?;
                let selector = required(&mux.attributes, "selector", location)?;
                let resource = mux.attributes.get("resource");
                let setting = mux.attributes.get("setting");
                let Scalar::Str(selector) = selector else {
                    return Err(error("CMP062", "mux selector must be a string or identifier", location));
                };
                let text = |value: Option<&Scalar>| match value {
                    Some(Scalar::Str(text)) => Ok(Some(text.clone())),
                    None => Ok(None),
                    Some(_) => Err(()),
                };
                let resource =
                    text(resource).map_err(|()| error("CMP063", "mux resource must be an identifier", location))?;
                let setting = text(setting)
                    .map_err(|()| error("CMP064", "mux setting must be a string or identifier", location))?;
                if resource.is_none() != setting.is_none() {
                    return Err(error("CMP065", "mux resource and setting must be specified together", location));
                }
                let when = condition(mux.attributes.get("when"), location)?;
                mux_options.push(MuxOption {
                    pad: mux.pad.clone(),
                    peripheral: mux.peripheral.clone(),
                    signal: mux.signal.clone(),
                    selector: selector.clone(),
                    resource,
                    setting,
                    when,
                });
            }
            Declaration::Unit(unit) => {
                let location = &unit.location;
                if units.contains_key(&unit.name) {
                    return Err(error("CMP088", format!("duplicate functional unit {}", repr(&unit.name)), location));
                }
                let mut raw = unit.attributes.clone();
                let shared = match raw.shift_remove("shared") {
                    None => false,
                    Some(Scalar::Bool(flag)) => flag,
                    Some(_) => return Err(error("CMP089", "unit shared property must be true or false", location)),
                };
                let mut terminals = IndexMap::new();
                for (name, value) in &raw {
                    let pad = string_value(value, "terminal pad", location)?.to_owned();
                    terminals.insert(name.clone(), TerminalBinding { pad, profile: None });
                }
                units.insert(
                    unit.name.clone(),
                    FunctionalUnitDefinition { name: unit.name.clone(), kind: unit.kind.clone(), terminals, shared },
                );
            }
            Declaration::SignalGroup(group) => {
                let location = &group.location;
                if groups.contains_key(&group.name) {
                    return Err(error("CMP090", format!("duplicate signal group {}", repr(&group.name)), location));
                }
                let mut raw = group.attributes.clone();
                let when = condition(raw.shift_remove("when").as_ref(), location)?;
                let mut members = IndexMap::new();
                for (name, value) in &raw {
                    members.insert(name.clone(), string_value(value, "signal-group member", location)?.to_owned());
                }
                groups.insert(
                    group.name.clone(),
                    SignalGroupDefinition {
                        name: group.name.clone(),
                        kind: group.kind.clone(),
                        members,
                        profile: None,
                        when,
                    },
                );
            }
            Declaration::ModeGroup(group) => {
                let location = &group.location;
                if mode_groups.contains_key(&group.name) {
                    return Err(error("CMP091", format!("duplicate mode group {}", repr(&group.name)), location));
                }
                reject_unknown(group.attributes.keys(), &["choices", "default"], location)?;
                let choices = csv_names(required(&group.attributes, "choices", location)?, "mode choices", location)?;
                let default = optional_string(group.attributes.get("default"), "mode default", location)?;
                if let Some(default) = &default
                    && !choices.contains(default)
                {
                    return Err(error(
                        "CMP092",
                        format!("mode default {} is not a declared choice", repr(default)),
                        location,
                    ));
                }
                mode_groups
                    .insert(group.name.clone(), ModeGroupDefinition { name: group.name.clone(), choices, default });
            }
            Declaration::PadSet(pad_set) => {
                let location = &pad_set.location;
                if pad_sets.contains_key(&pad_set.name) {
                    return Err(error("CMP093", format!("duplicate pad set {}", repr(&pad_set.name)), location));
                }
                reject_unknown(pad_set.attributes.keys(), &["pads"], location)?;
                let pads = csv_names(required(&pad_set.attributes, "pads", location)?, "pad set", location)?;
                pad_sets.insert(pad_set.name.clone(), PadSetDefinition { name: pad_set.name.clone(), pads });
            }
            Declaration::RouteRule(rule) => {
                let location = &rule.location;
                reject_unknown(rule.attributes.keys(), &["pad_set", "selector", "parameters", "when"], location)?;
                let pad_set =
                    string_value(required(&rule.attributes, "pad_set", location)?, "route pad_set", location)?
                        .to_owned();
                let kind =
                    string_value(required(&rule.attributes, "selector", location)?, "selector scheme", location)?
                        .to_owned();
                let parameters =
                    key_values(rule.attributes.get("parameters").unwrap_or(&empty()), "selector parameters", location)?;
                let when = condition(rule.attributes.get("when"), location)?;
                route_rules.push(RouteRule {
                    peripheral: rule.peripheral.clone(),
                    signal: rule.signal.clone(),
                    pad_set,
                    selector: SelectorScheme { kind, parameters },
                    when,
                });
            }
            _ => {
                return Err(error(
                    "CMP066",
                    "device files may only contain metadata, pads, power domains, peripherals, resources, and mux options",
                    &document.location,
                ));
            }
        }
    }
    let location = &document.location;
    for mux in &mux_options {
        if !pads.contains_key(&mux.pad) {
            return Err(error("CMP076", format!("mux references unknown device pad {}", repr(&mux.pad)), location));
        }
        let Some(peripheral) = peripherals.get(&mux.peripheral) else {
            return Err(error(
                "CMP067",
                format!("mux references unknown peripheral {}", repr(&mux.peripheral)),
                location,
            ));
        };
        if !peripheral.signals.contains_key(&mux.signal) {
            return Err(error(
                "CMP068",
                format!("mux references unknown signal {}.{}", mux.peripheral, mux.signal),
                location,
            ));
        }
        if let Some(resource) = &mux.resource
            && !resources.contains(resource)
        {
            return Err(error("CMP069", format!("mux references undeclared resource {}", repr(resource)), location));
        }
    }
    for pad in pads.values() {
        for reference in relative_limit_references(Some(&pad.profile)) {
            if !pads.contains_key(&reference) {
                return Err(error(
                    "CMP122",
                    format!("pad {} voltage limit references unknown device pad {}", repr(&pad.name), repr(&reference)),
                    location,
                ));
            }
        }
        for reference in logic_level_references(Some(&pad.profile)) {
            if !pads.contains_key(&reference) {
                return Err(error(
                    "CMP127",
                    format!("pad {} I/O rail references unknown device pad {}", repr(&pad.name), repr(&reference)),
                    location,
                ));
            }
        }
        if let Some(domain) = &pad.power_domain
            && !power_domains.contains_key(domain)
        {
            return Err(error(
                "CMP077",
                format!("pad {} references unknown power domain {}", repr(&pad.name), repr(domain)),
                location,
            ));
        }
    }
    for domain in power_domains.values() {
        let mut unknown: Vec<&String> = domain.supply_pads.iter().filter(|pad| !pads.contains_key(*pad)).collect();
        unknown.sort();
        if let Some(pad) = unknown.first() {
            return Err(error(
                "CMP078",
                format!("power domain {} references unknown supply pad {}", repr(&domain.name), repr(pad)),
                location,
            ));
        }
    }
    for unit in units.values() {
        for terminal in unit.terminals.values() {
            if !pads.contains_key(&terminal.pad) {
                return Err(error(
                    "CMP094",
                    format!("unit {} references unknown pad {}", repr(&unit.name), repr(&terminal.pad)),
                    location,
                ));
            }
        }
    }
    for group in groups.values() {
        let mut unknown: Vec<&String> = group.members.values().filter(|pad| !pads.contains_key(*pad)).collect();
        unknown.sort();
        unknown.dedup();
        if let Some(pad) = unknown.first() {
            return Err(error(
                "CMP095",
                format!("signal group {} references unknown pad {}", repr(&group.name), repr(pad)),
                location,
            ));
        }
        let members: BTreeSet<&str> = group.members.keys().map(String::as_str).collect();
        if group.kind == DIFFERENTIAL_PAIR && members != BTreeSet::from(["negative", "positive"]) {
            return Err(error(
                "CMP096",
                format!("differential group {} requires positive and negative members", repr(&group.name)),
                location,
            ));
        }
    }
    for pad_set in pad_sets.values() {
        let mut unknown: Vec<&String> = pad_set.pads.iter().filter(|pad| !pads.contains_key(*pad)).collect();
        unknown.sort();
        if let Some(pad) = unknown.first() {
            return Err(error(
                "CMP097",
                format!("pad set {} references unknown pad {}", repr(&pad_set.name), repr(pad)),
                location,
            ));
        }
    }
    for route in &route_rules {
        let known =
            peripherals.get(&route.peripheral).is_some_and(|peripheral| peripheral.signals.contains_key(&route.signal));
        if !known {
            return Err(error(
                "CMP098",
                format!("route references unknown signal {}.{}", route.peripheral, route.signal),
                location,
            ));
        }
        if !pad_sets.contains_key(&route.pad_set) {
            return Err(error(
                "CMP099",
                format!("route references unknown pad set {}", repr(&route.pad_set)),
                location,
            ));
        }
    }
    let keys: BTreeSet<(&str, &str, &str)> =
        mux_options.iter().map(|mux| (mux.pad.as_str(), mux.peripheral.as_str(), mux.signal.as_str())).collect();
    if keys.len() != mux_options.len() {
        return Err(error("CMP070", "device contains a duplicate mux option", location));
    }
    let source = source_reference(&raw_properties, location)?;
    Ok(DeviceDefinition {
        name: qualified_name.to_owned(),
        pads,
        peripherals,
        mux_options,
        power_domains,
        units,
        signal_groups: groups,
        mode_groups,
        pad_sets,
        route_rules,
        resources,
        metadata: properties.into_iter().filter(|(key, _)| !key.starts_with("source_")).collect(),
        source,
    })
}

fn is_parallel_group_name(text: &str) -> bool {
    let mut characters = text.chars();
    characters.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && characters.all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// `_compile_part`.
pub fn compile_part(
    document: &Document,
    qualified_name: &str,
    resolve_device: &dyn Fn(&str) -> String,
    devices: &IndexMap<String, DeviceDefinition>,
) -> Result<PartDefinition> {
    let mut properties: IndexMap<String, Scalar> = IndexMap::new();
    let mut pins: IndexMap<String, PackagePinDefinition> = IndexMap::new();
    let mut sim_blocks: Vec<&SimDecl> = Vec::new();
    for declaration in &document.declarations {
        match declaration {
            Declaration::Sim(block) => sim_blocks.push(block),
            Declaration::PartProperty(property) => {
                if properties.contains_key(&property.name) {
                    return Err(error(
                        "CMP042",
                        format!("duplicate part property {}", repr(&property.name)),
                        &property.location,
                    ));
                }
                properties.insert(property.name.clone(), property.value.clone());
            }
            Declaration::Pin(pin) => {
                let location = &pin.location;
                let attributes = &pin.attributes;
                if pins.contains_key(&pin.name) {
                    return Err(error("CMP043", format!("duplicate pin {}", repr(&pin.name)), location));
                }
                reject_unknown(
                    attributes.keys(),
                    &[
                        "number",
                        "domains",
                        "directions",
                        "drive_modes",
                        "traits",
                        "bond",
                        "voltage_min",
                        "voltage_max",
                        "absolute_min",
                        "absolute_max",
                        "current_max",
                        "emi_role",
                        "rise_time",
                        "fall_time",
                        "slew_rate",
                        "current_peak",
                        "current_rise_time",
                        "current_fall_time",
                        "data_rate",
                        "clock_frequency",
                        "signal_swing",
                        "spread_spectrum",
                        "output_impedance",
                        "open_circuit_swing",
                        "passes_to",
                        "io_supply",
                        "vih",
                        "vil",
                        "voh",
                        "vol",
                        "requires_pull",
                        "internal_pull",
                        "connection",
                        "required_net_traits",
                        "parallel_power_group",
                        "when",
                    ],
                    location,
                )?;
                let Scalar::Str(number) = required(attributes, "number", location)? else {
                    return Err(error("CMP044", "pin number must be a string", location));
                };
                let bonds = csv_names(attributes.get("bond").unwrap_or(&empty()), "pin bond", location)?;
                let default = Scalar::Str(ConnectionPolicy::Normal.value().to_owned());
                let policy_text =
                    string_value(attributes.get("connection").unwrap_or(&default), "connection policy", location)?;
                let Some(policy) = ConnectionPolicy::parse(policy_text) else {
                    return Err(error("CMP100", "unknown package-pin connection policy", location));
                };
                let has_profile = [
                    "domains",
                    "directions",
                    "drive_modes",
                    "traits",
                    "voltage_min",
                    "voltage_max",
                    "absolute_min",
                    "absolute_max",
                    "current_max",
                    "emi_role",
                    "rise_time",
                    "fall_time",
                    "slew_rate",
                    "current_peak",
                    "current_rise_time",
                    "current_fall_time",
                    "data_rate",
                    "clock_frequency",
                    "signal_swing",
                    "spread_spectrum",
                    "output_impedance",
                    "open_circuit_swing",
                    "io_supply",
                    "vih",
                    "vil",
                    "voh",
                    "vol",
                    "requires_pull",
                    "internal_pull",
                ]
                .iter()
                .any(|name| attributes.contains_key(*name));
                let profile = if has_profile { Some(electrical_profile(attributes, location)?) } else { None };
                let parallel = attributes.get("parallel_power_group");
                if let Some(parallel) = parallel {
                    let valid = matches!(parallel, Scalar::Str(text) if is_parallel_group_name(text))
                        && profile.as_ref().is_some_and(|profile| {
                            profile.domains == BTreeSet::from([SignalDomain::Power])
                                && profile.directions == BTreeSet::from([Direction::Output])
                        });
                    if !valid {
                        return Err(error(
                            "CMP200",
                            "parallel_power_group requires a named explicit power-only output",
                            location,
                        ));
                    }
                }
                let bond_condition = condition(attributes.get("when"), location)?;
                let mut compiled = Vec::new();
                for bond in &bonds {
                    let (pad, raw) = bond.split_once('@').unwrap_or((bond, ""));
                    let when = if bond.contains('@') {
                        condition(Some(&Scalar::Str(raw.to_owned())), location)?
                    } else {
                        bond_condition.clone()
                    };
                    compiled.push(BondDefinition { pad: pad.to_owned(), when });
                }
                let traits = csv_names(
                    attributes.get("required_net_traits").unwrap_or(&empty()),
                    "required net traits",
                    location,
                )?;
                pins.insert(
                    pin.name.clone(),
                    PackagePinDefinition {
                        name: pin.name.clone(),
                        number: number.clone(),
                        profile,
                        bonds: compiled,
                        connection_policy: policy,
                        required_net_traits: traits.into_iter().collect(),
                        parallel_power_group: match parallel {
                            Some(Scalar::Str(text)) => Some(text.clone()),
                            _ => None,
                        },
                        passes_to: match attributes.get("passes_to") {
                            None => None,
                            Some(Scalar::Str(text)) => Some(text.clone()),
                            Some(_) => {
                                return Err(error("CMP130", "passes_to must name a pin of the same part", location));
                            }
                        },
                    },
                );
            }
            _ => return Err(error("CMP046", "part files may only contain properties and pins", &document.location)),
        }
    }
    let location = &document.location;
    reject_unknown(
        properties.keys(),
        &[
            "category",
            "traits",
            "manufacturer",
            "assembled",
            "footprint",
            "device",
            "source_document",
            "source_revision",
            "source_location",
            "source_url",
            "source_checksum",
            "internal_pad_groups",
            "dc_power_path",
            "model",
            "model_sha256",
            "model_license",
            "model_redistributable",
            "height",
            SWITCHING_FREQUENCY,
            "switching_frequency_min",
            "switching_frequency_max",
            "topology",
            "shielding",
            "esl",
            "esr",
            "self_resonance",
            "output_capacitance",
            "external_cable",
            "cable_shielded",
            "cable_common_mode_impedance",
            "common_mode_impedance",
            "common_mode_impedance_frequency",
            PART_RATED_POWER,
            PART_RATED_VOLTAGE,
            crate::tolerance::TEMPCO,
            crate::tolerance::TEMPCO2,
        ],
        location,
    )?;
    let default_category = Scalar::Str("component.generic".to_owned());
    let category =
        string_value(properties.get("category").unwrap_or(&default_category), "part category", location)?.to_owned();
    let traits = csv_names(properties.get("traits").unwrap_or(&empty()), "part traits", location)?;
    let manufacturer = match properties.get("manufacturer") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP048", "part manufacturer must be a string", location)),
    };
    let assembled = match properties.get("assembled") {
        None => true,
        Some(Scalar::Bool(flag)) => *flag,
        Some(_) => return Err(error("CMP048", "part assembled must be a boolean", location)),
    };
    let footprint = match properties.get("footprint") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP049", "part footprint must be a string", location)),
    };
    let device = match properties.get("device") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP071", "part device must be an identifier", location)),
    };
    let resolved_device = device.as_deref().filter(|name| !name.is_empty()).map(resolve_device);
    let device_definition = devices.get(resolved_device.as_deref().unwrap_or(""));
    for pin in pins.values() {
        if resolved_device.is_some() && pin.bonds.is_empty() && pin.connection_policy != ConnectionPolicy::DoNotConnect
        {
            return Err(error("CMP079", format!("device-backed pin {} must declare bond", repr(&pin.name)), location));
        }
        if resolved_device.is_none()
            && pin.profile.is_none()
            && !matches!(pin.connection_policy, ConnectionPolicy::DoNotConnect | ConnectionPolicy::Optional)
        {
            return Err(error(
                "CMP080",
                format!("standalone pin {} must declare an electrical profile", repr(&pin.name)),
                location,
            ));
        }
        if let Some(device) = device_definition {
            let mut unknown: Vec<&String> =
                pin.bonds.iter().map(|bond| &bond.pad).filter(|pad| !device.pads.contains_key(*pad)).collect();
            unknown.sort();
            if let Some(pad) = unknown.first() {
                return Err(error(
                    "CMP081",
                    format!("pin {} bonds unknown device pad {}", repr(&pin.name), repr(pad)),
                    location,
                ));
            }
        }
        let unknown_reference = |reference: &String| {
            let known = pins.contains_key(reference)
                || device_definition.is_some_and(|device| device.pads.contains_key(reference));
            !known && (resolved_device.is_none() || device_definition.is_some())
        };
        for reference in relative_limit_references(pin.profile.as_ref()) {
            if unknown_reference(&reference) {
                return Err(error(
                    "CMP122",
                    format!(
                        "pin {} voltage limit references unknown pin or device pad {}",
                        repr(&pin.name),
                        repr(&reference)
                    ),
                    location,
                ));
            }
        }
        for reference in logic_level_references(pin.profile.as_ref()) {
            if unknown_reference(&reference) {
                return Err(error(
                    "CMP127",
                    format!(
                        "pin {} I/O rail references unknown pin or device pad {}",
                        repr(&pin.name),
                        repr(&reference)
                    ),
                    location,
                ));
            }
        }
    }
    validate_passes_to(&pins, location)?;
    if pins.is_empty() {
        return Err(error("CMP050", "part must declare at least one pin", location));
    }
    let numbers: Vec<String> = pins.values().map(|pin| pin.number.clone()).collect();
    let unique: BTreeSet<&String> = numbers.iter().collect();
    if unique.len() != numbers.len() {
        return Err(error("CMP087", "part contains duplicate physical pin numbers", location));
    }
    let raw_groups = match properties.get("internal_pad_groups") {
        None => String::new(),
        Some(Scalar::Str(text)) => text.clone(),
        Some(_) => return Err(error("CMP088", "internal_pad_groups must be a quoted string", location)),
    };
    let groups = if raw_groups.is_empty() {
        Vec::new()
    } else {
        let mut groups = Vec::new();
        for value in raw_groups.split(';') {
            let numbers: Vec<String> =
                value.replace(',', " ").split(python_isspace).filter(|n| !n.is_empty()).map(str::to_owned).collect();
            groups.push(InternalPadGroup::new(numbers).map_err(|message| error("CMP088", message, location))?);
        }
        validate_internal_pad_groups(groups, &numbers).map_err(|message| error("CMP088", message, location))?
    };
    let dc_power_path = csv_names(properties.get("dc_power_path").unwrap_or(&empty()), "dc_power_path", location)?;
    let mut part = PartDefinition::new(qualified_name, pins);
    part.device = resolved_device;
    part.dc_power_path = dc_power_path;
    part.validate_dc_power_path().map_err(|message| error("CMP201", message, location))?;
    part.category = category;
    part.traits = traits.into_iter().collect();
    part.footprints = footprint.into_iter().collect();
    part.manufacturer = manufacturer;
    part.assembled = assembled;
    part.source = source_reference(&properties, location)?;
    part.internal_pad_groups = groups;
    part.emi = part_emi(&properties, location)?;
    part.sim = crate::simulation::part_models(&sim_blocks, &part.pins, qualified_name)?;
    match properties.get("model") {
        None => {}
        Some(Scalar::Str(path)) if copper_physical::model3d::FootprintModel::storable(path) => {
            part.metadata.insert(PART_MODEL_KEY.to_owned(), path.clone());
            part.metadata.insert(PART_MODEL_SOURCE_KEY.to_owned(), location.filename.to_string());
        }
        Some(_) => return Err(error("CMP208", "part model must be a one-line file path string", location)),
    }
    url_model_fields(&mut part.metadata, &properties, location)?;
    if let Some(height) = properties.get("height") {
        let nm = height_nm(height).map_err(|reason| error("CMP209", format!("part height {reason}"), location))?;
        part.metadata.insert(PART_HEIGHT_KEY.to_owned(), nm.to_string());
    }
    // Stress ratings of a two-terminal part, judged only against simulation results.
    for (key, dimension) in [(PART_RATED_POWER, Dimension::Power), (PART_RATED_VOLTAGE, Dimension::Voltage)] {
        let Some(value) = properties.get(key) else { continue };
        let rating = positive_quantity("CMP213", value, dimension, key, location)?;
        if part.pins.len() != 2 {
            return Err(error(
                "CMP213",
                format!("{key} rates a two-terminal part; {} has {} pins", repr(qualified_name), part.pins.len()),
                location,
            ));
        }
        part.metadata.insert(key.to_owned(), rating.to_string());
    }
    // The temperature coefficients every component of a resistor, capacitor or inductor part takes
    // unless it declares its own (SIM111).
    let tempcos = crate::tolerance::part_tempcos(&properties, location)?;
    if !tempcos.is_empty() {
        let refuse = |reason: String| {
            error("SIM111", format!("part {} declares a tempco, but {reason}", repr(qualified_name)), location)
        };
        if part.pins.len() != 2 {
            return Err(refuse(format!(
                "it has {} pins; a part tempco belongs to a two-terminal resistor, capacitor or inductor",
                part.pins.len()
            )));
        }
        if !part.sim.is_empty() {
            return Err(refuse(
                "it simulates with its sim blocks; tempco applies to resistors, capacitors and inductors".to_owned(),
            ));
        }
        for (key, value) in tempcos {
            part.metadata.insert(key, value);
        }
    }
    Ok(part)
}

/// `PartDefinition.metadata` key of a two-terminal part's power rating (`rated_power`): the power it may
/// dissipate continuously.
pub const PART_RATED_POWER: &str = "rated_power";
/// `PartDefinition.metadata` key of a two-terminal part's voltage rating (`rated_voltage`): the largest voltage
/// across its terminals, either polarity.
pub const PART_RATED_VOLTAGE: &str = "rated_voltage";

/// `passes_to` (`CMP130`): the named pin exists, is another pin, the part has more than two pins, and both
/// directions of a declared pair agree. A pin may be the target of one pin only.
fn validate_passes_to(pins: &IndexMap<String, PackagePinDefinition>, location: &Location) -> Result<()> {
    let mut targeted: BTreeMap<&str, &str> = BTreeMap::new();
    for pin in pins.values() {
        let Some(target) = &pin.passes_to else { continue };
        if pins.len() <= 2 {
            return Err(error(
                "CMP130",
                format!("pin {} declares passes_to, which is for parts with more than two pins", repr(&pin.name)),
                location,
            ));
        }
        let Some(other) = pins.get(target) else {
            return Err(error(
                "CMP130",
                format!("pin {} passes_to unknown pin {}", repr(&pin.name), repr(target)),
                location,
            ));
        };
        if other.name == pin.name {
            return Err(error("CMP130", format!("pin {} passes_to itself", repr(&pin.name)), location));
        }
        if let Some(back) = &other.passes_to
            && *back != pin.name
        {
            return Err(error(
                "CMP130",
                format!(
                    "pin {} passes_to {} but {} passes_to {}; a declared pair must agree in both directions",
                    repr(&pin.name),
                    repr(target),
                    repr(target),
                    repr(back)
                ),
                location,
            ));
        }
        if targeted.insert(target.as_str(), pin.name.as_str()).is_some() {
            return Err(error(
                "CMP130",
                format!("pin {} is the target of more than one passes_to", repr(target)),
                location,
            ));
        }
    }
    Ok(())
}

/// `model_sha256`, `model_license` and `model_redistributable`: required and
/// allowed only with an `https://` model (see `remote_models`).
fn url_model_fields(
    metadata: &mut IndexMap<String, String>,
    properties: &IndexMap<String, Scalar>,
    location: &Location,
) -> Result<()> {
    let url = metadata.get(PART_MODEL_KEY).filter(|path| crate::remote_models::is_url(path)).cloned();
    let fields = ["model_sha256", "model_license", "model_redistributable"];
    let Some(url) = url else {
        if let Some(field) = fields.iter().find(|field| properties.contains_key(**field)) {
            return Err(error("CMP210", format!("part {field} applies only to an https:// model URL"), location));
        }
        return Ok(());
    };
    if !url.starts_with("https://") {
        return Err(error("CMP210", "part model URL must use https://", location));
    }
    if crate::remote_models::url_extension(&url).is_none() {
        return Err(error("CMP210", "part model URL must name a .step, .stp, .wrl or .vrml file", location));
    }
    let sha256 = match properties.get("model_sha256") {
        Some(Scalar::Str(text)) => crate::remote_models::normalized_sha256(text),
        _ => None,
    };
    let Some(sha256) = sha256 else {
        return Err(error(
            "CMP210",
            "a part model URL needs model_sha256 = \"<64 hex digits>\" (the file's SHA-256)",
            location,
        ));
    };
    metadata.insert(PART_MODEL_SHA256_KEY.to_owned(), sha256);
    match properties.get("model_license") {
        None => {}
        Some(Scalar::Str(text)) if !text.trim().is_empty() && !text.contains(['\n', '\r']) => {
            metadata.insert(PART_MODEL_LICENSE_KEY.to_owned(), text.clone());
        }
        Some(_) => return Err(error("CMP210", "part model_license must be a one-line string", location)),
    }
    match properties.get("model_redistributable") {
        None => {}
        Some(Scalar::Bool(value)) => {
            metadata.insert(PART_MODEL_REDISTRIBUTABLE_KEY.to_owned(), value.to_string());
        }
        Some(_) => return Err(error("CMP210", "part model_redistributable must be true or false", location)),
    }
    Ok(())
}

/// `PartDefinition.metadata` key holding the part's `model` path.
pub const PART_MODEL_KEY: &str = "model_3d";
/// `PartDefinition.metadata` key holding a model URL's `model_sha256`.
pub const PART_MODEL_SHA256_KEY: &str = "model_3d_sha256";
/// `PartDefinition.metadata` key holding a model URL's `model_license` note.
pub const PART_MODEL_LICENSE_KEY: &str = "model_3d_license";
/// `PartDefinition.metadata` key: `true` when the URL model may be redistributed.
pub const PART_MODEL_REDISTRIBUTABLE_KEY: &str = "model_3d_redistributable";
/// `PartDefinition.metadata` key holding the file that declared the part, which `model` is relative to.
pub const PART_MODEL_SOURCE_KEY: &str = "model_3d_source";
/// `PartDefinition.metadata` key holding the part's `height` in nanometres.
pub const PART_HEIGHT_KEY: &str = "height_nm";

/// A positive exact body height, as nanometres.
fn height_nm(value: &Scalar) -> std::result::Result<i64, String> {
    let Scalar::Quantity { value, unit } = value else { return Err("must be a typed length".to_owned()) };
    let number = Decimal::parse(value).map_err(|failure| failure.to_string())?;
    let quantity =
        Quantity::of(Dimension::Length, &number, unit).map_err(|failure| format!("must be a length ({failure})"))?;
    let nm = quantity.base_value().mul(&Decimal::from_i64(1_000_000_000)).map_err(|failure| failure.to_string())?;
    if !nm.is_integral() || nm <= Decimal::zero() {
        return Err("must be a positive whole number of nanometres".to_owned());
    }
    nm.to_i64().filter(|nm| *nm <= copper_physical::MAX_COORDINATE).ok_or_else(|| "is out of range".to_owned())
}

/// `_component`.
pub fn component(declaration: &ComponentDecl, part: &str) -> Result<ComponentInstance> {
    let location = &declaration.location;
    let attributes = &declaration.attributes;
    reject_unknown(
        attributes.keys(),
        &[
            "value",
            "footprint",
            "modes",
            "role",
            "decouples",
            SWITCHING_FREQUENCY,
            LOAD_CURRENT,
            CAPACITANCE_AT_BIAS,
            crate::tolerance::TOLERANCE,
            crate::tolerance::MATCH,
            crate::tolerance::MATCH_TOLERANCE,
            crate::tolerance::TEMPCO,
            crate::tolerance::TEMPCO2,
        ],
        location,
    )?;
    let value = match attributes.get("value") {
        Some(raw @ Scalar::Quantity { .. }) => Some(ComponentValue::Quantity(quantity(raw, location)?)),
        Some(Scalar::Str(text)) => Some(ComponentValue::Text(text.clone())),
        None => None,
        Some(_) => return Err(error("CMP004", "component value must be a quantity or string", location)),
    };
    let footprint = match attributes.get("footprint") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP005", "component footprint must be a string", location)),
    };
    let modes = key_values(attributes.get("modes").unwrap_or(&empty()), "component modes", location)?;
    let role = attributes.get("role");
    let target = attributes.get("decouples");
    let mut properties = IndexMap::new();
    if role.is_some() || target.is_some() {
        let (Some(Scalar::Str(role)), Some(Scalar::Str(target))) = (role, target) else {
            return Err(error(
                "CMP005",
                "decoupling requires role = decoupling and decouples = COMPONENT.PIN",
                location,
            ));
        };
        if role != "decoupling" {
            return Err(error(
                "CMP005",
                "decoupling requires role = decoupling and decouples = COMPONENT.PIN",
                location,
            ));
        }
        Endpoint::parse(target).map_err(|message| error("CMP005", message, location))?;
        properties.insert("role".to_owned(), role.clone());
        properties.insert("decouples".to_owned(), target.clone());
    }
    if let Some(frequency) = attributes.get(SWITCHING_FREQUENCY) {
        let frequency = emi_quantity(frequency, Dimension::Frequency, SWITCHING_FREQUENCY, location)?;
        properties.insert(SWITCHING_FREQUENCY.to_owned(), frequency.to_string());
    }
    if let Some(current) = attributes.get(LOAD_CURRENT) {
        let current = emi_quantity_coded("CMP133", current, Dimension::Current, LOAD_CURRENT, location)?;
        properties.insert(LOAD_CURRENT.to_owned(), current.to_string());
    }
    if let Some(capacitance) = attributes.get(CAPACITANCE_AT_BIAS) {
        let capacitance =
            emi_quantity_coded("CMP133", capacitance, Dimension::Capacitance, CAPACITANCE_AT_BIAS, location)?;
        match &value {
            Some(ComponentValue::Quantity(value)) if value.dimension() == Dimension::Capacitance => {
                if capacitance.base_value() > value.base_value() {
                    return Err(error(
                        "CMP133",
                        format!(
                            "{CAPACITANCE_AT_BIAS} {capacitance} exceeds the component value {value}; DC bias only lowers the capacitance"
                        ),
                        location,
                    ));
                }
            }
            _ => {
                return Err(error(
                    "CMP133",
                    format!("{CAPACITANCE_AT_BIAS} needs the component to declare a capacitance as its value"),
                    location,
                ));
            }
        }
        properties.insert(CAPACITANCE_AT_BIAS.to_owned(), capacitance.to_string());
    }
    properties.extend(crate::tolerance::component_properties(attributes, location)?);
    Ok(ComponentInstance {
        reference: declaration.reference.clone(),
        part: part.to_owned(),
        value,
        footprint,
        properties,
        modes,
    })
}

/// `_no_connects`.
pub fn no_connects(declaration: &NoConnectDecl) -> Result<Vec<NoConnect>> {
    reject_unknown(declaration.attributes.keys(), &["reason"], &declaration.location)?;
    let reason = match declaration.attributes.get("reason") {
        None => None,
        Some(Scalar::Str(text)) if !text.chars().all(python_isspace) => Some(text.clone()),
        Some(_) => return Err(error("CMP124", "no_connect reason must be a non-empty string", &declaration.location)),
    };
    let mut result = Vec::new();
    for (index, text) in declaration.endpoints.iter().enumerate() {
        let location = declaration.endpoint_locations.get(index).unwrap_or(&declaration.location);
        let endpoint = Endpoint::parse(text).map_err(|message| error("CMP125", message, location))?;
        if endpoint.component == "port" {
            return Err(error(
                "CMP125",
                "no_connect cannot target a module boundary port; every port must be on an internal net",
                location,
            ));
        }
        result.push(NoConnect { endpoint, reason: reason.clone() });
    }
    Ok(result)
}

/// `_supply`.
pub fn supply(declaration: &NamedBlock) -> Result<Supply> {
    let location = &declaration.location;
    let attributes = &declaration.attributes;
    reject_unknown(
        attributes.keys(),
        &["voltage", "net", "source", "external", "current_max", "current_peak_max", LOAD_CURRENT],
        location,
    )?;
    let voltage = quantity(required(attributes, "voltage", location)?, location)?;
    if !is_voltage(&voltage) {
        return Err(error("CMP006", "supply voltage must use V or mV", location));
    }
    let net = match attributes.get("net") {
        None => declaration.name.clone(),
        Some(Scalar::Str(text)) => text.clone(),
        Some(_) => return Err(error("CMP007", "supply net must be a net name", location)),
    };
    let source = match attributes.get("source") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP008", "supply source must be an endpoint", location)),
    };
    let externally_driven = match attributes.get("external") {
        None => false,
        Some(Scalar::Bool(flag)) => *flag,
        Some(_) => return Err(error("CMP009", "supply external property must be true or false", location)),
    };
    let source =
        source.map(|text| Endpoint::parse(&text).map_err(|message| error("CMP008", message, location))).transpose()?;
    let budget = |key: &str| -> Result<Option<Quantity>> {
        attributes
            .get(key)
            .map(|value| positive_quantity("CMP213", value, Dimension::Current, key, location))
            .transpose()
    };
    let current_max = budget("current_max")?;
    let current_peak_max = budget("current_peak_max")?;
    if let (Some(mean), Some(peak)) = (&current_max, &current_peak_max)
        && peak.base_value() < mean.base_value()
    {
        return Err(error("CMP213", format!("current_peak_max {peak} is below current_max {mean}"), location));
    }
    let load_current = budget(LOAD_CURRENT)?;
    if let (Some(load), Some(mean)) = (&load_current, &current_max)
        && load.base_value() > mean.base_value()
    {
        return Err(error("CMP213", format!("load_current {load} is above current_max {mean}"), location));
    }
    Ok(Supply {
        name: declaration.name.clone(),
        voltage,
        net,
        source,
        externally_driven,
        current_max,
        current_peak_max,
        load_current,
    })
}

/// A positive quantity of `dimension` (a rating or budget) under error `code`.
fn positive_quantity(
    code: &str,
    value: &Scalar,
    dimension: Dimension,
    label: &str,
    location: &Location,
) -> Result<Quantity> {
    let usage = || {
        let units: Vec<&str> = dimension.units().iter().map(|(name, _)| *name).collect();
        error(code, format!("{label} must be a positive {} in {}", dimension.name(), units.join(" or ")), location)
    };
    // The unit decides the dimension here (a power in W is no general board quantity).
    let Scalar::Quantity { value, unit } = value else { return Err(usage()) };
    if !dimension.units().iter().any(|(name, _)| name == unit) {
        return Err(usage());
    }
    let compiled = quantity_of(dimension, value, unit);
    if compiled.base_value().is_zero() || compiled.base_value().is_negative() {
        return Err(usage());
    }
    Ok(compiled)
}

/// `_interface`.
pub fn interface(declaration: &InterfaceDecl) -> Result<Interface> {
    let location = &declaration.location;
    let type_name =
        if declaration.kind.contains('.') { declaration.kind.clone() } else { format!("std.{}", declaration.kind) };
    let mut signals = IndexMap::new();
    for (name, value) in &declaration.attributes {
        if name == "pullup" {
            continue;
        }
        let Scalar::Str(net) = value else {
            return Err(error("CMP011", format!("interface signal {name} must be a net name"), location));
        };
        signals.insert(name.clone(), net.clone());
    }
    if type_name == "std.i2c" && !(signals.contains_key("sda") && signals.contains_key("scl")) {
        return Err(error("CMP011", "std.i2c requires sda and scl net mappings", location));
    }
    let pullup_supply = match declaration.attributes.get("pullup") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP012", "I2C pullup must be a supply name", location)),
    };
    let mut bindings = IndexMap::new();
    for binding in &declaration.bindings {
        bindings.insert(binding.component.clone(), binding.signals.clone());
    }
    Ok(Interface { name: declaration.name.clone(), type_name, signals, bindings, pullup_supply })
}

const BREAKOUT_RELAXES: [(&str, &str); 3] =
    [("breakout_width", "width"), ("breakout_gap", "pair_gap"), ("breakout_clearance", "clearance")];

fn parameter_length(value: Option<&ParameterValue>) -> Option<&Quantity> {
    match value {
        Some(ParameterValue::Quantity(quantity)) if is_length(quantity) => Some(quantity),
        _ => None,
    }
}

/// `_positive_length`.
fn positive_length<'a>(
    parameters: &'a IndexMap<String, ParameterValue>,
    name: &str,
    label: &str,
    location: &Location,
) -> Result<Option<&'a Quantity>> {
    let Some(value) = parameters.get(name) else { return Ok(None) };
    let code = if label == "routing" { "CMP110" } else { "CMP111" };
    let Some(length) = parameter_length(Some(value)) else {
        return Err(error(code, format!("{label} parameter {} must be a length", repr(name)), location));
    };
    if *length.base_value() <= Decimal::zero() {
        return Err(error(code, format!("{label} parameter {} must be positive", repr(name)), location));
    }
    Ok(Some(length))
}

fn number_value(value: &ParameterValue) -> Option<f64> {
    match value {
        ParameterValue::Int(number) => number.to_string().parse().ok(),
        ParameterValue::Float(number) => Some(*number),
        _ => None,
    }
}

fn blank(text: &str) -> bool {
    text.chars().all(python_isspace)
}

fn validate_routing(declaration: &ConstraintDecl, parameters: &IndexMap<String, ParameterValue>) -> Result<()> {
    let location = &declaration.location;
    let target = parameters.get("target_single_ended_ohms");
    if let Some(target) = target {
        let valid = matches!(target, ParameterValue::Int(number) if *number > 0.into());
        if !valid {
            return Err(error(
                "CMP110",
                "routing parameter 'target_single_ended_ohms' must be a positive integer",
                location,
            ));
        }
    }
    if let Some(tolerance) = parameters.get("impedance_tolerance_percent") {
        let valid = number_value(tolerance).is_some_and(|value| 0.0 < value && value < 100.0);
        if !valid {
            return Err(error(
                "CMP110",
                "routing parameter 'impedance_tolerance_percent' must be a number greater than 0 and below 100",
                location,
            ));
        }
        if !parameters.contains_key("target_impedance_ohms") && target.is_none() {
            return Err(error(
                "CMP110",
                "'impedance_tolerance_percent' requires 'target_impedance_ohms' or 'target_single_ended_ohms'",
                location,
            ));
        }
    }
    if let Some(group) = parameters.get("layer_group")
        && !matches!(group, ParameterValue::Text(text) if !blank(text))
    {
        return Err(error("CMP110", "routing parameter 'layer_group' must be a nonempty name", location));
    }
    let breakout_length = positive_length(parameters, "breakout_length", "routing", location)?;
    let relaxed: Vec<(&str, &str)> =
        BREAKOUT_RELAXES.iter().copied().filter(|(name, _)| parameters.contains_key(*name)).collect();
    for (name, base_name) in &relaxed {
        let value = positive_length(parameters, name, "routing", location)?.expect("present");
        let base = parameters.get(*base_name);
        if *name == "breakout_gap" && base.is_none() {
            return Err(error("CMP110", "'breakout_gap' requires a differential 'pair_gap'", location));
        }
        if let Some(base) = parameter_length(base)
            && value.base_value() > base.base_value()
        {
            return Err(error(
                "CMP110",
                format!("'{name}' may only relax '{base_name}', never tighten it ({name} exceeds {base_name})"),
                location,
            ));
        }
    }
    if !relaxed.is_empty() && breakout_length.is_none() {
        return Err(error("CMP110", "breakout properties require a positive 'breakout_length'", location));
    }
    if breakout_length.is_some() && relaxed.is_empty() {
        return Err(error(
            "CMP110",
            "'breakout_length' requires 'breakout_width', 'breakout_gap' or 'breakout_clearance'",
            location,
        ));
    }
    let style = parameters.get("tuning_style");
    let serpentine = matches!(style, Some(ParameterValue::Text(text)) if text == "serpentine");
    if let Some(style) = style
        && !matches!(style, ParameterValue::Text(text) if text == "bumps" || text == "serpentine")
    {
        return Err(error("CMP110", "routing parameter 'tuning_style' must be \"bumps\" or \"serpentine\"", location));
    }
    if positive_length(parameters, "tuning_spacing", "routing", location)?.is_some() && !serpentine {
        return Err(error("CMP110", "'tuning_spacing' requires tuning_style = \"serpentine\"", location));
    }
    let corner = parameters.get("corner_style");
    let arc = matches!(corner, Some(ParameterValue::Text(text)) if text == "arc");
    if let Some(corner) = corner
        && !matches!(corner, ParameterValue::Text(text) if text == "octilinear" || text == "arc")
    {
        return Err(error("CMP110", "routing parameter 'corner_style' must be \"octilinear\" or \"arc\"", location));
    }
    if positive_length(parameters, "corner_radius", "routing", location)?.is_some() && !arc {
        return Err(error("CMP110", "'corner_radius' requires corner_style = \"arc\"", location));
    }
    let fence = positive_length(parameters, "via_fence_pitch", "routing", location)?.is_some();
    if positive_length(parameters, "via_fence_gap", "routing", location)?.is_some() && !fence {
        return Err(error("CMP110", "'via_fence_gap' requires 'via_fence_pitch'", location));
    }
    if arc && parameters.contains_key("tuning_group") {
        return Err(error("CMP110", "'tuning_group' requires corner_style = \"octilinear\"", location));
    }
    if let Some(group) = parameters.get("tuning_group") {
        if !matches!(group, ParameterValue::Text(text) if !blank(text)) {
            return Err(error("CMP110", "routing parameter 'tuning_group' must be a nonempty name", location));
        }
        let general = match parameters.get("kind") {
            None => true,
            Some(ParameterValue::Text(text)) => text == "general",
            Some(_) => false,
        };
        if general {
            return Err(error("CMP110", "'tuning_group' requires a critical routing kind", location));
        }
    }
    Ok(())
}

fn validate_length_match(declaration: &ConstraintDecl, parameters: &IndexMap<String, ParameterValue>) -> Result<()> {
    let location = &declaration.location;
    if declaration.targets.len() < 2 {
        return Err(error("CMP111", "length_match requires at least two nets", location));
    }
    let mut duplicates: Vec<&String> = declaration
        .targets
        .iter()
        .filter(|target| declaration.targets.iter().filter(|other| other == target).count() > 1)
        .collect();
    duplicates.sort();
    if let Some(name) = duplicates.first() {
        return Err(error("CMP111", format!("length_match lists net {} more than once", repr(name)), location));
    }
    if let Some(pin) = declaration.targets.iter().find(|target| target.contains('.')) {
        return Err(error("CMP111", format!("length_match targets must be nets, not pins ({})", repr(pin)), location));
    }
    if !parameters.contains_key("max_skew") {
        return Err(error("CMP111", "length_match requires 'max_skew'", location));
    }
    positive_length(parameters, "max_skew", "length_match", location)?;
    Ok(())
}

fn validate_courtyard_gap(
    declaration: &ConstraintDecl,
    parameters: &IndexMap<String, ParameterValue>,
    mode: ConstraintMode,
) -> Result<()> {
    let location = &declaration.location;
    if !matches!(mode, ConstraintMode::Require | ConstraintMode::External) {
        return Err(error("CMP123", "courtyard_gap is a hard minimum; mode must be require or external", location));
    }
    if declaration.targets.is_empty() || declaration.targets.iter().any(|target| target.contains('.')) {
        return Err(error("CMP123", "courtyard_gap requires component targets, not pins", location));
    }
    let standalone = declaration.kind == ConstraintKind::CourtyardGap.value();
    let name = if standalone { "additional" } else { "courtyard_gap" };
    if standalone && (parameters.len() != 1 || !parameters.contains_key(name)) {
        return Err(error("CMP123", "courtyard_gap requires only the 'additional' parameter", location));
    }
    let Some(value) = parameter_length(parameters.get(name)) else {
        return Err(error(
            "CMP123",
            format!("courtyard_gap parameter {} must be a nonnegative length", repr(name)),
            location,
        ));
    };
    let millimetres = value.in_unit("mm").expect("lengths convert to mm");
    let nanometres = millimetres.mul(&Decimal::from_i64(1_000_000)).expect("within the context");
    if nanometres < Decimal::zero() || nanometres != nanometres.to_integral_value(Rounding::HalfEven) {
        return Err(error(
            "CMP123",
            format!("courtyard_gap parameter {} must be nonnegative exact integer nanometres", repr(name)),
            location,
        ));
    }
    Ok(())
}

/// `hole_clearance` and `pad_clearance`: one component, a positive length and a reason.
fn validate_component_clearance(
    kind: ConstraintKind,
    declaration: &ConstraintDecl,
    parameters: &IndexMap<String, ParameterValue>,
) -> Result<()> {
    let (code, name) = (constraint_parameter_code(kind), kind.value());
    let location = &declaration.location;
    if declaration.targets.len() != 1 {
        return Err(error(code, format!("{name} requires exactly one component"), location));
    }
    if declaration.targets[0].contains('.') {
        return Err(error(
            code,
            format!("{name} targets a component, not a pin ({})", repr(&declaration.targets[0])),
            location,
        ));
    }
    let Some(clearance) = parameters.get("clearance") else {
        return Err(error(code, format!("{name} requires 'clearance'"), location));
    };
    if !parameter_length(Some(clearance)).is_some_and(|length| *length.base_value() > Decimal::zero()) {
        return Err(error(code, format!("{name} parameter 'clearance' must be a positive length"), location));
    }
    let Some(reason) = parameters.get("reason") else {
        return Err(error(code, format!("{name} requires 'reason'"), location));
    };
    if !matches!(reason, ParameterValue::Text(text) if !blank(text)) {
        return Err(error(code, format!("{name} parameter 'reason' must be a nonempty string"), location));
    }
    Ok(())
}

/// `emission`: connector components, a limit `standard`, an optional `cable_length` (`CMP131`).
fn validate_emission(declaration: &ConstraintDecl, parameters: &IndexMap<String, ParameterValue>) -> Result<()> {
    let location = &declaration.location;
    if let Some(target) = declaration.targets.iter().find(|target| target.contains('.')) {
        return Err(error(
            "CMP131",
            format!("emission targets connector components, not pins ({})", repr(target)),
            location,
        ));
    }
    match parameters.get("standard") {
        Some(ParameterValue::Text(standard)) if EMISSION_STANDARDS.contains(&standard.as_str()) => {}
        Some(_) => {
            return Err(error(
                "CMP131",
                format!("emission parameter 'standard' must be one of: {}", EMISSION_STANDARDS.join(", ")),
                location,
            ));
        }
        None => return Err(error("CMP131", "emission requires 'standard'", location)),
    }
    if let Some(length) = parameters.get("cable_length")
        && !parameter_length(Some(length)).is_some_and(|length| *length.base_value() > Decimal::zero())
    {
        return Err(error("CMP131", "emission parameter 'cable_length' must be a positive length", location));
    }
    Ok(())
}

/// `emi_accept`: one component or `component.pin`, with `code` and `reason` (`CMP132`).
fn validate_emi_accept(declaration: &ConstraintDecl, parameters: &IndexMap<String, ParameterValue>) -> Result<()> {
    let location = &declaration.location;
    if declaration.targets.len() != 1 {
        return Err(error("CMP132", "emi_accept requires exactly one component or component.pin target", location));
    }
    for name in ["code", "reason"] {
        match parameters.get(name) {
            Some(ParameterValue::Text(text)) if !blank(text) => {}
            Some(_) => {
                let message = format!("emi_accept parameter {} must be a nonempty string", repr(name));
                return Err(error("CMP132", message, location));
            }
            None => return Err(error("CMP132", format!("emi_accept requires {}", repr(name)), location)),
        }
    }
    Ok(())
}

/// The code of a constraint kind's parameter errors: its own where it has one, `CMP134` otherwise.
pub fn constraint_parameter_code(kind: ConstraintKind) -> &'static str {
    match kind {
        ConstraintKind::Routing => "CMP110",
        ConstraintKind::LengthMatch => "CMP111",
        ConstraintKind::HoleClearance => "CMP112",
        ConstraintKind::PadClearance => "CMP135",
        ConstraintKind::CourtyardGap => "CMP123",
        ConstraintKind::Antenna => crate::antenna::CODE,
        ConstraintKind::Emission => "CMP131",
        ConstraintKind::EmiAccept => "CMP132",
        _ => "CMP134",
    }
}

/// A parameter the kind does not read is an error, never silently ignored: `layers` on a routing rule would
/// otherwise leave the rule without its layer restriction. The hint names the closest accepted name, or all of
/// them.
fn reject_unknown_parameters(
    kind: ConstraintKind,
    parameters: &IndexMap<String, ParameterValue>,
    location: &Location,
) -> Result<()> {
    let Some(known) = kind.parameters() else { return Ok(()) };
    let mut unknown: Vec<&String> = parameters.keys().filter(|name| !known.contains(&name.as_str())).collect();
    unknown.sort();
    let Some(name) = unknown.first() else { return Ok(()) };
    let mut sorted: Vec<&str> = known.to_vec();
    sorted.sort_unstable();
    let mut failure =
        error(constraint_parameter_code(kind), format!("unknown {} parameter {}", kind.value(), repr(name)), location);
    failure.hint = Some(match close_matches(name, &sorted, 1, 0.6).into_iter().next() {
        Some(word) => format!("did you mean {}?", repr(&word)),
        None => format!("{} accepts {} and {}", kind.value(), sorted.join(", "), CONSTRAINT_METADATA.join(", ")),
    });
    Err(failure)
}

/// `_constraint`.
pub fn constraint(declaration: &ConstraintDecl) -> Result<Constraint> {
    let location = &declaration.location;
    let Some(kind) = ConstraintKind::parse(&declaration.kind) else {
        return Err(error("CMP013", format!("unsupported constraint kind {}", repr(&declaration.kind)), location));
    };
    let mut parameters = IndexMap::new();
    for (name, value) in &declaration.parameters {
        if CONSTRAINT_METADATA.contains(&name.as_str()) {
            continue;
        }
        let compiled = match value {
            Scalar::Quantity { .. } => ParameterValue::Quantity(quantity(value, location)?),
            Scalar::Str(text) => ParameterValue::Text(text.clone()),
            Scalar::Int(number) => ParameterValue::Int(number.clone()),
            Scalar::Float(number) => ParameterValue::Float(*number),
            Scalar::Bool(flag) => ParameterValue::Bool(*flag),
        };
        parameters.insert(name.clone(), compiled);
    }
    let constraint_id = match declaration.parameters.get("id") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP014", "constraint id must be a string", location)),
    };
    let raw_mode = match declaration.parameters.get("mode") {
        None => "require".to_owned(),
        Some(Scalar::Str(text)) => text.clone(),
        Some(_) => return Err(error("CMP014", "constraint mode must be a name", location)),
    };
    let Some(mode) = ConstraintMode::parse(&raw_mode) else {
        return Err(error("CMP014", format!("unsupported constraint mode {}", repr(&raw_mode)), location));
    };
    let consumers = match declaration.parameters.get("consumers") {
        None => Vec::new(),
        Some(Scalar::Str(text)) => text
            .split(',')
            .map(|item| item.trim_matches(python_isspace))
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(_) => return Err(error("CMP014", "constraint consumers must be a comma-separated string", location)),
    };
    let verifier = match declaration.parameters.get("verifier") {
        None => None,
        Some(Scalar::Str(text)) => Some(text.clone()),
        Some(_) => return Err(error("CMP014", "constraint verifier must be a string", location)),
    };
    reject_unknown_parameters(kind, &parameters, location)?;
    match kind {
        ConstraintKind::Routing => validate_routing(declaration, &parameters)?,
        ConstraintKind::LengthMatch => validate_length_match(declaration, &parameters)?,
        ConstraintKind::HoleClearance | ConstraintKind::PadClearance => {
            validate_component_clearance(kind, declaration, &parameters)?
        }
        ConstraintKind::Antenna => crate::antenna::validate_antenna(declaration, &parameters)?,
        ConstraintKind::CourtyardGap => validate_courtyard_gap(declaration, &parameters, mode)?,
        ConstraintKind::Emission => validate_emission(declaration, &parameters)?,
        ConstraintKind::EmiAccept => validate_emi_accept(declaration, &parameters)?,
        ConstraintKind::PlacementRegion if parameters.contains_key("courtyard_gap") => {
            validate_courtyard_gap(declaration, &parameters, mode)?
        }
        _ => {}
    }
    if constraint_id.as_deref() == Some("") {
        return Err(error("CMP014", "constraint id cannot be empty", location));
    }
    if matches!(mode, ConstraintMode::Require | ConstraintMode::External) && consumers.is_empty() != verifier.is_none()
    {
        return Err(error("CMP014", "hard constraint ownership requires both consumers and verifier", location));
    }
    Ok(Constraint {
        kind,
        targets: declaration.targets.clone(),
        parameters,
        constraint_id,
        mode,
        consumers,
        verifier,
        origins: vec![location.to_string()],
    })
}

/// `_power_state`.
pub fn power_state(declaration: &PowerStateDecl) -> Result<PowerState> {
    let mut rails = IndexMap::new();
    for (rail, raw) in &declaration.rails {
        let Some(state) = PowerRailState::parse(raw) else {
            let allowed: Vec<&str> = PowerRailState::ALL.iter().map(|item| item.value()).collect();
            return Err(error(
                "CMP083",
                format!("unknown power rail state {}; expected: {}", repr(raw), allowed.join(", ")),
                &declaration.location,
            ));
        };
        rails.insert(rail.clone(), state);
    }
    Ok(PowerState { name: declaration.name.clone(), rails })
}

/// `_derive_selector`.
fn derive_selector(rule: Option<&RouteRule>, pad: Option<&str>) -> Option<String> {
    let (rule, pad) = (rule?, pad?);
    if rule.selector.kind == "pad_name" {
        return Some(pad.to_owned());
    }
    if rule.selector.kind == "nrf_psel"
        && pad.contains('_')
        && pad[1..].chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        let (port, pin) = pad[1..].split_once('_').expect("contains _");
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if digits(port) && digits(pin) {
            let port: u64 = port.parse().expect("digits");
            let pin: u64 = pin.parse().expect("digits");
            return Some((port * 32 + pin).to_string());
        }
    }
    Some(format!("{}:{pad}", rule.selector.kind))
}

/// `_configuration`.
pub fn configuration(
    declaration: &ConfigurationDecl,
    components: &[ComponentInstance],
    library: &IndexMap<String, PartDefinition>,
    devices: &IndexMap<String, DeviceDefinition>,
) -> Result<PeripheralSelection> {
    let component = components.iter().find(|item| item.reference == declaration.component);
    let part = component.and_then(|component| library.get(&component.part));
    let device = part.and_then(|part| part.device.as_ref()).and_then(|name| devices.get(name));
    let mut raw = declaration.signals.clone();
    let raw_usage = raw.shift_remove("usage").unwrap_or_else(|| SelectionUsage::Exclusive.value().to_owned());
    let Some(usage) = SelectionUsage::parse(&raw_usage) else {
        let allowed: Vec<&str> = SelectionUsage::ALL.iter().map(|item| item.value()).collect();
        return Err(error(
            "CMP082",
            format!("unknown configuration usage {}; expected: {}", repr(&raw_usage), allowed.join(", ")),
            &declaration.location,
        ));
    };
    let modes = component.map(|component| crate::modes::effective_modes(component, device)).unwrap_or_default();
    let mut signals = IndexMap::new();
    for (signal, pin) in &raw {
        let package_pin = part.and_then(|part| part.pins.get(pin));
        let bonded = match (package_pin, component) {
            (Some(package_pin), Some(component)) => crate::modes::active_bonded_pads(component, package_pin, device),
            _ => Vec::new(),
        };
        let options: Vec<&MuxOption> = device
            .map(|device| {
                device
                    .mux_options
                    .iter()
                    .filter(|option| {
                        bonded.contains(&option.pad)
                            && option.peripheral == declaration.peripheral
                            && option.signal == *signal
                    })
                    .collect()
            })
            .unwrap_or_default();
        let option = if options.len() == 1 { Some(options[0]) } else { None };
        let selected = if bonded.len() == 1 { Some(bonded[0].as_str()) } else { None };
        let route = match (device, selected) {
            (Some(device), Some(selected)) => device.route_rules.iter().find(|rule| {
                rule.peripheral == declaration.peripheral
                    && rule.signal == *signal
                    && device.pad_sets[&rule.pad_set].pads.iter().any(|pad| pad == selected)
                    && crate::modes::condition_active(rule.when.as_ref(), &modes)
            }),
            _ => None,
        };
        signals.insert(
            signal.clone(),
            PeripheralSignalSelection {
                pin: pin.clone(),
                pad: selected.map(str::to_owned),
                selector: match option {
                    Some(option) => Some(option.selector.clone()),
                    None => derive_selector(route, selected),
                },
                resource: option.and_then(|option| option.resource.clone()),
                setting: option.and_then(|option| option.setting.clone()),
            },
        );
    }
    Ok(PeripheralSelection {
        component: declaration.component.clone(),
        peripheral: declaration.peripheral.clone(),
        name: declaration.name.clone(),
        signals,
        usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_limits_follow_the_lazy_regex() {
        assert_eq!(relative_limit("VTERM+0.1V"), Some(("VTERM".into(), Some(('+', "0.1".into(), "V".into())))));
        assert_eq!(relative_limit(" VDD-IO - 300mV "), Some(("VDD-IO".into(), Some(('-', "300".into(), "mV".into())))));
        assert_eq!(relative_limit("VDD"), Some(("VDD".into(), None)));
        assert_eq!(relative_limit("1V"), None);
        assert_eq!(fixed_limit(" -1.5 V"), Some(("-1.5".into(), "V".into())));
    }

    #[test]
    fn unit_list_matches_python_sorting() {
        assert_eq!(quantity_units()[..5], ["A", "F", "GHz", "Gohm", "H"]);
        assert_eq!(quantity_dimension("ohm"), Some(Dimension::Resistance));
    }

    /// The first constraint of `board B { ... }`, lowered.
    fn lowered(body: &str) -> Result<Constraint> {
        let document = crate::parser::parse(&format!("board B {{\n{body}\n}}\n"), "b.copper").expect("parses");
        let declaration = document
            .declarations
            .iter()
            .find_map(|declaration| match declaration {
                Declaration::Constraint(constraint) => Some(constraint),
                _ => None,
            })
            .expect("a constraint");
        constraint(declaration)
    }

    #[test]
    fn an_unknown_routing_parameter_is_rejected_with_the_close_name() {
        let failure = lowered("constraint routing(PWR/LOGIC_FB) { width = 0.2mm; layers = \"F.Cu\"; max_vias = 0; }")
            .expect_err("layers is not a routing parameter");
        assert_eq!(failure.code, "CMP110");
        assert_eq!(failure.message, "unknown routing parameter 'layers'");
        assert_eq!(failure.hint.as_deref(), Some("did you mean 'allowed_layers'?"));
        assert_eq!(
            failure.to_string(),
            "b.copper:2:12: CMP110: unknown routing parameter 'layers' (did you mean 'allowed_layers'?)"
        );
    }

    #[test]
    fn a_far_unknown_name_lists_the_accepted_ones() {
        let failure = lowered("constraint align(U1, U2) { axis = y; spacing = 1mm; }").expect_err("unknown");
        assert_eq!(failure.code, "CMP134");
        assert_eq!(failure.message, "unknown align parameter 'spacing'");
        assert_eq!(
            failure.hint.as_deref(),
            Some("align accepts axis, tolerance, weight and id, mode, consumers, verifier")
        );
    }

    #[test]
    fn every_closed_kind_rejects_an_unknown_parameter() {
        let region = "name = \"r\"; x = 0mm; y = 0mm; width = 1mm; height = 1mm;";
        let cases = [
            ("max_distance(C1, U1)", "distance = 3mm; wieght = 5;".to_owned(), "wieght", "CMP134", Some("weight")),
            (
                "min_distance(U1, J1)",
                "distance = 8mm; distanse = 9mm;".to_owned(),
                "distanse",
                "CMP134",
                Some("distance"),
            ),
            ("placement_region(U2)", format!("{region} sides = front;"), "sides", "CMP134", Some("side")),
            (
                "courtyard_gap(C1, C2)",
                "additional = 0.1mm; aditional = 0.2mm;".to_owned(),
                "aditional",
                "CMP123",
                Some("additional"),
            ),
            ("fixed_placement(J1)", "x = 1mm; y = 1mm; rotate = 90;".to_owned(), "rotate", "CMP134", Some("rotation")),
            ("allowed_orientations(U1)", "value = \"0,90\";".to_owned(), "value", "CMP134", Some("values")),
            ("align(U1, U2)", "axis = y; tolerence = 0.5mm;".to_owned(), "tolerence", "CMP134", Some("tolerance")),
            ("placement_group(U1, U2)", "name = \"g\"; anchr = U1;".to_owned(), "anchr", "CMP134", Some("anchor")),
            ("keepout()", format!("{region} max_height = 1mm;"), "max_height", "CMP134", Some("maximum_height")),
            (
                "routing(USB_DP)",
                "width = 0.2mm; clearence = 0.2mm;".to_owned(),
                "clearence",
                "CMP110",
                Some("clearance"),
            ),
            ("copper_zone(GND)", "layers = \"F.Cu\"; net_tie = true;".to_owned(), "net_tie", "CMP134", None),
            ("via_in_pad(U1.EP)", "process = \"filled-capped\"; spacing = 1mm;".to_owned(), "spacing", "CMP134", None),
            ("length_match(A, B)", "max_skew = 1mm; tolerance = 1mm;".to_owned(), "tolerance", "CMP111", None),
            (
                "hole_clearance(J1)",
                "clearance = 0.2mm; reason = \"r\"; reasons = \"r\";".to_owned(),
                "reasons",
                "CMP112",
                Some("reason"),
            ),
            (
                "pad_clearance(J1)",
                "clearance = 0.2mm; reason = \"r\"; clearence = 0.2mm;".to_owned(),
                "clearence",
                "CMP135",
                Some("clearance"),
            ),
            ("antenna(ANT1.FEED)", format!("{region} bandz = \"2.4GHz\";"), "bandz", "CMP126", Some("bands")),
            ("emission(J1)", "standard = \"cispr32_class_b\"; cable = 1m;".to_owned(), "cable", "CMP131", None),
            (
                "emi_accept(U1)",
                "code = \"X\"; reason = \"r\"; codes = \"Y\";".to_owned(),
                "codes",
                "CMP132",
                Some("code"),
            ),
        ];
        for (head, body, name, code, suggestion) in cases {
            let failure = lowered(&format!("constraint {head} {{ {body} }}")).expect_err(head);
            let kind = head.split('(').next().expect("a kind");
            assert_eq!(failure.code, code, "{head}");
            assert_eq!(failure.message, format!("unknown {kind} parameter '{name}'"), "{head}");
            match suggestion {
                Some(word) => assert_eq!(failure.hint, Some(format!("did you mean '{word}'?")), "{head}"),
                None => {
                    let listed =
                        failure.hint.as_deref().is_some_and(|hint| hint.starts_with(&format!("{kind} accepts ")));
                    assert!(listed, "{head}: {:?}", failure.hint);
                }
            }
        }
    }

    /// A value of the right type for most names; a name that needs another one may still fail, never as unknown.
    fn sample(name: &str) -> &'static str {
        match name {
            "kind" | "topology" | "axis" | "side" | "pad_connection" | "island_policy" | "return_via_policy" => "x",
            "partner"
            | "return_via_net"
            | "name"
            | "anchor"
            | "layer_group"
            | "tuning_group"
            | "region"
            | "ground"
            | "short"
            | "code"
            | "reason"
            | "standard"
            | "impedance_evidence_digest"
            | "tuned_for"
            | "geometry" => "\"x\"",
            "allowed_layers" | "layers" | "shared_reference_layer" => "\"F.Cu\"",
            "values" => "\"0,90\"",
            "polygon_mm" => "\"0,0;1,0;1,1\"",
            "bands" => "\"2.4GHz\"",
            "process" => "\"filled-capped\"",
            "tuning_style" => "\"bumps\"",
            "corner_style" => "\"octilinear\"",
            "priority"
            | "weight"
            | "max_vias"
            | "rows"
            | "columns"
            | "target_impedance_ohms"
            | "target_single_ended_ohms" => "1",
            "rotation"
            | "impedance_tolerance_percent"
            | "max_return_loss_db"
            | "sensitivity_dbm"
            | "desense_margin_db" => "5",
            "require_return_vias" | "reserve_corridor" | "reserve_routing" | "allow_same_net_hard_macro_overlap" => {
                "true"
            }
            _ => "1mm",
        }
    }

    #[test]
    fn every_accepted_parameter_is_accepted() {
        for kind in ConstraintKind::ALL.iter().copied() {
            let Some(names) = kind.parameters() else { continue };
            let targets = match kind {
                ConstraintKind::Routing | ConstraintKind::CopperZone => "N",
                ConstraintKind::LengthMatch => "A, B",
                ConstraintKind::ViaInPad | ConstraintKind::Antenna => "U1.P",
                ConstraintKind::Keepout => "",
                _ => "U1, U2",
            };
            for name in names {
                let source = format!("constraint {kind}({targets}) {{ {name} = {}; }}", sample(name));
                if let Err(failure) = lowered(&source) {
                    assert!(!failure.message.starts_with("unknown "), "{source}: {failure}");
                }
            }
            // All of them together, as a source may write them.
            let all: String = names.iter().map(|name| format!("{name} = {}; ", sample(name))).collect();
            let source = format!("constraint {kind}({targets}) {{ {all}}}");
            if let Err(failure) = lowered(&source) {
                assert!(!failure.message.starts_with("unknown "), "{source}: {failure}");
            }
        }
    }

    #[test]
    fn note_parameters_stay_free_metadata() {
        let note = lowered("constraint note(U1) { text = \"hand-solder last\"; anything = 1mm; }").expect("a note");
        assert_eq!(note.parameters.keys().collect::<Vec<_>>(), ["text", "anything"]);
    }
}
