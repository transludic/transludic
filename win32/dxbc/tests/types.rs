//! Types that use each other, built by hand: chains as long as the chunk has room for, circles, and one type
//! used from many places. Everything here runs on a stack of 128 KB, an eighth of what wasm32 has.

mod common;

use common::*;
use dxbc::rdef::{Resources, Type};
use dxbc::{Chunk, Container, Error, Result, Shader};

/// The four ways one type uses another.
#[derive(Clone, Copy, Debug)]
enum Link {
    Member,
    SubType,
    BaseClass,
    Interface,
}

const LINKS: [Link; 4] = [
    Link::Member,
    Link::SubType,
    Link::BaseClass,
    Link::Interface,
];

/// Where the types start: behind the header, one buffer, one variable and an empty name.
const TYPES: u32 = 60 + 24 + 40 + 4;

/// A chunk of model 5.0 with one variable of the first of these types. Each type uses the ones with the
/// numbers in its list.
fn chunk(link: Link, uses: &[Vec<u32>]) -> Vec<u8> {
    let empty = TYPES - 4;
    let mut words = vec![1, 60, 0, 0, 0xffff_0500, 0, empty];
    words.extend([u32::from_le_bytes(*b"RD11"), 60, 24, 32, 40, 36, 12, 0]);
    words.extend([empty, 1, 84, 16, 0, 0]);
    words.extend([empty, 0, 16, 2, TYPES, 0, 0, 0, 0, 0]);
    words.push(0);
    let place = |ty: &u32| TYPES + 36 * ty;
    let mut table = place(&(uses.len() as u32));
    let mut lists = Vec::new();
    for used in uses {
        let mut words_of = [5, 0, 0, 0, 0, 0, 0, 0, 0];
        let count = used.len() as u32;
        match link {
            Link::Member => {
                (words_of[2], words_of[3]) = (count << 16, table);
                lists.extend(used.iter().flat_map(|ty| [empty, place(ty), 0]));
                table += 12 * count;
            }
            Link::SubType => words_of[4] = used.first().map_or(0, place),
            Link::BaseClass => words_of[5] = used.first().map_or(0, place),
            Link::Interface => {
                (words_of[6], words_of[7]) = (count, table);
                lists.extend(used.iter().map(place));
                table += 4 * count;
            }
        }
        words.extend(words_of);
    }
    words.extend(lists);
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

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

fn on_a_small_stack(test: fn()) {
    let builder = std::thread::Builder::new().stack_size(128 << 10);
    builder.spawn(test).unwrap().join().unwrap();
}

fn uses(ty: &Type) -> impl Iterator<Item = usize> {
    let members = ty.members.iter().map(|member| member.ty);
    let one = [ty.sub_type, ty.base_class].into_iter().flatten();
    members.chain(one).chain(ty.interfaces.iter().copied())
}

/// How many levels there are, as the documentation says to work such things out: in one pass from the front.
fn depth(resources: &Resources) -> usize {
    let mut depths: Vec<usize> = Vec::new();
    for ty in &resources.types {
        let deepest = uses(ty).map(|used| depths[used]).max();
        depths.push(1 + deepest.unwrap_or(0));
    }
    let mut variables = resources.buffers.iter().flat_map(|b| &b.variables);
    depths[variables.next().unwrap().ty]
}

#[test]
fn chains_as_long_as_the_chunk() {
    on_a_small_stack(|| {
        let n = 25_000;
        let uses: Vec<Vec<u32>> = (1..=n)
            .map(|i| (i < n).then_some(i).into_iter().collect())
            .collect();
        for link in LINKS {
            let data = chunk(link, &uses);
            let resources = parse(&data).unwrap();
            assert_eq!(resources.types.len(), n as usize, "{link:?}");
            assert_eq!(depth(&resources), n as usize, "{link:?}");
            // Copied, compared, printed and dropped.
            let copy = resources.clone();
            assert!(copy == resources);
            assert!(format!("{resources:?}").len() > data.len());
        }
    });
}

#[test]
fn circles() {
    on_a_small_stack(|| {
        for link in LINKS {
            // `before` types lead to a circle of `length`.
            for (before, length) in [(0, 1), (0, 2), (0, 1000), (1, 1), (1000, 1), (1000, 1000)] {
                let n = before + length;
                let uses: Vec<Vec<u32>> = (1..=n)
                    .map(|i| vec![if i < n { i } else { before }])
                    .collect();
                let offset = (TYPES + 36 * before) as usize;
                assert_eq!(
                    parse(&chunk(link, &uses)),
                    Err(Error::CircularType { offset }),
                    "{link:?}, {before} and {length}"
                );
            }
        }
    });
}

/// Every type uses the next one twice: more ways through it than there are atoms, and 1000 types.
#[test]
fn one_type_used_from_many_places() {
    on_a_small_stack(|| {
        let n = 1000;
        for link in [Link::Member, Link::Interface] {
            let uses: Vec<Vec<u32>> = (1..=n)
                .map(|i| if i < n { vec![i, i] } else { Vec::new() })
                .collect();
            let resources = parse(&chunk(link, &uses)).unwrap();
            assert_eq!(resources.types.len(), n as usize);
            assert_eq!(depth(&resources), n as usize);
        }
    });
}

/// The order the documentation promises, on what the compiler writes.
#[test]
fn each_type_comes_after_the_ones_it_uses() {
    let mut deepest = 0;
    for file in files(&data().join("shaders"), "dxbc") {
        let bytes = std::fs::read(&file).unwrap();
        let resources = decode_unverified(&bytes).unwrap().resources.unwrap();
        for (i, ty) in resources.types.iter().enumerate() {
            assert!(uses(ty).all(|used| used < i), "{}", file.display());
        }
        if resources.buffers.iter().any(|b| !b.variables.is_empty()) {
            deepest = deepest.max(depth(&resources));
        }
    }
    // vs_nested_100: a hundred structures and the float4 inside.
    assert_eq!(deepest, 101);
}
