//! Which loops tc takes for a wait on another thread (waits.rs), by what the x86 code does: a
//! round that writes no memory and changes nothing the loop goes by repeats itself until another
//! thread writes what it reads (Intel SDM vol. 3, 9.2: writes to memory become visible to other
//! processors); a scan, a count or a walk down a list ends by itself.

use super::CodeGen;
use super::tests_x87p::state;
use crate::ir::Op;
use std::collections::{BTreeSet, HashMap};

/// The loop at 0x1001 (after a `nop`, so that the function's entry isn't its head), then `ret`s:
/// whether func::barrier_heads, func::spin_heads, Rust mode's text and the lowered region each
/// have the head. (A one-block loop that writes no register it addresses with has its hand-over
/// from frame::is_spin_wait, not spin_heads.)
fn found(blocks: &[&[u8]]) -> [bool; 4] {
    let mut at = 0x1001;
    let mut code: Vec<(u32, &[u8])> = vec![(0x1000, &[0x90])];
    for b in blocks {
        code.push((at, b));
        at += b.len() as u32;
    }
    code.push((at, &[0xc3]));
    let state = state(false, &code);
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    assert_eq!(f.blocks.len(), code.len(), "{:x?}", f.blocks);
    let head = BTreeSet::from([0x1001]);
    let barred: BTreeSet<u32> = super::func::barrier_heads(&state.module, f, &part, &state.blocks)
        .into_iter()
        .collect();
    assert!(barred.is_subset(&head), "{barred:x?}");
    let spins = super::func::spin_heads(f, &part, &state.blocks);
    super::LOOP_BARRIER_TEST.set(Some(true));
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    let text = cg.buf.contains("runtime::loop_barrier();");
    let r = CodeGen::new(&state, false, true, false).try_ir(f, &part, &state.blocks);
    super::LOOP_BARRIER_TEST.set(None);
    let r = r.unwrap_or_else(|e| panic!("not lowered: {e:?}"));
    let ir = r
        .blocks
        .iter()
        .any(|b| b.pc == 0x1001 && b.ops.iter().any(|op| matches!(op, Op::Barrier)));
    [barred == head, spins.contains_key(&0x1001), text, ir]
}

fn is_a_wait(what: &str, blocks: &[&[u8]]) {
    assert_eq!(found(blocks), [true; 4], "{what}");
}

fn is_no_wait(what: &str, blocks: &[&[u8]]) {
    assert_eq!(found(blocks), [false; 4], "{what}");
}

/// The wait of a read lock: the lock's address, kept in the frame, goes into the register that
/// the flag is then read into.
#[test]
fn a_pointer_loaded_again_each_round_is_a_wait() {
    // mov edx,[ebp-20h]; mov dl,[edx+2]; test dl,dl; jne 1001h
    is_a_wait(
        "through one register",
        &[&[0x8b, 0x55, 0xe0, 0x8a, 0x52, 0x02, 0x84, 0xd2, 0x75, 0xf6]],
    );
    // mov eax,[esi]; mov eax,[eax+8]; mov eax,[eax]; cmp eax,3; je 1001h
    is_a_wait(
        "three deep",
        &[&[
            0x8b, 0x06, 0x8b, 0x40, 0x08, 0x8b, 0x00, 0x83, 0xf8, 0x03, 0x74, 0xf4,
        ]],
    );
    // mov edx,[ebp-20h]; mov [ebp-24h],edx; mov ecx,[ebp-24h]; cmp byte [ecx+2],0; jne 1001h
    is_a_wait(
        "by way of a frame slot the loop writes",
        &[&[
            0x8b, 0x55, 0xe0, 0x89, 0x55, 0xdc, 0x8b, 0x4d, 0xdc, 0x80, 0x79, 0x02, 0x00, 0x75,
            0xf1,
        ]],
    );
    // lea ecx,[esi+eax*4]; add ecx,8; mov ecx,[ecx]; test ecx,ecx; jne 1001h
    is_a_wait(
        "an address computed again",
        &[&[
            0x8d, 0x0c, 0x86, 0x83, 0xc1, 0x08, 0x8b, 0x09, 0x85, 0xc9, 0x75, 0xf4,
        ]],
    );
}

/// What a wait does besides doesn't matter, nor how long it is.
#[test]
fn a_wait_may_count_and_be_long() {
    // mov edx,[ebp-20h]; inc ecx; mov eax,ecx; and eax,0Fh; mov ebx,eax; shl ebx,2;
    // add ebx,eax; mov dl,[edx+2]; test dl,dl; jne 1001h
    is_a_wait(
        "with a count nothing tests",
        &[&[
            0x8b, 0x55, 0xe0, 0x41, 0x8b, 0xc1, 0x83, 0xe0, 0x0f, 0x8b, 0xd8, 0xc1, 0xe3, 0x02,
            0x03, 0xd8, 0x8a, 0x52, 0x02, 0x84, 0xd2, 0x75, 0xe9,
        ]],
    );
    // 1001h: mov eax,[esi]; mov eax,[eax+4]; test eax,eax; je 1001h: the way round that finds
    // nothing. Then the work, a store: mov [edi],eax; add edi,4; jmp 1001h.
    is_a_wait(
        "with work once something comes",
        &[
            &[0x8b, 0x06, 0x8b, 0x40, 0x04, 0x85, 0xc0, 0x74, 0xf7],
            &[0x89, 0x07, 0x83, 0xc7, 0x04, 0x83, 0xff, 0x40, 0x72, 0xed],
        ],
    );
}

/// String scans, as compilers write them: the address moves on.
#[test]
fn a_scan_is_no_wait() {
    // strlen: mov cl,[eax]; inc eax; test cl,cl; jne 1001h
    is_no_wait("strlen", &[&[0x8a, 0x08, 0x40, 0x84, 0xc9, 0x75, 0xf9]]);
    // wcslen: mov dx,[eax]; add eax,2; test dx,dx; jne 1001h
    is_no_wait(
        "wcslen",
        &[&[
            0x66, 0x8b, 0x10, 0x83, 0xc0, 0x02, 0x66, 0x85, 0xd2, 0x75, 0xf5,
        ]],
    );
    // strcmp: mov dl,[ecx]; cmp dl,[eax]; jne out; inc ecx; inc eax; test dl,dl; jne 1001h
    is_no_wait(
        "strcmp",
        &[
            &[0x8a, 0x11, 0x3a, 0x10, 0x75, 0x06],
            &[0x41, 0x40, 0x84, 0xd2, 0x75, 0xf4],
        ],
    );
    // Unoptimised code keeps the pointer in the frame: mov eax,[ebp-4]; mov cl,[eax];
    // add dword [ebp-4],1; test cl,cl; jne 1001h
    is_no_wait(
        "strlen with its pointer in a slot",
        &[&[
            0x8b, 0x45, 0xfc, 0x8a, 0x08, 0x83, 0x45, 0xfc, 0x01, 0x84, 0xc9, 0x75, 0xf3,
        ]],
    );
    // mov eax,[ebp-4]; mov cl,[eax]; mov edx,eax; lea edx,[edx+1]; mov [ebp-4],edx;
    // cmp cl,20h; je 1001h
    is_no_wait(
        "skipping spaces by way of a copy",
        &[&[
            0x8b, 0x45, 0xfc, 0x8a, 0x08, 0x8b, 0xd0, 0x8d, 0x52, 0x01, 0x89, 0x55, 0xfc, 0x80,
            0xf9, 0x20, 0x74, 0xee,
        ]],
    );
}

#[test]
fn a_walk_or_a_count_is_no_wait() {
    // mov eax,[eax+4]; cmp dword [eax],0; jne 1001h
    is_no_wait(
        "a list walked to its end",
        &[&[0x8b, 0x40, 0x04, 0x83, 0x38, 0x00, 0x75, 0xf8]],
    );
    // mov edx,[ebp-20h]; mov dl,[edx+2]; test dl,dl; je out; dec ecx; jne 1001h: it gives up.
    is_no_wait(
        "a wait with a limit",
        &[
            &[0x8b, 0x55, 0xe0, 0x8a, 0x52, 0x02, 0x84, 0xd2, 0x74, 0x03],
            &[0x49, 0x75, 0xf3],
        ],
    );
    // mov edx,[ebp-20h]; add eax,[edx]; dec dword [ebp-8]; jne 1001h
    is_no_wait(
        "a count in a slot",
        &[&[0x8b, 0x55, 0xe0, 0x03, 0x02, 0xff, 0x4d, 0xf8, 0x75, 0xf6]],
    );
}
