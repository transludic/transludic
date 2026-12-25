//! Element indices in parameter names (issue 989), as Microsoft's d3dx9_27 answers them:
//! tools/wineprobe/d3dx9_effect_raw_names.c and its .ms-d3dx9_27.txt ("GetParameterByName"
//! lines) on `float3 v3[2]`. The index is decimal digits (wrapping in 32 bits) and a closing
//! bracket; blanks, signs and letters make no parameter (Wine's atoi reads "v3[ 1]" as element
//! 1, which Microsoft doesn't).

use super::effect_mixed_test_data::MIXED_FX;
use super::fx::Effect;

#[test]
fn element_index_is_digits_in_brackets() {
    let e = Effect::parse(MIXED_FX).unwrap();
    let v3 = e.get_parameter_by_name(None, "v3").unwrap();
    let (e0, e1) = (e.params[v3].members[0], e.params[v3].members[1]);
    for (name, want) in [
        ("v3[0]", Some(e0)),
        ("v3[1]", Some(e1)),
        ("v3[ 1]", None),
        ("v3[\t1]", None),
        ("v3[-1]", None),
        ("v3[abc]", None),
        ("v3[1x]", None),
        ("v3[+1]", None),
        ("v3[- 1]", None),
        ("v3[-0]", None),
        ("v3[2]", None),
        ("v3[4294967295]", None),
        // 32-bit wrap: 4294967296 is 0, 4294967297 is 1.
        ("v3[4294967296]", Some(e0)),
        ("v3[4294967297]", Some(e1)),
        ("v3[]", None),
        ("v3[1", None),
        ("v3[01]", Some(e1)),
        ("v3[1].x", None),
        ("v3[ 0]", None),
    ] {
        assert_eq!(e.get_parameter_by_name(None, name), want, "{name}");
    }
    // Through the array's handle: neither its own name nor an index alone is a parameter.
    assert_eq!(e.get_parameter_by_name(Some(v3), "v3"), None);
    assert_eq!(e.get_parameter_by_name(Some(v3), "[0]"), None);
    assert_eq!(e.get_parameter_by_name(Some(e0), "x"), None);
}
