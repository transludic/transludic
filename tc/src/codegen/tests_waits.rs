//! Which loops tc takes for a wait on another thread (waits.rs), by what the x86 code does: a
//! round that changes nothing the loop goes by repeats itself until another thread writes what it
//! reads (Intel SDM vol. 3, 9.2: writes to memory become visible to other processors). A scan or
//! a count ends by itself, and only those are shown to (`isnt_shown_to_end`).

use super::CodeGen;
use super::tests_x87p::state;
use crate::ir::{self, Op};
use std::collections::{BTreeSet, HashMap};

/// The loop at 0x1001 (after `mov ebp,esp`, so that ebp holds the frame, and a `nop`), then `ret`s:
/// whether func::barrier_heads, func::spin_heads, Rust mode's text and the lowered region each
/// have the head. (A one-block loop that writes no register it addresses with has its hand-over
/// from frame::is_spin_wait, not spin_heads.)
fn found(blocks: &[&[u8]]) -> [bool; 4] {
    let (tc, ir) = judged(None, &[0x1001], blocks);
    [tc[0], tc[1], tc[2], ir.expect("lowered")]
}

/// The same of every loop head in `heads`, in a module of its own; the region's part is None if
/// it has a locked instruction that isn't lowered yet. Fails if another loop has a barrier.
fn judged(
    module: Option<crate::Module>,
    heads: &[u32],
    blocks: &[&[u8]],
) -> ([bool; 3], Option<bool>) {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let mut at = 0x1001;
    let mut code: Vec<(u32, &[u8])> = vec![(0xffe, &[0x8b, 0xec, 0x90])];
    for b in blocks {
        code.push((at, b));
        at += b.len() as u32;
    }
    code.push((at, &[0xc3]));
    let mut state = state(false, &code);
    if let Some(m) = module {
        state.module = m;
    }
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0xffe, &[]);
    let f = part.funcs.iter().find(|f| f.entry == 0xffe).unwrap();
    assert_eq!(f.blocks.len(), code.len(), "{:x?}", f.blocks);
    let heads = BTreeSet::from_iter(heads.iter().copied());
    let barred: BTreeSet<u32> = super::func::barrier_heads(&state.module, f, &part, &state.blocks)
        .into_iter()
        .collect();
    assert!(barred.is_subset(&heads), "{barred:x?}");
    let spins = super::func::spin_heads(&state.module, f, &part, &state.blocks);
    super::LOOP_BARRIER_TEST.set(Some(true));
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    let text = cg.buf.contains("runtime::loop_barrier();");
    let r = CodeGen::new(&state, false, true, false).try_ir(f, &part, &state.blocks);
    super::LOOP_BARRIER_TEST.set(None);
    let ir = match r {
        Ok(r) => {
            let barred = |b: &&ir::Block| b.ops.iter().any(|op| matches!(op, Op::Barrier));
            let barred: BTreeSet<u32> = r.blocks.iter().filter(barred).map(|b| b.pc).collect();
            Some(heads.is_subset(&barred))
        }
        Err(("unsupported lock", _)) => None,
        Err(e) => panic!("not lowered: {e:?}"),
    };
    let spin = heads.iter().all(|h| spins.contains_key(h));
    ([barred == heads, spin, text], ir)
}

fn is_a_wait(what: &str, blocks: &[&[u8]]) {
    assert_eq!(found(blocks), [true; 4], "{what}");
}

fn is_no_wait(what: &str, blocks: &[&[u8]]) {
    assert_eq!(found(blocks), [false; 4], "{what}");
}

/// Loops that end by themselves if no other thread writes, which waits.rs doesn't show.
fn isnt_shown_to_end(what: &str, blocks: &[&[u8]]) {
    assert_eq!(found(blocks), [true; 4], "{what}");
}

/// The same, where the loops at both heads are none that waits.rs shows to end.
fn neither_is_shown_to_end(what: &str, heads: [u32; 2], blocks: &[&[u8]]) {
    assert_eq!(
        judged(None, &heads, blocks),
        ([true; 3], Some(true)),
        "{what}"
    );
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
fn a_count_is_no_wait() {
    // mov eax,[eax+4]; cmp dword [eax],0; jne 1001h: a ring of nodes has no end.
    isnt_shown_to_end(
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

/// The ways round may read the same thing in two places, or leave their answer in which way was
/// taken; what they count is no matter as long as nothing goes by it.
#[test]
fn a_wait_may_have_two_ways_round() {
    // 1001h: inc ecx; test cl,0Fh; je 100bh
    // 1007h: mov eax,[esi]; jmp 100eh
    // 100bh: nop; mov eax,[esi]
    // 100eh: test eax,eax; je 1001h
    is_a_wait(
        "a nop every sixteenth time",
        &[
            &[0x41, 0xf6, 0xc1, 0x0f, 0x74, 0x04],
            &[0x8b, 0x06, 0xeb, 0x03],
            &[0x90, 0x8b, 0x06],
            &[0x85, 0xc0, 0x74, 0xef],
        ],
    );
    // 1001h: xor eax,eax; cmp byte [esi],0; je 1009h
    // 1008h: inc eax
    // 1009h: test eax,eax; je 1001h
    is_a_wait(
        "with its answer in a register",
        &[
            &[0x33, 0xc0, 0x80, 0x3e, 0x00, 0x74, 0x01],
            &[0x40],
            &[0x85, 0xc0, 0x74, 0xf4],
        ],
    );
}

/// The next key, looked up by bisection until one has an entry (deusex-web issue 3053). The outer
/// loop goes by the bounds, which come new from memory every round, but by way of comparisons
/// with the key; the inner one moves either bound, neither of them every round.
#[test]
fn a_binary_search_for_the_next_key_isnt_shown_to_end() {
    neither_is_shown_to_end(
        "bounds in edi and a slot, key in edx",
        [0x1001, 0x1009],
        &[
            // 1001h: mov eax,[ebx]; inc edx; xor edi,edi; mov [ebp+8],eax
            &[0x8b, 0x03, 0x42, 0x33, 0xff, 0x89, 0x45, 0x08],
            // 1009h: mov ecx,[ebp+8]; cmp edi,ecx; jae out
            &[0x8b, 0x4d, 0x08, 0x3b, 0xf9, 0x73, 0x20],
            // 1010h: sub ecx,edi; shr ecx,1; add ecx,edi; mov eax,[esi+ecx*8]; cmp eax,edx;
            // je 1029h
            &[
                0x2b, 0xcf, 0xd1, 0xe9, 0x03, 0xcf, 0x8b, 0x04, 0xce, 0x3b, 0xc2, 0x74, 0x0c,
            ],
            // 101dh: jae 1024h
            &[0x73, 0x05],
            // 101fh: lea edi,[ecx+1]; jmp 1009h
            &[0x8d, 0x79, 0x01, 0xeb, 0xe5],
            // 1024h: mov [ebp+8],ecx; jmp 1009h
            &[0x89, 0x4d, 0x08, 0xeb, 0xe0],
            // 1029h: cmp dword [esi+ecx*8+4],0; je 1001h
            &[0x83, 0x7c, 0xce, 0x04, 0x00, 0x74, 0xd1],
        ],
    );
}

/// ebp in a function that doesn't keep its frame there (deusex-web issue 3053).
#[test]
fn ebp_may_be_a_register_like_any_other() {
    // A search that steps ebp, unless it is at the end already.
    isnt_shown_to_end(
        "an index in ebp",
        &[
            // 1001h: cmp ebp,[ebx+4]; jae out
            &[0x3b, 0x6b, 0x04, 0x73, 0x10],
            // 1006h: mov eax,[ebx]; cmp dword [eax+ebp*4],0; je out
            &[0x8b, 0x03, 0x83, 0x3c, 0xa8, 0x00, 0x74, 0x08],
            // 100eh: cmp ebp,[ebx+4]; jae 1001h
            &[0x3b, 0x6b, 0x04, 0x73, 0xee],
            // 1013h: inc ebp; jmp 1001h
            &[0x45, 0xeb, 0xeb],
        ],
    );
    // A node put in front of a list: mov eax,[ecx]; mov [ebp],eax; cmp eax,[ecx]; jne 1001h.
    // Both reads are of one round, which ends the loop if no other thread writes. Then
    // mov ebp,esi.
    isnt_shown_to_end(
        "a store through ebp",
        &[
            &[0x8b, 0x01, 0x89, 0x45, 0x00, 0x3b, 0x01, 0x75, 0xf7],
            &[0x8b, 0xee],
        ],
    );
    // The read lock's wait with the lock's address in ebp: mov edx,[ebp]; mov dl,[edx+2];
    // test dl,dl; jne 1001h; mov ebp,esi.
    is_a_wait(
        "a lock addressed by ebp",
        &[
            &[0x8b, 0x55, 0x00, 0x8a, 0x52, 0x02, 0x84, 0xd2, 0x75, 0xf6],
            &[0x8b, 0xee],
        ],
    );
}

/// The shapes of deusex-web issue 3057: the value read goes through the x87 status word, through
/// a register of which only a part is new, or through a slot read in another size.
#[test]
fn a_wait_may_look_at_what_it_read_in_any_way() {
    is_a_wait(
        "compared by the x87 unit",
        &[
            // h: mov edx,[ebp-0x20]; mov edx,[edx]; fld dword ptr [edx+2]; fcomp dword ptr [edi];
            // fnstsw ax; test ah,0x44; jp h
            &[
                0x8b, 0x55, 0xe0, 0x8b, 0x12, 0xd9, 0x42, 0x02, 0xd8, 0x1f, 0xdf, 0xe0, 0xf6, 0xc4,
                0x44, 0x7a, 0xef,
            ],
        ],
    );
    is_a_wait(
        "a byte masked in its register",
        &[
            // h: mov edx,[ebp-0x20]; mov edx,[edx]; mov al,[edx+2]; and eax,0xff; test eax,eax;
            // jne h
            &[
                0x8b, 0x55, 0xe0, 0x8b, 0x12, 0x8a, 0x42, 0x02, 0x25, 0xff, 0x00, 0x00, 0x00, 0x85,
                0xc0, 0x75, 0xef,
            ],
        ],
    );
    is_a_wait(
        "the carry of a comparison",
        &[
            // h: mov edx,[ebp-0x20]; cmp byte ptr [edx+2],1; sbb eax,eax; test eax,eax; jne h
            &[
                0x8b, 0x55, 0xe0, 0x80, 0x7a, 0x02, 0x01, 0x19, 0xc0, 0x85, 0xc0, 0x75, 0xf3,
            ],
        ],
    );
    is_a_wait(
        "compared with a register set to -1",
        &[
            // h: mov edx,[ebp-0x20]; or eax,-1; cmp [edx+2],al; je h
            &[
                0x8b, 0x55, 0xe0, 0x83, 0xc8, 0xff, 0x38, 0x42, 0x02, 0x74, 0xf5,
            ],
        ],
    );
    is_a_wait(
        "a byte stored, four read",
        &[
            // h: mov edx,[ebp-0x20]; mov dl,[edx+2]; mov [ebp-4],dl; mov eax,[ebp-4]; and eax,0xff;
            // test eax,eax; jne h
            &[
                0x8b, 0x55, 0xe0, 0x8a, 0x52, 0x02, 0x88, 0x55, 0xfc, 0x8b, 0x45, 0xfc, 0x25, 0xff,
                0x00, 0x00, 0x00, 0x85, 0xc0, 0x75, 0xeb,
            ],
        ],
    );
    is_a_wait(
        "an integer made a float",
        &[
            // h: mov edx,[ebp-0x20]; mov edx,[edx+4]; cvtsi2ss xmm0,edx; ucomiss xmm0,xmm1; jne h
            &[
                0x8b, 0x55, 0xe0, 0x8b, 0x52, 0x04, 0xf3, 0x0f, 0x2a, 0xc2, 0x0f, 0x2e, 0xc1, 0x75,
                0xf1,
            ],
        ],
    );
}

/// The inner loop waits, the outer one counts, and both start at the same place.
#[test]
fn a_wait_may_share_its_head_with_a_count() {
    is_a_wait(
        "nothing stored",
        &[
            // h: mov edx,[ebp-0x20]; cmp byte ptr [edx+2],0; jne h
            &[0x8b, 0x55, 0xe0, 0x80, 0x7a, 0x02, 0x00, 0x75, 0xf7],
            // b: dec ecx; jne h
            &[0x49, 0x75, 0xf4],
        ],
    );
}

/// Asking for a lock with a locked instruction, which writes what is there already for as long
/// as another thread holds it.
#[test]
fn asking_for_a_lock_is_a_wait() {
    is_a_wait(
        "xchg",
        &[
            // h: mov eax,1; mov edx,[ebp-0x20]; xchg [edx],eax; test eax,eax; jne h
            &[
                0xb8, 0x01, 0x00, 0x00, 0x00, 0x8b, 0x55, 0xe0, 0x87, 0x02, 0x85, 0xc0, 0x75, 0xf2,
            ],
        ],
    );
    is_a_wait(
        "cmpxchg",
        &[
            // h: xor eax,eax; mov edx,1; lock cmpxchg [esi],edx; jne h
            &[
                0x31, 0xc0, 0xba, 0x01, 0x00, 0x00, 0x00, 0xf0, 0x0f, 0xb1, 0x16, 0x75, 0xf3,
            ],
        ],
    );
    is_no_wait(
        "xchg along an array",
        &[
            // h: mov eax,ebx; xchg [edx],eax; add edx,4; test eax,eax; jne h
            &[
                0x89, 0xd8, 0x87, 0x02, 0x83, 0xc2, 0x04, 0x85, 0xc0, 0x75, 0xf5,
            ],
        ],
    );
}

/// What a loop hands on from place to place comes to rest after a few rounds.
#[test]
fn values_handed_on_come_to_rest() {
    is_a_wait(
        "the last lock but one, then always the same",
        &[
            // h: mov edx,[ebp-4]; mov [ebp-4],esi; mov al,[edx+2]; test al,al; jne h
            &[
                0x8b, 0x55, 0xfc, 0x89, 0x75, 0xfc, 0x8a, 0x42, 0x02, 0x84, 0xc0, 0x75, 0xf3,
            ],
        ],
    );
    isnt_shown_to_end(
        "until the pointer handed on is the last one",
        &[
            // h: mov eax,[edi]; mov esi,edx; mov edx,[ebp-4]; mov [ebp-4],eax; cmp esi,eax; jne h
            &[
                0x8b, 0x07, 0x89, 0xd6, 0x8b, 0x55, 0xfc, 0x89, 0x45, 0xfc, 0x39, 0xc6, 0x75, 0xf2,
            ],
        ],
    );
}

/// Which way round a count takes doesn't matter if each way waits. That one of them ends the loop
/// isn't seen if it does so by what it leaves in a register.
#[test]
fn a_count_may_choose_the_way_round() {
    is_a_wait(
        "two flags read in turn",
        &[
            // h: inc ecx; test cl,1; je b
            &[0x41, 0xf6, 0xc1, 0x01, 0x74, 0x04],
            // a: mov eax,[esi]; jmp c
            &[0x8b, 0x06, 0xeb, 0x03],
            // b: mov eax,[esi+4]
            &[0x8b, 0x46, 0x04],
            // c: test eax,eax; je h
            &[0x85, 0xc0, 0x74, 0xef],
        ],
    );
    isnt_shown_to_end(
        "a wait that gives up",
        &[
            // h: xor eax,eax; inc ecx; cmp ecx,100; jb b
            &[0x31, 0xc0, 0x41, 0x83, 0xf9, 0x64, 0x72, 0x01],
            // a: inc eax
            &[0x40],
            // b: cmp dword ptr [esi],0; jne out
            &[0x83, 0x3e, 0x00, 0x75, 0x04],
            // c: test eax,eax; je h
            &[0x85, 0xc0, 0x74, 0xee],
            // out: nop
            &[0x90],
        ],
    );
}

/// A table searched for a free entry, again and again until there is one: the inner loop steps
/// through it, the outer one starts over. Then the same with the search done by the ways round one
/// head.
#[test]
fn a_search_that_starts_over_is_a_wait() {
    is_a_wait(
        "64 entries of 8 bytes",
        &[
            // h: xor eax,eax; mov edx,[ebp-0x20]; xor bl,bl
            &[0x31, 0xc0, 0x8b, 0x55, 0xe0, 0x30, 0xdb],
            // a: cmp dword ptr [edx],0; jne c
            &[0x83, 0x3a, 0x00, 0x75, 0x04],
            // b: mov bl,1; mov edi,edx
            &[0xb3, 0x01, 0x89, 0xd7],
            // c: add edx,8; inc eax; cmp eax,64; jl a
            &[0x83, 0xc2, 0x08, 0x40, 0x83, 0xf8, 0x40, 0x7c, 0xee],
            // d: test bl,bl; je h
            &[0x84, 0xdb, 0x74, 0xe3],
        ],
    );
    is_a_wait(
        "tested first",
        &[
            // h: xor eax,eax; jmp c
            &[0x31, 0xc0, 0xeb, 0x07],
            // a: cmp dword ptr [esi+eax*4],0; je out
            &[0x83, 0x3c, 0x86, 0x00, 0x74, 0x08],
            // b: inc eax
            &[0x40],
            // c: cmp eax,8; jl a
            &[0x83, 0xf8, 0x08, 0x7c, 0xf4],
            // d: jmp h
            &[0xeb, 0xee],
            // out: nop
            &[0x90],
        ],
    );
}

/// Text converted into a buffer, where a character that needs two places finds one left: the way
/// round that writes nothing and moves on over nothing repeats itself until the text changes.
#[test]
fn a_conversion_out_of_room_is_a_wait() {
    is_a_wait(
        "one place left",
        &[
            // h: cmp esi,[esp+0x24]; je out
            &[0x3b, 0x74, 0x24, 0x24, 0x74, 0x24],
            // a: mov al,[ecx]; test al,al; js b
            &[0x8a, 0x01, 0x84, 0xc0, 0x78, 0x07],
            // mov [esi],al; inc esi; inc edi; inc ecx; jmp d
            &[0x88, 0x06, 0x46, 0x47, 0x41, 0xeb, 0x11],
            // b: cmp edi,[esp+0x24]; je d
            &[0x3b, 0x7c, 0x24, 0x24, 0x74, 0x0b],
            // c: mov [esi],al; add esi,2; add edi,2; add ecx,2
            &[
                0x88, 0x06, 0x83, 0xc6, 0x02, 0x83, 0xc7, 0x02, 0x83, 0xc1, 0x02,
            ],
            // d: cmp ecx,[esp+0x1c]; jne h
            &[0x3b, 0x4c, 0x24, 0x1c, 0x75, 0xd6],
            // out: nop
            &[0x90],
        ],
    );
}

/// The next character that isn't a blank or in a comment, with the pointer kept in memory: every
/// way round that stores nothing needs one character to be two at once, which waits.rs doesn't look
/// at. In the comment (c) the pointer comes from memory every round too, where others may write it.
#[test]
fn a_scan_by_a_pointer_in_memory_isnt_shown_to_end() {
    neither_is_shown_to_end(
        "blanks and # comments",
        [0x1001, 0x1015],
        &[
            // h: mov edx,[ecx]; mov al,[edx]; cmp al,0x20; jne b
            &[0x8b, 0x11, 0x8a, 0x02, 0x3c, 0x20, 0x75, 0x05],
            // a: inc edx; mov [ecx],edx; jmp h
            &[0x42, 0x89, 0x11, 0xeb, 0xf3],
            // b: mov eax,[ecx]; cmp byte ptr [eax],0x23; jne out
            &[0x8b, 0x01, 0x80, 0x38, 0x23, 0x75, 0x13],
            // c: mov eax,[ecx]; mov dl,[eax]; cmp dl,0x0a; je h
            &[0x8b, 0x01, 0x8a, 0x10, 0x80, 0xfa, 0x0a, 0x74, 0xe3],
            // d: inc eax; mov [ecx],eax; cmp byte ptr [eax],0; jne c
            &[0x40, 0x89, 0x01, 0x80, 0x38, 0x00, 0x75, 0xef],
            // e: jmp h
            &[0xeb, 0xd9],
            // out: nop
            &[0x90],
        ],
    );
}

/// One way round reads the same thing again if the data is wrong: the loop then waits, as the
/// original does.
#[test]
fn a_way_round_that_changes_nothing_is_a_wait() {
    is_a_wait(
        "a table walk whose step may be nothing",
        &[
            // h: mov ecx,[esi]; cmp ecx,2; je b
            &[0x8b, 0x0e, 0x83, 0xf9, 0x02, 0x74, 0x09],
            // a: test ecx,ecx; jle h
            &[0x85, 0xc9, 0x7e, 0xf5],
            // c: add esi,ecx; dec edx; jne h
            &[0x01, 0xce, 0x4a, 0x75, 0xf0],
            // b: nop
            &[0x90],
        ],
    );
    isnt_shown_to_end(
        "a count that every way steps, or ends by a flag",
        &[
            // h: xor al,al; cmp dword ptr [edi],0; je b
            &[0x30, 0xc0, 0x83, 0x3f, 0x00, 0x74, 0x03],
            // a: dec esi; jmp c
            &[0x4e, 0xeb, 0x02],
            // b: mov al,1
            &[0xb0, 0x01],
            // c: test al,al; jne out
            &[0x84, 0xc0, 0x75, 0x04],
            // d: test esi,esi; jg h
            &[0x85, 0xf6, 0x7f, 0xec],
            // out: nop
            &[0x90],
        ],
    );
}

/// The same condition twice in one round comes out the same way, which waits.rs doesn't look at:
/// what it reads could be read twice, too. (The nops make the loops longer
/// than func::spin_heads' own spin-wait shape, which doesn't look at that.)
#[test]
fn a_way_round_that_isnt_possible_counts() {
    isnt_shown_to_end(
        "a byte, then the register it was widened to",
        &[
            // h: nop; nop; nop; nop; movzx eax,byte ptr [esi]; cmp al,5; ja b
            &[
                0x90, 0x90, 0x90, 0x90, 0x0f, 0xb6, 0x06, 0x3c, 0x05, 0x77, 0x05,
            ],
            // a: cmp eax,9; ja h
            &[0x83, 0xf8, 0x09, 0x77, 0xf0],
            // b: nop
            &[0x90],
        ],
    );
    isnt_shown_to_end(
        "by the order of two registers, turned round",
        &[
            // h: nop; nop; nop; nop; mov eax,[esi]; cmp eax,ebx; jl b
            &[0x90, 0x90, 0x90, 0x90, 0x8b, 0x06, 0x39, 0xd8, 0x7c, 0x04],
            // a: cmp ebx,eax; jg h
            &[0x39, 0xc3, 0x7f, 0xf2],
            // b: nop
            &[0x90],
        ],
    );
    is_a_wait(
        "signed and unsigned are two things",
        &[
            // h: mov eax,[esi]; cmp eax,ebx; jl b
            &[0x8b, 0x06, 0x39, 0xd8, 0x7c, 0x04],
            // a: cmp eax,ebx; jb h
            &[0x39, 0xd8, 0x72, 0xf6],
            // b: nop
            &[0x90],
        ],
    );
}

/// Eight of them, so that a loop is no longer func.rs's own spin-wait shape.
const NOPS: &[u8] = &[0x90; 8];

/// A displacement in the module's constants says nothing when a register is added to it.
#[test]
#[allow(clippy::single_range_in_vec_init)] // one writable section: a Vec of ranges, not of addresses
fn an_address_with_a_register_isnt_fixed() {
    let found = |code: &[u8]| {
        let module = crate::Module::Windows(crate::WindowsModule {
            bits: 32,
            image_base: 0x400000,
            image_size: 0x5000,
            writable: vec![0x403000..0x404000],
            ..Default::default()
        });
        let (tc, ir) = judged(Some(module), &[0x1001], &[&[NOPS, code].concat()]);
        [tc[0], tc[1], tc[2], ir.expect("lowered")]
    };
    // h: nops; cmp dword ptr [esi+0x402000],0; je h
    let base = [0x83, 0xbe, 0x00, 0x20, 0x40, 0x00, 0x00, 0x74, 0xef];
    assert_eq!(found(&base), [true; 4], "a base");
    // h: nops; cmp dword ptr [esi*4+0x402000],0; je h
    let index = [0x83, 0x3c, 0xb5, 0x00, 0x20, 0x40, 0x00, 0x00, 0x74, 0xee];
    assert_eq!(found(&index), [true; 4], "an index");
    // h: nops; cmp dword ptr [0x402000],0; je h: no thread can end it.
    let none = [0x83, 0x3d, 0x00, 0x20, 0x40, 0x00, 0x00, 0x74, 0xef];
    assert_eq!(found(&none), [false; 4], "neither");
}

/// The other locked instructions that leave memory as it is while another thread holds it. (With
/// `lock` in front, bts and btr aren't lowered yet: tc translates those as Rust.)
#[test]
fn any_locked_instruction_may_ask_for_a_lock() {
    // h: nops; lock bts dword ptr [esi],0; jb h
    let code: [&[u8]; 2] = [NOPS, &[0xf0, 0x0f, 0xba, 0x2e, 0x00, 0x72, 0xf1]];
    let judge = |code: &[u8]| judged(None, &[0x1001], &[code]);
    let (tc, ir) = judge(&code.concat());
    assert_eq!((tc, ir.unwrap_or(true)), ([true; 3], true), "lock bts");
    // h: nops; lock btr dword ptr [esi],0; jae h
    let code: [&[u8]; 2] = [NOPS, &[0xf0, 0x0f, 0xba, 0x36, 0x00, 0x73, 0xf1]];
    let (tc, ir) = judge(&code.concat());
    assert_eq!((tc, ir.unwrap_or(true)), ([true; 3], true), "lock btr");
    // h: nops; xor eax,eax; xor edx,edx; lock cmpxchg8b [esi]; jne h
    let code: [&[u8]; 2] = [
        NOPS,
        &[0x31, 0xc0, 0x31, 0xd2, 0xf0, 0x0f, 0xc7, 0x0e, 0x75, 0xee],
    ];
    is_a_wait("lock cmpxchg8b", &[&code.concat()]);
    // h: nops; xor eax,eax; lock xadd [esi],eax; test eax,eax; jne h
    let code: [&[u8]; 2] = [
        NOPS,
        &[0x31, 0xc0, 0xf0, 0x0f, 0xc1, 0x06, 0x85, 0xc0, 0x75, 0xee],
    ];
    is_a_wait("lock xadd of 0", &[&code.concat()]);
    // h: nops; lock or dword ptr [esi],0; jne h
    let code: [&[u8]; 2] = [NOPS, &[0xf0, 0x83, 0x0e, 0x00, 0x75, 0xf2]];
    is_a_wait("lock or with 0", &[&code.concat()]);
    // h: nops; lock and dword ptr [esi],-1; jne h
    let code: [&[u8]; 2] = [NOPS, &[0xf0, 0x83, 0x26, 0xff, 0x75, 0xf2]];
    is_a_wait("lock and with -1", &[&code.concat()]);
}

/// ebp takes the frame at the start of the function and another address later on: what it
/// addresses is no slot of this thread's own.
#[test]
fn ebp_may_hold_the_frame_only_at_first() {
    is_a_wait(
        "a flag taken by a load and a store",
        &[
            // h: nops; mov eax,[ebp+8]; mov [ebp+8],edx; test eax,eax; jne h
            &[
                0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x8b, 0x45, 0x08, 0x89, 0x55, 0x08,
                0x85, 0xc0, 0x75, 0xee,
            ],
            // mov ebp,esi
            &[0x8b, 0xee],
        ],
    );
}

/// `while (p->busy) { p = l->head; if (l->quit) break; }`: p is the same from the second round
/// on, but what the first round read of it isn't what the second one reads.
#[test]
fn a_value_that_comes_to_rest_is_read_again() {
    is_a_wait(
        "the head of a list",
        &[
            // h: nops; cmp dword ptr [esi+8],0; je out
            &[
                0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x83, 0x7e, 0x08, 0x00, 0x74, 0x08,
            ],
            // mov esi,[edi]; cmp dword ptr [edi+4],0; je h
            &[0x8b, 0x37, 0x83, 0x7f, 0x04, 0x00, 0x74, 0xea],
            // out: nop
            &[0x90],
        ],
    );
}

/// Values that come round again: the same few places are read over and over.
#[test]
fn a_ring_is_a_wait() {
    // h: nops; inc eax; and eax,3; cmp dword ptr [esi+eax*4],0; je h
    let code: [&[u8]; 2] = [
        NOPS,
        &[0x40, 0x83, 0xe0, 0x03, 0x83, 0x3c, 0x86, 0x00, 0x74, 0xee],
    ];
    is_a_wait("four slots in turn", &[&code.concat()]);
    // h: nops; xor ecx,1; cmp dword ptr [esi+ecx*4],0; je h
    let code: [&[u8]; 2] = [
        NOPS,
        &[0x83, 0xf1, 0x01, 0x83, 0x3c, 0x8e, 0x00, 0x74, 0xef],
    ];
    is_a_wait("one of two", &[&code.concat()]);
    // h: nops; inc eax; movzx ecx,al; cmp dword ptr [esi+ecx*4],0; je h
    let code: [&[u8]; 2] = [
        NOPS,
        &[0x40, 0x0f, 0xb6, 0xc8, 0x83, 0x3c, 0x8e, 0x00, 0x74, 0xee],
    ];
    is_a_wait("256 slots", &[&code.concat()]);
}

/// What a loop stores is no way to end it.
#[test]
fn a_wait_may_store() {
    is_a_wait(
        "the rounds counted in memory",
        // h: inc dword ptr [esi+4]; cmp dword ptr [esi],0; je h
        &[&[0xff, 0x46, 0x04, 0x83, 0x3e, 0x00, 0x74, 0xf8]],
    );
    is_no_wait(
        "a copy",
        // h: mov al,[esi]; mov [edi],al; inc esi; inc edi; dec ecx; jne h
        &[&[0x8a, 0x06, 0x88, 0x07, 0x46, 0x47, 0x49, 0x75, 0xf7]],
    );
    is_no_wait(
        "a string copied",
        // h: mov al,[esi]; mov [edi],al; inc esi; inc edi; test al,al; jne h
        &[&[0x8a, 0x06, 0x88, 0x07, 0x46, 0x47, 0x84, 0xc0, 0x75, 0xf6]],
    );
    is_no_wait(
        "rows and columns",
        &[
            // h: mov ecx,ebx
            &[0x89, 0xd9],
            // a: mov eax,[esi]; add [edi],eax; add esi,4; add edi,4; dec ecx; jne a
            &[
                0x8b, 0x06, 0x01, 0x07, 0x83, 0xc6, 0x04, 0x83, 0xc7, 0x04, 0x49, 0x75, 0xf3,
            ],
            // dec edx; jne h
            &[0x4a, 0x75, 0xee],
        ],
    );
}

/// `for (; p != v->end; p += 4)`: whatever another thread writes there, p comes to it or to a page
/// that isn't there, if every round reads through it. The same step through a ring, a read behind
/// a condition, a step or a base from memory, or no bound but a flag: none of these ends so.
#[test]
fn a_moving_access_ends_at_any_bound() {
    is_no_wait(
        "a sum up to an end in memory",
        // h: add eax,[esi]; add esi,4; cmp esi,[edi+4]; jne h
        &[&[0x03, 0x06, 0x83, 0xc6, 0x04, 0x3b, 0x77, 0x04, 0x75, 0xf6]],
    );
    is_no_wait(
        "stores up to an end in memory",
        // h: mov [esi],eax; add esi,4; cmp esi,[edi+4]; jne h
        &[&[0x89, 0x06, 0x83, 0xc6, 0x04, 0x3b, 0x77, 0x04, 0x75, 0xf6]],
    );
    // h: nops; add eax,[ebx+esi]; add esi,4; and esi,0Fh; cmp esi,[edi+4]; jne h
    let code: [&[u8]; 2] = [
        NOPS,
        &[
            0x03, 0x04, 0x33, 0x83, 0xc6, 0x04, 0x83, 0xe6, 0x0f, 0x3b, 0x77, 0x04, 0x75, 0xea,
        ],
    ];
    is_a_wait("a ring", &[&code.concat()]);
    is_a_wait(
        "read behind a condition",
        &[
            // h: test ebx,ebx; je b
            &[0x85, 0xdb, 0x74, 0x02],
            // add eax,[esi]
            &[0x03, 0x06],
            // b: nops; add esi,4; cmp esi,[edi+4]; jne h
            &[
                0x90, 0x90, 0x90, 0x90, 0x83, 0xc6, 0x04, 0x3b, 0x77, 0x04, 0x75, 0xee,
            ],
        ],
    );
    is_a_wait(
        "a step from memory",
        // h: nops; add eax,[esi]; add esi,[edi+8]; cmp esi,[edi+4]; jne h
        &[&[
            0x90, 0x90, 0x90, 0x90, 0x90, 0x03, 0x06, 0x03, 0x77, 0x08, 0x3b, 0x77, 0x04, 0x75,
            0xf1,
        ]],
    );
    is_a_wait(
        "no bound but a flag",
        // h: nops; add eax,[esi]; add esi,4; cmp dword ptr [edi+4],0; je h
        &[&[
            0x90, 0x90, 0x90, 0x90, 0x90, 0x03, 0x06, 0x83, 0xc6, 0x04, 0x83, 0x7f, 0x04, 0x00,
            0x74, 0xf0,
        ]],
    );
}

/// A number of 32 bits doubled 40 times is 0 at the end of every round, and then it is
/// for another thread to write the 0 it is compared with. Each `add eax,eax` has two ways back to
/// the same value: tc must not go all 2^40 of them (it would not come back from here).
#[test]
fn a_value_added_to_itself_is_followed_within_bounds() {
    // h: add eax,eax (40 times); cmp eax,[edi]; jne h
    let mut code = [0x03, 0xc0].repeat(40);
    code.extend([0x3b, 0x07, 0x75, 0xac]);
    is_a_wait("doubled 40 times", &[&code]);
}
