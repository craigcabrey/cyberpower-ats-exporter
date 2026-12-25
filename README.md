# cyberpower-ats-exporter

Prometheus exporter for CyberPower **PDU24001** automatic transfer switches (`FW 0.9.3`, `HW 1.0`) over their serial CLI (`9600` baud, 8N1).

The exporter holds a dedicated serial connection open in a background thread, logs in automatically (and re-logs in after session idle timeouts), polls `devsta show` on a configurable interval, and serves Prometheus metrics and raw status output over HTTP without blocking scrapes on serial I/O.

## Configuration

All configuration is via environment variables:

| Variable | Default | Description |
| --- | --- | --- |
| `LISTEN_ADDR` | `[::]:9109` | HTTP listen address (IPv6 dual-stack by default for IPv6-primary clusters). |
| `SERIAL_DEVICE` | `/dev/ats` | Path to the USB-to-serial device node. |
| `SERIAL_BAUD` | `9600` | Serial baud rate (8N1, no flow control). |
| `POLL_INTERVAL` | `30s` | Poll interval (e.g. `30s`, `1m`, `2m30s`, or plain seconds like `30`). |
| `SERIAL_TIMEOUT` | `10s` | Per-command serial login/poll deadline. |
| `LIVENESS_MAX_STALE` | `10m` | Maximum time since startup or the last successful poll before `/healthz` returns `503` (forces container restart and `/dev/ats` re-bind). |
| `ATS_USERNAME` | *(required)* | ATS serial CLI username (not required in `--parse-file` mode). |
| `ATS_PASSWORD` | *(required)* | ATS serial CLI password (not required in `--parse-file` mode). |
| `RUST_LOG` | `info` | Tracing filter level (e.g. `info`, `debug`, `cyberpower_ats_exporter=debug`). |

## HTTP Endpoints

- `GET /metrics` — Prometheus text exposition metrics (always returns `200`, reporting `ats_scrape_success 0` before the first poll or when the last poll fails).
- `GET /status` — Latest raw `devsta show` output as `text/plain; charset=utf-8` (`503` before the first successful poll).
- `GET /healthz` — Liveness probe (`200 ok` if a successful poll completed within `LIVENESS_MAX_STALE`, or within `LIVENESS_MAX_STALE` of startup before the first poll; otherwise `503` so Kubernetes recreates the container and re-binds `/dev/ats`).
- `GET /readyz` — Readiness probe (`200 ok` if the last successful poll completed within `3 * POLL_INTERVAL`, otherwise `503`).

## Metrics

- `ats_selected_source{source="a|b"}` (gauge: `1` for active source, `0` for other)
- `ats_preferred_source{source="a|b"}` (gauge: `1` for preferred source, `0` for other)
- `ats_source_voltage_volts{source="a|b"}` (gauge)
- `ats_source_frequency_hertz{source="a|b"}` (gauge)
- `ats_source_ok{source="a|b"}` (gauge: `1` if status is `OK`, `0` otherwise)
- `ats_source_status_info{source="a|b",status="..."}` (gauge: `1`)
- `ats_phase_sync` (gauge: `1` for `Yes`, `0` for `No`)
- `ats_load_amperes` (gauge)
- `ats_load_watts` (gauge)
- `ats_load_va` (gauge)
- `ats_power_factor` (gauge)
- `ats_peak_load_amperes` (gauge)
- `ats_energy_kwh_total` (counter)
- `ats_scrape_success` (gauge: `1` if last poll succeeded, `0` otherwise)
- `ats_poll_errors_total` (counter)
- `ats_last_poll_timestamp_seconds` (gauge)

## Local Usage (`--parse-file`)

Test parsing a captured `devsta show` dump and emit Prometheus metrics without serial hardware:

```sh
cargo run -- --parse-file ./sample-devsta.txt
```

## Kubernetes Secret

Create the credentials secret before deploying:

```sh
kubectl create secret generic cyberpower-ats-credentials \
  -n monitoring \
  --from-literal=username=cyber \
  --from-literal=password=cyber
```

## Build Notes

- `serialport` is compiled with `default-features = false`, so `libudev` is not required for building or cross-compiling (`linux/amd64` and `linux/arm64`).
- The container image is based on `gcr.io/distroless/cc-debian12` and defaults `LISTEN_ADDR` to `[::]:9109`.
