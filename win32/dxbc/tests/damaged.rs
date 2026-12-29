//! Damaged containers: whatever is cut off or changed, decoding comes back with a shader or an error. A
//! panic fails the test, and so does an overflow, which debug builds check; a hang would never end it.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use dxbc::text::disassemble;
use dxbc::{Chunk, Container, Shader};

fn containers() -> Vec<Vec<u8>> {
    files(&data().join("shaders"), "dxbc")
        .iter()
        .map(|file| std::fs::read(file).unwrap())
        .collect()
}

/// Decodes and prints, and says whether that went well.
fn survives(data: &[u8]) -> bool {
    decode_unverified(data)
        .inspect(|shader| drop(shader.program.as_ref().map(disassemble)))
        .is_ok()
}

fn chunk_survives(tag: [u8; 4], offset: usize, data: &[u8]) -> bool {
    let chunks = vec![Chunk { tag, offset, data }];
    let container = Container {
        checksum: [0; 16],
        chunks,
        trailing: 0,
    };
    Shader::from_container(&container)
        .inspect(|s| drop(s.program.as_ref().map(disassemble)))
        .is_ok()
}

/// Runs `test` on every item, on a few threads.
fn each<T: Sync>(items: &[T], test: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    test(item);
                }
            });
        }
    });
}

#[test]
fn every_truncation() {
    each(&containers(), |whole| {
        for end in 0..whole.len() {
            // The size in the header no longer fits, so nothing gets past the container.
            assert!(!survives(&whole[..end]), "{end}");
        }
        // Each chunk cut short on its own reaches the code behind that.
        for chunk in Container::parse_unverified(whole).unwrap().chunks {
            for end in 0..chunk.data.len() {
                chunk_survives(chunk.tag, chunk.offset, &chunk.data[..end]);
            }
        }
    });
}

/// `values` gives what to put in place of a byte. A change inside a chunk can only be seen by what reads
/// that chunk, so only that is decoded again; changes to the header and the chunk table get the whole.
fn change_every_byte(values: impl Fn(u8) -> Vec<u8> + Sync) {
    each(&containers(), |whole| {
        let chunks = Container::parse_unverified(whole).unwrap().chunks;
        let mut data = whole.clone();
        for at in 0..data.len() {
            let old = data[at];
            let chunk = chunks
                .iter()
                .find(|c| (c.offset..c.offset + c.data.len()).contains(&at));
            for new in values(old).into_iter().filter(|&new| new != old) {
                data[at] = new;
                match chunk {
                    Some(c) => {
                        chunk_survives(c.tag, c.offset, &data[c.offset..c.offset + c.data.len()]);
                    }
                    None => {
                        survives(&data);
                    }
                }
            }
            data[at] = old;
        }
        assert_eq!(&data, whole);
    });
}

/// The ends of the range, the neighbour and the highest bit: these make lengths and offsets zero, huge or
/// off by one.
#[test]
fn every_byte_changed() {
    change_every_byte(|old| vec![0, 0xff, old.wrapping_add(1), old ^ 0x80]);
}

/// Some minutes in a release build.
#[test]
#[ignore = "all 255 changes of every byte"]
fn every_byte_changed_to_everything() {
    change_every_byte(|_| (0..=255).collect());
}
