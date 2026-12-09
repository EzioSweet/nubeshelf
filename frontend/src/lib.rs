#![allow(special_module_name)]

pub mod api;
pub mod app;
pub mod components;
// `src/lib.rs` (this file) and `src/lib/mod.rs` would otherwise be ambiguous
// candidates for a module named `lib`; point at the directory module explicitly.
#[path = "lib/mod.rs"]
pub mod lib;
pub mod route;
pub mod state;
pub mod styles;
pub mod types;
pub mod views;
