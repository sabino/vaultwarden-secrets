FROM rust:1.94-slim-trixie AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY examples/pilot.rs examples/pilot.rs
COPY provisioning/ provisioning/
RUN cargo build --locked --release --bin vws --example pilot

FROM debian:trixie-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates coreutils libstdc++6 libssl3t64 \
    && rm -r /var/lib/apt/lists/* && mkdir /opt/bw
COPY --from=builder /src/target/release/vws /usr/local/bin/vws
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/vws", "--config", "/run/secrets/config.toml"]
CMD ["check"]

FROM runtime AS pilot
USER root
RUN apt-get update && apt-get install -y --no-install-recommends postgresql-client && rm -r /var/lib/apt/lists/*
COPY --from=builder /src/target/release/examples/pilot /usr/local/bin/probe
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/probe"]
CMD []

FROM runtime AS default
