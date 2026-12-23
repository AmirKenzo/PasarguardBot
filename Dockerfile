# syntax=docker/dockerfile:1.20

FROM oven/bun:1-slim AS frontend-build

WORKDIR /app/frontend

COPY frontend/package.json frontend/bun.lock ./
RUN --mount=type=cache,id=pasarguardbot-bun,target=/root/.bun/install/cache \
    bun install --frozen-lockfile

COPY frontend/ ./
RUN bun run build

# CI reads the Rust version from this line (.github/actions/setup-rust).
FROM rust:1.100-slim-bookworm AS rust-build

ENV CARGO_BUILD_TARGET=x86_64-unknown-linux-musl

WORKDIR /build

RUN apt-get update \
    && apt-get install -y --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add "$CARGO_BUILD_TARGET"

# Dependencies get a layer of their own: the GitHub cache does not keep cache mounts.
COPY --parents Cargo.toml Cargo.lock crates/**/Cargo.toml ./
RUN for manifest in $(find crates -name Cargo.toml); do \
        src="$(dirname "$manifest")/src" \
        && mkdir -p "$src" \
        && touch "$src/lib.rs"; \
    done \
    && echo 'fn main() {}' > crates/app/src/main.rs \
    && cargo build --release --locked --bin pasarguardbot \
    && rm -rf crates

COPY locales/ locales/
COPY crates/ crates/
# The sources can be older than the empty crates above, and cargo would keep those.
RUN find crates -name '*.rs' -exec touch {} + \
    && cargo build --release --locked --bin pasarguardbot \
    && mv "target/$CARGO_BUILD_TARGET/release/pasarguardbot" /pasarguardbot

# mariadb-client newer than 11.4 insists on TLS and could not back up older servers.
FROM debian:bookworm-slim

WORKDIR /app

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        iputils-ping \
        mariadb-client \
        tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p logs sessions data/pwa_icons

COPY --from=frontend-build /app/frontend/dist ./frontend/dist
COPY --from=rust-build /pasarguardbot ./pasarguardbot

RUN ./pasarguardbot --version && mariadb-dump --version

# Version labels last: REVISION changes on every commit.
ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="PasarguardBot" \
      org.opencontainers.image.description="PasarguardBot Telegram management bot" \
      org.opencontainers.image.source="https://github.com/AmirKenzo/PasarguardBot" \
      org.opencontainers.image.url="https://github.com/AmirKenzo/PasarguardBot" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"

CMD ["/app/pasarguardbot"]
