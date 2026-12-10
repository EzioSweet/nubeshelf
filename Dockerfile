# nubeshelf — single-binary OneDrive drive: frontend built by Trunk (Rust/WASM), backend by Rust,
# shipped on an Alpine (musl) runtime (spec §8). Every stage is Alpine: the host target of the
# rust:*-alpine images is x86_64-unknown-linux-musl, so the backend is a static musl binary.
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
# Both crates carry the same MSRV (1.92, see README §2.1), but the full build still pins a much
# newer toolchain for this stage: 1.99.1, matching the resolution Cargo.lock was written against.
# The backend stage below deliberately keeps its own image, pinned to exactly the 1.92 MSRV, so
# the backend contract is proven by the image that builds it.
FROM rust:1.99.1-alpine AS frontend

WORKDIR /app/frontend

# build-base gives trunk's own compile a C toolchain on the musl host; perl is for ring (pulled in
# transitively by the frontend dependency tree) assembly generation.
RUN apk add --no-cache build-base perl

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
FROM rust:1.92-alpine AS backend

WORKDIR /app

# The dependency tree is pure Rust on the TLS side (reqwest with `rustls-tls` -- ring +
# webpki-roots, no native-tls/openssl), so the musl build needs only ring's build-time tools:
# a C compiler (build-base) and perl for its assembly generation, plus linux-headers for the
# syscalls ring probes. The resulting x86_64-unknown-linux-musl binary is statically linked --
# nothing has to be installed to run it. The image is pinned to the 1.92 MSRV on purpose --
# a green build here is the MSRV contract.
RUN apk add --no-cache build-base perl linux-headers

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
RUN find src tests -type f -exec touch {} \; && \
    rm -rf target/release/nubeshelf target/release/.fingerprint/nubeshelf-* target/release/deps/nubeshelf-* && \
    cargo build --release --bin nubeshelf && \
    # Fail the build rather than ship a stub: the real server is tens of megabytes once the SPA is
    # embedded, and it must answer --help with clap's usage text. BusyBox wc, not GNU stat -c.
    test "$(wc -c < target/release/nubeshelf)" -gt 4000000 && \
    ./target/release/nubeshelf --help | grep -q -- --data-dir

# ----------------------------------------------------------------------------------------------
# 3/3 运行时 — the shipped image
# ----------------------------------------------------------------------------------------------
FROM alpine:3.22 AS runtime

# ca-certificates is not needed by the binary itself (rustls ships webpki-roots), but an Alpine
# image without any CA store makes every later debugging step — wget, openssl — fail, and it
# costs one layer. The musl binary is static, so nothing else has to be installed to run it.
RUN apk add --no-cache ca-certificates

COPY --from=backend /app/target/release/nubeshelf /usr/local/bin/nubeshelf

# The only writable directory: sled's data dir lives here (spec §3 — no config file and no env-var
# settings, the CLI takes only --listen and --data-dir; RUST_LOG may still tune log verbosity, and
# logs go to stderr, so `docker logs` shows startup and request lines).
VOLUME /data

EXPOSE 8080

# Exec form, so the binary is PID 1 and receives SIGTERM from `docker stop` (sled flushes on drop).
CMD ["nubeshelf", "--listen", "0.0.0.0:8080", "--data-dir", "/data"]
