# XDM licence server.
#
# Build from this directory (the crate builds standalone outside the workspace):
#   docker build -t xdm-license-server .
#
# Run behind an HTTPS reverse proxy (see README.md):
#   docker run -d --name license-server -p 127.0.0.1:8787:8787 \
#     -v /srv/xdm-license:/data xdm-license-server

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml ./
COPY src ./src
RUN cargo build --release --bin license-server

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin dp \
    && mkdir -p /data && chown dp:dp /data && chmod 0700 /data
COPY --from=build /src/target/release/license-server /usr/local/bin/license-server
USER dp
VOLUME ["/data"]
EXPOSE 8787
ENV DP_DATA_DIR=/data \
    DP_LISTEN=0.0.0.0:8787
HEALTHCHECK --interval=30s --timeout=3s --retries=3 \
    CMD ["/bin/bash", "-c","exec 3<>/dev/tcp/127.0.0.1/8787 && printf 'GET /healthz HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q ok <&3"]
ENTRYPOINT ["license-server"]
# --trust-proxy: the container is only reachable through your reverse proxy,
# which sets X-Forwarded-For (needed for per-client rate limiting and audit IPs).
CMD ["serve", "--trust-proxy"]
