use crate::{M64, M64_ZERO};

/// The MMX registers (ops/mmx.rs: a vector in wasm, a u64 elsewhere).
#[derive(Clone, Copy)]
pub struct MMX {
    pub mm0: M64,
    pub mm1: M64,
    pub mm2: M64,
    pub mm3: M64,
    pub mm4: M64,
    pub mm5: M64,
    pub mm6: M64,
    pub mm7: M64,
}

impl MMX {
    const ZERO: MMX = MMX {
        mm0: M64_ZERO,
        mm1: M64_ZERO,
        mm2: M64_ZERO,
        mm3: M64_ZERO,
        mm4: M64_ZERO,
        mm5: M64_ZERO,
        mm6: M64_ZERO,
        mm7: M64_ZERO,
    };
    pub const fn default() -> MMX {
        MMX::ZERO
    }
}

impl Default for MMX {
    fn default() -> MMX {
        MMX::ZERO
    }
}

/// Moving MMX registers between function-mode locals and the CPU state; one access per
/// register on both sides, for the same store-forwarding reason as `Regs::spill`.
impl MMX {
    #[inline(always)]
    pub fn entry(src: &MMX) -> MMX {
        let mut m = MMX::default();
        m.reload(src);
        m
    }
    #[inline(always)]
    pub fn spill(&self, dst: &mut MMX) {
        unsafe {
            std::ptr::write_volatile(&mut dst.mm0, self.mm0);
            std::ptr::write_volatile(&mut dst.mm1, self.mm1);
            std::ptr::write_volatile(&mut dst.mm2, self.mm2);
            std::ptr::write_volatile(&mut dst.mm3, self.mm3);
            std::ptr::write_volatile(&mut dst.mm4, self.mm4);
            std::ptr::write_volatile(&mut dst.mm5, self.mm5);
            std::ptr::write_volatile(&mut dst.mm6, self.mm6);
            std::ptr::write_volatile(&mut dst.mm7, self.mm7);
        }
    }
    #[inline(always)]
    pub fn reload(&mut self, src: &MMX) {
        unsafe {
            self.mm0 = std::ptr::read_volatile(&src.mm0);
            self.mm1 = std::ptr::read_volatile(&src.mm1);
            self.mm2 = std::ptr::read_volatile(&src.mm2);
            self.mm3 = std::ptr::read_volatile(&src.mm3);
            self.mm4 = std::ptr::read_volatile(&src.mm4);
            self.mm5 = std::ptr::read_volatile(&src.mm5);
            self.mm6 = std::ptr::read_volatile(&src.mm6);
            self.mm7 = std::ptr::read_volatile(&src.mm7);
        }
    }
}
