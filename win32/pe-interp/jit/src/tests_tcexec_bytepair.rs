//! The loop that compares two byte strings a pair of bytes per trip, by hand (codex 819b3269c,
//! llvm_strcmp.rs: once a pair has matched, a compare of 16 bytes on the loop's back edge passes
//! over whole equal pairs). Codex's own tests compare with the interpreter. Here each result is
//! worked out from the instructions (Intel SDM vol. 2A CMP, vol. 2B SBB, TEST and XOR): what SBB
//! and XOR leave in EAX and in CF, PF, ZF, SF and OF, where ESI stops, and the bytes last loaded
//! into DL, BL and CL. AF isn't compared: XOR leaves it undefined and the runtime has none.

use std::collections::{BTreeSet, HashMap};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Fun, Hooks, Out, SPAN, STACK, b, check_ir, check_linked_call, fun,
    install_leaf, load_modules, stubs,
};
use crate::tests_tcexec_parallel::sites;
use crate::tests_tcexec_ranges::byte_pair_compare;
use crate::{ir, llvm};

/// How the loop is reached, or which loop it is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// From its top: the pairs are bytes (0, 1), (2, 3) and so on.
    Plain,
    /// Byte 0 is compared outside the loop, which is entered at its second compare.
    Second,
    /// Byte 0 is compared outside the loop, which is entered at its last block with both
    /// pointers one back: the pairs are bytes (1, 2), (3, 4) and so on.
    Last,
    /// Another loop: its second compare loads CL, which the first one doesn't write.
    Kept,
    /// `Kept`'s loop with one more instruction: the first compare copies its byte to CL.
    Copied,
}

/// What the strings have at the first index where they differ or end.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    /// 0x80 in the first string, 0x7f in the second.
    Above,
    /// 0x7f in the first, 0x80 in the second.
    Below,
    /// 0 in both.
    Nul,
}

impl End {
    fn bytes(self) -> (u8, u8) {
        match self {
            End::Above => (0x80, 0x7f),
            End::Below => (0x7f, 0x80),
            End::Nul => (0, 0),
        }
    }
}

/// The strings' addresses, and the index `n` below which they are equal and not 0.
#[derive(Clone, Copy, Debug)]
struct Input {
    x: u32,
    y: u32,
    n: u32,
    end: End,
}

/// Byte `i` of both strings, where they are equal: never 0, and not the same two bytes running.
fn text(i: u32) -> u8 {
    (i as u8).wrapping_mul(37).wrapping_add(11) | 1
}

/// The bytes written at each string's address. Past index `n` they are equal and not 0 again, so
/// a compare that passed over the end would go on.
const LEN: u32 = 56;

fn write(memory: &mut Memory, input: &Input) {
    let (first, second) = input.end.bytes();
    for (at, end) in [(input.x, first), (input.y, second)] {
        for i in 0..LEN {
            let byte = if i == input.n { end } else { text(i) };
            memory.write::<u8>(at.wrapping_add(i), byte);
        }
    }
}

/// EDX, EBX and ECX before the call: the loops write only their low bytes.
const SCRATCH: [u32; 3] = [0x1122_3344, 0x5566_7788, 0x99aa_bbcc];
/// EBP before the call; its low two bits choose the way into `entries`' loop.
const EBP: u32 = 0x0bad_f000;

fn way(shape: Shape) -> u32 {
    match shape {
        Shape::Second => 1,
        Shape::Last => 2,
        Shape::Plain | Shape::Kept | Shape::Copied => 0,
    }
}

/// What the function leaves: EAX, ESI, the low bytes of EDX, EBX and ECX, and CF, PF, ZF, SF
/// and OF.
#[derive(Debug, PartialEq)]
struct Want {
    eax: u32,
    esi: u32,
    low: [u8; 3],
    flags: u32,
}

fn by_hand(shape: Shape, input: &Input) -> Want {
    let Input { y, n, end, .. } = *input;
    let (first, second) = end.bytes();
    // The pair that holds index n: where it starts, and whether n is its second byte.
    let (pair, is_second) = match shape {
        Shape::Last if n == 0 => (0, false),
        Shape::Last => (((n - 1) & !1) + 1, n % 2 == 0),
        _ => (n & !1, n % 2 == 1),
    };
    let stop = match (end, shape) {
        // `Last`'s own compare finds the 0, and the loop's last block then adds 2 to ESI - 1.
        (End::Nul, Shape::Last) if n == 0 => y.wrapping_add(1),
        // A 0 in a pair's first byte leaves before the pointers move; in its second byte, after.
        (End::Nul, _) => y.wrapping_add(pair + if is_second { 2 } else { 0 }),
        // A difference leaves from the compare, before the pointers move.
        _ => y.wrapping_add(pair),
    };
    let [_, kept_b, kept_c] = SCRATCH.map(|whole| whole as u8);
    let low = match shape {
        // Each compare loads DL and BL and copies DL to CL.
        Shape::Plain | Shape::Second | Shape::Last => [first, second, first],
        // The first compare loads DL and the second CL; the other string's byte is compared in
        // memory. So a first compare leaves CL as the pair before left it.
        Shape::Kept | Shape::Copied if is_second => [text(n - 1), kept_b, first],
        Shape::Kept if n == 0 => [first, kept_b, kept_c],
        Shape::Kept => [first, kept_b, text(n - 1)],
        // The first compare loads DL and copies it to CL.
        Shape::Copied => [first, kept_b, first],
    };
    // SBB EAX, EAX after CMP: 0 - CF, and CF is the borrow of first - second. Its flags are
    // those of 0 (ZF, PF) or of -1 (CF, SF, PF). XOR EAX, EAX: 0, ZF and PF.
    let (result, flags) = match end {
        End::Below => (u32::MAX, 0x85),
        End::Above | End::Nul => (0, 0x44),
    };
    Want {
        eax: result,
        esi: stop,
        low,
        flags,
    }
}

/// `by_hand`'s own arithmetic on rows worked out one at a time.
#[test]
fn the_expected_values() {
    let row = |shape, n, end| {
        let input = Input {
            x: 0x1000,
            y: 0x2000,
            n,
            end,
        };
        let w = by_hand(shape, &input);
        (w.eax, w.esi, w.low, w.flags)
    };
    // Index 17 is the second byte of the pair at 16; 18 is the first byte of its pair.
    assert_eq!(
        row(Shape::Plain, 17, End::Above),
        (0, 0x2010, [0x80, 0x7f, 0x80], 0x44)
    );
    assert_eq!(
        row(Shape::Plain, 18, End::Below),
        (u32::MAX, 0x2012, [0x7f, 0x80, 0x7f], 0x85)
    );
    assert_eq!(row(Shape::Plain, 18, End::Nul), (0, 0x2012, [0; 3], 0x44));
    assert_eq!(row(Shape::Plain, 19, End::Nul), (0, 0x2014, [0; 3], 0x44));
    assert_eq!(row(Shape::Plain, 0, End::Nul), (0, 0x2000, [0; 3], 0x44));
    assert_eq!(row(Shape::Second, 1, End::Nul), (0, 0x2002, [0; 3], 0x44));
    // One byte, then pairs from index 1: 4 is the second byte of the pair at 3.
    assert_eq!(row(Shape::Last, 0, End::Above).1, 0x2000);
    assert_eq!(row(Shape::Last, 0, End::Nul).1, 0x2001);
    assert_eq!(row(Shape::Last, 1, End::Below).1, 0x2001);
    assert_eq!(row(Shape::Last, 4, End::Above).1, 0x2003);
    assert_eq!(row(Shape::Last, 4, End::Nul).1, 0x2005);
    assert_eq!(row(Shape::Last, 5, End::Nul).1, 0x2005);
    // 5 * 37 + 11 is 196, and 6 * 37 + 11 is 233.
    assert_eq!((text(5), text(6)), (0xc5, 0xe9));
    assert_eq!(
        row(Shape::Kept, 6, End::Above),
        (0, 0x2006, [0x80, 0x88, 0xc5], 0x44)
    );
    assert_eq!(
        row(Shape::Kept, 7, End::Nul),
        (0, 0x2008, [0xe9, 0x88, 0], 0x44)
    );
    assert_eq!(
        row(Shape::Kept, 0, End::Below),
        (u32::MAX, 0x2000, [0x7f, 0x88, 0xcc], 0x85)
    );
    assert_eq!(
        row(Shape::Copied, 6, End::Above),
        (0, 0x2006, [0x80, 0x88, 0x80], 0x44)
    );
    assert_eq!(
        row(Shape::Copied, 7, End::Nul),
        (0, 0x2008, [0xe9, 0x88, 0], 0x44)
    );
    assert_eq!(
        row(Shape::Copied, 0, End::Below),
        (u32::MAX, 0x2000, [0x7f, 0x88, 0x7f], 0x85)
    );
}

/// Runs `f` from each input in both scheduler modes; what it leaves must be `by_hand`'s.
fn run(name: &str, f: Fun, inputs: &[(Shape, Input)], inspect: impl FnOnce(&str)) {
    check_ir(
        name,
        vec![f],
        2 * inputs.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (shape, input) = inputs[k / 2];
                write(&mut ctx.memory, &input);
                let r = &mut ctx.cpu.regs;
                (r.edi, r.esi) = (input.x, input.y);
                [r.edx, r.ebx, r.ecx] = SCRATCH;
                r.ebp = EBP | way(shape);
            },
            oracle: &|_, k, c: &Out, _| {
                let (shape, input) = inputs[k / 2];
                let w = by_hand(shape, &input);
                let [low_d, low_b, low_c] = [0, 1, 2].map(|i| SCRATCH[i] & !0xff | w.low[i] as u32);
                // EAX, ECX, EDX, EBX, ESI, EDI, ESP after the RET, EBP.
                let regs = [
                    w.eax,
                    low_c,
                    low_d,
                    low_b,
                    w.esi,
                    input.x,
                    STACK + 4,
                    EBP | way(shape),
                ];
                let got = (c.ret, c.regs, c.flags & 0x8c5);
                let want = (DONE, regs, w.flags);
                if got == want {
                    return Vec::new();
                }
                vec![format!(
                    "{shape:?} {input:x?} parallel {}: {got:x?}, by hand {want:x?}",
                    k % 2
                )]
            },
        },
        inspect,
    );
}

/// The module has the vector compare, once.
fn compared(ll: &str) {
    assert!(sites(ll).iter().any(|s| s.kind == "strcmp"), "{ll}");
    assert_eq!(ll.matches("load <16 x i8>").count(), 2, "{ll}");
}

/// A page's end inside the image, away from the code, the data and the stack.
const PAGE_END: u32 = 0xd_1000;
/// In the data, at no particular offset.
const ORDINARY: u32 = DATA + 0x103;

/// A string whose third byte, where the first vector compare can start, is `offset` into a page.
fn near(offset: u32) -> u32 {
    PAGE_END - 4096 + offset - 2
}

/// Zero, one and two vector compares, and the trips between them. The vector compare reads 16
/// bytes only where both pointers are at most 4080 into a page, the guest's and the host's
/// (llvm_strcmp.rs tests the host address too, and guest memory needn't start at a host page's
/// start). So which trips take it depends on the host. Where guest memory is page-aligned: from
/// 4061 there are two of them and then scalar trips up to the page's end; from 4081 none before
/// the next page. Elsewhere some of these start later or are scalar. What the loop leaves is
/// the same on either path, and that is what is compared.
#[test]
fn compared_pairs_by_hand() {
    let mut inputs = Vec::new();
    for swap in [false, true] {
        for offset in [4061, 4077, 4079, 4080, 4081] {
            for n in [0, 1, 2, 3, 17, 18, 19, 34, 35, 36, 37] {
                for end in [End::Above, End::Below, End::Nul] {
                    let (x, y) = if swap {
                        (ORDINARY, near(offset))
                    } else {
                        (near(offset), ORDINARY)
                    };
                    inputs.push((Shape::Plain, Input { x, y, n, end }));
                }
            }
        }
    }
    assert_eq!(inputs.len(), 330);
    run(
        "compared_pairs_by_hand",
        byte_pair_compare(0),
        &inputs,
        compared,
    );
}

/// A string that starts 32 bytes below 4 GiB and goes on at address 0. Where guest memory is
/// page-aligned on the host: one vector compare before the wrap (from 0xffffffe2), scalar trips
/// over it, another at address 0. Elsewhere the compares start at other trips; what the loop
/// leaves is the same.
#[test]
fn compared_pairs_across_4_gib() {
    const HIGH: u32 = 0xffff_ffe0;
    let mut inputs = Vec::new();
    for (x, y) in [(HIGH, ORDINARY), (ORDINARY, HIGH)] {
        for n in [35, 36, 37, 38] {
            for end in [End::Above, End::Below, End::Nul] {
                inputs.push((Shape::Plain, Input { x, y, n, end }));
            }
        }
    }
    // The index 37 of a string at HIGH is address 5, and ESI stops at its pair, address 4.
    let wrapped = Input {
        x: ORDINARY,
        y: HIGH,
        n: 37,
        end: End::Above,
    };
    assert_eq!(by_hand(Shape::Plain, &wrapped).esi, 4);
    run(
        "compared_pairs_across_4_gib",
        byte_pair_compare(0),
        &inputs,
        compared,
    );
}

/// The loop with a first compare through DL and a second one through CL. `copied`: the first
/// also writes CL.
fn kept(copied: bool) -> Fun {
    let name = if copied {
        "paired compare that copies to CL"
    } else {
        "paired compare that keeps CL"
    };
    let (name, code) = case(name, move |a| {
        let mut head = a.create_label();
        let mut equal = a.create_label();
        let mut miss = a.create_label();
        a.mov(eax, edi)?;
        a.set_label(&mut head)?;
        a.mov(dl, byte_ptr(eax))?;
        if copied {
            a.mov(cl, dl)?;
        }
        a.cmp(dl, byte_ptr(esi))?;
        a.jne(miss)?;
        a.test(dl, dl)?;
        a.je(equal)?;
        a.mov(cl, byte_ptr(eax + 1))?;
        a.cmp(cl, byte_ptr(esi + 1))?;
        a.jne(miss)?;
        a.add(eax, 2)?;
        a.add(esi, 2)?;
        a.test(cl, cl)?;
        a.jne(head)?;
        a.set_label(&mut equal)?;
        a.xor(eax, eax)?;
        a.ret()?;
        a.set_label(&mut miss)?;
        a.sbb(eax, eax)?;
        a.ret()
    });
    fun(&name, code, vec![])
}

/// The first block of this loop doesn't write CL, so a trip that leaves from the first compare
/// leaves CL as the pair before loaded it. A vector compare would pass over that pair: the loop
/// must not get one (llvm_strcmp.rs `discards_low`). With a difference or a 0 at an even index
/// from 4 on, one would start after the first pair and leave CL as that pair's second byte.
///
/// The control is the same loop with `mov cl, dl` in its first block: nothing of CL's incoming
/// value is left to read, and that loop must get the vector compare. So it is the kept byte that
/// refuses the first loop, and not something else about the loop's form (memory operands in
/// its compares, no BL).
#[test]
fn a_scratch_byte_the_head_keeps() {
    let mut inputs = Vec::new();
    let mut control = Vec::new();
    for n in 0..=20 {
        for end in [End::Above, End::Below, End::Nul] {
            let (x, y) = (PAGE_END - 0x800, ORDINARY);
            inputs.push((Shape::Kept, Input { x, y, n, end }));
            control.push((Shape::Copied, Input { x, y, n, end }));
        }
        // Or the runs couldn't tell the first pair's second byte from the last pair's.
        assert!(n < 3 || text(n - 1) != text(1), "index {n}");
    }
    run(
        "a_scratch_byte_the_head_writes",
        kept(true),
        &control,
        compared,
    );
    run(
        "a_scratch_byte_the_head_keeps",
        kept(false),
        &inputs,
        |ll| {
            assert!(!sites(ll).iter().any(|s| s.kind == "strcmp"), "{ll}");
            assert!(!ll.contains("load <16 x i8>"), "{ll}");
        },
    );
}

/// Codex's loop with two more ways in, by EBP's low bits: both compare byte 0 themselves; one
/// then jumps to the loop's second compare, the other to its last block with the pointers one
/// back. So two of the loop's four blocks have a predecessor outside it.
fn entries() -> Fun {
    let (name, code) = case("paired compare with two more ways in", |a| {
        let mut head = a.create_label();
        let mut second = a.create_label();
        let mut last = a.create_label();
        let mut equal = a.create_label();
        let mut miss = a.create_label();
        let mut to_second = a.create_label();
        let mut to_last = a.create_label();
        a.mov(eax, edi)?;
        a.test(ebp, 1)?;
        a.jnz(to_second)?;
        a.test(ebp, 2)?;
        a.jnz(to_last)?;
        a.set_label(&mut head)?;
        a.mov(dl, byte_ptr(eax))?;
        a.mov(bl, byte_ptr(esi))?;
        a.mov(cl, dl)?;
        a.cmp(dl, bl)?;
        a.jne(miss)?;
        a.test(cl, cl)?;
        a.je(equal)?;
        a.set_label(&mut second)?;
        a.mov(dl, byte_ptr(eax + 1))?;
        a.mov(bl, byte_ptr(esi + 1))?;
        a.mov(cl, dl)?;
        a.cmp(dl, bl)?;
        a.jne(miss)?;
        a.set_label(&mut last)?;
        a.add(eax, 2)?;
        a.add(esi, 2)?;
        a.test(cl, cl)?;
        a.jne(head)?;
        a.set_label(&mut equal)?;
        a.xor(eax, eax)?;
        a.ret()?;
        a.set_label(&mut miss)?;
        a.sbb(eax, eax)?;
        a.ret()?;
        a.set_label(&mut to_second)?;
        a.mov(dl, byte_ptr(eax))?;
        a.mov(bl, byte_ptr(esi))?;
        a.mov(cl, dl)?;
        a.cmp(dl, bl)?;
        a.jne(miss)?;
        a.test(cl, cl)?;
        a.je(equal)?;
        a.jmp(second)?;
        a.set_label(&mut to_last)?;
        a.mov(dl, byte_ptr(eax))?;
        a.mov(bl, byte_ptr(esi))?;
        a.mov(cl, dl)?;
        a.cmp(dl, bl)?;
        a.jne(miss)?;
        a.lea(eax, dword_ptr(eax - 1))?;
        a.lea(esi, dword_ptr(esi - 1))?;
        a.jmp(last)
    });
    fun(&name, code, vec![])
}

/// The vector compare is on the loop's back edge whichever way the loop was entered, and starts
/// from the pointers of that trip.
#[test]
fn a_second_way_into_the_loop() {
    let mut inputs = Vec::new();
    for shape in [Shape::Plain, Shape::Second, Shape::Last] {
        for offset in [4061, 4081] {
            for n in [0, 1, 2, 3, 4, 17, 18, 19, 20, 35, 36, 37, 38] {
                for end in [End::Above, End::Below, End::Nul] {
                    let (x, y) = (near(offset), ORDINARY);
                    inputs.push((shape, Input { x, y, n, end }));
                }
            }
        }
    }
    run("a_second_way_into_the_loop", entries(), &inputs, compared);
}

/// Where the caller finds each pair's two addresses; a 0 ends the list.
const TABLE: u32 = DATA + 0x180;
/// The caller's two results: a digit in base 4 for each pair, and the sum of ESI after each call.
const DIGITS: u32 = DATA + 0x1f0;
const SUM: u32 = DATA + 0x1f4;
const LEAF: u32 = CODE + SPAN;

/// Calls the compare for each pair of the table and sorts the outcome by what the callee leaves:
/// 1 for CF (or EAX's sign) set, else 2 for DL and BL apart, else 3. `carry_first`: CF is read
/// straight after the return and EAX after it; otherwise EAX alone, and nothing reads the
/// callee's flags.
fn caller(carry_first: bool) -> Asm {
    b(move |a| {
        let mut next = a.create_label();
        let mut less = a.create_label();
        let mut same = a.create_label();
        let mut store = a.create_label();
        let mut wrong = a.create_label();
        let mut done = a.create_label();
        a.mov(ebp, TABLE)?;
        a.set_label(&mut next)?;
        a.mov(edi, dword_ptr(ebp))?;
        a.test(edi, edi)?;
        a.jz(done)?;
        a.mov(esi, dword_ptr(ebp + 4))?;
        a.add(ebp, 8)?;
        a.call(LEAF as u64)?;
        if carry_first {
            a.jb(less)?;
            a.test(eax, eax)?;
            a.jnz(wrong)?;
        } else {
            a.test(eax, eax)?;
            a.js(less)?;
            a.jnz(wrong)?;
        }
        a.cmp(dl, bl)?;
        a.je(same)?;
        a.mov(eax, 2)?;
        a.jmp(store)?;
        a.set_label(&mut same)?;
        a.mov(eax, 3)?;
        a.jmp(store)?;
        a.set_label(&mut less)?;
        a.cmp(eax, -1)?;
        a.jne(wrong)?;
        a.mov(eax, 1)?;
        a.set_label(&mut store)?;
        a.shl(dword_ptr(DIGITS), 2)?;
        a.add(dword_ptr(DIGITS), eax)?;
        a.add(dword_ptr(SUM), esi)?;
        a.jmp(next)?;
        a.set_label(&mut wrong)?;
        a.mov(dword_ptr(DIGITS), 0xdead)?;
        a.set_label(&mut done)?;
        a.ret()
    })
}

/// The compare as a leaf that a loop calls: the caller's module has its own copy of it, with
/// the vector compare, and the caller branches on the CF and the EAX the copy returns. Strings
/// of 35 to 40 equal bytes take two vector compares; two short ones take none.
#[test]
fn the_compare_as_a_called_leaf() {
    let _serial = crate::tests_exec::serial();
    const PAIRS: [(u32, End); 6] = [
        (40, End::Below),
        (37, End::Above),
        (36, End::Nul),
        (1, End::Below),
        (0, End::Nul),
        (35, End::Nul),
    ];
    // The first pair's first string ends at a page's end; the others are 256 bytes apart.
    let inputs: Vec<Input> = (0u32..)
        .zip(PAIRS)
        .map(|(i, (n, end))| Input {
            x: if i == 0 {
                near(4061)
            } else {
                PAGE_END + 0x1021 + 0x100 * i
            },
            y: PAGE_END + 0x1093 + 0x100 * i,
            n,
            end,
        })
        .collect();
    // By hand: below, above, equal, below, equal, equal as digits 1 2 3 1 3 3 in base 4, and
    // ESI stops 40, 36, 36, 0, 0 and 36 bytes into the second strings.
    let stops: Vec<u32> = inputs
        .iter()
        .map(|input| by_hand(Shape::Plain, input).esi - input.y)
        .collect();
    assert_eq!(stops, [40, 36, 36, 0, 0, 36]);
    let sum = inputs.iter().map(|input| input.y).sum::<u32>() + 148;
    let digits = 0b01_10_11_01_11_11;
    for carry_first in [true, false] {
        let name = format!("compare_as_a_called_leaf_{carry_first}");
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let regions = [
            install_leaf(&mut ctx, CODE, caller(carry_first)),
            install_leaf(&mut ctx, LEAF, byte_pair_compare(0).body),
        ];
        let by_pc: HashMap<u32, &ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let plan = llvm::Indirect::new(&regions, &[], |_| true);
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let emit = |r| llvm::module_tc_linked(r, &by_pc, &resolve, &plan).0;
        let (calling, called) = (emit(&regions[0]), emit(&regions[1]));
        // The caller's module has the leaf's body and its vector compare.
        let copy = format!("define internal i64 @t_{LEAF:x}");
        assert!(calling.contains(&copy), "{name}\n{calling}");
        compared(&calling);
        let support = stubs(&BTreeSet::from([LEAF]));
        let Some(m) = load_modules(&[&calling, &called, &support], &name, &[CODE]) else {
            return;
        };
        for parallel in [0, 1] {
            unsafe { *m.parallel = parallel };
            let interpreted = check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
                for (i, input) in (0u32..).zip(&inputs) {
                    write(&mut ctx.memory, input);
                    ctx.memory.write::<u32>(TABLE + 8 * i, input.x);
                    ctx.memory.write::<u32>(TABLE + 8 * i + 4, input.y);
                }
                ctx.memory.write::<u32>(TABLE + 8 * inputs.len() as u32, 0);
                ctx.memory.write::<u32>(DIGITS, 0);
                ctx.memory.write::<u32>(SUM, 0);
                let r = &mut ctx.cpu.regs;
                [r.edx, r.ebx, r.ecx] = SCRATCH;
            });
            assert!(!interpreted, "{name}, parallel {parallel}");
            let got = (ctx.memory.read::<u32>(DIGITS), ctx.memory.read::<u32>(SUM));
            assert_eq!(got, (digits, sum), "{name}, parallel {parallel}");
        }
    }
}
