use std::io::{self, Read, Write};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use serialport::{DataBits, FlowControl, Parity, StopBits};
use tokio::sync::watch;
use tracing::{debug, error, info, warn};

use crate::config::Config;
use crate::metrics::MetricsSnapshot;
use crate::parser::{AtsStatus, normalize_output, parse_devsta_show};

const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const SERIAL_READ_SLICE: Duration = Duration::from_millis(250);
const SHUTDOWN_SLEEP_SLICE: Duration = Duration::from_millis(200);
const MAX_AUTH_STEPS: usize = 6;

#[derive(Debug)]
pub struct ExporterState {
    pub metrics: MetricsSnapshot,
    pub raw_status: Option<String>,
    pub last_success_instant: Option<Instant>,
    pub started_at: Instant,
}

impl Default for ExporterState {
    fn default() -> Self {
        Self {
            metrics: MetricsSnapshot::default(),
            raw_status: None,
            last_success_instant: None,
            started_at: Instant::now(),
        }
    }
}

pub struct PollResult {
    pub raw_status: String,
    pub status: AtsStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptKind {
    Command,
    Username,
    Password,
    AuthFailed,
}

pub fn spawn_poller(
    config: Config,
    state: Arc<RwLock<ExporterState>>,
    shutdown: watch::Receiver<bool>,
) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("ats-serial-poller".to_string())
        .spawn(move || run_poller(config, state, shutdown))
}

fn run_poller(config: Config, state: Arc<RwLock<ExporterState>>, shutdown: watch::Receiver<bool>) {
    let mut backoff = INITIAL_BACKOFF;
    let mut session: Option<SerialSession<Box<dyn serialport::SerialPort>>> = None;

    while !*shutdown.borrow() {
        if session.is_none() {
            match open_serial_port(&config) {
                Ok(port) => {
                    info!(
                        device = %config.serial_device,
                        baud = config.serial_baud,
                        "opened serial device"
                    );
                    let mut new_session = SerialSession::new(
                        port,
                        config.username.clone(),
                        config.password.clone(),
                        config.serial_timeout,
                    );
                    if let Err(err) = new_session.ensure_authenticated() {
                        warn!(error = %err, "initial ATS CLI authentication failed");
                        record_error(&state);
                        if sleep_interruptible(backoff, &shutdown) {
                            break;
                        }
                        backoff = next_backoff(backoff);
                        continue;
                    }
                    info!("authenticated to CyberPower ATS serial CLI");
                    session = Some(new_session);
                    backoff = INITIAL_BACKOFF;
                }
                Err(err) => {
                    warn!(
                        device = %config.serial_device,
                        backoff_secs = backoff.as_secs(),
                        error = %err,
                        "failed to open serial device"
                    );
                    record_error(&state);
                    if sleep_interruptible(backoff, &shutdown) {
                        break;
                    }
                    backoff = next_backoff(backoff);
                    continue;
                }
            }
        }

        let poll_outcome = session.as_mut().unwrap().poll_once();
        match poll_outcome {
            Ok(poll) => {
                debug!(
                    selected = poll.status.selected_source.as_str(),
                    preferred = poll.status.preferred_source.as_str(),
                    load_w = poll.status.load_watts,
                    "polled ATS status"
                );
                record_success(&state, poll);
                backoff = INITIAL_BACKOFF;
                if sleep_interruptible(config.poll_interval, &shutdown) {
                    break;
                }
            }
            Err(err) => {
                error!(
                    backoff_secs = backoff.as_secs(),
                    error = %err,
                    "ATS poll failed; closing serial session for reconnect"
                );
                record_error(&state);
                session = None;
                if sleep_interruptible(backoff, &shutdown) {
                    break;
                }
                backoff = next_backoff(backoff);
            }
        }
    }

    info!("ATS serial poller shutting down");
}

fn open_serial_port(config: &Config) -> Result<Box<dyn serialport::SerialPort>> {
    let read_timeout = config.serial_timeout.min(SERIAL_READ_SLICE);
    let port = serialport::new(&config.serial_device, config.serial_baud)
        .data_bits(DataBits::Eight)
        .parity(Parity::None)
        .stop_bits(StopBits::One)
        .flow_control(FlowControl::None)
        .timeout(read_timeout)
        .open()?;
    Ok(port)
}

fn record_success(state: &Arc<RwLock<ExporterState>>, poll: PollResult) {
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    let mut guard = state.write().expect("exporter state lock poisoned");
    guard.metrics.status = Some(poll.status);
    guard.metrics.scrape_success = true;
    guard.metrics.last_poll_timestamp_seconds = now_unix;
    guard.raw_status = Some(poll.raw_status);
    guard.last_success_instant = Some(Instant::now());
}

fn record_error(state: &Arc<RwLock<ExporterState>>) {
    let mut guard = state.write().expect("exporter state lock poisoned");
    guard.metrics.scrape_success = false;
    guard.metrics.poll_errors_total = guard.metrics.poll_errors_total.saturating_add(1);
}

fn next_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_BACKOFF)
}

fn sleep_interruptible(duration: Duration, shutdown: &watch::Receiver<bool>) -> bool {
    let deadline = Instant::now() + duration;
    loop {
        if *shutdown.borrow() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let remaining = deadline - now;
        thread::sleep(remaining.min(SHUTDOWN_SLEEP_SLICE));
    }
}

pub struct SerialSession<T: Read + Write> {
    transport: T,
    username: String,
    password: String,
    timeout: Duration,
    authenticated: bool,
}

impl<T: Read + Write> SerialSession<T> {
    pub fn new(transport: T, username: String, password: String, timeout: Duration) -> Self {
        Self {
            transport,
            username,
            password,
            timeout,
            authenticated: false,
        }
    }

    pub fn ensure_authenticated(&mut self) -> Result<()> {
        let mut buf = String::new();
        self.write_line("")?;

        for _ in 0..MAX_AUTH_STEPS {
            match self.read_until_prompt(&mut buf, detect_prompt)? {
                PromptKind::Command => {
                    self.authenticated = true;
                    return Ok(());
                }
                PromptKind::Username => {
                    debug!("detected ATS username prompt; sending username");
                    self.write_line(&self.username.clone())?;
                    buf.clear();
                }
                PromptKind::Password => {
                    debug!("detected ATS password prompt; sending password");
                    self.write_line(&self.password.clone())?;
                    buf.clear();
                }
                PromptKind::AuthFailed => {
                    self.authenticated = false;
                    bail!("ATS serial CLI rejected credentials");
                }
            }
        }

        self.authenticated = false;
        bail!("exceeded maximum authentication steps ({MAX_AUTH_STEPS})")
    }

    pub fn poll_once(&mut self) -> Result<PollResult> {
        if !self.authenticated {
            self.ensure_authenticated()?;
        }

        for attempt in 0..2 {
            self.write_line("devsta show")?;
            let mut buf = String::new();
            let prompt = self.read_until_prompt(&mut buf, detect_prompt)?;

            match prompt {
                PromptKind::Command => {
                    let raw_status = strip_command_echo_and_prompt(&buf);
                    let status = parse_devsta_show(&raw_status)?;
                    return Ok(PollResult { raw_status, status });
                }
                PromptKind::Username | PromptKind::Password if attempt == 0 => {
                    info!("ATS CLI session timed out; re-authenticating");
                    self.authenticated = false;
                    // Respond to the prompt we just saw before retrying devsta show.
                    self.finish_login_from_prompt(prompt)?;
                    continue;
                }
                PromptKind::AuthFailed => {
                    self.authenticated = false;
                    bail!("ATS serial CLI authentication failed during poll");
                }
                _ => {
                    self.authenticated = false;
                    bail!("failed to receive CyberPower prompt after re-authentication");
                }
            }
        }

        bail!("unreachable poll retry state")
    }

    fn finish_login_from_prompt(&mut self, initial: PromptKind) -> Result<()> {
        let mut buf = String::new();
        let mut next = initial;

        for _ in 0..MAX_AUTH_STEPS {
            match next {
                PromptKind::Command => {
                    self.authenticated = true;
                    return Ok(());
                }
                PromptKind::Username => {
                    debug!("sending username for re-authentication");
                    self.write_line(&self.username.clone())?;
                }
                PromptKind::Password => {
                    debug!("sending password for re-authentication");
                    self.write_line(&self.password.clone())?;
                }
                PromptKind::AuthFailed => {
                    self.authenticated = false;
                    bail!("ATS serial CLI rejected credentials during re-authentication");
                }
            }

            buf.clear();
            next = self.read_until_prompt(&mut buf, detect_prompt)?;
        }

        self.authenticated = false;
        bail!("exceeded maximum re-authentication steps ({MAX_AUTH_STEPS})")
    }

    fn write_line(&mut self, line: &str) -> Result<()> {
        self.transport.write_all(line.as_bytes())?;
        self.transport.write_all(b"\r\n")?;
        self.transport.flush()?;
        Ok(())
    }

    fn read_until_prompt<F>(&mut self, buf: &mut String, detect: F) -> Result<PromptKind>
    where
        F: Fn(&str) -> Option<PromptKind>,
    {
        let deadline = Instant::now() + self.timeout;
        let mut chunk = [0u8; 512];

        loop {
            if let Some(kind) = detect(buf) {
                return Ok(kind);
            }
            if Instant::now() >= deadline {
                bail!("timed out waiting for CyberPower CLI prompt after {:?}", self.timeout);
            }

            match self.transport.read(&mut chunk) {
                Ok(0) => {
                    bail!("serial device reached EOF");
                }
                Ok(n) => {
                    buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
                }
                Err(err)
                    if err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::WouldBlock =>
                {
                    continue;
                }
                Err(err) => return Err(err.into()),
            }
        }
    }
}

fn detect_prompt(raw: &str) -> Option<PromptKind> {
    let normalized = normalize_output(raw);
    let lower = normalized.to_ascii_lowercase();

    if lower.contains("invalid") && (lower.contains("user") || lower.contains("password") || lower.contains("login"))
        || lower.contains("incorrect")
        || lower.contains("login failed")
        || lower.contains("authentication failed")
    {
        return Some(PromptKind::AuthFailed);
    }

    let last_line = normalized.lines().rev().find(|l| !l.trim().is_empty())?;
    let trimmed = last_line.trim().to_ascii_lowercase();

    if trimmed == "cyberpower >" || trimmed == "cyberpower>" || (trimmed.contains("cyberpower") && trimmed.ends_with('>')) {
        return Some(PromptKind::Command);
    }
    if trimmed.ends_with(':')
        && (trimmed.contains("user name") || trimmed.contains("username") || trimmed.contains("login"))
    {
        return Some(PromptKind::Username);
    }
    if trimmed.ends_with(':') && trimmed.contains("password") {
        return Some(PromptKind::Password);
    }

    None
}

fn strip_command_echo_and_prompt(raw: &str) -> String {
    let normalized = normalize_output(raw);
    let mut lines: Vec<&str> = normalized.lines().collect();

    // Remove trailing prompt line (e.g. "CyberPower >").
    while let Some(last) = lines.last() {
        let trimmed = last.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty() || (lower.contains("cyberpower") && lower.ends_with('>')) {
            lines.pop();
        } else {
            break;
        }
    }

    // Remove leading blank lines and echoed command line.
    while let Some(first) = lines.first() {
        let trimmed = first.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.is_empty()
            || lower == "devsta show"
            || (lower.contains("cyberpower") && lower.ends_with("devsta show"))
        {
            lines.remove(0);
        } else {
            break;
        }
    }

    let mut result = lines.join("\n");
    if !result.is_empty() {
        result.push('\n');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Source;
    use std::collections::VecDeque;

    struct ScriptedTransport {
        reads: VecDeque<io::Result<Vec<u8>>>,
        written: Vec<u8>,
    }

    impl ScriptedTransport {
        fn new(chunks: Vec<&str>) -> Self {
            Self {
                reads: chunks
                    .into_iter()
                    .map(|c| Ok(c.as_bytes().to_vec()))
                    .collect(),
                written: Vec::new(),
            }
        }

        fn written_str(&self) -> String {
            String::from_utf8_lossy(&self.written).to_string()
        }
    }

    impl Read for ScriptedTransport {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.reads.pop_front() {
                Some(Ok(data)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    if n < data.len() {
                        self.reads.push_front(Ok(data[n..].to_vec()));
                    }
                    Ok(n)
                }
                Some(Err(err)) => Err(err),
                None => Err(io::Error::new(io::ErrorKind::TimedOut, "no more mock data")),
            }
        }
    }

    impl Write for ScriptedTransport {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    const SAMPLE_DEVSTA: &str = "devsta show\r\n\r\n\
\u{00a0} \u{00a0} Source\r\n\
\u{00a0} \u{00a0} -----------------------------------------------\r\n\
\u{00a0} \u{00a0} Selected Source : Source A\u{00a0}\r\n\
\u{00a0} \u{00a0} Preferred Source : Source A\r\n\
\u{00a0} \u{00a0} Source Voltage (A/B) : 118.7 /119.0 V\r\n\
\u{00a0} \u{00a0} Source Frequency (A/B) : 60.0 /60.0 Hz\r\n\
\u{00a0} \u{00a0} Source Status (A/B) : OK/OK\r\n\
\u{00a0} \u{00a0} Phase Synchronization : Yes\r\n\
\u{00a0} \u{00a0} Device Load : 8.34 A/ 757 W/ 992 VA\r\n\
\u{00a0} \u{00a0} Power Factor : 0.76\r\n\
\u{00a0} \u{00a0} Peak Load : 11.20A\r\n\
\u{00a0} \u{00a0} Energy : 7591.6kWh\r\n\
CyberPower > ";

    #[test]
    fn detects_cli_prompts() {
        assert_eq!(detect_prompt("CyberPower > "), Some(PromptKind::Command));
        assert_eq!(detect_prompt("hello\r\nCyberPower>"), Some(PromptKind::Command));
        assert_eq!(detect_prompt("User Name : "), Some(PromptKind::Username));
        assert_eq!(detect_prompt("Username:"), Some(PromptKind::Username));
        assert_eq!(detect_prompt("Login: "), Some(PromptKind::Username));
        assert_eq!(detect_prompt("Password : "), Some(PromptKind::Password));
        assert_eq!(
            detect_prompt("Invalid User Name or Password\r\nUser Name :"),
            Some(PromptKind::AuthFailed)
        );
        assert_eq!(detect_prompt("Selected Source : Source A"), None);
    }

    #[test]
    fn session_logs_in_and_polls() {
        let transport = ScriptedTransport::new(vec![
            "User Name : ",
            "Password : ",
            "\r\nCyberPower > ",
            SAMPLE_DEVSTA,
        ]);
        let mut session = SerialSession::new(
            transport,
            "cyber".to_string(),
            "secret".to_string(),
            Duration::from_secs(2),
        );

        session.ensure_authenticated().unwrap();
        let poll = session.poll_once().unwrap();
        assert_eq!(poll.status.selected_source, Source::A);
        assert_eq!(poll.status.load_watts, 757.0);
        assert!(!poll.raw_status.contains("CyberPower >"));
        assert!(!poll.raw_status.starts_with("devsta show"));

        let sent = session.transport.written_str();
        assert_eq!(sent, "\r\ncyber\r\nsecret\r\ndevsta show\r\n");
    }

    #[test]
    fn session_reauthenticates_on_idle_timeout() {
        let transport = ScriptedTransport::new(vec![
            "CyberPower > ",
            "Session timed out.\r\nUser Name : ",
            "Password : ",
            "\r\nCyberPower > ",
            SAMPLE_DEVSTA,
        ]);
        let mut session = SerialSession::new(
            transport,
            "cyber".to_string(),
            "secret".to_string(),
            Duration::from_secs(2),
        );

        session.ensure_authenticated().unwrap();
        let poll = session.poll_once().unwrap();
        assert_eq!(poll.status.energy_kwh_total, 7591.6);

        let sent = session.transport.written_str();
        assert_eq!(sent, "\r\ndevsta show\r\ncyber\r\nsecret\r\ndevsta show\r\n");
    }

    #[test]
    fn next_backoff_caps_at_30s() {
        let mut d = INITIAL_BACKOFF;
        for _ in 0..10 {
            d = next_backoff(d);
        }
        assert_eq!(d, MAX_BACKOFF);
    }
}
