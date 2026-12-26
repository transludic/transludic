//! Every form tc IR may step (steppable.rs ROWS) against this host's processor: the bytes are
//! run in 32-bit mode (tests_step_native32.rs) and by the step (step.rs `step_one`) from the
//! same registers, flags and memory, and what each left is compared: the eight registers,
//! where the instruction went, the memory around the data pointer and the stack pointer, and
//! the flags Intel defines for the instruction (SDM vol. 2, each instruction's "Flags
//! Affected"; AF never: the interpreter doesn't keep it, deusex-web issue 2690). The expected
//! values are the processor's; none is written here.
//!
//! The locked forms and xchg with memory are also run through the path guest threads in
//! parallel take (interp_isa.rs `locked_step`), which must take every one of them.

use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use super::step::{Did, step_one};
use super::steppable::{FLAGS_WORD, ROWS, can_step, step_words};
use super::tests_step_native32::{Native, native};
use crate::tcir::TrapGo;
use crate::{CPU, Context, Flags, FuncFn, Memory};

const CODE: u32 = 0x1_0000;
const IMAGE_END: u32 = 0x3_0000;
/// Where the instruction is put, and the landing pad a branch, call or return goes to.
const INS: u32 = 0x1_2000;
const TARGET: u32 = INS + 0x40;
/// The data pointer (esi) and the stack pointer, and the bytes compared around each.
const DATA: u32 = 0x3_0100;
const STACK: u32 = 0x7_ff00;
const AROUND: u32 = 32;
/// What the function at TARGET returns: no address of the test's.
const ELSEWHERE: u32 = 0xdead_0000;

const CF: u32 = 1;
const PF: u32 = 4;
const ZF: u32 = 0x40;
const SF: u32 = 0x80;
const DF: u32 = 0x400;
const OF: u32 = 0x800;
const ARITH: u32 = OF | SF | ZF | CF | PF;

thread_local! {
    /// The stepped call's callee ran.
    static CALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The translated function at TARGET: a stepped call dispatches it.
fn callee(_: &mut Context, _: u32) -> u32 {
    CALLED.set(true);
    ELSEWHERE
}

static FUNCS: &[(u32, FuncFn)] = &[(TARGET, callee)];

/// The cases: an instruction (GNU as, Intel syntax) and its bytes. Every row of ROWS has at
/// least one (`every_row_has_a_case`). Memory operands are at esi, which points into the
/// compared data.
#[rustfmt::skip]
const CASES: &[(&str, &[u8])] = &[
    ("neg cl", &[0xf6, 0xd9]),
    ("neg byte ptr [esi]", &[0xf6, 0x1e]),
    ("lock neg byte ptr [esi]", &[0xf0, 0xf6, 0x1e]),
    ("neg cx", &[0x66, 0xf7, 0xd9]),
    ("neg word ptr [esi]", &[0x66, 0xf7, 0x1e]),
    ("lock neg word ptr [esi]", &[0x66, 0xf0, 0xf7, 0x1e]),
    ("neg ecx", &[0xf7, 0xd9]),
    ("neg dword ptr [esi]", &[0xf7, 0x1e]),
    ("lock neg dword ptr [esi]", &[0xf0, 0xf7, 0x1e]),
    ("not cl", &[0xf6, 0xd1]),
    ("not byte ptr [esi]", &[0xf6, 0x16]),
    ("lock not byte ptr [esi]", &[0xf0, 0xf6, 0x16]),
    ("not cx", &[0x66, 0xf7, 0xd1]),
    ("not word ptr [esi]", &[0x66, 0xf7, 0x16]),
    ("lock not word ptr [esi]", &[0x66, 0xf0, 0xf7, 0x16]),
    ("not ecx", &[0xf7, 0xd1]),
    ("not dword ptr [esi]", &[0xf7, 0x16]),
    ("lock not dword ptr [esi]", &[0xf0, 0xf7, 0x16]),
    ("adc dl, cl", &[0x10, 0xca]),
    ("adc byte ptr [esi], cl", &[0x10, 0x0e]),
    ("lock adc byte ptr [esi], cl", &[0xf0, 0x10, 0x0e]),
    ("adc dx, cx", &[0x66, 0x11, 0xca]),
    ("adc word ptr [esi], cx", &[0x66, 0x11, 0x0e]),
    ("lock adc word ptr [esi], cx", &[0x66, 0xf0, 0x11, 0x0e]),
    ("adc edx, ecx", &[0x11, 0xca]),
    ("adc dword ptr [esi], ecx", &[0x11, 0x0e]),
    ("lock adc dword ptr [esi], ecx", &[0xf0, 0x11, 0x0e]),
    ("adc cl, byte ptr [esi]", &[0x12, 0x0e]),
    ("adc cx, word ptr [esi]", &[0x66, 0x13, 0x0e]),
    ("adc ecx, dword ptr [esi+8]", &[0x13, 0x4e, 0x08]),
    ("adc al, 0x7f", &[0x14, 0x7f]),
    ("adc ax, 0x8234", &[0x66, 0x15, 0x34, 0x82]),
    ("adc eax, 0x82345678", &[0x15, 0x78, 0x56, 0x34, 0x82]),
    ("adc cl, 0x90", &[0x80, 0xd1, 0x90]),
    ("adc byte ptr [esi], 0x7f", &[0x80, 0x16, 0x7f]),
    ("lock adc byte ptr [esi], 0x7f", &[0xf0, 0x80, 0x16, 0x7f]),
    ("adc cx, 0x1234", &[0x66, 0x81, 0xd1, 0x34, 0x12]),
    ("adc word ptr [esi], 0x8234", &[0x66, 0x81, 0x16, 0x34, 0x82]),
    ("lock adc word ptr [esi], 0x8234", &[0x66, 0xf0, 0x81, 0x16, 0x34, 0x82]),
    ("adc ecx, 0x12345678", &[0x81, 0xd1, 0x78, 0x56, 0x34, 0x12]),
    ("adc dword ptr [esi], 0x82345678", &[0x81, 0x16, 0x78, 0x56, 0x34, 0x82]),
    ("lock adc dword ptr [esi], 0x82345678", &[0xf0, 0x81, 0x16, 0x78, 0x56, 0x34, 0x82]),
    ("adc cx, -3", &[0x66, 0x83, 0xd1, 0xfd]),
    ("adc word ptr [esi], 5", &[0x66, 0x83, 0x16, 0x05]),
    ("lock adc word ptr [esi], -3", &[0x66, 0xf0, 0x83, 0x16, 0xfd]),
    ("adc ecx, 5", &[0x83, 0xd1, 0x05]),
    ("adc dword ptr [esi], -3", &[0x83, 0x16, 0xfd]),
    ("lock adc dword ptr [esi], 5", &[0xf0, 0x83, 0x16, 0x05]),
    ("sbb dl, cl", &[0x18, 0xca]),
    ("sbb byte ptr [esi], cl", &[0x18, 0x0e]),
    ("lock sbb byte ptr [esi], cl", &[0xf0, 0x18, 0x0e]),
    ("sbb dx, cx", &[0x66, 0x19, 0xca]),
    ("sbb word ptr [esi], cx", &[0x66, 0x19, 0x0e]),
    ("lock sbb word ptr [esi], cx", &[0x66, 0xf0, 0x19, 0x0e]),
    ("sbb edx, ecx", &[0x19, 0xca]),
    ("sbb dword ptr [esi], ecx", &[0x19, 0x0e]),
    ("lock sbb dword ptr [esi], ecx", &[0xf0, 0x19, 0x0e]),
    ("sbb cl, byte ptr [esi]", &[0x1a, 0x0e]),
    ("sbb cx, word ptr [esi]", &[0x66, 0x1b, 0x0e]),
    ("sbb ecx, dword ptr [esi+8]", &[0x1b, 0x4e, 0x08]),
    ("sbb al, 0x7f", &[0x1c, 0x7f]),
    ("sbb ax, 0x8234", &[0x66, 0x1d, 0x34, 0x82]),
    ("sbb eax, 0x82345678", &[0x1d, 0x78, 0x56, 0x34, 0x82]),
    ("sbb cl, 0x90", &[0x80, 0xd9, 0x90]),
    ("sbb byte ptr [esi], 0x7f", &[0x80, 0x1e, 0x7f]),
    ("lock sbb byte ptr [esi], 0x7f", &[0xf0, 0x80, 0x1e, 0x7f]),
    ("sbb cx, 0x1234", &[0x66, 0x81, 0xd9, 0x34, 0x12]),
    ("sbb word ptr [esi], 0x8234", &[0x66, 0x81, 0x1e, 0x34, 0x82]),
    ("lock sbb word ptr [esi], 0x8234", &[0x66, 0xf0, 0x81, 0x1e, 0x34, 0x82]),
    ("sbb ecx, 0x12345678", &[0x81, 0xd9, 0x78, 0x56, 0x34, 0x12]),
    ("sbb dword ptr [esi], 0x82345678", &[0x81, 0x1e, 0x78, 0x56, 0x34, 0x82]),
    ("lock sbb dword ptr [esi], 0x82345678", &[0xf0, 0x81, 0x1e, 0x78, 0x56, 0x34, 0x82]),
    ("sbb cx, -3", &[0x66, 0x83, 0xd9, 0xfd]),
    ("sbb word ptr [esi], 5", &[0x66, 0x83, 0x1e, 0x05]),
    ("lock sbb word ptr [esi], -3", &[0x66, 0xf0, 0x83, 0x1e, 0xfd]),
    ("sbb ecx, 5", &[0x83, 0xd9, 0x05]),
    ("sbb dword ptr [esi], -3", &[0x83, 0x1e, 0xfd]),
    ("lock sbb dword ptr [esi], 5", &[0xf0, 0x83, 0x1e, 0x05]),
    ("bts dx, bx", &[0x66, 0x0f, 0xab, 0xda]),
    ("bts word ptr [esi], bx", &[0x66, 0x0f, 0xab, 0x1e]),
    ("lock bts word ptr [esi], bx", &[0x66, 0xf0, 0x0f, 0xab, 0x1e]),
    ("bts edx, ebx", &[0x0f, 0xab, 0xda]),
    ("bts dword ptr [esi], ebx", &[0x0f, 0xab, 0x1e]),
    ("lock bts dword ptr [esi], ebx", &[0xf0, 0x0f, 0xab, 0x1e]),
    ("bts dx, 13", &[0x66, 0x0f, 0xba, 0xea, 0x0d]),
    ("bts word ptr [esi], 21", &[0x66, 0x0f, 0xba, 0x2e, 0x15]),
    ("lock bts word ptr [esi], 3", &[0x66, 0xf0, 0x0f, 0xba, 0x2e, 0x03]),
    ("bts edx, 29", &[0x0f, 0xba, 0xea, 0x1d]),
    ("bts dword ptr [esi], 37", &[0x0f, 0xba, 0x2e, 0x25]),
    ("lock bts dword ptr [esi], 31", &[0xf0, 0x0f, 0xba, 0x2e, 0x1f]),
    ("btr dx, bx", &[0x66, 0x0f, 0xb3, 0xda]),
    ("btr word ptr [esi], bx", &[0x66, 0x0f, 0xb3, 0x1e]),
    ("lock btr word ptr [esi], bx", &[0x66, 0xf0, 0x0f, 0xb3, 0x1e]),
    ("btr edx, ebx", &[0x0f, 0xb3, 0xda]),
    ("btr dword ptr [esi], ebx", &[0x0f, 0xb3, 0x1e]),
    ("lock btr dword ptr [esi], ebx", &[0xf0, 0x0f, 0xb3, 0x1e]),
    ("btr dx, 13", &[0x66, 0x0f, 0xba, 0xf2, 0x0d]),
    ("btr word ptr [esi], 21", &[0x66, 0x0f, 0xba, 0x36, 0x15]),
    ("lock btr word ptr [esi], 3", &[0x66, 0xf0, 0x0f, 0xba, 0x36, 0x03]),
    ("btr edx, 29", &[0x0f, 0xba, 0xf2, 0x1d]),
    ("btr dword ptr [esi], 37", &[0x0f, 0xba, 0x36, 0x25]),
    ("lock btr dword ptr [esi], 31", &[0xf0, 0x0f, 0xba, 0x36, 0x1f]),
    ("btc dx, bx", &[0x66, 0x0f, 0xbb, 0xda]),
    ("btc word ptr [esi], bx", &[0x66, 0x0f, 0xbb, 0x1e]),
    ("lock btc word ptr [esi], bx", &[0x66, 0xf0, 0x0f, 0xbb, 0x1e]),
    ("btc edx, ebx", &[0x0f, 0xbb, 0xda]),
    ("btc dword ptr [esi], ebx", &[0x0f, 0xbb, 0x1e]),
    ("lock btc dword ptr [esi], ebx", &[0xf0, 0x0f, 0xbb, 0x1e]),
    ("btc dx, 13", &[0x66, 0x0f, 0xba, 0xfa, 0x0d]),
    ("btc word ptr [esi], 21", &[0x66, 0x0f, 0xba, 0x3e, 0x15]),
    ("lock btc word ptr [esi], 3", &[0x66, 0xf0, 0x0f, 0xba, 0x3e, 0x03]),
    ("btc edx, 29", &[0x0f, 0xba, 0xfa, 0x1d]),
    ("btc dword ptr [esi], 37", &[0x0f, 0xba, 0x3e, 0x25]),
    ("lock btc dword ptr [esi], 31", &[0xf0, 0x0f, 0xba, 0x3e, 0x1f]),
    ("xchg dl, cl", &[0x86, 0xca]),
    ("xchg byte ptr [esi], cl", &[0x86, 0x0e]),
    ("lock xchg byte ptr [esi], cl", &[0xf0, 0x86, 0x0e]),
    ("xchg dx, cx", &[0x66, 0x87, 0xca]),
    ("xchg word ptr [esi], cx", &[0x66, 0x87, 0x0e]),
    ("lock xchg word ptr [esi], cx", &[0x66, 0xf0, 0x87, 0x0e]),
    ("xchg edx, ecx", &[0x87, 0xca]),
    ("xchg dword ptr [esi], ecx", &[0x87, 0x0e]),
    ("lock xchg dword ptr [esi], ecx", &[0xf0, 0x87, 0x0e]),
    ("shl dl, 3", &[0xc0, 0xe2, 0x03]),
    ("shl dl, 8", &[0xc0, 0xe2, 0x08]),
    ("shl dl, 15", &[0xc0, 0xe2, 0x0f]),
    ("shl dl, 16", &[0xc0, 0xe2, 0x10]),
    ("shl dl, 31", &[0xc0, 0xe2, 0x1f]),
    ("shl dl, 32", &[0xc0, 0xe2, 0x20]),
    ("shl byte ptr [esi], 9", &[0xc0, 0x26, 0x09]),
    ("shl dx, 5", &[0x66, 0xc1, 0xe2, 0x05]),
    ("shl dx, 16", &[0x66, 0xc1, 0xe2, 0x10]),
    ("shl dx, 31", &[0x66, 0xc1, 0xe2, 0x1f]),
    ("shl word ptr [esi], 17", &[0x66, 0xc1, 0x26, 0x11]),
    ("shr dl, 3", &[0xc0, 0xea, 0x03]),
    ("shr dl, 8", &[0xc0, 0xea, 0x08]),
    ("shr dl, 9", &[0xc0, 0xea, 0x09]),
    ("shr dl, 31", &[0xc0, 0xea, 0x1f]),
    ("shr byte ptr [esi], 8", &[0xc0, 0x2e, 0x08]),
    ("shr dx, 5", &[0x66, 0xc1, 0xea, 0x05]),
    ("shr dx, 16", &[0x66, 0xc1, 0xea, 0x10]),
    ("shr dx, 31", &[0x66, 0xc1, 0xea, 0x1f]),
    ("shr word ptr [esi], 17", &[0x66, 0xc1, 0x2e, 0x11]),
    ("sar dl, 3", &[0xc0, 0xfa, 0x03]),
    ("sar dl, 8", &[0xc0, 0xfa, 0x08]),
    ("sar dl, 31", &[0xc0, 0xfa, 0x1f]),
    ("sar byte ptr [esi], 9", &[0xc0, 0x3e, 0x09]),
    ("sar dx, 5", &[0x66, 0xc1, 0xfa, 0x05]),
    ("sar dx, 16", &[0x66, 0xc1, 0xfa, 0x10]),
    ("sar dx, 31", &[0x66, 0xc1, 0xfa, 0x1f]),
    ("sar word ptr [esi], 17", &[0x66, 0xc1, 0x3e, 0x11]),
    ("rcl dl, 1", &[0xd0, 0xd2]),
    ("rcl byte ptr [esi], 1", &[0xd0, 0x16]),
    ("rcl dl, 5", &[0xc0, 0xd2, 0x05]),
    ("rcl dl, 9", &[0xc0, 0xd2, 0x09]),
    ("rcl dl, 17", &[0xc0, 0xd2, 0x11]),
    ("rcl byte ptr [esi], 31", &[0xc0, 0x16, 0x1f]),
    ("rcl dl, cl", &[0xd2, 0xd2]),
    ("rcl byte ptr [esi], cl", &[0xd2, 0x16]),
    ("rcl dx, 1", &[0x66, 0xd1, 0xd2]),
    ("rcl word ptr [esi], 1", &[0x66, 0xd1, 0x16]),
    ("rcl dx, 5", &[0x66, 0xc1, 0xd2, 0x05]),
    ("rcl dx, 17", &[0x66, 0xc1, 0xd2, 0x11]),
    ("rcl word ptr [esi], 31", &[0x66, 0xc1, 0x16, 0x1f]),
    ("rcl dx, cl", &[0x66, 0xd3, 0xd2]),
    ("rcl word ptr [esi], cl", &[0x66, 0xd3, 0x16]),
    ("rcl edx, 1", &[0xd1, 0xd2]),
    ("rcl dword ptr [esi], 1", &[0xd1, 0x16]),
    ("rcl edx, 5", &[0xc1, 0xd2, 0x05]),
    ("rcl dword ptr [esi], 32", &[0xc1, 0x16, 0x20]),
    ("rcl edx, cl", &[0xd3, 0xd2]),
    ("rcl dword ptr [esi], cl", &[0xd3, 0x16]),
    ("rcr dl, 1", &[0xd0, 0xda]),
    ("rcr byte ptr [esi], 1", &[0xd0, 0x1e]),
    ("rcr dl, 5", &[0xc0, 0xda, 0x05]),
    ("rcr dl, 9", &[0xc0, 0xda, 0x09]),
    ("rcr dl, 17", &[0xc0, 0xda, 0x11]),
    ("rcr byte ptr [esi], 31", &[0xc0, 0x1e, 0x1f]),
    ("rcr dl, cl", &[0xd2, 0xda]),
    ("rcr byte ptr [esi], cl", &[0xd2, 0x1e]),
    ("rcr dx, 1", &[0x66, 0xd1, 0xda]),
    ("rcr word ptr [esi], 1", &[0x66, 0xd1, 0x1e]),
    ("rcr dx, 5", &[0x66, 0xc1, 0xda, 0x05]),
    ("rcr dx, 17", &[0x66, 0xc1, 0xda, 0x11]),
    ("rcr word ptr [esi], 31", &[0x66, 0xc1, 0x1e, 0x1f]),
    ("rcr dx, cl", &[0x66, 0xd3, 0xda]),
    ("rcr word ptr [esi], cl", &[0x66, 0xd3, 0x1e]),
    ("rcr edx, 1", &[0xd1, 0xda]),
    ("rcr dword ptr [esi], 1", &[0xd1, 0x1e]),
    ("rcr edx, 5", &[0xc1, 0xda, 0x05]),
    ("rcr dword ptr [esi], 32", &[0xc1, 0x1e, 0x20]),
    ("rcr edx, cl", &[0xd3, 0xda]),
    ("rcr dword ptr [esi], cl", &[0xd3, 0x1e]),
    ("popaw", &[0x66, 0x61]),
    ("pushw 0x8234", &[0x66, 0x68, 0x34, 0x82]),
    ("pushw -3", &[0x66, 0x6a, 0xfd]),
    ("prefetchw byte ptr [esi]", &[0x0f, 0x0d, 0x0e]),
    ("add dl, cl", &[0x00, 0xca]),
    ("add byte ptr [esi], cl", &[0x00, 0x0e]),
    ("lock add byte ptr [esi], cl", &[0xf0, 0x00, 0x0e]),
    ("add dx, cx", &[0x66, 0x01, 0xca]),
    ("add word ptr [esi], cx", &[0x66, 0x01, 0x0e]),
    ("add edx, ecx", &[0x01, 0xca]),
    ("add dword ptr [esi], ecx", &[0x01, 0x0e]),
    ("lock add dword ptr [esi], ecx", &[0xf0, 0x01, 0x0e]),
    ("add ecx, dword ptr [esi]", &[0x03, 0x0e]),
    ("add ecx, 5", &[0x83, 0xc1, 0x05]),
    ("add dword ptr [esi], -3", &[0x83, 0x06, 0xfd]),
    ("add ecx, 0x82345678", &[0x81, 0xc1, 0x78, 0x56, 0x34, 0x82]),
    ("add dword ptr [esi], 0x12345678", &[0x81, 0x06, 0x78, 0x56, 0x34, 0x12]),
    ("sub dl, cl", &[0x28, 0xca]),
    ("sub byte ptr [esi], cl", &[0x28, 0x0e]),
    ("sub dx, cx", &[0x66, 0x29, 0xca]),
    ("sub word ptr [esi], cx", &[0x66, 0x29, 0x0e]),
    ("sub edx, ecx", &[0x29, 0xca]),
    ("sub dword ptr [esi], ecx", &[0x29, 0x0e]),
    ("lock sub dword ptr [esi], ecx", &[0xf0, 0x29, 0x0e]),
    ("sub ecx, dword ptr [esi]", &[0x2b, 0x0e]),
    ("sub ecx, 5", &[0x83, 0xe9, 0x05]),
    ("sub dword ptr [esi], -3", &[0x83, 0x2e, 0xfd]),
    ("sub ecx, 0x82345678", &[0x81, 0xe9, 0x78, 0x56, 0x34, 0x82]),
    ("sub dword ptr [esi], 0x12345678", &[0x81, 0x2e, 0x78, 0x56, 0x34, 0x12]),
    ("xor dl, cl", &[0x30, 0xca]),
    ("xor byte ptr [esi], cl", &[0x30, 0x0e]),
    ("xor dx, cx", &[0x66, 0x31, 0xca]),
    ("xor word ptr [esi], cx", &[0x66, 0x31, 0x0e]),
    ("xor edx, ecx", &[0x31, 0xca]),
    ("xor dword ptr [esi], ecx", &[0x31, 0x0e]),
    ("lock xor dword ptr [esi], ecx", &[0xf0, 0x31, 0x0e]),
    ("xor ecx, dword ptr [esi]", &[0x33, 0x0e]),
    ("xor ecx, 5", &[0x83, 0xf1, 0x05]),
    ("xor dword ptr [esi], -3", &[0x83, 0x36, 0xfd]),
    ("xor ecx, 0x82345678", &[0x81, 0xf1, 0x78, 0x56, 0x34, 0x82]),
    ("xor dword ptr [esi], 0x12345678", &[0x81, 0x36, 0x78, 0x56, 0x34, 0x12]),
    ("cmp dl, cl", &[0x38, 0xca]),
    ("cmp byte ptr [esi], cl", &[0x38, 0x0e]),
    ("cmp dx, cx", &[0x66, 0x39, 0xca]),
    ("cmp word ptr [esi], cx", &[0x66, 0x39, 0x0e]),
    ("cmp edx, ecx", &[0x39, 0xca]),
    ("cmp dword ptr [esi], ecx", &[0x39, 0x0e]),
    ("cmp ecx, dword ptr [esi]", &[0x3b, 0x0e]),
    ("cmp ecx, 5", &[0x83, 0xf9, 0x05]),
    ("cmp dword ptr [esi], -3", &[0x83, 0x3e, 0xfd]),
    ("cmp ecx, 0x82345678", &[0x81, 0xf9, 0x78, 0x56, 0x34, 0x82]),
    ("cmp dword ptr [esi], 0x12345678", &[0x81, 0x3e, 0x78, 0x56, 0x34, 0x12]),
    ("test edx, ecx", &[0x85, 0xca]),
    ("test dword ptr [esi], ecx", &[0x85, 0x0e]),
    ("mov dl, cl", &[0x88, 0xca]),
    ("mov byte ptr [esi], cl", &[0x88, 0x0e]),
    ("mov cl, byte ptr [esi]", &[0x8a, 0x0e]),
    ("mov edx, ecx", &[0x89, 0xca]),
    ("mov dword ptr [esi], ecx", &[0x89, 0x0e]),
    ("mov ecx, dword ptr [esi+8]", &[0x8b, 0x4e, 0x08]),
    ("mov ecx, 0x82345678", &[0xb9, 0x78, 0x56, 0x34, 0x82]),
    ("mov dword ptr [esi], 0x12345678", &[0xc7, 0x06, 0x78, 0x56, 0x34, 0x12]),
    ("lea ecx, [esi+edx*4+0x12345678]", &[0x8d, 0x8c, 0x96, 0x78, 0x56, 0x34, 0x12]),
    ("lea ecx, [edx]", &[0x8d, 0x0a]),
    ("inc ecx", &[0x41]),
    ("dec ecx", &[0x49]),
    ("inc dword ptr [esi]", &[0xff, 0x06]),
    ("lock inc dword ptr [esi]", &[0xf0, 0xff, 0x06]),
    ("dec dword ptr [esi]", &[0xff, 0x0e]),
    ("lock dec dword ptr [esi]", &[0xf0, 0xff, 0x0e]),
    ("push ecx", &[0x51]),
    ("push esp", &[0x54]),
    ("pop ecx", &[0x59]),
    ("pop esp", &[0x5c]),
    ("jmp ebx", &[0xff, 0xe3]),
    ("jmp dword ptr [esi]", &[0xff, 0x26]),
    ("call ebx", &[0xff, 0xd3]),
    ("call dword ptr [esi]", &[0xff, 0x16]),
    ("ret", &[0xc3]),
    ("ret 8", &[0xc2, 0x08, 0x00]),
    ("div ecx", &[0xf7, 0xf1]),
    ("div dword ptr [esi]", &[0xf7, 0x36]),
    ("idiv ecx", &[0xf7, 0xf9]),
    ("idiv dword ptr [esi]", &[0xf7, 0x3e]),
    ("std", &[0xfd]),
    ("cld", &[0xfc]),
    // Encodings GNU as doesn't choose: the 0x82 alias of 0x80, and /6 of the shift group (sal).
    ("adc cl, 0x90 (82)", &[0x82, 0xd1, 0x90]),
    ("adc byte ptr [esi], 0x7f (82)", &[0x82, 0x16, 0x7f]),
    ("lock adc byte ptr [esi], 0x7f (82)", &[0xf0, 0x82, 0x16, 0x7f]),
    ("sbb cl, 0x90 (82)", &[0x82, 0xd9, 0x90]),
    ("sbb byte ptr [esi], 0x7f (82)", &[0x82, 0x1e, 0x7f]),
    ("lock sbb byte ptr [esi], 0x7f (82)", &[0xf0, 0x82, 0x1e, 0x7f]),
    ("sal dl, 3 (/6)", &[0xc0, 0xf2, 0x03]),
    ("sal dl, 8 (/6)", &[0xc0, 0xf2, 0x08]),
    ("sal byte ptr [esi], 9 (/6)", &[0xc0, 0x36, 0x09]),
    ("sal dx, 5 (/6)", &[0x66, 0xc1, 0xf2, 0x05]),
    ("sal dx, 16 (/6)", &[0x66, 0xc1, 0xf2, 0x10]),
    ("sal word ptr [esi], 17 (/6)", &[0x66, 0xc1, 0x36, 0x11]),
    ("verr ecx", &[0x0f, 0x00, 0xe1]),
    ("verr cx", &[0x66, 0x0f, 0x00, 0xe1]),
    ("verr word ptr [esi]", &[0x0f, 0x00, 0x26]),
    ("verr word ptr [esi] (66)", &[0x66, 0x0f, 0x00, 0x26]),
    ("verw ecx", &[0x0f, 0x00, 0xe9]),
    ("verw cx", &[0x66, 0x0f, 0x00, 0xe9]),
    ("verw word ptr [esi]", &[0x0f, 0x00, 0x2e]),
    ("verw word ptr [esi] (66)", &[0x66, 0x0f, 0x00, 0x2e]),
    ("fincstp", &[0xd9, 0xf7]),
];

/// The conditional and unconditional jumps and the call to TARGET, by displacement size: the
/// opcode bytes, to which the displacement from INS is added.
fn branches() -> Vec<(String, Vec<u8>)> {
    const CC: [&str; 16] = [
        "o", "no", "b", "ae", "e", "ne", "be", "a", "s", "ns", "p", "np", "l", "ge", "le", "g",
    ];
    let mut v = Vec::new();
    let mut add = |name: String, op: &[u8], wide: bool| {
        let len = op.len() as u32 + if wide { 4 } else { 1 };
        let rel = TARGET - (INS + len);
        let mut b = op.to_vec();
        if wide {
            b.extend(rel.to_le_bytes());
        } else {
            b.push(rel as u8);
        }
        v.push((name, b));
    };
    for (k, cc) in CC.iter().enumerate() {
        add(format!("j{cc} short"), &[0x70 + k as u8], false);
        add(format!("j{cc} near"), &[0x0f, 0x80 + k as u8], true);
    }
    add("jmp short".into(), &[0xeb], false);
    add("jmp near".into(), &[0xe9], true);
    add("call near".into(), &[0xe8], true);
    v
}

fn all_cases() -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<_> = CASES
        .iter()
        .map(|(name, b)| (name.to_string(), b.to_vec()))
        .collect();
    v.extend(branches());
    v
}

fn decode(bytes: &[u8]) -> Instruction {
    Decoder::with_ip(32, bytes, INS as u64, DecoderOptions::NONE).decode()
}

/// xorshift64* (Vigna, "An experimental exploration of Marsaglia's xorshift generators,
/// scrambled"): the vectors are the same in every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32
    }

    /// A register's value: half the time one at an edge of a size.
    fn value(&mut self) -> u32 {
        const EDGES: [u32; 16] = [
            0,
            1,
            0xffff_ffff,
            0x8000_0000,
            0x7fff_ffff,
            0xff,
            0x80,
            0x7f,
            0xffff,
            0x8000,
            0x7fff,
            0x1_0000,
            0x100,
            2,
            0xffff_fffe,
            0x8000_0001,
        ];
        let r = self.next();
        if r & 1 == 0 {
            EDGES[(r >> 1) as usize % EDGES.len()]
        } else {
            self.next()
        }
    }
}

/// One run's start: the registers (eax ecx edx ebx esp ebp esi edi), the flags, and the bytes
/// around the data and stack pointers.
#[derive(Clone)]
struct Start {
    regs: [u32; 8],
    flags: u32,
    data: Vec<u8>,
    stack: Vec<u8>,
}

impl Start {
    fn new(rng: &mut Rng) -> Start {
        let mut regs = [0u32; 8];
        for r in regs.iter_mut() {
            *r = rng.value();
        }
        (regs[4], regs[6]) = (STACK, DATA);
        let bytes =
            |rng: &mut Rng| -> Vec<u8> { (0..2 * AROUND).map(|_| rng.value() as u8).collect() };
        Start {
            regs,
            flags: rng.next() & (ARITH | 0x10 | DF),
            data: bytes(rng),
            stack: bytes(rng),
        }
    }

    fn put32(window: &mut [u8], off: u32, v: u32) {
        let at = (AROUND + off) as usize;
        if let Some(w) = window.get_mut(at..at + 4) {
            w.copy_from_slice(&v.to_le_bytes());
        }
    }

    fn get32(window: &[u8], off: u32) -> u32 {
        let at = (AROUND + off) as usize;
        u32::from_le_bytes(
            window
                .get(at..at + 4)
                .and_then(|w| w.try_into().ok())
                .unwrap_or_default(),
        )
    }

    /// What the instruction needs so that it can run in a process at all: an indirect target
    /// that is the landing pad, a bit offset that stays in the compared data, a division that
    /// doesn't fault (a divide error is tests_step.rs's, with a handler in its place).
    fn fit(&mut self, i: &Instruction, rng: &mut Rng) {
        use Mnemonic::*;
        let mem0 = i.op_count() > 0 && i.op0_kind() == OpKind::Memory;
        match i.mnemonic() {
            Jmp | Call if i.op0_kind() == OpKind::Register => self.regs[3] = TARGET,
            Jmp | Call if mem0 => Start::put32(&mut self.data, 0, TARGET),
            Ret => Start::put32(&mut self.stack, 0, TARGET),
            Bts | Btr | Btc if mem0 && i.op1_kind() == OpKind::Register => {
                // Within 64 bits either side of the operand.
                let off = (rng.next() % 128) as i32 - 64;
                self.regs[3] = if i.op1_register() == Register::BX {
                    self.regs[3] & 0xffff_0000 | off as u16 as u32
                } else {
                    off as u32
                };
            }
            // A selector that names no segment on either side (`verr_by_the_segments_role` has
            // the others): null, or past the end of this processor's descriptor table.
            Verr | Verw => {
                let v = rng.next();
                let sel = if v & 0x100 == 0 {
                    v & 3
                } else {
                    v & 0xffff | 0x80
                };
                if mem0 {
                    Start::put32(&mut self.data, 0, sel);
                } else {
                    self.regs[1] = self.regs[1] & 0xffff_0000 | sel;
                }
            }
            Div | Idiv => {
                let mut y = if mem0 {
                    Start::get32(&self.data, 0)
                } else {
                    self.regs[1]
                };
                if y == 0 || y == 0xffff_ffff {
                    y = 7;
                }
                if mem0 {
                    Start::put32(&mut self.data, 0, y);
                } else {
                    self.regs[1] = y;
                }
                // The quotient fits: the dividend's high half below the divisor (div), or the
                // sign of its low half (idiv).
                self.regs[2] = if i.mnemonic() == Div {
                    self.regs[2] % y
                } else {
                    ((self.regs[0] as i32) >> 31) as u32
                };
            }
            _ => {}
        }
    }
}

/// The flags Intel leaves undefined after `i` run from `start` (SDM vol. 2 "Flags Affected").
fn undefined(i: &Instruction, start: &Start) -> u32 {
    use Mnemonic::*;
    let count = match i.op_count() {
        2 if i.op1_kind() == OpKind::Immediate8 => i.immediate8() as u32,
        2 if i.op1_kind() == OpKind::Register => start.regs[1],
        _ => 1,
    } & 31;
    let bits = match i.op0_kind() {
        OpKind::Register => i.op0_register().size() as u32 * 8,
        _ => i.memory_size().size() as u32 * 8,
    };
    match i.mnemonic() {
        // "The OF flag is affected only for 1-bit shifts; otherwise, it is undefined"; CF "is
        // undefined for SHL and SHR instructions where the count is greater than or equal to
        // the size (in bits) of the destination operand"; a count of 0 affects none.
        Shl | Shr | Sal | Sar if count == 0 => 0,
        Shl | Shr | Sal if count >= bits => OF | CF,
        Shl | Shr | Sal | Sar if count != 1 => OF,
        // "If the masked count is 1, then the OF flag is affected, otherwise (masked count is
        // greater than 1) the OF flag is undefined."
        Rcl | Rcr if count > 1 => OF,
        // "The CF flag contains the value of the selected bit before it is set [...] The ZF
        // flag is unaffected. The OF, SF, AF, and PF flags are undefined."
        Bts | Btr | Btc => OF | SF | PF,
        // "The CF, OF, SF, ZF, AF, and PF flags are undefined."
        Div | Idiv => ARITH,
        _ => 0,
    }
}

/// What a run left, in the terms compared.
#[derive(PartialEq, Debug)]
struct Left {
    regs: [u32; 8],
    went: u32,
    flags: u32,
    data: Vec<u8>,
    stack: Vec<u8>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Left {
    fn diff(&self, guest: &Left) -> String {
        let mut s = String::new();
        const NAMES: [&str; 8] = ["eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi"];
        for (k, name) in NAMES.iter().enumerate() {
            if self.regs[k] != guest.regs[k] {
                s += &format!(" {name} {:#x} (step {:#x})", self.regs[k], guest.regs[k]);
            }
        }
        if self.went != guest.went {
            s += &format!(" went {:#x} (step {:#x})", self.went, guest.went);
        }
        if self.flags != guest.flags {
            s += &format!(" flags {:#x} (step {:#x})", self.flags, guest.flags);
        }
        if self.data != guest.data {
            s += &format!(" data {} (step {})", hex(&self.data), hex(&guest.data));
        }
        if self.stack != guest.stack {
            s += &format!(" stack {} (step {})", hex(&self.stack), hex(&guest.stack));
        }
        s
    }
}

/// The processor's run of `bytes` from `start`.
fn on_processor(n: &Native, bytes: &[u8], start: &Start, defined: u32) -> Left {
    n.put(INS, bytes);
    n.pad(INS + bytes.len() as u32);
    n.pad(TARGET);
    n.put(DATA - AROUND, &start.data);
    n.put(STACK - AROUND, &start.stack);
    let o = n.run(INS, start.regs, start.flags);
    Left {
        regs: o.regs,
        went: o.pc,
        flags: o.flags & defined,
        data: n.get(DATA - AROUND, 2 * AROUND as usize),
        stack: n.get(STACK - AROUND, 2 * AROUND as usize),
    }
}

fn guest() -> Context {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::EMPTY,
        crate::CodeMap::made(FUNCS),
    );
    super::add_code_range(CODE, IMAGE_END, true);
    // The pad after the instruction is never run by a step; any bytes that decode will do.
    ctx.memory[INS..][..64].fill(0x90);
    ctx
}

fn set(ctx: &mut Context, bytes: &[u8], start: &Start) {
    ctx.memory[INS..][..bytes.len()].copy_from_slice(bytes);
    ctx.memory[DATA - AROUND..][..start.data.len()].copy_from_slice(&start.data);
    ctx.memory[STACK - AROUND..][..start.stack.len()].copy_from_slice(&start.stack);
    let r = &mut ctx.cpu.regs;
    [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = start.regs;
    ctx.cpu.flags = Flags::from_bits_retain(start.flags);
}

fn left(ctx: &Context, went: u32, defined: u32) -> Left {
    let r = &ctx.cpu.regs;
    Left {
        regs: [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi],
        went,
        flags: ctx.cpu.flags.bits() & defined,
        data: ctx.memory[DATA - AROUND..][..2 * AROUND as usize].to_vec(),
        stack: ctx.memory[STACK - AROUND..][..2 * AROUND as usize].to_vec(),
    }
}

/// The step's run of `bytes` from `start`.
fn by_step(ctx: &mut Context, bytes: &[u8], start: &Start, defined: u32) -> Left {
    set(ctx, bytes, start);
    CALLED.set(false);
    let went = match step_one(ctx, INS) {
        Did::On(t) | Did::Left(TrapGo::Ret(t)) | Did::Left(TrapGo::Jump(t)) => t,
        // A call: the callee ran and came back elsewhere.
        Did::Left(TrapGo::Unwind(ELSEWHERE)) if CALLED.get() => TARGET,
        Did::Left(TrapGo::Unwind(t)) => t,
        Did::Left(TrapGo::Gap) => 0,
    };
    left(ctx, went, defined)
}

/// The atomic path's run of `bytes` (a locked form, or xchg with memory) from `start`.
fn by_locked_step(ctx: &mut Context, bytes: &[u8], start: &Start, defined: u32) -> Option<Left> {
    set(ctx, bytes, start);
    let i = decode(bytes);
    super::isa::locked_step_any(ctx, &i).then(|| left(ctx, i.next_ip32(), defined))
}

const VECTORS: usize = 32;

#[test]
fn rows_match_the_processor() {
    let _serial = super::tests::serial();
    let n = native();
    let mut ctx = guest();
    let mut failed = Vec::new();
    for (k, (name, bytes)) in all_cases().iter().enumerate() {
        let i = decode(bytes);
        assert!(
            !i.is_invalid() && i.len() == bytes.len() && can_step(&i),
            "{name}: {bytes:02x?} isn't one listed instruction ({:?})",
            i.code()
        );
        let lockish = (i.has_lock_prefix() || i.mnemonic() == Mnemonic::Xchg)
            && (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory);
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ (k as u64 + 1) << 32);
        let mut bad = 0;
        for _ in 0..VECTORS {
            let mut start = Start::new(&mut rng);
            start.fit(&i, &mut rng);
            let defined = (ARITH | DF) & !undefined(&i, &start);
            let want = on_processor(&n, bytes, &start, defined);
            let mut runs = vec![("", Some(by_step(&mut ctx, bytes, &start, defined)))];
            if lockish {
                let got = by_locked_step(&mut ctx, bytes, &start, defined);
                runs.push((" [atomic path]", got));
            }
            for (how, got) in runs {
                let line = match got {
                    Some(got) if got == want => continue,
                    Some(got) => want.diff(&got),
                    None => " declined".into(),
                };
                if bad < 2 {
                    failed.push(format!(
                        "{name} ({}){how} from {:08x?} flags {:#x}:{line}",
                        hex(bytes),
                        start.regs,
                        start.flags,
                    ));
                }
                bad += 1;
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} differences from the processor:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// The state words `step_words` gives each row, on the processor: a register or a flag it
/// doesn't call written is unchanged, and one it doesn't call read can hold anything without
/// changing what the instruction does to the rest.
#[test]
fn rows_touch_the_words_they_say() {
    let _serial = super::tests::serial();
    let n = native();
    let mut failed = Vec::new();
    for (k, (name, bytes)) in all_cases().iter().enumerate() {
        let i = decode(bytes);
        let w = step_words(&i);
        let mut rng = Rng(0xd1b5_4a32_d192_ed03 ^ (k as u64 + 1) << 32);
        let mut bad = Vec::new();
        for _ in 0..VECTORS {
            let mut start = Start::new(&mut rng);
            start.fit(&i, &mut rng);
            let defined = (ARITH | DF) & !undefined(&i, &start);
            let base = on_processor(&n, bytes, &start, defined);
            for r in 0..8 {
                let bit = 1u16 << r;
                if w.writes & bit == 0 && base.regs[r] != start.regs[r] {
                    bad.push(format!("changes register {r}"));
                }
                if w.reads & bit != 0 {
                    continue;
                }
                let (was, other) = (start.regs[r], !start.regs[r]);
                start.regs[r] = other;
                let mut got = on_processor(&n, bytes, &start, defined);
                start.regs[r] = was;
                if w.writes & bit == 0 && got.regs[r] == other {
                    got.regs[r] = was;
                }
                if got != base {
                    bad.push(format!("depends on register {r}:{}", base.diff(&got)));
                }
            }
            if w.writes & FLAGS_WORD == 0 && base.flags != start.flags & defined {
                bad.push("changes the flags".into());
            }
        }
        assert!(w.reads & FLAGS_WORD != 0, "{name}: every step reads DF");
        if let Some(first) = bad.first() {
            failed.push(format!("{name}: {} times, first {first}", bad.len()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    // The words themselves, for a few forms (Intel SDM vol. 2, each instruction's operation).
    const ECX: u16 = 2;
    const EDX: u16 = 4;
    const ESP: u16 = 0x10;
    for (bytes, reads, writes) in [
        (&[0x89, 0xca][..], ECX, EDX),                // mov edx, ecx
        (&[0x88, 0xca], ECX | EDX, EDX),              // mov dl, cl
        (&[0x11, 0xca], ECX | EDX, EDX | FLAGS_WORD), // adc edx, ecx
        (&[0x51], ECX | ESP, ESP),                    // push ecx
        (&[0x59], ESP, ECX | ESP),                    // pop ecx
        (&[0x66, 0x61], 0xff, 0xff),                  // popaw
        (&[0xff, 0xd3], 0x1ff, 0x1ff),                // call ebx
        (&[0xf7, 0xf1], 0x1ff, 0x1ff),                // div ecx
    ] {
        let w = step_words(&decode(bytes));
        assert_eq!(
            (w.reads, w.writes),
            (reads | FLAGS_WORD, writes),
            "{bytes:02x?}"
        );
    }
}

/// verr and verw of the selectors a 32-bit Windows program holds, by what the segment is: the
/// numbers differ from this Linux process's, the descriptors' kind and privilege level don't.
/// The processor's answer for its own selector is the expected one for the program's.
#[test]
fn verr_by_the_segments_role() {
    let _serial = super::tests::serial();
    let n = native();
    let thread = n.thread_segment(DATA & !0xffff) as u32;
    let mut ctx = guest();
    let mut rng = Rng(0x2958);
    // (the segment, the program's selector, this process's: __USER32_CS, __USER_DS and the
    // thread's descriptor, set_thread_area; readable, writable)
    let roles = [
        ("flat code", 0x1b, 0x23, true, false),
        ("flat data", 0x23, 0x2b, true, true),
        ("the thread's", 0x3b, thread, true, true),
        ("flat code, RPL 0", 0x18, 0x20, true, false),
        ("flat data, RPL 0", 0x20, 0x28, true, true),
        ("the thread's, RPL 0", 0x38, thread & !3, true, true),
        ("null", 0, 0, false, false),
        ("null, RPL 3", 3, 3, false, false),
        ("past the table", 0xfffb, 0xfffb, false, false),
        ("no local table", 0x1f, 0x1f, false, false),
    ];
    let ops: [(&[u8], bool); 4] = [
        (&[0x0f, 0x00, 0xe1], false), // verr ecx
        (&[0x0f, 0x00, 0x26], false), // verr word ptr [esi]
        (&[0x0f, 0x00, 0xe9], true),  // verw ecx
        (&[0x0f, 0x00, 0x2e], true),  // verw word ptr [esi]
    ];
    for (what, windows, here, readable, writable) in roles {
        for (bytes, write) in ops {
            let expected = if write { writable } else { readable };
            for zf in [0, ZF] {
                let mut start = Start::new(&mut rng);
                start.flags = start.flags & !ZF | zf;
                let mut with = |sel: u32| {
                    start.regs[1] = 0x5a5a_0000 | sel;
                    Start::put32(&mut start.data, 0, 0xa5a5_0000 | sel);
                    start.clone()
                };
                let (theirs, ours) = (with(here), with(windows));
                let want = on_processor(&n, bytes, &theirs, ARITH | DF);
                assert_eq!(
                    want.flags & ZF != 0,
                    expected,
                    "{what} {bytes:02x?}: the processor"
                );
                let got = by_step(&mut ctx, bytes, &ours, ARITH | DF);
                assert_eq!(got.flags, want.flags, "{what} {bytes:02x?}: flags");
                assert_eq!((got.regs, got.went), (ours.regs, want.went), "{what}");
                assert_eq!((got.data, got.stack), (ours.data, ours.stack), "{what}");
            }
        }
    }
}

#[test]
fn every_row_has_a_case() {
    let seen: Vec<Code> = all_cases().iter().map(|(_, b)| decode(b).code()).collect();
    let missing: Vec<&Code> = ROWS.iter().filter(|c| !seen.contains(c)).collect();
    assert!(missing.is_empty(), "rows without a case: {missing:?}");
    let mut rows = ROWS.to_vec();
    rows.sort_by_key(|c| *c as u32);
    rows.dedup();
    assert_eq!(rows.len(), ROWS.len(), "a row is listed twice");
}

/// What the list leaves out stays out: prefixes the cases don't cover, and forms with no row
/// (arpl; iretd; a far jump; a 16-bit `ret`, which the interpreter runs wrongly).
#[test]
fn unlisted_forms_are_refused() {
    for bytes in [
        &[0xf3, 0x01, 0xca][..],         // rep add edx, ecx
        &[0xf2, 0xf0, 0x01, 0x0e],       // xacquire lock add [esi], ecx
        &[0x67, 0x01, 0x0c],             // add [si], ecx
        &[0x67, 0x01, 0x0e, 0x34, 0x12], // add [0x1234], ecx (16-bit address)
        &[0x63, 0xca],                   // arpl dx, cx
        &[0xcf],                         // iretd
        &[0xea, 0, 0, 0, 0, 0x23, 0],    // jmp far
        &[0x66, 0xc3],                   // ret (16-bit)
        &[0x0f, 0x0b],                   // ud2
    ] {
        let i = decode(bytes);
        assert!(!i.is_invalid(), "{bytes:02x?}");
        assert!(!can_step(&i), "{bytes:02x?} ({:?})", i.code());
    }
    // A segment override is the addressing every instruction shares: allowed.
    assert!(can_step(&decode(&[0x64, 0x01, 0x0e]))); // add fs:[esi], ecx
}
