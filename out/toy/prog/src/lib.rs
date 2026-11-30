#[cfg(target_family = "wasm")]
use wasm_bindgen::prelude::*;

#[cfg_attr(target_family = "wasm", wasm_bindgen)]
pub fn main() {
    winapi::program::run(&toy_toyexe::MODULE, &[&toy_toydll::MODULE, ]);
}
