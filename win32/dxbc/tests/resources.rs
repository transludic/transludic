//! Resource definitions built by hand: the layout of model 5.1, which D3DCompiler_43.dll doesn't write, and
//! damage that a changed byte doesn't make. The recorded ones are compared in shaders.rs.

mod common;

use common::*;
use dxbc::rdef::*;
use dxbc::{Chunk, Container, Error, Result, Shader};

fn parse(data: &[u8]) -> Result<Resources> {
    let chunks = vec![Chunk {
        tag: *b"RDEF",
        offset: 0,
        data,
    }];
    let container = Container {
        checksum: [0; 16],
        chunks,
        trailing: 0,
    };
    Shader::from_container(&container).map(|shader| shader.resources.unwrap())
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

const AB: u32 = u32::from_le_bytes(*b"AB\0\0");

/// Decoding only, after the container in Wine's dlls/d3dcompiler_43/tests/reflection.c
/// (test_reflection_bound_resources_sm51_blob), whose bindings have the space and the number behind.
#[test]
fn bindings_of_5_1() {
    let mut words = vec![0, 0, 1, 60, 0xffff_0501, 0x100, 100];
    words.extend([0x2544_1313, 60, 24, 40, 40, 36, 12, 0]);
    words.extend([100, 2, 5, 4, u32::MAX, 4, 6, 0xc, 7, 3, AB]);
    let resources = parse(&bytes(&words)).unwrap();
    assert_eq!(
        (resources.target, resources.creator.as_str()),
        (0xffff_0501, "AB")
    );
    let expected = Binding {
        name: "AB".into(),
        kind: BindingKind::Texture,
        return_type: BindingReturnType::Float,
        dimension: BindingDimension::Texture2D,
        samples: u32::MAX,
        slot: 4,
        count: 6,
        flags: 0xc,
        space: 7,
        id: 3,
    };
    assert_eq!(resources.bindings, [expected]);

    // The older record size under the newer tag, and a tag that is neither.
    words[10] = 32;
    let error = parse(&bytes(&words)).unwrap_err();
    assert_eq!(
        error,
        Error::Length {
            offset: 40,
            value: 32,
            what: "size of a record"
        }
    );
    words[7] = 5;
    assert!(matches!(
        parse(&bytes(&words)),
        Err(Error::Value {
            offset: 28,
            value: 5,
            ..
        })
    ));
}

/// One buffer with one variable, a struct with a float in it, in the layout of model 4.0.
fn model_4() -> Vec<u32> {
    let (buffer, variable, outer, member, inner, name) = (28, 52, 76, 92, 104, 120);
    [
        [1, buffer, 0, 0, 0xffff_0400, 0, name].as_slice(),
        &[name, 1, variable, 16, 0, 0],
        &[name, 0, 16, 2, outer, 0],
        &[5, 4 << 16 | 1, 1 << 16, member],
        &[name, inner, 0],
        &[3 << 16, 1 << 16 | 1, 0, 0],
        &[AB],
    ]
    .concat()
}

#[test]
fn types_in_a_circle() {
    let mut words = model_4();
    let resources = parse(&bytes(&words)).unwrap();
    let variable = &resources.buffers[0].variables[0];
    let outer = &resources.types[variable.ty];
    assert_eq!(
        (outer.class, outer.columns, outer.members.len()),
        (TypeClass::Struct, 4, 1)
    );
    let inner = &resources.types[outer.members[0].ty];
    assert_eq!(
        (inner.class, inner.base, inner.name.as_ref()),
        (TypeClass::Scalar, BaseType::Float, None)
    );

    words[24] = 76; // the member has the type it is in
    let error = parse(&bytes(&words)).unwrap_err();
    assert_eq!(error, Error::CircularType { offset: 76 });
}

/// A name's offset is 0 for no name; a type's name in the first byte would be the count of buffers.
#[test]
fn a_type_without_a_name() {
    let (buffer, variable, ty, name) = (60, 84, 124, 160);
    let mut words = vec![1, buffer, 0, 0, 0xffff_0500, 0, name];
    words.extend([u32::from_le_bytes(*b"RD11"), 60, 24, 32, 40, 36, 12, 0]);
    words.extend([name, 1, variable, 16, 0, 0]);
    words.extend([name, 0, 4, 2, ty, 0, 0, 0, 0, 0]);
    words.extend([3 << 16, 1 << 16 | 1, 0, 0, 0, 0, 0, 0, 0]);
    words.push(AB);
    let names = |words: &[u32]| {
        let types = parse(&bytes(words)).unwrap().types;
        types.into_iter().map(|ty| ty.name).collect::<Vec<_>>()
    };
    assert_eq!(names(&words), [None]);
    words[39] = name;
    assert_eq!(names(&words), [Some("AB".into())]);
}

/// Many variables with one long name: the file has it once, the decoded data would have it every time.
#[test]
fn a_name_used_over_and_over() {
    let (variables, name) = (4000u32, 4000usize);
    let table = 52;
    let ty = table + variables * 24;
    let text = ty + 16;
    let mut words = vec![
        1,
        28,
        0,
        0,
        0xffff_0400,
        0,
        text,
        text,
        variables,
        table,
        16,
        0,
        0,
    ];
    for _ in 0..variables {
        words.extend([text, 0, 4, 2, ty, 0]);
    }
    words.extend([3 << 16, 1 << 16 | 1, 0, 0]);
    let mut data = bytes(&words);
    data.extend(vec![b'n'; name]);
    data.push(0);
    assert!(matches!(parse(&data), Err(Error::TooMuchData { .. })));
    data.truncate(text as usize);
    data.extend(b"short\0");
    assert_eq!(
        parse(&data).unwrap().buffers[0].variables.len(),
        variables as usize
    );

    // Counts far beyond the data are refused before anything is reserved for them.
    words[8] = u32::MAX;
    assert!(matches!(
        parse(&bytes(&words)),
        Err(Error::Truncated { .. })
    ));
}

/// Stripped shaders and containers without a program are no error.
#[test]
fn missing_parts() {
    let mut empty = b"DXBC".to_vec();
    empty.extend([0; 16]);
    empty.extend(bytes(&[1, 32, 0]));
    let shader = decode_unverified(&empty).unwrap();
    assert!(shader.program.is_none() && shader.resources.is_none() && shader.stats.is_none());
}
