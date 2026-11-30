#[derive(Default, Clone, Copy)]
pub struct MMX {
    pub mm0: u64,
    pub mm1: u64,
    pub mm2: u64,
    pub mm3: u64,
    pub mm4: u64,
    pub mm5: u64,
    pub mm6: u64,
    pub mm7: u64,
}

impl MMX {
    pub const fn default() -> MMX {
        MMX {
            mm0: 0,
            mm1: 0,
            mm2: 0,
            mm3: 0,
            mm4: 0,
            mm5: 0,
            mm6: 0,
            mm7: 0,
        }
    }
}

/// Moving MMX registers between function-mode locals and the CPU state; one 8-byte access per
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
