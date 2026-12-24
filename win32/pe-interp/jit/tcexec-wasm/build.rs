fn main() {
    // A case's modules are a second wasm module with this one's memory and table.
    println!("cargo:rustc-link-arg-cdylib=--export-table");
    println!("cargo:rustc-link-arg-cdylib=--growable-table");
}
