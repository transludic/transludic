//! The checksum: which bytes, and both ways to end.

mod common;

use common::*;
use dxbc::checksum::checksum;
use dxbc::{Container, Error};

/// Containers whose last block has room for the padding and the count, and ones where it hasn't: the
/// compiler's own checksum is the expected value.
#[test]
fn both_sides_of_56_bytes() {
    let mut remainders = Vec::new();
    for file in files(&data().join("shaders"), "dxbc") {
        let bytes = std::fs::read(&file).unwrap();
        if Container::parse(&bytes).is_ok() {
            assert_eq!(checksum(&bytes[20..]), bytes[4..20]);
            remainders.push((bytes.len() - 20) % 64);
        }
    }
    remainders.sort();
    remainders.dedup();
    let below: Vec<_> = remainders.iter().filter(|&&r| r < 56).collect();
    let above: Vec<_> = remainders.iter().filter(|&&r| r >= 56).collect();
    assert!(
        below.len() > 5 && remainders.contains(&52),
        "{remainders:?}"
    );
    assert!(
        remainders.contains(&56) && !above.is_empty(),
        "{remainders:?}"
    );
}

/// A changed byte is found, wherever it is; bytes behind the container aren't part of it.
#[test]
fn a_changed_byte() {
    let mut bytes = std::fs::read(data().join("shaders/ps_empty.dxbc")).unwrap();
    for at in 20..bytes.len() {
        bytes[at] ^= 1;
        assert!(Container::parse(&bytes).is_err(), "{at}");
        bytes[at] ^= 1;
    }
    bytes[7] ^= 1;
    assert!(matches!(
        Container::parse(&bytes),
        Err(Error::Checksum { offset: 4, .. })
    ));
    bytes[7] ^= 1;
    bytes.extend([1, 2, 3]);
    assert_eq!(Container::parse(&bytes).unwrap().trailing, 3);
}
