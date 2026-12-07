//! OUT_DIR/stubs.rs: `STUBS`, a pool of entries for imports winapi lacks. A builtin entry gets no
//! argument, so each import needs one of its own to say which it is: `missing::<N>` panics with
//! the name the loader gave index N.
fn main() {
    const N: usize = 4096;
    let mut s = format!("pub static STUBS: [runtime::ContFn; {N}] = [\n");
    for i in 0..N {
        s.push_str(&format!("    missing::<{i}>,\n"));
    }
    s.push_str("];\n");
    let path = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("stubs.rs");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(s.as_str()) {
        std::fs::write(&path, s).unwrap();
    }
    println!("cargo:rerun-if-changed=build.rs");
}
