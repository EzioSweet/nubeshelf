//! Declares the embedded frontend as a build input.
//!
//! `rust-embed` reads `frontend/dist` at compile time. In a debug build it also emits its own
//! `rerun-if-changed` lines per asset, but a release build embeds the bytes and tells cargo nothing:
//! so after `npm run build` adds a *new* file — a font, an icon, a chunk the bundler started
//! splitting — an incremental `cargo build --release` can ship a binary that does not contain it,
//! and the only symptom is one 404 in the browser.
//!
//! Watching the directory is the edge cargo cannot infer on its own: a file no source line mentions
//! adds no dependency. Nothing is generated here; the file exists purely for its `cargo:` lines.
//! `frontend/dist` always exists in a checkout (`frontend/dist/.gitkeep` is committed for exactly
//! that reason), so this never warns about a missing path.
fn main() {
    println!("cargo:rerun-if-changed=frontend/dist");
}
