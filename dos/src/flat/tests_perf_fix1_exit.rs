//! P27: DOS exit paths must store open files before reporting exit on the web.

#[test]
fn dos_report_exit_stores_open_files_before_reporting() {
    let src = include_str!("mod.rs");
    let body = src
        .split("\npub fn report_exit(code: u8) {")
        .nth(1)
        .and_then(|s| s.split("\n}\n").next())
        .expect("report_exit not found in dos/src/flat/mod.rs");
    let stores = body.find("host::fs::store_open_files();");
    let report = body.find("host::report(");
    assert!(
        stores.is_some() && stores < report,
        "report_exit must call host::fs::store_open_files() before host::report():\n{body}"
    );
}

#[test]
fn dos_entry_return_stores_open_files() {
    let src = include_str!("mod.rs");
    let after_call = src
        .split("ctx.call32_x86(entry, vec![]);")
        .nth(1)
        .and_then(|s| s.split("\n}\n").next())
        .expect("call32_x86 return path not found in dos/src/flat/mod.rs");
    assert!(
        after_call.contains("host::fs::store_open_files();"),
        "entry point return path must call host::fs::store_open_files():\n{after_call}"
    );
}
