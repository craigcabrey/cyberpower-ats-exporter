mod config;
mod metrics;
mod parser;
mod serial;

use std::env;
use std::fs;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::config::Config;
use crate::metrics::{MetricsSnapshot, PROMETHEUS_CONTENT_TYPE, render_prometheus};
use crate::parser::parse_devsta_show;
use crate::serial::{ExporterState, spawn_poller};

#[derive(Clone)]
struct AppState {
    exporter: Arc<RwLock<ExporterState>>,
    ready_max_age: Duration,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if handle_cli_args(&args)? {
        return Ok(());
    }

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = Config::from_env()?;
    let ready_max_age = config.poll_interval.saturating_mul(3);
    let listen_addr = config.listen_addr;

    info!(
        listen_addr = %listen_addr,
        serial_device = %config.serial_device,
        serial_baud = config.serial_baud,
        poll_interval_secs = config.poll_interval.as_secs_f64(),
        serial_timeout_secs = config.serial_timeout.as_secs_f64(),
        "starting cyberpower-ats-exporter"
    );

    let exporter = Arc::new(RwLock::new(ExporterState::default()));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let poller_handle = spawn_poller(config, Arc::clone(&exporter), shutdown_rx)
        .context("failed to spawn serial poller thread")?;

    let app_state = AppState {
        exporter,
        ready_max_age,
    };

    let router = Router::new()
        .route("/metrics", get(metrics_handler))
        .route("/status", get(status_handler))
        .route("/healthz", get(healthz_handler))
        .route("/readyz", get(readyz_handler))
        .with_state(app_state);

    let listener = TcpListener::bind(listen_addr)
        .await
        .with_context(|| format!("failed to bind HTTP server to {listen_addr}"))?;

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server exited with error")?;

    let _ = shutdown_tx.send(true);
    if poller_handle.join().is_err() {
        warn!("serial poller thread panicked during shutdown");
    }

    info!("shutdown complete");
    Ok(())
}

fn handle_cli_args(args: &[String]) -> Result<bool> {
    let Some(first) = args.first() else {
        return Ok(false);
    };

    match first.as_str() {
        "--parse-file" => {
            let path = args
                .get(1)
                .context("--parse-file requires a file path argument")?;
            if args.len() > 2 {
                bail!("unexpected extra argument '{}' after '{path}'", args[2]);
            }
            let raw = fs::read_to_string(path)
                .with_context(|| format!("failed to read '{path}'"))?;
            let status =
                parse_devsta_show(&raw).with_context(|| format!("failed to parse '{path}'"))?;
            let now_unix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            let snapshot = MetricsSnapshot {
                status: Some(status),
                scrape_success: true,
                poll_errors_total: 0,
                last_poll_timestamp_seconds: now_unix,
            };
            print!("{}", render_prometheus(&snapshot));
            Ok(true)
        }
        "-h" | "--help" => {
            println!(
                "Usage: cyberpower-ats-exporter [--parse-file <path>]\n\n\
                 Runs a Prometheus exporter for the CyberPower PDU24001 ATS over serial.\n\
                 Use --parse-file <path> to parse a saved `devsta show` dump and print metrics."
            );
            Ok(true)
        }
        other => {
            bail!("unknown argument '{other}' (try --help)");
        }
    }
}

async fn metrics_handler(State(state): State<AppState>) -> Response {
    let body = {
        let guard = state.exporter.read().expect("exporter state lock poisoned");
        render_prometheus(&guard.metrics)
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, PROMETHEUS_CONTENT_TYPE)],
        body,
    )
        .into_response()
}

async fn status_handler(State(state): State<AppState>) -> Response {
    let raw = {
        let guard = state.exporter.read().expect("exporter state lock poisoned");
        guard.raw_status.clone()
    };
    match raw {
        Some(text) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            text,
        )
            .into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "no successful poll yet\n",
        )
            .into_response(),
    }
}

async fn healthz_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "ok\n",
    )
}

async fn readyz_handler(State(state): State<AppState>) -> impl IntoResponse {
    let ready = {
        let guard = state.exporter.read().expect("exporter state lock poisoned");
        guard
            .last_success_instant
            .is_some_and(|last| last.elapsed() <= state.ready_max_age)
    };

    if ready {
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "ok\n",
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            "stale or no successful poll\n",
        )
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
