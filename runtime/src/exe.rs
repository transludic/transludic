use crate::{Cont, Context, FuncFn, Memory, Regs, mapping::Mappings};

pub struct EXEData {
    pub image_base: u32,
    pub resources: std::ops::Range<u32>,
    pub blocks: &'static [(u32, fn(&mut Context) -> Cont)],
    /// Function mode: every translated block address and the function that contains it,
    /// sorted by address. Empty for block-mode output.
    pub funcs: &'static [(u32, FuncFn)],
    pub init: fn(&mut Regs, &mut Memory, &mut Mappings),
    pub entry_point: Cont,
}
