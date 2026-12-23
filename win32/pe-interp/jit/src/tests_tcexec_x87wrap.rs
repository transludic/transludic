//! A scalar x87 reduction over a stream that runs past 4 GB, where the guest's address goes back
//! to 0 (llvm_scalar.rs `Scalar::check` compares the stream and the scalar as 64-bit intervals).
//! The scalar lies in the stream before the wrap, in it after the wrap, or in neither. The guest's
//! 4 GB are a mapping of their own. Expected: a plain loop in the guest's order with 32-bit
//! addresses, each product and sum rounded to 53 bits (PC = 53, Intel SDM vol. 1 8.1.5.2).

use std::collections::BTreeSet;
use std::ffi::{c_int, c_void};

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, b, load, lower_leaf, stubs};
use crate::{ir, llvm};

unsafe extern "C" {
    fn mmap(
        a: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        at: i64,
    ) -> *mut c_void;
    fn munmap(a: *mut c_void, len: usize) -> c_int;
}

/// The guest's memory, and a page behind it that no access may reach.
struct Guest(*mut c_void);

impl Guest {
    const LEN: usize = (1 << 32) + 4096;

    fn new() -> Self {
        const READ_WRITE: c_int = 1 | 2;
        const PRIVATE_ANONYMOUS_NORESERVE: c_int = 2 | 0x20 | 0x4000;
        let flags = PRIVATE_ANONYMOUS_NORESERVE;
        let base = unsafe { mmap(std::ptr::null_mut(), Self::LEN, READ_WRITE, flags, -1, 0) };
        assert_ne!(
            base as isize,
            -1,
            "mmap: {}",
            std::io::Error::last_os_error()
        );
        Self(base)
    }

    fn at<T>(&self, addr: u32) -> *mut T {
        unsafe { self.0.byte_add(addr as usize).cast() }
    }

    fn read(&self, addr: u32, single: bool) -> f64 {
        unsafe {
            if single {
                self.at::<f32>(addr).read_unaligned().into()
            } else {
                self.at::<f64>(addr).read_unaligned()
            }
        }
    }

    fn write(&self, addr: u32, single: bool, v: f64) {
        unsafe {
            if single {
                self.at::<f32>(addr).write_unaligned(v as f32);
            } else {
                self.at::<f64>(addr).write_unaligned(v);
            }
        }
    }

    /// The bytes around each address the loop uses, and the page behind the guest's memory.
    fn bytes(&self) -> Vec<u8> {
        let mut all = Vec::new();
        for (addr, len) in [(0, 256), (WRAP - 240, 256 + 4096), (DATA, 256), (FAR, 256)] {
            all.extend_from_slice(unsafe { std::slice::from_raw_parts(self.at::<u8>(addr), len) });
        }
        all
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        unsafe { munmap(self.0, Self::LEN) };
    }
}

/// 16 bytes below 4 GB: the stream wraps within its first trip.
const WRAP: u32 = 0xffff_fff0;
/// In neither stream.
const FAR: u32 = DATA + 0x1000;

#[test]
fn scalar_store_with_a_stream_across_4gb() {
    const NAME: &str = "scalar_store_with_a_stream_across_4gb";
    let _serial = crate::tests_exec::serial();
    let guest = Guest::new();
    // Only its registers are used.
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    for single in [true, false] {
        let size = if single { 4 } else { 8 };
        let code = b(move |a| {
            let mut again = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut again)?;
            if single {
                a.fld(dword_ptr(ebx + 16))?;
            } else {
                a.fld(qword_ptr(ebx + 16))?;
            }
            for j in 0..4i32 {
                if single {
                    a.fld(dword_ptr(esi + 4 * j))?;
                    a.fmul(dword_ptr(edi + 4 * j))?;
                    a.faddp(st1, st0)?;
                    a.fst(dword_ptr(ebx + 16))?;
                } else {
                    a.fld(qword_ptr(esi + 8 * j))?;
                    a.fmul(qword_ptr(edi + 8 * j))?;
                    a.faddp(st1, st0)?;
                    a.fst(qword_ptr(ebx + 16))?;
                }
            }
            a.fstp(st0)?;
            a.add(esi, 4 * size)?;
            a.add(edi, 4 * size)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        });
        let region = lower_leaf(CODE, code);
        let ll = llvm::module_tc(&[&region], &|_| None);
        assert!(ll.contains("apart = icmp ugt i64"), "{ll}");
        let Some(m) = load(&ll, &stubs(&BTreeSet::new()), NAME, &[CODE]) else {
            return;
        };
        let size = size as u32;
        for (x, y) in [(WRAP, DATA), (DATA, WRAP)] {
            for scalar in [0, WRAP, FAR] {
                let reset = || {
                    for part in [0, WRAP, DATA, FAR] {
                        for i in 0..32 {
                            let v = 0.3 + 0.7 * f64::from(i) + f64::from(part >> 31);
                            guest.write(part.wrapping_add(size * i), single, v);
                        }
                    }
                    unsafe { guest.at::<u32>(STACK).write_unaligned(DONE) };
                };
                reset();
                for trip in 0..3 {
                    let mut sum = guest.read(scalar, single);
                    for j in 0..4 {
                        let at = size * (4 * trip + j);
                        let (p, q) = (x.wrapping_add(at), y.wrapping_add(at));
                        sum += guest.read(p, single) * guest.read(q, single);
                        guest.write(scalar, single, sum);
                    }
                }
                let want = guest.bytes();
                for parallel in [0, 1] {
                    let what = format!("f32 {single}, {x:#x}, {y:#x}, scalar {scalar:#x}");
                    reset();
                    ctx.cpu = CPU::default();
                    (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control) = (8, 0x027f);
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.edi, r.ebx) = (x, y, scalar.wrapping_sub(16));
                    r.esp = STACK;
                    unsafe { *m.parallel = parallel };
                    let stp = unsafe {
                        (&mut ctx as *mut Context as *mut u8)
                            .add(std::mem::offset_of!(Context, cpu))
                    };
                    let exit = unsafe { (m.fns[0])(stp, guest.0.cast(), CODE) };
                    assert_eq!((exit >> 32) as u32, ir::EXIT_RET, "{what}");
                    assert_eq!(exit as u32, DONE, "{what}");
                    assert!(guest.bytes() == want, "{what}, parallel {parallel}: memory");
                    let r = &ctx.cpu.regs;
                    let end = [x, y].map(|a| a.wrapping_add(12 * size));
                    assert_eq!(([r.esi, r.edi], r.ecx), (end, 0), "{what}");
                    assert_eq!(ctx.cpu.fpu.st_top, 8, "{what}");
                }
            }
        }
    }
}
