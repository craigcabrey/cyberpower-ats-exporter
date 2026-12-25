use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    A,
    B,
}

impl Source {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "b",
        }
    }

    pub const fn as_label_value(self) -> &'static str {
        self.as_str()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtsStatus {
    pub selected_source: Source,
    pub preferred_source: Source,
    pub source_a_voltage_volts: f64,
    pub source_b_voltage_volts: f64,
    pub source_a_frequency_hertz: f64,
    pub source_b_frequency_hertz: f64,
    pub source_a_status: String,
    pub source_b_status: String,
    pub phase_sync: bool,
    pub load_amperes: f64,
    pub load_watts: f64,
    pub load_va: f64,
    pub power_factor: f64,
    pub peak_load_amperes: f64,
    pub energy_kwh_total: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    message: String,
}

impl ParseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ParseError {}

/// Normalizes CRLF/CR line endings and converts non-breaking spaces (`\u{00a0}`)
/// to ASCII spaces so CyberPower CLI output parses reliably.
pub fn normalize_output(input: &str) -> String {
    input
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{00a0}', " ")
}

pub fn parse_devsta_show(raw: &str) -> Result<AtsStatus, ParseError> {
    let normalized = normalize_output(raw);

    let mut selected_source = None;
    let mut preferred_source = None;
    let mut voltages = None;
    let mut frequencies = None;
    let mut statuses = None;
    let mut phase_sync = None;
    let mut load = None;
    let mut power_factor = None;
    let mut peak_load_amperes = None;
    let mut energy_kwh_total = None;

    for line in normalized.lines() {
        let trimmed = line.trim();
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        match key {
            "Selected Source" => {
                selected_source = Some(parse_source(value, key)?);
            }
            "Preferred Source" => {
                preferred_source = Some(parse_source(value, key)?);
            }
            "Source Voltage (A/B)" => {
                voltages = Some(parse_pair_with_unit(value, "V", key)?);
            }
            "Source Frequency (A/B)" => {
                frequencies = Some(parse_pair_with_unit(value, "Hz", key)?);
            }
            "Source Status (A/B)" => {
                statuses = Some(parse_status_pair(value)?);
            }
            "Phase Synchronization" => {
                phase_sync = Some(parse_yes_no(value, key)?);
            }
            "Device Load" => {
                load = Some(parse_device_load(value)?);
            }
            "Power Factor" => {
                power_factor = Some(parse_float(value, key)?);
            }
            "Peak Load" => {
                peak_load_amperes = Some(parse_value_with_unit(value, "A", key)?);
            }
            "Energy" => {
                energy_kwh_total = Some(parse_value_with_unit(value, "kWh", key)?);
            }
            _ => {}
        }
    }

    let mut missing = Vec::new();
    if selected_source.is_none() {
        missing.push("Selected Source");
    }
    if preferred_source.is_none() {
        missing.push("Preferred Source");
    }
    if voltages.is_none() {
        missing.push("Source Voltage (A/B)");
    }
    if frequencies.is_none() {
        missing.push("Source Frequency (A/B)");
    }
    if statuses.is_none() {
        missing.push("Source Status (A/B)");
    }
    if phase_sync.is_none() {
        missing.push("Phase Synchronization");
    }
    if load.is_none() {
        missing.push("Device Load");
    }
    if power_factor.is_none() {
        missing.push("Power Factor");
    }
    if peak_load_amperes.is_none() {
        missing.push("Peak Load");
    }
    if energy_kwh_total.is_none() {
        missing.push("Energy");
    }

    if !missing.is_empty() {
        return Err(ParseError::new(format!(
            "incomplete devsta show output; missing field(s): {}",
            missing.join(", ")
        )));
    }

    let (source_a_voltage_volts, source_b_voltage_volts) = voltages.unwrap();
    let (source_a_frequency_hertz, source_b_frequency_hertz) = frequencies.unwrap();
    let (source_a_status, source_b_status) = statuses.unwrap();
    let (load_amperes, load_watts, load_va) = load.unwrap();

    Ok(AtsStatus {
        selected_source: selected_source.unwrap(),
        preferred_source: preferred_source.unwrap(),
        source_a_voltage_volts,
        source_b_voltage_volts,
        source_a_frequency_hertz,
        source_b_frequency_hertz,
        source_a_status,
        source_b_status,
        phase_sync: phase_sync.unwrap(),
        load_amperes,
        load_watts,
        load_va,
        power_factor: power_factor.unwrap(),
        peak_load_amperes: peak_load_amperes.unwrap(),
        energy_kwh_total: energy_kwh_total.unwrap(),
    })
}

fn parse_source(value: &str, field: &str) -> Result<Source, ParseError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "source a" | "a" => Ok(Source::A),
        "source b" | "b" => Ok(Source::B),
        _ => Err(ParseError::new(format!("invalid {field} value '{value}'"))),
    }
}

fn parse_yes_no(value: &str, field: &str) -> Result<bool, ParseError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err(ParseError::new(format!(
            "invalid {field} value '{value}' (expected Yes or No)"
        ))),
    }
}

fn parse_status_pair(value: &str) -> Result<(String, String), ParseError> {
    let (a, b) = value.split_once('/').ok_or_else(|| {
        ParseError::new(format!(
            "invalid Source Status (A/B) value '{value}' (expected 'A/B')"
        ))
    })?;
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return Err(ParseError::new(format!(
            "invalid Source Status (A/B) value '{value}' (empty status)"
        )));
    }
    Ok((a.to_string(), b.to_string()))
}

fn parse_pair_with_unit(value: &str, unit: &str, field: &str) -> Result<(f64, f64), ParseError> {
    let without_unit = strip_unit_suffix(value, unit)
        .ok_or_else(|| ParseError::new(format!("invalid {field} value '{value}' (missing {unit})")))?;
    let (a, b) = without_unit.split_once('/').ok_or_else(|| {
        ParseError::new(format!("invalid {field} value '{value}' (expected 'A/B')"))
    })?;
    let val_a = parse_float(a.trim(), field)?;
    let val_b = parse_float(b.trim(), field)?;
    Ok((val_a, val_b))
}

fn parse_device_load(value: &str) -> Result<(f64, f64, f64), ParseError> {
    let parts: Vec<&str> = value.split('/').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(ParseError::new(format!(
            "invalid Device Load value '{value}' (expected 'A/ W/ VA')"
        )));
    }
    let amps = parse_value_with_unit(parts[0], "A", "Device Load")?;
    let watts = parse_value_with_unit(parts[1], "W", "Device Load")?;
    let va = parse_value_with_unit(parts[2], "VA", "Device Load")?;
    Ok((amps, watts, va))
}

fn parse_value_with_unit(value: &str, unit: &str, field: &str) -> Result<f64, ParseError> {
    let numeric = strip_unit_suffix(value, unit)
        .ok_or_else(|| ParseError::new(format!("invalid {field} value '{value}' (missing {unit})")))?;
    parse_float(numeric, field)
}

fn strip_unit_suffix<'a>(value: &'a str, unit: &str) -> Option<&'a str> {
    let trimmed = value.trim();
    if trimmed.len() < unit.len() {
        return None;
    }
    let split_idx = trimmed.len() - unit.len();
    if !trimmed.is_char_boundary(split_idx) {
        return None;
    }
    let (prefix, suffix) = trimmed.split_at(split_idx);
    if suffix.eq_ignore_ascii_case(unit) {
        Some(prefix.trim())
    } else {
        None
    }
}

fn parse_float(value: &str, field: &str) -> Result<f64, ParseError> {
    let parsed = value
        .trim()
        .parse::<f64>()
        .map_err(|_| ParseError::new(format!("invalid numeric value '{value}' for {field}")))?;
    if !parsed.is_finite() {
        return Err(ParseError::new(format!(
            "non-finite numeric value '{value}' for {field}"
        )));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_normal_devsta_sample_with_nbsp_and_crlf() {
        let sample = "CyberPower > devsta show\r\n\r\n\
\u{00a0} \u{00a0} Source\r\n\
\u{00a0} \u{00a0} -----------------------------------------------\r\n\
\u{00a0} \u{00a0} Selected Source : Source A\u{00a0}\r\n\
\u{00a0} \u{00a0} Preferred Source : Source A\r\n\
\u{00a0} \u{00a0} Source Voltage (A/B) : 118.7 /119.0 V\r\n\
\u{00a0} \u{00a0} Source Frequency (A/B) : 60.0 /60.0 Hz\r\n\
\u{00a0} \u{00a0} Source Status (A/B) : OK/OK\r\n\
\u{00a0} \u{00a0} Phase Synchronization : Yes\r\n\
\r\n\
\u{00a0} \u{00a0} Load\r\n\
\u{00a0} \u{00a0} -----------------------------------------------\r\n\
\u{00a0} \u{00a0} Device Load : 8.34 A/ 757 W/ 992 VA\r\n\
\u{00a0} \u{00a0} Power Factor : 0.76\r\n\
\u{00a0} \u{00a0} Peak Load : 11.20A\r\n\
\u{00a0} \u{00a0} Energy : 7591.6kWh\r\n\
CyberPower > ";

        let status = parse_devsta_show(sample).unwrap();
        assert_eq!(status.selected_source, Source::A);
        assert_eq!(status.preferred_source, Source::A);
        assert_eq!(status.source_a_voltage_volts, 118.7);
        assert_eq!(status.source_b_voltage_volts, 119.0);
        assert_eq!(status.source_a_frequency_hertz, 60.0);
        assert_eq!(status.source_b_frequency_hertz, 60.0);
        assert_eq!(status.source_a_status, "OK");
        assert_eq!(status.source_b_status, "OK");
        assert!(status.phase_sync);
        assert_eq!(status.load_amperes, 8.34);
        assert_eq!(status.load_watts, 757.0);
        assert_eq!(status.load_va, 992.0);
        assert_eq!(status.power_factor, 0.76);
        assert_eq!(status.peak_load_amperes, 11.20);
        assert_eq!(status.energy_kwh_total, 7591.6);
    }

    #[test]
    fn parses_2026_12_19_source_b_fault_state() {
        let sample = "\
    Source
    -----------------------------------------------
    Selected Source : Source A
    Preferred Source : Source A
    Source Voltage (A/B) : 119.4 /0.0 V
    Source Frequency (A/B) : 60.0 /0.0 Hz
    Source Status (A/B) : OK/Under Frequency.
    Phase Synchronization : No

    Load
    -----------------------------------------------
    Device Load : 6.65 A/ 642 W/ 797 VA
    Power Factor : 0.81
    Peak Load : 11.20 A
    Energy : 14480.3 kWh
";

        let status = parse_devsta_show(sample).unwrap();
        assert_eq!(status.selected_source, Source::A);
        assert_eq!(status.preferred_source, Source::A);
        assert_eq!(status.source_a_voltage_volts, 119.4);
        assert_eq!(status.source_b_voltage_volts, 0.0);
        assert_eq!(status.source_a_frequency_hertz, 60.0);
        assert_eq!(status.source_b_frequency_hertz, 0.0);
        assert_eq!(status.source_a_status, "OK");
        assert_eq!(status.source_b_status, "Under Frequency.");
        assert!(!status.phase_sync);
        assert_eq!(status.load_amperes, 6.65);
        assert_eq!(status.load_watts, 642.0);
        assert_eq!(status.load_va, 797.0);
        assert_eq!(status.power_factor, 0.81);
        assert_eq!(status.peak_load_amperes, 11.20);
        assert_eq!(status.energy_kwh_total, 14480.3);
    }

    #[test]
    fn parses_failover_source_b_selected_source_a_preferred() {
        let sample = "\
    Selected Source : Source B
    Preferred Source : Source A
    Source Voltage (A/B) : 102.5 /120.1 V
    Source Frequency (A/B) : 59.8 /60.0 Hz
    Source Status (A/B) : Under Voltage./OK
    Phase Synchronization : Yes
    Device Load : 5.10 A/ 500 W/ 612 VA
    Power Factor : 0.82
    Peak Load : 9.45A
    Energy : 15001.2kWh
";

        let status = parse_devsta_show(sample).unwrap();
        assert_eq!(status.selected_source, Source::B);
        assert_eq!(status.preferred_source, Source::A);
        assert_eq!(status.source_a_status, "Under Voltage.");
        assert_eq!(status.source_b_status, "OK");
    }

    #[test]
    fn rejects_empty_and_incomplete_output() {
        assert!(parse_devsta_show("").is_err());

        let incomplete = "\
    Selected Source : Source A
    Preferred Source : Source A
";
        let err = parse_devsta_show(incomplete).unwrap_err();
        assert!(err.to_string().contains("Source Voltage (A/B)"));
        assert!(err.to_string().contains("Energy"));
    }

    #[test]
    fn rejects_malformed_values() {
        let bad_voltage = "\
    Selected Source : Source A
    Preferred Source : Source A
    Source Voltage (A/B) : bad /119.0 V
    Source Frequency (A/B) : 60.0 /60.0 Hz
    Source Status (A/B) : OK/OK
    Phase Synchronization : Yes
    Device Load : 8.34 A/ 757 W/ 992 VA
    Power Factor : 0.76
    Peak Load : 11.20A
    Energy : 7591.6kWh
";
        assert!(parse_devsta_show(bad_voltage).is_err());

        let bad_source = bad_voltage
            .replace("bad /119.0 V", "118.7 /119.0 V")
            .replace("Selected Source : Source A", "Selected Source : Source C");
        assert!(parse_devsta_show(&bad_source).is_err());

        let bad_sync = bad_voltage
            .replace("bad /119.0 V", "118.7 /119.0 V")
            .replace("Phase Synchronization : Yes", "Phase Synchronization : Maybe");
        assert!(parse_devsta_show(&bad_sync).is_err());
    }
}
