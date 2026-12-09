# nubeshelf — single-binary OneDrive drive: frontend built by Trunk (Rust/WASM), backend by Rust,
# shipped on a slim Debian runtime (spec §8).
#
# THE ORDER IS THE CONTRACT. `rust-embed` reads `frontend/dist/` at *compile time* of the backend
# crate, so the frontend stage must have produced a real bundle before `cargo build --release`
# starts. Copy the dist in first, then build. Build the backend first and you get a binary that
# serves 503 "前端尚未构建" forever, with no build error to tell you so — the same trap `cargo test`
# falls into on a fresh clone (see README 构建顺序).
#
# syntax is left at the default (no BuildKit-only features): this file builds with plain `docker build`.

# ----------------------------------------------------------------------------------------------
# 1/3 前端 — Yew + Trunk → frontend/dist
# ----------------------------------------------------------------------------------------------
# The full build needs a much newer Rust than the backend's MSRV (see README §2.1): the frontend
# crate's floor is 1.84 and the pinned toolchain here is 1.99.1, matching `rust-version` in
# frontend/Cargo.toml's toolchain story and Cargo.lock's resolution. The backend stage below
# deliberately keeps its own image so its 1.82 MSRV contract is unchanged.
FROM rust:1.99.1-slim-bookworm AS frontend

WORKDIR /app/frontend

# Trunk drives cargo for the wasm32 target and then runs wasm-bindgen/wasm-opt; both tools are
# fetched by Trunk itself during the build. Trunk is pinned (--locked, exact version) so the
# image builds the same tool the lockfile/config in this repo were written against (Trunk.toml
# also declares trunk-version = "0.22.2").
RUN rustup target add wasm32-unknown-unknown && \
    cargo install --locked trunk --version 0.22.2

# Manifest + lockfile + Trunk config first, then the sources: `trunk build` writes dist/ next to
# the sources, which is exactly the path the backend stage copies and exactly the path
# rust-embed's `frontend/dist/` literal expects. The committed dist/ (and target/) from the build
# context are deliberately not copied — the bundle in the image is the one this stage produces.
COPY frontend/Cargo.toml frontend/Cargo.lock frontend/index.html frontend/Trunk.toml ./
COPY frontend/src ./src
RUN trunk build --release --locked

# ----------------------------------------------------------------------------------------------
# 2/3 后端 — Rust + Actix → target/release/nubeshelf
# ----------------------------------------------------------------------------------------------
FROM rust:slim-bookworm AS backend

WORKDIR /app

# No apt-get: the dependency tree is pure Rust on the TLS side (reqwest with `rustls-tls`, no
# native-tls/openssl), and `rust:slim-bookworm` already carries the C toolchain the few crates that
# need one (ring, zstd) require. Verified against the linked binary: it needs only libc, libm and
# libgcc, so nothing has to be installed to build it and nothing to run it.

# -- Layer-cached dependency build ---------------------------------------------------------------
# Cargo can't fetch-and-build dependencies without a crate to build them for, so a stub crate with
# the real manifest compiles the whole dependency graph into target/. When the real sources land
# below, only `nubeshelf` itself recompiles. The stub must satisfy both targets Cargo.toml declares
# (a lib and a bin), or the build fails before it has compiled anything.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && \
    echo "// stub for the dependency layer; replaced by the real sources below" > src/lib.rs && \
    echo "fn main() {}" > src/main.rs && \
    cargo build --release && \
    rm -rf src

# The embedded bundle, BEFORE the backend compiles. rust-embed's folder literal is resolved relative
# to the workspace root, i.e. this WORKDIR.
COPY --from=frontend /app/frontend/dist ./frontend/dist

# The real sources, then the rebuild.
#
# `touch` is not decoration. `COPY` preserves the mtimes of the files in the build context, which are
# *older* than the artefacts the stub layer just produced, so cargo's mtime fingerprint would call the
# crate fresh and re-link the stub — a 400 KB `fn main() {}` shipped as if it were the server. Updating
# the mtimes (and dropping the crate's own fingerprints and outputs) is what forces the real compile.
# Without this the image builds green and the container exits 0 in silence.
COPY src ./src
COPY tests ./tests
RUN find src tests -type f -exec touch {} + && \
    rm -rf target/release/nubeshelf target/release/.fingerprint/nubeshelf-* target/release/deps/nubeshelf-* && \
    cargo build --release --bin nubeshelf && \
    # Fail the build rather than ship a stub: the real server is tens of megabytes once the SPA is
    # embedded, and it must answer --help with clap's usage text.
    test "$(stat -c %s target/release/nubeshelf)" -gt 4000000 && \
    ./target/release/nubeshelf --help | grep -q -- --data-dir

# ----------------------------------------------------------------------------------------------
# 3/3 运行时 — the shipped image
# ----------------------------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

# ca-certificates is not needed by the binary itself (rustls ships webpki-roots), but a slim image
# without any CA store makes every later debugging step — curl, wget — fail, and it costs one layer.
RUN apt-get update && \
    apt-get install -y --no-install-recommends ca-certificates && \
    rm -rf /var/lib/apt/lists/*

COPY --from=backend /app/target/release/nubeshelf /usr/local/bin/nubeshelf

# The only writable directory: sled's data dir lives here (spec §3 — no config file, no env vars,
# the CLI takes only --listen and --data-dir).
VOLUME /data

EXPOSE 8080

# Exec form, so the binary is PID 1 and receives SIGTERM from `docker stop` (sled flushes on drop).
CMD ["nubeshelf", "--listen", "0.0.0.0:8080", "--data-dir", "/data"]
