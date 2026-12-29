//! Damaged containers: whatever is cut off or changed, decoding comes back with a shader or an error. A
//! panic fails the test, and so does an overflow, which debug builds check; a hang would never end it.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use dxbc::text::disassemble;
use dxbc::{Chunk, Container, Shader};

fn containers() -> Vec<Vec<u8>> {
    let mut all = files(&data().join("shaders"), "dxbc");
    all.extend(files(&data().join("review1"), "bin"));
    all.iter()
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

/// Every how many bytes the everyday tests damage a container: all of them, but for the few larger ones, where
/// the work grows by the square. 17 gets to each of a word's four bytes in turn.
fn step(whole: &[u8]) -> usize {
    if whole.len() > 8192 { 17 } else { 1 }
}

/// Runs `test` on every item, on half of the machine.
fn each<T: Sync>(items: &[T], test: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    test(item);
                }
            });
        }
    });
}

fn truncate(step: fn(&[u8]) -> usize) {
    each(&containers(), |whole| {
        for end in (0..whole.len()).step_by(step(whole)) {
            // The size in the header no longer fits, so nothing gets past the container.
            assert!(!survives(&whole[..end]), "{end}");
        }
        // Each chunk cut short on its own reaches the code behind that.
        for chunk in Container::parse_unverified(whole).unwrap().chunks {
            for end in (0..chunk.data.len()).step_by(step(whole)) {
                chunk_survives(chunk.tag, chunk.offset, &chunk.data[..end]);
            }
        }
    });
}

#[test]
fn every_truncation() {
    truncate(step);
}

/// `values` gives what to put in place of a byte. A change inside a chunk can only be seen by what reads
/// that chunk, so only that is decoded again; changes to the header and the chunk table get the whole.
fn change_every_byte(step: fn(&[u8]) -> usize, values: impl Fn(u8) -> Vec<u8> + Sync) {
    each(&containers(), |whole| {
        let chunks = Container::parse_unverified(whole).unwrap().chunks;
        let mut data = whole.clone();
        for at in (0..data.len()).step_by(step(whole)) {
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
fn telling(old: u8) -> Vec<u8> {
    vec![0, 0xff, old.wrapping_add(1), old ^ 0x80]
}

#[test]
fn every_byte_changed() {
    change_every_byte(step, telling);
}

#[test]
#[ignore = "every byte of the larger containers too: a minute in a release build"]
fn every_byte_of_all_changed() {
    change_every_byte(|_| 1, telling);
}

#[test]
#[ignore = "all 255 changes of a byte: some minutes in a release build"]
fn every_byte_changed_to_everything() {
    change_every_byte(step, |_| (0..=255).collect());
}

#[test]
#[ignore = "the larger containers too, cut at every byte"]
fn every_truncation_of_all() {
    truncate(|_| 1);
}
