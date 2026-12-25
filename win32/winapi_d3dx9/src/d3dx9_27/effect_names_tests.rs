//! Element indices in parameter names (issue 989): "w[ 2]" is element 2, "w[-1]" is past the
//! elements and no parameter, as C's atoi reads the index.
//!
//! ```hlsl
//! float4 w[3]; float2 sm[3]; float4x4 cb[2]; row_major float4x4 rb[2];
//! struct S { float4 a; float4 b; }; S st;
//! ```

use super::effect_consts_test_data::CONSTS_FX;
use super::fx::Effect;

#[test]
fn element_index_is_read_as_atoi() {
    let e = Effect::parse(CONSTS_FX).unwrap();
    let w = e.get_parameter_by_name(None, "w").unwrap();
    let elem = |k: usize| Some(e.params[w].members[k]);
    for (name, want) in [
        ("w[0]", elem(0)),
        ("w[2]", elem(2)),
        ("w[ 2]", elem(2)),
        ("w[\t1]", elem(1)),
        ("w[+1]", elem(1)),
        ("w[1x]", elem(1)),
        ("w[abc]", elem(0)),
        ("w[3]", None),
        ("w[-1]", None),
        ("w[- 1]", elem(0)),
        ("w[-0]", elem(0)),
        // Past 32 bits the value wraps: 4294967297 is 1.
        ("w[4294967297]", elem(1)),
        ("w[4294967295]", None),
        ("w[]", None),
        ("w[1", None),
    ] {
        assert_eq!(e.get_parameter_by_name(None, name), want, "{name}");
    }
    // The same through a parent handle and in the middle of a path.
    let st = e.get_parameter_by_name(None, "st").unwrap();
    assert_eq!(
        e.get_parameter_by_name(Some(st), "a"),
        e.get_parameter_by_name(None, "st.a")
    );
    let cb = e.get_parameter_by_name(None, "cb").unwrap();
    assert_eq!(
        e.get_parameter_by_name(None, "cb[ 1]"),
        Some(e.params[cb].members[1])
    );
    assert_eq!(e.get_parameter_by_name(None, "cb[-1]"), None);
}
