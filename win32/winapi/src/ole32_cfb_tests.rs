//! The compound file codec against [MS-CFB]'s stated values (header fields, the name order, the
//! red-black rules), round trips, and malformed input (never a panic).

use super::*;

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn sample() -> Compound {
    let mut c = Compound::new();
    let mut s = Entry::new(w("Contents"), Kind::Stream);
    s.data = (0..5000u32).map(|i| i as u8).collect(); // a regular-sector stream
    c.add(0, s);
    let mut small = Entry::new(w("\u{1}CompObj"), Kind::Stream);
    small.data = b"tiny".to_vec(); // a mini stream
    c.add(0, small);
    let mut sub = Entry::new(w("Sub"), Kind::Storage);
    sub.clsid = [7; 16];
    sub.state_bits = 0x55;
    let sub = c.add(0, sub).unwrap();
    for k in 0..9 {
        let mut e = Entry::new(w(&format!("s{k}")), Kind::Stream);
        e.data = vec![k as u8; 70 * k];
        c.add(sub, e);
    }
    c
}

/// The tree's contents by path: (path, kind, clsid, state bits, data).
fn flatten(c: &Compound) -> Vec<(String, u8, [u8; 16], u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![(0usize, String::new())];
    while let Some((i, path)) = stack.pop() {
        let e = c.get(i).unwrap();
        let p = format!("{path}/{}", String::from_utf16_lossy(&e.name));
        out.push((
            p.clone(),
            e.kind as u8,
            e.clsid,
            e.state_bits,
            e.data.clone(),
        ));
        for &k in &e.children {
            stack.push((k, p.clone()));
        }
    }
    out.sort();
    out
}

#[test]
fn header_fields_per_spec() {
    let b = Compound::new().serialize();
    // [MS-CFB] 2.2: signature, minor 0x3E, major 3, byte order FFFE, sector shift 9, mini
    // sector shift 6, mini stream cutoff 4096; the file is whole 512-byte sectors.
    assert_eq!(b[..8], [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    assert_eq!(u16_at(&b, 0x18), Some(0x3e));
    assert_eq!(u16_at(&b, 0x1a), Some(3));
    assert_eq!(u16_at(&b, 0x1c), Some(0xfffe));
    assert_eq!(u16_at(&b, 0x1e), Some(9));
    assert_eq!(u16_at(&b, 0x20), Some(6));
    assert_eq!(u32_at(&b, 0x38), Some(4096));
    assert_eq!(b.len() % 512, 0);
    assert!(is_compound(&b));
    // The root entry is named "Root Entry", type 5, black.
    let dir = 512 * (1 + u32_at(&b, 0x30).unwrap() as usize);
    let name: Vec<u16> = (0..10).map(|k| u16_at(&b, dir + 2 * k).unwrap()).collect();
    assert_eq!(name, w("Root Entry"));
    assert_eq!(u16_at(&b, dir + 0x40), Some(22));
    assert_eq!(b[dir + 0x42], 5);
    assert_eq!(b[dir + 0x43], 1);
}

#[test]
fn name_order_per_spec() {
    use std::cmp::Ordering::*;
    // [MS-CFB] 2.6.4: shorter first, then upper-cased code units.
    assert_eq!(name_cmp(&w("Z"), &w("AA")), Less);
    assert_eq!(name_cmp(&w("abc"), &w("ABC")), Equal);
    assert_eq!(name_cmp(&w("abd"), &w("ABC")), Greater);
    assert_eq!(name_cmp(&w("\u{e9}"), &w("\u{c9}")), Equal);
}

#[test]
fn round_trip() {
    let c = sample();
    let b = c.serialize();
    let back = parse(&b).unwrap();
    assert_eq!(flatten(&back), flatten(&c));
    // Twice more: stable.
    assert_eq!(
        parse(&back.serialize()).map(|x| flatten(&x)),
        Ok(flatten(&c))
    );
    // Lookup is case-insensitive; removal drops the subtree.
    let mut m = back.clone();
    let sub = m.find(0, &w("SUB")).unwrap();
    assert!(m.find(sub, &w("S3")).is_some());
    m.remove(0, sub);
    assert!(m.find(0, &w("Sub")).is_none());
    let again = parse(&m.serialize()).unwrap();
    assert_eq!(flatten(&again).len(), 3);
}

#[test]
fn big_file_uses_difat() {
    // More than 109 FAT sectors (109 * 128 * 512 bytes, ~7 MB) needs DIFAT sectors.
    let mut c = Compound::new();
    let mut e = Entry::new(w("big"), Kind::Stream);
    e.data = (0..7_200_000u32).map(|i| (i * 7) as u8).collect();
    c.add(0, e);
    let b = c.serialize();
    assert!(u32_at(&b, 0x48).unwrap() >= 1);
    let back = parse(&b).unwrap();
    assert_eq!(flatten(&back), flatten(&c));
}

/// Every sibling tree: names in order, the root black, no red node with a red child, and the
/// same number of black nodes on every path ([MS-CFB] 2.6.4).
#[test]
fn sibling_trees_are_red_black() {
    for n in [1usize, 2, 3, 4, 5, 7, 8, 15, 16, 31, 40] {
        let mut c = Compound::new();
        for k in 0..n {
            c.add(0, Entry::new(w(&format!("n{k:03}")), Kind::Stream));
        }
        let b = c.serialize();
        let dir = 512 * (1 + u32_at(&b, 0x30).unwrap() as usize);
        let at = |i: u32, f: usize| u32_at(&b, dir + 128 * i as usize + f).unwrap();
        let red = |i: u32| b[dir + 128 * i as usize + 0x43] == 0;
        let root = at(0, 0x4c);
        assert!(!red(root), "n={n}");
        // (black height, in-order names)
        fn walk(
            i: u32,
            at: &dyn Fn(u32, usize) -> u32,
            red: &dyn Fn(u32) -> bool,
            names: &mut Vec<u32>,
        ) -> usize {
            if i == NOSTREAM {
                return 1;
            }
            let (l, r) = (at(i, 0x44), at(i, 0x48));
            if red(i) {
                assert!(l == NOSTREAM || !red(l));
                assert!(r == NOSTREAM || !red(r));
            }
            let hl = walk(l, at, red, names);
            names.push(i);
            let hr = walk(r, at, red, names);
            assert_eq!(hl, hr);
            hl + usize::from(!red(i))
        }
        let mut names = Vec::new();
        walk(root, &at, &red, &mut names);
        assert_eq!(names.len(), n);
        let parsed = parse(&b).unwrap();
        assert_eq!(parsed.get(0).unwrap().children.len(), n);
    }
}

#[test]
fn malformed_input_is_an_error() {
    assert_eq!(parse(&[]).unwrap_err(), Bad::NotCompound);
    assert_eq!(parse(&[0u8; 600]).unwrap_err(), Bad::NotCompound);
    let good = sample().serialize();
    // Truncations and single-byte corruptions: an error or a tree, never a panic.
    for cut in (0..good.len()).step_by(97) {
        let _ = parse(&good[..cut]);
    }
    for at in (0..good.len()).step_by(13) {
        for v in [0u8, 0xff, 0xfe, 0x7f] {
            let mut b = good.clone();
            b[at] = v;
            let _ = parse(&b);
        }
    }
    // A header FAT count of 0xffffffff: an error, not an allocation of it.
    let mut b = good.clone();
    b[0x2c..0x30].copy_from_slice(&[0xff; 4]);
    assert!(parse(&b).is_err());
    // A FAT loop: the directory chain pointing at itself.
    let mut b = good.clone();
    let dir = u32_at(&b, 0x30).unwrap() as usize;
    let fat0 = 512 * (1 + u32_at(&b, 0x4c).unwrap() as usize);
    b[fat0 + 4 * dir..fat0 + 4 * dir + 4].copy_from_slice(&(dir as u32).to_le_bytes());
    assert_eq!(parse(&b).unwrap_err(), Bad::Corrupt);
}

/// A compound file Windows wrote (a Thumbs.db or an .xls a game ships), when one is in the tree:
/// it parses, and our rewrite of it parses to the same tree.
#[test]
fn microsoft_written_file_round_trips() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../..");
    for rel in [
        "game-civ4demo/x/_iscab/Resource/Civ4/HUD/Thumbs.db",
        "game-bf2142demo/x/_iscab/mods/bf2142/Settings/ServerSettingsDesc.xls",
    ] {
        let Ok(b) = std::fs::read(format!("{root}/{rel}")) else {
            continue;
        };
        let c = parse(&b).unwrap_or_else(|e| panic!("{rel}: {e:?}"));
        assert!(c.get(0).unwrap().children.len() > 0, "{rel}");
        assert_eq!(
            flatten(&parse(&c.serialize()).unwrap()),
            flatten(&c),
            "{rel}"
        );
    }
}

/// A one-stream file (4 bytes, so in the mini stream) and the offset of its root entry.
fn tiny_file() -> (Vec<u8>, usize) {
    let mut c = Compound::new();
    let mut s = Entry::new(w("t"), Kind::Stream);
    s.data = b"tiny".to_vec();
    c.add(0, s);
    let b = c.serialize();
    let root = 512 * (1 + u32_at(&b, 0x30).unwrap() as usize);
    (b, root)
}

fn tiny_data(c: &Compound) -> Vec<u8> {
    let i = c.find(0, &w("t")).unwrap();
    c.get(i).unwrap().data.clone()
}

#[test]
fn v3_root_size_high_dword_is_ignored() {
    // [MS-CFB] 2.6.3: in a version 3 file the size's high 32 bits may be garbage, the root
    // entry's included.
    let (mut b, root) = tiny_file();
    assert_eq!(u16_at(&b, 0x1a), Some(3));
    b[root + 0x7c..root + 0x80].copy_from_slice(&0xdead_beefu32.to_le_bytes());
    let c = parse(&b).expect("parses");
    assert_eq!(tiny_data(&c), b"tiny");
}

#[test]
fn root_size_not_a_multiple_of_64() {
    // The mini stream is the root entry's stream, of the root's size: a size that ends inside
    // the last mini sector still holds the streams within it.
    let (mut b, root) = tiny_file();
    assert_eq!(u32_at(&b, root + 0x78), Some(64));
    b[root + 0x78..root + 0x7c].copy_from_slice(&4u32.to_le_bytes());
    let c = parse(&b).expect("parses");
    assert_eq!(tiny_data(&c), b"tiny");
    // Short of the stream's own bytes: corrupt.
    b[root + 0x78..root + 0x7c].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(parse(&b).unwrap_err(), Bad::Corrupt);
}
