//! Tests on files that can't be in the repository. All are ignored; run them with
//! `cargo test -p dxbc --release -- --ignored`.

mod common;

use std::collections::HashSet;
use std::path::PathBuf;

use common::*;
use dxbc::Shader;
use dxbc::stat::Stat;

/// THESEUS_DXBC_CORPUS is a folder of containers, THESEUS_DXBC_CORPUS_TEXT one with what tests/probe
/// recorded of them: index.txt has on each line a name, a tab and the container's file, and name.asm and
/// name.refl hold Microsoft's answers.
#[test]
#[ignore = "needs a folder of containers and Microsoft's recorded text"]
fn corpus_as_microsoft() {
    let folder = |name: &str| {
        PathBuf::from(std::env::var(name).unwrap_or_else(|_| panic!("{name} isn't set")))
    };
    let (containers, texts) = (
        folder("THESEUS_DXBC_CORPUS"),
        folder("THESEUS_DXBC_CORPUS_TEXT"),
    );
    let index = read_text(&texts.join("index.txt"));
    let mut wrong = Vec::new();
    let mut agreed = 0;
    for line in index.lines() {
        let (name, file) = line.split_once('\t').unwrap();
        let bytes = std::fs::read(containers.join(file)).unwrap();
        let text = read_text(&texts.join(format!("{name}.asm")));
        let reflected = read_text(&texts.join(format!("{name}.refl")));
        let mut differences = match Shader::decode(&bytes) {
            Ok(shader) => {
                let mut differences = differences(&shader, &text, &reflected);
                let count = shader.program.unwrap().instructions().count() as u32;
                let stat = shader.stats.unwrap().get(Stat::InstructionCount);
                if stat != Some(count) {
                    differences.push(format!("{count} instructions, STAT has {stat:?}"));
                }
                differences
            }
            Err(error) => vec![error.to_string()],
        };
        if differences.is_empty() {
            agreed += 1;
        }
        wrong.extend(differences.drain(..).map(|d| format!("{name}: {d}")));
    }
    let total = index.lines().count();
    println!("{agreed} of {total} agree");
    assert!(total > 0, "no containers");
    assert!(
        wrong.is_empty(),
        "{agreed} of {total} agree\n{}",
        wrong.join("\n")
    );
}

/// Every Direct3D 10 shader of the game's cache. Expected are 74412 shaders, 74242 of them distinct.
#[test]
#[ignore = "needs the game's shader cache (THESEUS_DXBC_CACHE)"]
fn shader_cache_decodes() {
    let path = std::env::var_os("THESEUS_DXBC_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
            home.join("claude-work/deusex-web/game-crysis/c/Crysis/Game/ShaderCache.pak")
        });
    let Ok(pak) = std::fs::read(&path) else {
        println!("skipped: there is no {}", path.display());
        return;
    };
    let (mut shaders, mut distinct, mut wrong) = (0, HashSet::new(), Vec::new());
    for (name, entry) in stored_entries(&pak) {
        let name = name.to_ascii_lowercase().replace('\\', "/");
        if !name.contains("shaders/cache/d3d10/") {
            continue;
        }
        // An entry has many shaders among tables of the game's own. A shader is where the unpacked bytes are
        // 16 of the game's and then a container of exactly the size that is left.
        let mut at = 0;
        while let Some(packed) = entry.get(at..).filter(|rest| rest.len() > 4) {
            let size = word(packed, 0).unwrap();
            let is_start = (48..1 << 24).contains(&size) && {
                let (start, _) = unpack(&packed[4..], 48);
                start.get(16..20) == Some(b"DXBC") && word(&start, 40) == Some(size - 16)
            };
            if !is_start {
                at += 1;
                continue;
            }
            let (unpacked, used) = unpack(&packed[4..], size);
            at += 4 + used;
            shaders += 1;
            let bytes = &unpacked[16..];
            distinct.insert(bytes.to_vec());
            match Shader::decode(bytes) {
                Ok(shader) => {
                    let count = shader.program.map(|p| p.instructions().count() as u32);
                    let stat = shader.stats.and_then(|s| s.get(Stat::InstructionCount));
                    if count.is_none() || count != stat {
                        wrong.push(format!(
                            "shader {shaders}: {count:?} instructions, STAT has {stat:?}"
                        ));
                    }
                }
                Err(error) => wrong.push(format!("shader {shaders}: {error}")),
            }
        }
    }
    let failures = wrong.len();
    println!(
        "{shaders} shaders, {} distinct, {failures} failures",
        distinct.len()
    );
    wrong.truncate(20);
    assert!(failures == 0, "{failures} failures\n{}", wrong.join("\n"));
    assert_eq!((shaders, distinct.len()), (74_412, 74_242));
}

/// DXBC_SKYRIM_FXP (or THESEUS_DXBC_SKYRIM_FXP, since the clean room hands a cargo job only variables of
/// that prefix) is a game's shader file with plain containers in it, which have signatures and the program
/// but neither RDEF nor STAT. The counts are from a walk over the tokens that wasn't this crate's.
#[test]
#[ignore = "needs a game's shader file (DXBC_SKYRIM_FXP)"]
fn containers_without_definitions() {
    let path =
        std::env::var_os("DXBC_SKYRIM_FXP").or_else(|| std::env::var_os("THESEUS_DXBC_SKYRIM_FXP"));
    let file = path.and_then(|path| std::fs::read(path).ok());
    let Some(file) = file else {
        println!("skipped: DXBC_SKYRIM_FXP names no file");
        return;
    };
    let (mut at, mut containers, mut distinct) = (0, 0, HashSet::new());
    while let Some(next) = file[at..].windows(4).position(|w| w == b"DXBC") {
        at += next;
        let size = word(&file, at + 24).unwrap_or(0);
        // A magic without a container's size behind it is chance.
        let whole = file.get(at..at + size).filter(|whole| whole.len() >= 32);
        let Some(whole) = whole else {
            at += 4;
            continue;
        };
        containers += 1;
        distinct.insert(whole);
        at += size;
    }
    let (mut stages, mut wrong) = ([0; 6], Vec::new());
    for whole in &distinct {
        match Shader::decode(whole) {
            Ok(shader) => {
                let program = shader.program.as_ref().unwrap();
                assert_eq!((program.major, program.minor), (5, 0));
                stages[program.stage as usize] += 1;
                assert!(
                    shader.resources.is_none()
                        && shader.stats.is_none()
                        && shader.others.is_empty()
                );
            }
            Err(error) => wrong.push(error.to_string()),
        }
    }
    let (count, failures) = (distinct.len(), wrong.len());
    println!("{containers} containers, {count} distinct, {failures} failures, ps to cs {stages:?}");
    wrong.truncate(20);
    assert!(
        wrong.is_empty(),
        "{failures} failures\n{}",
        wrong.join("\n")
    );
    assert_eq!((containers, count), (16_034, 8_052));
    // In the order of the token format: pixel, vertex, geometry, hull, domain, compute.
    assert_eq!(stages, [7_570, 463, 0, 0, 0, 19]);
}

fn word(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk::<4>()?;
    Some(u32::from_le_bytes(*bytes) as usize)
}

fn half(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk::<2>()?;
    Some(usize::from(u16::from_le_bytes(*bytes)))
}

/// Names and data of a ZIP file's uncompressed entries, from its central directory (PKWARE's APPNOTE.TXT,
/// 4.3.7, 4.3.12 and 4.3.16). The directory is walked by its records, because its own count has 16 bits.
fn stored_entries(zip: &[u8]) -> Vec<(String, &[u8])> {
    let end = zip
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .expect("no end of central directory");
    let mut at = word(zip, end + 16).unwrap();
    let mut out = Vec::new();
    while zip.get(at..at + 4) == Some(b"PK\x01\x02") {
        let field = |offset| half(zip, at + offset).unwrap();
        let (method, name, extra, comment) = (field(10), field(28), field(30), field(32));
        let (size, local) = (word(zip, at + 20).unwrap(), word(zip, at + 42).unwrap());
        let text = zip[at + 46..at + 46 + name]
            .iter()
            .map(|&b| char::from(b))
            .collect();
        let data = local + 30 + half(zip, local + 26).unwrap() + half(zip, local + 28).unwrap();
        if method == 0 {
            out.push((text, &zip[data..data + size]));
        }
        at += 46 + name + extra + comment;
    }
    out
}

/// LZSS: a ring of 4096 spaces written from 0xfee on; a byte of eight flags, lowest first, where 1 is a byte
/// and 0 a position of 12 bits with a length of 3 to 18. Gives at most `size` bytes and how many it read.
/// Two shaders copy from the ring before it is written: only with spaces there are their checksums right.
fn unpack(packed: &[u8], size: usize) -> (Vec<u8>, usize) {
    let (mut ring, mut at) = ([b' '; 4096], 0xfee);
    let (mut out, mut used, mut flags) = (Vec::new(), 0, 1u32);
    while out.len() < size {
        if flags == 1 {
            let Some(&byte) = packed.get(used) else { break };
            // A ninth bit marks the end of the eight.
            flags = u32::from(byte) | 0x100;
            used += 1;
        }
        let literal = flags & 1 != 0;
        flags >>= 1;
        let Some(&first) = packed.get(used) else {
            break;
        };
        used += 1;
        let (from, length) = if literal {
            (None, 1)
        } else {
            let Some(&second) = packed.get(used) else {
                break;
            };
            used += 1;
            let from = usize::from(first) | usize::from(second >> 4) << 8;
            (Some(from), usize::from(second & 15) + 3)
        };
        for n in 0..length.min(size - out.len()) {
            let byte = from.map_or(first, |from| ring[(from + n) % 4096]);
            ring[at] = byte;
            at = (at + 1) % 4096;
            out.push(byte);
        }
    }
    (out, used)
}
