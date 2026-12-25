use std::fmt::Write;

use crate::parser::{AtsStatus, Source};

pub const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

#[derive(Debug, Clone)]
pub struct MetricsSnapshot {
    pub status: Option<AtsStatus>,
    pub scrape_success: bool,
    pub poll_errors_total: u64,
    pub last_poll_timestamp_seconds: f64,
}

impl Default for MetricsSnapshot {
    fn default() -> Self {
        Self {
            status: None,
            scrape_success: false,
            poll_errors_total: 0,
            last_poll_timestamp_seconds: 0.0,
        }
    }
}

pub fn render_prometheus(snapshot: &MetricsSnapshot) -> String {
    let mut out = String::with_capacity(2048);

    if let Some(status) = &snapshot.status {
        write_metric_header(
            &mut out,
            "ats_selected_source",
            "gauge",
            "Active input source (1 for selected source, 0 otherwise).",
        );
        for src in [Source::A, Source::B] {
            let v = if status.selected_source == src { 1 } else { 0 };
            let _ = writeln!(
                out,
                "ats_selected_source{{source=\"{}\"}} {v}",
                src.as_label_value()
            );
        }

        write_metric_header(
            &mut out,
            "ats_preferred_source",
            "gauge",
            "Preferred input source (1 for preferred source, 0 otherwise).",
        );
        for src in [Source::A, Source::B] {
            let v = if status.preferred_source == src { 1 } else { 0 };
            let _ = writeln!(
                out,
                "ats_preferred_source{{source=\"{}\"}} {v}",
                src.as_label_value()
            );
        }

        write_metric_header(
            &mut out,
            "ats_source_voltage_volts",
            "gauge",
            "Input source voltage in volts.",
        );
        let _ = writeln!(
            out,
            "ats_source_voltage_volts{{source=\"a\"}} {}",
            status.source_a_voltage_volts
        );
        let _ = writeln!(
            out,
            "ats_source_voltage_volts{{source=\"b\"}} {}",
            status.source_b_voltage_volts
        );

        write_metric_header(
            &mut out,
            "ats_source_frequency_hertz",
            "gauge",
            "Input source frequency in hertz.",
        );
        let _ = writeln!(
            out,
            "ats_source_frequency_hertz{{source=\"a\"}} {}",
            status.source_a_frequency_hertz
        );
        let _ = writeln!(
            out,
            "ats_source_frequency_hertz{{source=\"b\"}} {}",
            status.source_b_frequency_hertz
        );

        write_metric_header(
            &mut out,
            "ats_source_ok",
            "gauge",
            "Whether input source status is OK (1 if OK, 0 otherwise).",
        );
        let a_ok = if status.source_a_status.eq_ignore_ascii_case("OK") {
            1
        } else {
            0
        };
        let b_ok = if status.source_b_status.eq_ignore_ascii_case("OK") {
            1
        } else {
            0
        };
        let _ = writeln!(out, "ats_source_ok{{source=\"a\"}} {a_ok}");
        let _ = writeln!(out, "ats_source_ok{{source=\"b\"}} {b_ok}");

        write_metric_header(
            &mut out,
            "ats_source_status_info",
            "gauge",
            "Informational metric carrying the raw input source status text.",
        );
        let _ = writeln!(
            out,
            "ats_source_status_info{{source=\"a\",status=\"{}\"}} 1",
            escape_label_value(&status.source_a_status)
        );
        let _ = writeln!(
            out,
            "ats_source_status_info{{source=\"b\",status=\"{}\"}} 1",
            escape_label_value(&status.source_b_status)
        );

        write_metric_header(
            &mut out,
            "ats_phase_sync",
            "gauge",
            "Whether input sources are phase synchronized (1 for Yes, 0 for No).",
        );
        let _ = writeln!(out, "ats_phase_sync {}", if status.phase_sync { 1 } else { 0 });

        write_metric_header(&mut out, "ats_load_amperes", "gauge", "Current load in amperes.");
        let _ = writeln!(out, "ats_load_amperes {}", status.load_amperes);

        write_metric_header(&mut out, "ats_load_watts", "gauge", "Current real load in watts.");
        let _ = writeln!(out, "ats_load_watts {}", status.load_watts);

        write_metric_header(
            &mut out,
            "ats_load_va",
            "gauge",
            "Current apparent load in volt-amperes.",
        );
        let _ = writeln!(out, "ats_load_va {}", status.load_va);

        write_metric_header(&mut out, "ats_power_factor", "gauge", "Current load power factor.");
        let _ = writeln!(out, "ats_power_factor {}", status.power_factor);

        write_metric_header(
            &mut out,
            "ats_peak_load_amperes",
            "gauge",
            "Peak recorded load in amperes.",
        );
        let _ = writeln!(out, "ats_peak_load_amperes {}", status.peak_load_amperes);

        write_metric_header(
            &mut out,
            "ats_energy_kwh_total",
            "counter",
            "Cumulative energy consumption in kilowatt-hours.",
        );
        let _ = writeln!(out, "ats_energy_kwh_total {}", status.energy_kwh_total);
    }

    write_metric_header(
        &mut out,
        "ats_scrape_success",
        "gauge",
        "Whether the most recent ATS serial poll succeeded (1 for success, 0 for failure).",
    );
    let _ = writeln!(
        out,
        "ats_scrape_success {}",
        if snapshot.scrape_success { 1 } else { 0 }
    );

    write_metric_header(
        &mut out,
        "ats_poll_errors_total",
        "counter",
        "Total number of failed ATS serial polls.",
    );
    let _ = writeln!(out, "ats_poll_errors_total {}", snapshot.poll_errors_total);

    write_metric_header(
        &mut out,
        "ats_last_poll_timestamp_seconds",
        "gauge",
        "Unix timestamp of the last successful ATS serial poll.",
    );
    let _ = writeln!(
        out,
        "ats_last_poll_timestamp_seconds {:.3}",
        snapshot.last_poll_timestamp_seconds
    );

    out
}

fn write_metric_header(out: &mut String, name: &str, metric_type: &str, help: &str) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {metric_type}");
}

pub fn escape_label_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '"' => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_prometheus_label_values() {
        assert_eq!(
            escape_label_value("a\\b\"c\nd"),
            "a\\\\b\\\"c\\nd"
        );
    }

    #[test]
    fn renders_all_metrics_for_status_snapshot() {
        let snapshot = MetricsSnapshot {
            status: Some(AtsStatus {
                selected_source: Source::B,
                preferred_source: Source::A,
                source_a_voltage_volts: 119.4,
                source_b_voltage_volts: 0.0,
                source_a_frequency_hertz: 60.0,
                source_b_frequency_hertz: 0.0,
                source_a_status: "OK".to_string(),
                source_b_status: "Under \"Frequency\".".to_string(),
                phase_sync: false,
                load_amperes: 6.65,
                load_watts: 642.0,
                load_va: 797.0,
                power_factor: 0.81,
                peak_load_amperes: 11.2,
                energy_kwh_total: 14480.3,
            }),
            scrape_success: true,
            poll_errors_total: 3,
            last_poll_timestamp_seconds: 1700000000.5,
        };

        let rendered = render_prometheus(&snapshot);
        for expected in [
            "ats_selected_source{source=\"a\"} 0",
            "ats_selected_source{source=\"b\"} 1",
            "ats_preferred_source{source=\"a\"} 1",
            "ats_preferred_source{source=\"b\"} 0",
            "ats_source_voltage_volts{source=\"a\"} 119.4",
            "ats_source_voltage_volts{source=\"b\"} 0",
            "ats_source_frequency_hertz{source=\"a\"} 60",
            "ats_source_frequency_hertz{source=\"b\"} 0",
            "ats_source_ok{source=\"a\"} 1",
            "ats_source_ok{source=\"b\"} 0",
            "ats_source_status_info{source=\"a\",status=\"OK\"} 1",
            "ats_source_status_info{source=\"b\",status=\"Under \\\"Frequency\\\".\"} 1",
            "ats_phase_sync 0",
            "ats_load_amperes 6.65",
            "ats_load_watts 642",
            "ats_load_va 797",
            "ats_power_factor 0.81",
            "ats_peak_load_amperes 11.2",
            "ats_energy_kwh_total 14480.3",
            "ats_scrape_success 1",
            "ats_poll_errors_total 3",
            "ats_last_poll_timestamp_seconds 1700000000.500",
            "# TYPE ats_energy_kwh_total counter",
            "# TYPE ats_poll_errors_total counter",
        ] {
            assert!(
                rendered.contains(expected),
                "missing expected line '{expected}' in:\n{rendered}"
            );
        }
    }

    #[test]
    fn renders_health_only_before_first_poll() {
        let rendered = render_prometheus(&MetricsSnapshot::default());
        assert!(rendered.contains("ats_scrape_success 0"));
        assert!(rendered.contains("ats_poll_errors_total 0"));
        assert!(rendered.contains("ats_last_poll_timestamp_seconds 0.000"));
        assert!(!rendered.contains("ats_source_voltage_volts"));
        assert!(!rendered.contains("ats_energy_kwh_total"));
    }
}
