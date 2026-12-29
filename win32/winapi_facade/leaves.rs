// The split-out winapi crates (win32/<dir>, package <dir>), whose src build.rs scans beside the
// core's for EXPORT_KINDS and BUILTIN_TABLE, and whose modules src/lib.rs re-exports. A crate
// split out of win32/winapi is added here, to this crate's Cargo.toml dependencies and to
// src/lib.rs's `pub use` lines (deusex-web traces/crate-split-map.md); every_dllexport_is_listed
// goes red on a win32/winapi_* crate on disk that this list lacks. `include!`d by build.rs and by
// src/lib.rs's tests.
const LEAF_CRATES: &[&str] = &[
    "winapi_compat",
    "winapi_d3dx9",
    "winapi_dsound",
    "winapi_dx_legacy",
    "winapi_misc",
    "winapi_msvcrt",
    "winapi_winmm",
];
