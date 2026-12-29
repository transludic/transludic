//! The bound of the crate's documentation, measured: decoding never holds more than 64 bytes for each byte
//! of the input and a kilobyte. On wasm32 an allocation that fails ends the whole program. The chunks here
//! name the same bytes over and over, or are as dense as their records allow.

mod common;
#[path = "common/counting.rs"]
mod counting;

use common::*;
use counting::{Most, measured};
use dxbc::{Chunk, Container, Error, Result, Shader};

const BOUND: usize = 64;
const SMALL: usize = 1024;

/// Decodes a container with this one chunk, and says what it took in bytes for each byte of the chunk.
fn decode(name: &str, tag: [u8; 4], data: &[u8]) -> (Result<()>, usize) {
    let chunks = vec![Chunk {
        tag,
        offset: 0,
        data,
    }];
    let container = Container {
        checksum: [0; 16],
        chunks,
        trailing: 0,
    };
    let (shader, peak) = measured(|| Shader::from_container(&container));
    let len = data.len();
    assert!(
        peak <= BOUND * len + SMALL,
        "{name}: {peak} bytes for a chunk of {len}"
    );
    (shader.map(drop), peak.div_ceil(len))
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A chunk under construction: whatever is pointed to goes in before what points to it.
struct Words(Vec<u32>);

impl Words {
    /// Appends the records and says where the first is.
    fn table(&mut self, records: impl IntoIterator<Item = Vec<u32>>) -> u32 {
        let at = self.0.len() as u32 * 4;
        self.0.extend(records.into_iter().flatten());
        at
    }

    /// A string of `length` letters.
    fn name(&mut self, length: u32) -> u32 {
        let mut text = vec![b'n'; length as usize];
        text.resize(text.len() / 4 * 4 + 4, 0);
        let words = text.chunks(4);
        self.table(words.map(|w| vec![u32::from_le_bytes(w.try_into().unwrap())]))
    }
}

/// Resource definitions for model 4.0, or 5.0 when `longer`: the header without its tables.
fn header(longer: bool) -> Words {
    let mut words = vec![0; 7];
    words[4] = if longer { 0xffff_0500 } else { 0xffff_0400 };
    if longer {
        words.extend([u32::from_le_bytes(*b"RD11"), 60, 24, 32, 40, 36, 12, 0]);
    }
    Words(words)
}

/// The whole chunk, with `count` buffers from `table`. `empty` has the compiler's name.
fn buffers(mut w: Words, count: u32, table: u32, empty: u32) -> Vec<u32> {
    (w.0[0], w.0[1], w.0[6]) = (count, table, empty);
    w.0
}

/// One buffer with `count` variables from `table`.
fn variables(mut w: Words, count: u32, table: u32, empty: u32) -> Vec<u32> {
    let buffer = w.table([vec![empty, count, table, 16, 0, 0]]);
    buffers(w, 1, buffer, empty)
}

/// One variable that is a structure with a member of each of these types, all with the name at `name`.
fn members(mut w: Words, name: u32, types: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let longer = w.0[4] == 0xffff_0500;
    let members: Vec<_> = types.into_iter().map(|ty| vec![name, ty, 0]).collect();
    let count = members.len() as u32;
    let table = w.table(members);
    let empty = w.name(0);
    let mut structure = vec![5, 1 << 16 | 1, count << 16, table];
    let mut variable = vec![empty, 0, 4, 2, 0, 0];
    if longer {
        structure.extend([0; 5]);
        variable.extend([0; 4]);
    }
    variable[4] = w.table([structure]);
    let variable = w.table([variable]);
    variables(w, 1, variable, empty)
}

const FLOAT: [u32; 4] = [3 << 16, 1 << 16 | 1, 0, 0];

type Build = fn(u32, u32) -> Vec<u32>;

/// Resource definitions in which `n` records name the same `size` bytes or records.
const SHARED: [(&str, Build); 9] = [
    ("buffers with one table of variables", |n, size| {
        let mut w = header(false);
        let (empty, ty) = (w.name(0), w.table([FLOAT.to_vec()]));
        let table = w.table((0..size).map(|_| vec![empty, 0, 4, 2, ty, 0]));
        let table = w.table((0..n).map(|_| vec![empty, size, table, 16, 0, 0]));
        buffers(w, n, table, empty)
    }),
    ("buffers with one name", |n, size| {
        let mut w = header(false);
        let (empty, name) = (w.name(0), w.name(size));
        let table = w.table((0..n).map(|_| vec![name, 0, 0, 16, 0, 0]));
        buffers(w, n, table, empty)
    }),
    ("bindings with one name", |n, size| {
        let mut w = header(true);
        let (empty, name) = (w.name(0), w.name(size));
        let table = w.table((0..n).map(|_| vec![name, 0, 0, 0, 0, 0, 1, 0]));
        (w.0[2], w.0[3]) = (n, table);
        buffers(w, 0, 0, empty)
    }),
    ("variables with one name", |n, size| {
        let mut w = header(false);
        let (empty, name) = (w.name(0), w.name(size));
        let ty = w.table([FLOAT.to_vec()]);
        let table = w.table((0..n).map(|_| vec![name, 0, 4, 2, ty, 0]));
        variables(w, n, table, empty)
    }),
    ("variables with one default value", |n, size| {
        let mut w = header(false);
        let (empty, value) = (w.name(0), w.name(size));
        let ty = w.table([FLOAT.to_vec()]);
        let table = w.table((0..n).map(|_| vec![empty, 0, size, 2, ty, value]));
        variables(w, n, table, empty)
    }),
    ("types with one table of members", |n, size| {
        let mut w = header(false);
        let (empty, ty) = (w.name(0), w.table([FLOAT.to_vec()]));
        let table = w.table((0..size).map(|_| vec![empty, ty, 0]));
        let types = w.table((0..n).map(|_| vec![5, 0, size << 16, table]));
        members(w, empty, (0..n).map(|i| types + 16 * i))
    }),
    ("members with one name", |n, size| {
        let mut w = header(false);
        let (name, ty) = (w.name(size), w.table([FLOAT.to_vec()]));
        members(w, name, (0..n).map(|_| ty))
    }),
    ("types with one name", |n, size| {
        let mut w = header(true);
        let (empty, name) = (w.name(0), w.name(size));
        let types = w.table((0..n).map(|_| [&FLOAT[..], &[0, 0, 0, 0, name]].concat()));
        members(w, empty, (0..n).map(|i| types + 36 * i))
    }),
    ("classes with one table of interfaces", |n, size| {
        let mut w = header(true);
        let (empty, interface) = (w.name(0), w.table([vec![6, 0, 0, 0, 0, 0, 0, 0, 0]]));
        let table = w.table((0..size).map(|_| vec![interface]));
        let types = w.table((0..n).map(|_| vec![5, 0, 0, 0, 0, 0, size, table, 0]));
        members(w, empty, (0..n).map(|i| types + 36 * i))
    }),
];

/// A signature of `n` elements with one name.
fn signature(tag: [u8; 4], n: u32, size: u32) -> Vec<u32> {
    let mut w = Words(vec![n, 0]);
    let name = w.name(size);
    let stream: &[u32] = if matches!(tag[3], b'5' | b'1') {
        &[0]
    } else {
        &[]
    };
    let precision: &[u32] = if tag[3] == b'1' { &[0] } else { &[] };
    let element = [stream, &[name, 0, 0, 3, 0, 0x0f0f], precision].concat();
    w.0[1] = w.table((0..n).map(|_| element.clone()));
    w.0
}

/// A few sharing a little is what a compiler may well write, so it must decode; many sharing much must not,
/// and must not have taken the memory before that is found.
#[test]
fn shared_bytes() {
    let mut chunks: Vec<(String, [u8; 4], [Vec<u32>; 2])> = Vec::new();
    for (name, build) in SHARED {
        chunks.push((name.into(), *b"RDEF", [build(10, 10), build(1000, 4000)]));
    }
    for tag in [
        b"ISGN", b"OSGN", b"PCSG", b"OSG5", b"ISG1", b"OSG1", b"PSG1",
    ] {
        let name = format!("{} with one name", tag.escape_ascii());
        let sizes = [signature(*tag, 10, 10), signature(*tag, 1000, 4000)];
        chunks.push((name, *tag, sizes));
    }
    for (name, tag, [few, many]) in chunks {
        let (shader, _) = decode(&name, tag, &bytes(&few));
        assert_eq!(shader, Ok(()), "{name}");
        let (shader, _) = decode(&name, tag, &bytes(&many));
        assert!(
            matches!(shader, Err(Error::TooMuchData { .. })),
            "{name}: {shader:?}"
        );
    }
}

/// `tokens` as a program.
fn program(tokens: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut words = vec![0x0000_0050, 0];
    words.extend(tokens);
    words[1] = words.len() as u32;
    words
}

/// Null, an operand of a single token.
const NULL: u32 = 0xd000;

/// Chunks that say everything once, in records as small as they get: all of these must decode. The budget
/// has room for them, and where there is no budget the sizes alone keep to the bound.
#[test]
fn dense_chunks() {
    let n = 20_000u32;
    let types = |longer: bool, stride: u32| {
        let mut w = header(longer);
        let empty = w.name(0);
        let float = [&FLOAT[..], &[0; 5]].concat();
        let types = w.table((0..n).map(|_| float[..stride as usize / 4].to_vec()));
        members(w, empty, (0..n).map(|i| types + stride * i))
    };
    // Records that overlap: a type of zeros at every byte, each named by an interface table.
    let overlapping = {
        let mut w = header(true);
        let empty = w.name(0);
        let zeros = w.table((0..n / 4 + 9).map(|_| vec![0]));
        let table = w.table((0..n).map(|i| vec![zeros + i]));
        let class = w.table([vec![5, 0, 0, 0, 0, 0, n, table, 0]]);
        members(w, empty, [class])
    };
    // An index that is a register alone takes no word, and an operand has up to three: four levels of them.
    fn nested(depth: u32, out: &mut Vec<u32>) {
        out.push(if depth == 0 { 0 } else { 0x24b0_0000 });
        for _ in 0..if depth == 0 { 0 } else { 3 } {
            nested(depth - 1, out);
        }
    }
    let mut indices = Vec::new();
    nested(4, &mut indices);
    let feedback = |operands: &[u32]| {
        let length = operands.len() as u32 + 1;
        let one = [&[219 | length << 24], operands].concat();
        program((0..n / length).flat_map(|_| one.clone()))
    };
    // The text is "a".
    let message = [
        &[0x2035, 8 + n, 0x20_0104, 1, 1, n, n][..],
        &vec![NULL; n as usize],
        &[0x61],
    ]
    .concat();
    let messages = [0x2035, 9, 0x20_0104, 1, 1, 1, 1, NULL, 0x61];
    let long = |opcode: u32, head: &[u32]| {
        let length = 2 + head.len() as u32 + n;
        program([&[opcode | 1 << 31, length], head, &vec![0; n as usize]].concat())
    };
    let chunks: [(&str, &[u8; 4], Vec<u32>); 15] = [
        ("types", b"RDEF", types(false, 16)),
        ("types of model 5", b"RDEF", types(true, 36)),
        ("types that overlap", b"RDEF", overlapping),
        ("signature", b"ISGN", signature(*b"ISGN", n, 0)),
        ("nop", b"SHDR", program((0..n).map(|_| 0x0100_003a))),
        ("ret", b"SHDR", program((0..n).map(|_| 0x0100_003e))),
        ("one operand", b"SHDR", feedback(&[NULL])),
        ("two operands", b"SHDR", feedback(&[NULL; 2])),
        ("five operands", b"SHDR", feedback(&[NULL; 5])),
        ("126 operands", b"SHDR", feedback(&[NULL; 126])),
        ("operands with nested indices", b"SHDR", feedback(&indices)),
        ("a message", b"SHDR", program(message)),
        ("messages", b"SHDR", program((0..n).flat_map(|_| messages))),
        ("comments", b"SHDR", program((0..n).flat_map(|_| [0x35, 2]))),
        ("a function table", b"SHDR", long(145, &[2, n])),
    ];
    for (name, tag, words) in chunks {
        let (shader, ratio) = decode(name, *tag, &bytes(&words));
        assert_eq!(shader, Ok(()), "{name}");
        println!("{name}: {ratio} bytes for each byte");
    }
}

/// Chunks without data: 12 bytes each in the file.
#[test]
fn many_chunks() {
    let n = 10_000usize;
    let mut data = b"DXBC".to_vec();
    data.extend([0; 16]);
    data.extend(bytes(&[1, (32 + 12 * n) as u32, n as u32]));
    data.extend((0..n).flat_map(|i| ((32 + 4 * n + 8 * i) as u32).to_le_bytes()));
    data.extend((0..n).flat_map(|_| *b"none\0\0\0\0"));
    let (chunks, peak) = measured(|| decode_unverified(&data).unwrap().others.len());
    assert_eq!(chunks, n);
    assert!(peak <= BOUND * data.len(), "{peak}");
}

/// What Microsoft's compiler writes, the small shaders and the large ones, is far from the bound.
#[test]
fn recorded_shaders() {
    let mut most = Most::default();
    let mut all = files(&data().join("shaders"), "dxbc");
    all.extend(files(&data().join("review1"), "bin"));
    for file in &all {
        let data = std::fs::read(file).unwrap();
        // Two have a checksum that `Shader::decode` refuses, but only after it decoded them.
        let shader = most.decode(&data);
        assert!(
            matches!(shader, Ok(_) | Err(Error::DebugChecksum { .. })),
            "{}",
            file.display()
        );
    }
    most.check();
}
