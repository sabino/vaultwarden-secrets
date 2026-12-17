FROM rust:1.94-slim-trixie AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY provisioning/ provisioning/
RUN cargo build --locked --release

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates coreutils libstdc++6 libssl3t64 \
    && rm -r /var/lib/apt/lists/* && mkdir /opt/bw
COPY --from=builder /src/target/release/vws /usr/local/bin/vws
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/vws", "--config", "/run/secrets/config.toml"]
CMD ["check"]
