
# syntax=docker/dockerfile:1

# Frontend build
FROM node:26-alpine AS frontend

ARG SKIP_FRONTEND=0

WORKDIR /app/codasaurus-frontend

COPY codasaurus-frontend/package.json codasaurus-frontend/package-lock.json ./

RUN --mount=type=cache,target=/root/.npm \
    if [ "$SKIP_FRONTEND" != "1" ]; then \
    npm ci --ignore-scripts; \
    fi

COPY codasaurus-frontend/ ./

RUN if [ "$SKIP_FRONTEND" = "1" ]; then \
    mkdir -p dist && \
    printf '<!doctype html><title>Codasaurus</title>' > dist/index.html; \
    else \
    npm run build; \
    fi


# Backend build — keep the Rust version aligned with rust-toolchain.toml.
FROM rust:1.101.0-slim-bookworm AS backend

WORKDIR /app

ENV CODASAURUS_SKIP_FRONTEND_BUILD=1

COPY Cargo.toml Cargo.lock build.rs ./
COPY src/ ./src/
COPY migrations/ ./migrations/
COPY assets/ ./assets/

COPY --from=frontend /app/codasaurus-frontend/dist/ codasaurus-frontend/dist/

# Rebuild the application while retaining cached dependencies.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target,sharing=locked \
    cargo clean --release -p codasaurus \
    && cargo build --release --locked \
    && cp target/release/codasaurus /app/codasaurus


# Production runtime
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 65532 codasaurus \
    && useradd --system \
    --no-log-init \
    --uid 65532 \
    --gid codasaurus \
    --home-dir /data \
    --create-home \
    codasaurus \
    && mkdir -p /tmp/codasaurus \
    && chown -R 65532:65532 /data /tmp/codasaurus

WORKDIR /app

COPY --link --from=frontend /app/codasaurus-frontend/dist/ /app/codasaurus-frontend/dist/
COPY --link --from=backend /app/codasaurus /usr/local/bin/codasaurus

ENV PORT=3000 \
    CODASAURUS_DATA_DIR=/data \
    HOME=/data

USER 65532:65532

EXPOSE 3000

# Allow sufficient time for startup and the CLI's 5-second request timeout.
HEALTHCHECK --interval=30s --timeout=8s --start-period=90s --retries=5 \
    CMD ["codasaurus", "health", "--ready"]

ENTRYPOINT ["codasaurus"]
CMD ["serve", "--host", "0.0.0.0"]
