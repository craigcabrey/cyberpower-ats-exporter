use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result, bail};

pub const DEFAULT_LISTEN_ADDR: &str = "[::]:9109";
pub const DEFAULT_SERIAL_DEVICE: &str = "/dev/ats";
pub const DEFAULT_SERIAL_BAUD: u32 = 9600;
pub const DEFAULT_POLL_INTERVAL: &str = "30s";
pub const DEFAULT_SERIAL_TIMEOUT: &str = "10s";
pub const DEFAULT_LIVENESS_MAX_STALE: &str = "10m";

#[derive(Debug, Clone)]
pub struct Config {
    pub listen_addr: SocketAddr,
    pub serial_device: String,
    pub serial_baud: u32,
    pub poll_interval: Duration,
    pub serial_timeout: Duration,
    pub liveness_max_stale: Duration,
    pub username: String,
    pub password: String,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    pub fn from_lookup<F>(lookup: F) -> Result<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        let listen_raw = lookup("LISTEN_ADDR")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_LISTEN_ADDR.to_string());
        let listen_addr = listen_raw
            .parse::<SocketAddr>()
            .with_context(|| format!("invalid LISTEN_ADDR '{listen_raw}'"))?;

        let serial_device = lookup("SERIAL_DEVICE")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SERIAL_DEVICE.to_string());

        let baud_raw = lookup("SERIAL_BAUD")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SERIAL_BAUD.to_string());
        let serial_baud = baud_raw
            .parse::<u32>()
            .with_context(|| format!("invalid SERIAL_BAUD '{baud_raw}'"))?;
        if serial_baud == 0 {
            bail!("SERIAL_BAUD must be greater than 0");
        }

        let poll_raw = lookup("POLL_INTERVAL")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_POLL_INTERVAL.to_string());
        let poll_interval = parse_duration(&poll_raw)
            .with_context(|| format!("invalid POLL_INTERVAL '{poll_raw}'"))?;

        let timeout_raw = lookup("SERIAL_TIMEOUT")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SERIAL_TIMEOUT.to_string());
        let serial_timeout = parse_duration(&timeout_raw)
            .with_context(|| format!("invalid SERIAL_TIMEOUT '{timeout_raw}'"))?;

        let liveness_raw = lookup("LIVENESS_MAX_STALE")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_LIVENESS_MAX_STALE.to_string());
        let liveness_max_stale = parse_duration(&liveness_raw)
            .with_context(|| format!("invalid LIVENESS_MAX_STALE '{liveness_raw}'"))?;

        let username = lookup("ATS_USERNAME")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .context("ATS_USERNAME environment variable is required")?;

        let password = lookup("ATS_PASSWORD")
            .filter(|s| !s.is_empty())
            .context("ATS_PASSWORD environment variable is required")?;

        Ok(Self {
            listen_addr,
            serial_device,
            serial_baud,
            poll_interval,
            serial_timeout,
            liveness_max_stale,
            username,
            password,
        })
    }
}

/// Parses a human-readable duration (e.g. `30s`, `1m`, `2m30s`, `1h`, `500ms`)
/// or plain seconds (e.g. `30`). Rejects empty, malformed, and zero durations.
pub fn parse_duration(input: &str) -> Result<Duration> {
    let s = input.trim();
    if s.is_empty() {
        bail!("duration cannot be empty");
    }

    // Plain integer or decimal number defaults to seconds.
    if s.chars().all(|c| c.is_ascii_digit()) {
        let secs = s.parse::<u64>().context("invalid seconds value")?;
        if secs == 0 {
            bail!("duration must be greater than zero");
        }
        return Ok(Duration::from_secs(secs));
    }

    let mut total_millis: u64 = 0;
    let bytes = s.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let num_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == num_start {
            bail!("expected number in duration '{s}'");
        }
        let value = s[num_start..i]
            .parse::<u64>()
            .context("invalid numeric value in duration")?;

        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let unit = &s[unit_start..i];
        let multiplier_ms: u64 = match unit.to_ascii_lowercase().as_str() {
            "ms" => 1,
            "s" | "sec" | "secs" => 1_000,
            "m" | "min" | "mins" => 60_000,
            "h" | "hr" | "hrs" => 3_600_000,
            "" => bail!("missing unit in duration '{s}'"),
            other => bail!("unsupported duration unit '{other}' in '{s}'"),
        };

        let part = value
            .checked_mul(multiplier_ms)
            .context("duration overflow")?;
        total_millis = total_millis
            .checked_add(part)
            .context("duration overflow")?;
    }

    if total_millis == 0 {
        bail!("duration must be greater than zero");
    }

    Ok(Duration::from_millis(total_millis))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn parse_duration_variants() {
        assert_eq!(parse_duration("30").unwrap(), Duration::from_secs(30));
        assert_eq!(parse_duration("30s").unwrap(), Duration::from_secs(30));
        assert_eq!(parse_duration("1m").unwrap(), Duration::from_secs(60));
        assert_eq!(parse_duration("2m30s").unwrap(), Duration::from_secs(150));
        assert_eq!(parse_duration("1h 5m").unwrap(), Duration::from_secs(3900));
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
    }

    #[test]
    fn parse_duration_rejects_invalid() {
        assert!(parse_duration("").is_err());
        assert!(parse_duration("0").is_err());
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("abc").is_err());
        assert!(parse_duration("10d").is_err());
        assert!(parse_duration("1m30").is_err());
    }

    #[test]
    fn config_defaults_and_required_credentials() {
        let mut env = HashMap::new();
        assert!(Config::from_lookup(|k| env.get(k).cloned()).is_err());

        env.insert("ATS_USERNAME".to_string(), "cyber".to_string());
        env.insert("ATS_PASSWORD".to_string(), "secret".to_string());

        let cfg = Config::from_lookup(|k| env.get(k).cloned()).unwrap();
        assert_eq!(cfg.listen_addr, "[::]:9109".parse().unwrap());
        assert_eq!(cfg.serial_device, "/dev/ats");
        assert_eq!(cfg.serial_baud, 9600);
        assert_eq!(cfg.poll_interval, Duration::from_secs(30));
        assert_eq!(cfg.serial_timeout, Duration::from_secs(10));
        assert_eq!(cfg.liveness_max_stale, Duration::from_secs(600));
        assert_eq!(cfg.username, "cyber");
        assert_eq!(cfg.password, "secret");
    }

    #[test]
    fn config_overrides() {
        let env = HashMap::from([
            ("LISTEN_ADDR", "127.0.0.1:9999"),
            ("SERIAL_DEVICE", "/dev/ttyUSB0"),
            ("SERIAL_BAUD", "19200"),
            ("POLL_INTERVAL", "1m"),
            ("SERIAL_TIMEOUT", "5"),
            ("LIVENESS_MAX_STALE", "5m"),
            ("ATS_USERNAME", "admin"),
            ("ATS_PASSWORD", "pw"),
        ]);

        let cfg = Config::from_lookup(|k| env.get(k).map(|v| v.to_string())).unwrap();
        assert_eq!(cfg.listen_addr, "127.0.0.1:9999".parse().unwrap());
        assert_eq!(cfg.serial_device, "/dev/ttyUSB0");
        assert_eq!(cfg.serial_baud, 19200);
        assert_eq!(cfg.poll_interval, Duration::from_secs(60));
        assert_eq!(cfg.serial_timeout, Duration::from_secs(5));
        assert_eq!(cfg.liveness_max_stale, Duration::from_secs(300));
        assert_eq!(cfg.username, "admin");
        assert_eq!(cfg.password, "pw");
    }
}
