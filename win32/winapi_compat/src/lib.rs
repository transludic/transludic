//! Game & legacy compatibility leaf crate (`wing32`, `storm`, `starcraft`), split out of
//! `win32/winapi` so edits here rebuild this crate instead of the core (deusex-web
//! traces/crate-split-map.md). Users depend on `win32/winapi_facade`, which re-exports these
//! modules as `winapi::<mod>` and calls `register_hooks` at startup.
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// Core items at `crate::*` so moved modules keep their `crate::...` imports unchanged.
#[allow(unused_imports)]
use ::winapi::*;

pub mod starcraft;
pub mod storm;
pub mod wing32;

fn install_game_shims(ctx: &runtime::Context) {
    // Storm's SCode programs in Rust (storm.rs), if the program has the known storm.dll.
    storm::install(ctx);
    // The StarCraft demo's view, moved by touch drags (starcraft.rs), if the exe is that one.
    starcraft::install(ctx);
}

/// Register game-shim installation hooks (`storm`, `starcraft`) with `winapi` core.
/// Idempotent; called at startup by `winapi_facade::install_leaf_hooks`.
pub fn register_hooks() {
    ::winapi::hooks::install_game_shims(install_game_shims);
}
