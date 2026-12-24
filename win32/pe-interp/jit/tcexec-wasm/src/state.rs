//! A test Context's state as bytes that mean the same on every target (deusex-web issue 2957):
//! theseus-jit's tests write them on the build host (tests_tcwasm.rs includes this file) and
//! the wasm runner (lib.rs) reads them, field by field, so neither side depends on the other's
//! layout (an MMX register is 16 bytes on wasm, `st_top` 4).

use runtime::{Context, Flags};

/// The windows `out` gives byte for byte: tests_tcexec_fns.rs's (its recorder checks they are).
pub const DATA: u32 = 0xC_0000;
pub const DATA_LEN: u32 = 0x200;
pub const STACK: u32 = 0xF_0000;
pub const STACK_LO: u32 = STACK - 0x200;
/// The data window's last word: a loop barrier's safepoint adds 1 to it (tests_tcexec_fns.rs
/// `Watch`).
pub const POKED: u32 = DATA + DATA_LEN - 4;

pub struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

/// A value of the state, little-endian.
pub trait Field: Sized {
    fn put(&self, w: &mut Vec<u8>);
    fn get(r: &mut Reader) -> Self;
}

macro_rules! ints {
    ($($t:ty),*) => { $(impl Field for $t {
        fn put(&self, w: &mut Vec<u8>) {
            w.extend_from_slice(&self.to_le_bytes());
        }
        fn get(r: &mut Reader) -> Self {
            let n = std::mem::size_of::<$t>();
            let v = <$t>::from_le_bytes(r.bytes[r.at..r.at + n].try_into().unwrap());
            r.at += n;
            v
        }
    })* };
}
ints!(u8, u16, u32, u64, u128);

impl Field for bool {
    fn put(&self, w: &mut Vec<u8>) {
        (*self as u8).put(w);
    }
    fn get(r: &mut Reader) -> Self {
        u8::get(r) != 0
    }
}

/// `st_top`: 0..=8.
impl Field for usize {
    fn put(&self, w: &mut Vec<u8>) {
        (*self as u32).put(w);
    }
    fn get(r: &mut Reader) -> Self {
        u32::get(r) as usize
    }
}

impl Field for f64 {
    fn put(&self, w: &mut Vec<u8>) {
        self.to_bits().put(w);
    }
    fn get(r: &mut Reader) -> Self {
        f64::from_bits(u64::get(r))
    }
}

impl Field for Flags {
    fn put(&self, w: &mut Vec<u8>) {
        self.bits().put(w);
    }
    fn get(r: &mut Reader) -> Self {
        Flags::from_bits_retain(u32::get(r))
    }
}

/// An MMX register where it is a v128 (elsewhere it is a u64): its 64 bits.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
impl Field for runtime::M64 {
    fn put(&self, w: &mut Vec<u8>) {
        runtime::m64_to_u64(*self).put(w);
    }
    fn get(r: &mut Reader) -> Self {
        runtime::m64(u64::get(r))
    }
}

impl<T: Field, const N: usize> Field for [T; N] {
    fn put(&self, w: &mut Vec<u8>) {
        for x in self {
            x.put(w);
        }
    }
    fn get(r: &mut Reader) -> Self {
        std::array::from_fn(|_| T::get(r))
    }
}

/// `save` and `restore` over the same list of places, in its order.
macro_rules! state {
    ($c:ident => $($place:expr),* $(,)?) => {
        /// Everything of `ctx` a test sets or a run changes, but guest memory.
        pub fn save($c: &Context) -> Vec<u8> {
            let mut w = Vec::new();
            $(Field::put(&$place, &mut w);)*
            w
        }

        /// `save`'s bytes back into `ctx`.
        pub fn restore($c: &mut Context, bytes: &[u8]) {
            let mut r = Reader { bytes, at: 0 };
            $($place = Field::get(&mut r);)*
            assert_eq!(r.at, bytes.len(), "a state of another size");
        }
    };
}

state!(c =>
    c.cpu.regs.eax, c.cpu.regs.ecx, c.cpu.regs.edx, c.cpu.regs.ebx,
    c.cpu.regs.esi, c.cpu.regs.edi, c.cpu.regs.esp, c.cpu.regs.ebp,
    c.cpu.regs.cs, c.cpu.regs.ds, c.cpu.regs.es, c.cpu.regs.fs, c.cpu.regs.gs, c.cpu.regs.ss,
    c.cpu.regs.fs_base, c.cpu.regs.eip_context,
    c.cpu.flags,
    c.cpu.fpu.st, c.cpu.fpu.st_top, c.cpu.fpu.cc, c.cpu.fpu.control,
    c.cpu.mmx.mm0, c.cpu.mmx.mm1, c.cpu.mmx.mm2, c.cpu.mmx.mm3,
    c.cpu.mmx.mm4, c.cpu.mmx.mm5, c.cpu.mmx.mm6, c.cpu.mmx.mm7,
    c.cpu.real_mode, c.cpu.long_mode,
    c.cpu64.regs.rax, c.cpu64.regs.rcx, c.cpu64.regs.rdx, c.cpu64.regs.rbx,
    c.cpu64.regs.rsp, c.cpu64.regs.rbp, c.cpu64.regs.rsi, c.cpu64.regs.rdi,
    c.cpu64.regs.r8, c.cpu64.regs.r9, c.cpu64.regs.r10, c.cpu64.regs.r11,
    c.cpu64.regs.r12, c.cpu64.regs.r13, c.cpu64.regs.r14, c.cpu64.regs.r15,
    c.cpu64.regs.gs_base,
    c.cpu64.xmm,
    c.depth, c.redirect, c.cont_pc, c.unwinding,
);

/// A run's end as the tests compare it (tests_tcexec_fns.rs `Out`, in its order): ret; eax,
/// ecx, edx, ebx, esi, edi, esp, ebp; cs, ds, es, fs, gs, ss; the flags; the x87 top, st[0..8],
/// control word and condition codes; xmm0-7; mm0-7; the bytes of the DATA window, then of
/// STACK_LO..STACK + 4. ../tcexec_wasm.mjs names these fields by their offsets (OUT).
pub fn out(c: &Context, ret: u32) -> Vec<u8> {
    let g = &c.cpu.regs;
    let f = &c.cpu.fpu;
    let m = &c.cpu.mmx;
    let mut w = Vec::new();
    ret.put(&mut w);
    [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp].put(&mut w);
    [g.cs, g.ds, g.es, g.fs, g.gs, g.ss].put(&mut w);
    c.cpu.flags.put(&mut w);
    f.st_top.put(&mut w);
    f.st.put(&mut w);
    f.control.put(&mut w);
    f.cc.put(&mut w);
    for x in &c.cpu64.xmm[..8] {
        x.put(&mut w);
    }
    [m.mm0, m.mm1, m.mm2, m.mm3, m.mm4, m.mm5, m.mm6, m.mm7].put(&mut w);
    w.extend(windows(c));
    w
}

/// The bytes of the DATA window, then of STACK_LO..STACK + 4.
pub fn windows(c: &Context) -> Vec<u8> {
    let addrs = (DATA..DATA + DATA_LEN).chain(STACK_LO..STACK + 4);
    addrs.map(|a| c.memory.read::<u8>(a)).collect()
}

/// The windows (`windows`' bytes) at a loop barrier's safepoint, as the tests compare them
/// there (tests_tcexec_fns.rs `watch_apart`), in 64 bits: every byte of the data window, and
/// the stack's from `top` up (the interpreter's esp there: what is below it no correct
/// program can read). FNV-1a, a byte below `top` taken as 0.
pub fn at_safepoint(windows: &[u8], top: u32) -> u64 {
    let addrs = (DATA..DATA + DATA_LEN).chain(STACK_LO..STACK + 4);
    assert_eq!(
        windows.len(),
        addrs.clone().count(),
        "windows of another size"
    );
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for (b, a) in windows.iter().zip(addrs) {
        let b = if (STACK_LO..top).contains(&a) { 0 } else { *b };
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
