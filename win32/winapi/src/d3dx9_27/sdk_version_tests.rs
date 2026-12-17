// provenance-begin: wine-data/fact dlls/d3dx9_36/effect.c, include/d3dx9effect.h (D3DX_SDK_VERSION conditionals) (borderline: see plans/PROVENANCE_INVENTORY.md)
//! The D3DX_SDK_VERSION conditionals of Wine's d3dx9 (wine-12.0-rc1; every d3dx9_NN is built
//! from dlls/d3dx9_36 with -DD3DX_SDK_VERSION=NN) as a table, to show which versions behave
//! as d3dx9_27 (winapi::DLL_ALIASES).

/// (where, what the condition selects for a version). Each site's file:line was read in
/// wine-12.0-rc1; `<= 36` marks the rows that only HLSL compilation reads.
type Row = (&'static str, bool, fn(u32) -> u32);

const ROWS: &[Row] = &[
    (
        "dlls/d3dx9_36/effect.c:4298 DeleteParameterBlock (>= 26)",
        false,
        |v| (v >= 26) as u32,
    ),
    (
        "dlls/d3dx9_36/effect.c:4601 vtable DeleteParameterBlock (>= 26)",
        false,
        |v| (v >= 26) as u32,
    ),
    (
        "include/d3dx9effect.h:291 DeleteParameterBlock (>= 26)",
        false,
        |v| (v >= 26) as u32,
    ),
    (
        "dlls/d3dx9_36/effect.c:4442 SetRawValue (>= 27)",
        false,
        |v| (v >= 27) as u32,
    ),
    (
        "dlls/d3dx9_36/effect.c:4605 vtable SetRawValue (>= 27)",
        false,
        |v| (v >= 27) as u32,
    ),
    (
        "include/d3dx9effect.h:295 SetRawValue (>= 27)",
        false,
        |v| (v >= 27) as u32,
    ),
    (
        "include/d3dx9effect.h:200-206 IID_ID3DXEffect (<= 25, == 26, else)",
        false,
        |v| {
            if v <= 25 {
                0
            } else if v == 26 {
                1
            } else {
                2
            }
        },
    ),
    (
        "dlls/d3dx9_36/effect.c:6701 effect HLSL backwards compatibility (<= 36)",
        true,
        |v| (v <= 36) as u32,
    ),
    (
        "dlls/d3dx9_36/shader.c:457 D3DXCompileShader backwards compatibility (<= 36)",
        true,
        |v| (v <= 36) as u32,
    ),
    (
        "dlls/d3dx9_36/shader.c:197-199 assembler's d3dcompiler (== 42, == 43, else)",
        false,
        |v| {
            if v == 42 {
                0
            } else if v == 43 {
                1
            } else {
                2
            }
        },
    ),
    (
        "dlls/d3dx9_36/shader.c:460 compiler: vkd3d (< 42) or D3DCompile",
        false,
        |v| (v < 42) as u32,
    ),
    (
        "dlls/d3dx9_36/shader.c:465 the version given to vkd3d's compiler, read at \
         libs/vkd3d/libs/vkd3d-utils/vkd3d_utils_main.c:283 (> 43), 493/496 (>= 37), \
         506 (<= 39), 513 (< 42)",
        true,
        |v| {
            (v > 43) as u32
                | ((v >= 37) as u32) << 1
                | ((v <= 39) as u32) << 2
                | ((v < 42) as u32) << 3
        },
    ),
    (
        "include/d3dx9shader.h:119 IID_ID3DXConstantTable (< 43)",
        false,
        |v| (v < 43) as u32,
    ),
    // main.c:31 D3DXCheckVersion compares the DLL's own version: winapi has none.
];

fn differs(a: u32, b: u32) -> Vec<(&'static str, bool)> {
    ROWS.iter()
        .filter(|(_, _, f)| f(a) != f(b))
        .map(|(site, hlsl, _)| (*site, *hlsl))
        .collect()
}

#[test]
fn aliases_behave_as_27() {
    for v in [29, 30, 31, 34, 35] {
        assert_eq!(differs(v, 27), [], "d3dx9_{v}");
    }
    // 41: only the HLSL compile rows (no D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY, and the
    // version vkd3d is told), which winapi has no compiler to read yet.
    let d41 = differs(41, 27);
    assert!(!d41.is_empty());
    assert!(d41.iter().all(|(_, hlsl)| *hlsl), "{d41:?}");
    // 26: only the effect interface rows (IID, no SetRawValue), which d3dx9_27/sdk.rs selects
    // per program.
    let d26: Vec<&str> = differs(26, 27).iter().map(|(site, _)| *site).collect();
    assert_eq!(
        d26,
        [
            "dlls/d3dx9_36/effect.c:4442 SetRawValue (>= 27)",
            "dlls/d3dx9_36/effect.c:4605 vtable SetRawValue (>= 27)",
            "include/d3dx9effect.h:295 SetRawValue (>= 27)",
            "include/d3dx9effect.h:200-206 IID_ID3DXEffect (<= 25, == 26, else)",
        ]
    );
}

#[test]
fn alias_list() {
    for v in [
        "d3dx9_26", "d3dx9_29", "d3dx9_30", "d3dx9_31", "d3dx9_34", "d3dx9_35", "d3dx9_41",
    ] {
        assert_eq!(crate::winapi_dll(v), "d3dx9_27", "{v}");
    }
    for own in ["d3dx9_27", "d3dx9_33", "d3dx9_36"] {
        assert_eq!(crate::winapi_dll(own), own);
    }
}
// provenance-end
