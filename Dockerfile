# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS builder

WORKDIR /app

# Cache dependencies separately from source changes.
# serialport uses default-features = false, so libudev is not required.
COPY Cargo.toml Cargo.lock* ./
RUN mkdir -p src \
    && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked 2>/dev/null || cargo build --release \
    && rm -rf src

COPY src ./src
RUN touch src/main.rs \
    && cargo build --release --locked || cargo build --release

# Using default cc-debian12 (root) because Kubernetes hostPath serial devices
# are typically owned by root:dialout (0660). Override via securityContext if needed.
FROM gcr.io/distroless/cc-debian12

COPY --from=builder /app/target/release/cyberpower-ats-exporter /usr/local/bin/cyberpower-ats-exporter

ENV LISTEN_ADDR="[::]:9109"
ENV SERIAL_DEVICE="/dev/ats"
ENV SERIAL_BAUD="9600"
ENV POLL_INTERVAL="30s"
ENV SERIAL_TIMEOUT="10s"
ENV RUST_LOG="info"

EXPOSE 9109

ENTRYPOINT ["/usr/local/bin/cyberpower-ats-exporter"]
