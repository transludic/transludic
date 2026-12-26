//! sdk::version_of leaves out a d3dx9 the program ships and translated (deusex-web
//! plans/BUNDLED_MS_DLLS.md): tc binds that DLL's importers to the module, so only the other
//! d3dx9 imports pick this module's interfaces.

use super::sdk;
use crate::test_util::in_own_process;
use runtime::ModuleData;

static D3DX9_30: ModuleData = ModuleData {
    name: "d3dx9_30.dll",
    path: "C:\\Game\\d3dx9_30.dll",
    base: 0xa000,
    size: 0x1000,
    entry: 0,
    is_dll: true,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

#[test]
fn shipped_d3dx9_is_not_served_here() {
    in_own_process(
        concat!(module_path!(), "::shipped_d3dx9_is_not_served_here"),
        || {
            let v =
                |n: &[&str]| sdk::version_of(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
            // Without the module: 26 and 30 both served here, so 27's interface (and a faked line).
            assert_eq!(v(&["d3dx9_26.dll", "d3dx9_30.dll"]), 27);
            crate::program::set_modules_for_tests(&[&D3DX9_30]);
            // With the program's own d3dx9_30: only d3dx9_26 is served here.
            assert_eq!(v(&["d3dx9_26.dll", "d3dx9_30.dll"]), 26);
            assert_eq!(v(&["d3dx9_30.dll"]), 27);
        },
    );
}
