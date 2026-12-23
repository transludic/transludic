//! Chaining (deusex-web issue 2598): a region's exit to another compiled region goes there in
//! wasm, without coming back to the host's block loop.
//!
//! A region's exit writes its registers, count and poll countdown to the state struct, as an exit
//! to the host does, and tail-calls one of the helpers here, by the kind of the exit. The helper
//! either tail-calls the target's region or returns, and then the region's caller, the host,
//! finishes the exit as it always did. A tail call leaves no frame, so a chain of any length
//! runs in one wasm frame.
//!
//! What a helper needs to know about the target is in the link table: a memory of the helper
//! module's own, which guest code has no way to address (a guest access is relative to the guest
//! memory). An entry is found by the hash of the guest address, holds that address, and its
//! place is also the region's place in a table of functions, which only the host writes. So no
//! index and no pointer a chain uses comes from memory the guest can write.
//!
//! A chain keeps the return addresses of the calls it made (S_RETS, S_SP). A `ret` goes on in the
//! chain only if the address it popped off the guest's stack is the one its call pushed; if not,
//! or past the first call, the host gets the exit. Leaving a chain with calls open is leaving
//! from inside inline calls (front.rs frames): lib.rs `finish` completes them, innermost first.
//!
//! A target whose code hasn't been checked since the code epoch moved (runtime code_epoch: every
//! builtin moves it), or that uses vector registers the state struct doesn't hold (S_HAVE), is
//! first prepared by the host (lib.rs `prepare`): it compares the code and copies the registers
//! in, as at an entry from outside.
//!
//! What stays with the host, and so ends a chain: a target that isn't a region (address 0, a
//! null pointer called, never is), or whose code changed; a store into a page of compiled code (S_CW), also the push of the return address;
//! the back edge the poll countdown ends on; a 17th open call; and CHAIN_MAX transfers
//! (S_LEFT). An interrupt that waits ends it at the next `prepare`.

use std::sync::OnceLock;

use wasm_encoder::{
    BlockType, CodeSection, EntityType, ExportKind, ExportSection, Function, FunctionSection,
    ImportSection, Instruction as I, MemArg, MemorySection, MemoryType, Module as M, NameMap,
    NameSection, RefType, TableSection, TableType, TypeSection, ValType,
};
use wasmtime::{Engine, Extern, Func, Instance, Memory, Module, Ref, Store, Table};

use crate::ir::*;

/// Links (a power of two), and an entry's fields: the region's head (0: free), its vector
/// registers (front::Stats::xmm), the code epoch its code was last found unchanged at, its index
/// (lib.rs Jit::regions) plus 1 (0 for a free link, so that it names no region), and, in the tests, the entries from chains.
const LINKS_LOG: u32 = 16;
const LINKS: u32 = 1 << LINKS_LOG;
const ENTRY_LOG: u32 = 5;
const E_PC: u32 = 0;
const E_MASK: u32 = 4;
const E_VALID: u32 = 8;
const E_INDEX: u32 = 16;
#[cfg(test)]
const E_RUNS: u32 = 20;
/// The link memory, in bytes.
pub(crate) const LINK_BYTES: usize = 1 << (LINKS_LOG + ENTRY_LOG);
const HASH: u32 = 0x9E37_79B1;

/// The helpers, in export and import order (`HELPERS`).
pub(crate) const NEXT: u32 = 0;
pub(crate) const JUMP: u32 = 1;
pub(crate) const CALL: u32 = 2;
pub(crate) const RET: u32 = 3;
pub(crate) const PUSH: u32 = 4;
pub(crate) const HELPERS: [&str; 5] = ["next", "jump", "call", "ret", "push"];
/// An inline frame of at most this many calls goes into the chain's (`PUSH`'s parameters).
pub(crate) const PUSH_MAX: usize = 3;

/// The module's functions: the import `prepare`, then the helpers.
const PREPARE: u32 = 0;
const HELPER: u32 = 1;

/// The helpers' types, after which the module's types go on: `next`, `jump` and `ret` take
/// (state, target, at), `call` the return address too, and `push` (state, n, r0, r1, r2).
pub(crate) fn helper_params(k: u32) -> usize {
    match k {
        CALL => 4,
        PUSH => 5,
        _ => 3,
    }
}

/// The place of the link to `pc` that is tried first; the other is `^ 1`.
pub(crate) fn home(pc: u32) -> u32 {
    pc.wrapping_mul(HASH) >> (32 - LINKS_LOG)
}

fn ma(offset: u32, align: u32, memory_index: u32) -> MemArg {
    MemArg {
        offset: offset as u64,
        align,
        memory_index,
    }
}

/// The helper module. `code_map` as wasm::Options::code_map.
pub(crate) fn emit(code_map: u32) -> Vec<u8> {
    let i32s = |n: usize| vec![ValType::I32; n];
    let mut m = M::new();
    let mut types = TypeSection::new();
    types.ty().function(i32s(1), i32s(1)); // 0: a region
    for k in 0..HELPERS.len() as u32 {
        types.ty().function(i32s(helper_params(k)), i32s(1));
    }
    m.section(&types);
    let mut imports = ImportSection::new();
    imports.import(
        "env",
        "mem",
        EntityType::Memory(MemoryType {
            minimum: 65536,
            maximum: Some(65536),
            memory64: false,
            shared: false,
            page_size_log2: None,
        }),
    );
    // `prepare` (E_INDEX): 1 if the region may be entered now.
    imports.import("env", "prepare", EntityType::Function(0));
    m.section(&imports);
    let mut funcs = FunctionSection::new();
    for k in 0..HELPERS.len() as u32 {
        funcs.function(1 + k);
    }
    m.section(&funcs);
    let mut tables = TableSection::new();
    tables.table(TableType {
        element_type: RefType::FUNCREF,
        table64: false,
        minimum: LINKS as u64,
        maximum: Some(LINKS as u64),
        shared: false,
    });
    m.section(&tables);
    let mut mems = MemorySection::new();
    let pages = (LINK_BYTES >> 16) as u64;
    mems.memory(MemoryType {
        minimum: pages,
        maximum: Some(pages),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&mems);
    let mut exports = ExportSection::new();
    for (k, name) in HELPERS.iter().enumerate() {
        exports.export(name, ExportKind::Func, HELPER + k as u32);
    }
    exports.export("links", ExportKind::Memory, 1);
    exports.export("table", ExportKind::Table, 0);
    m.section(&exports);
    let mut code = CodeSection::new();
    for k in [NEXT, JUMP, CALL, RET] {
        code.function(&transfer(k, code_map));
    }
    code.function(&push());
    m.section(&code);
    let mut map = NameMap::new();
    for (k, name) in HELPERS.iter().enumerate() {
        map.append(HELPER + k as u32, &format!("chain_{name}"));
    }
    let mut names = NameSection::new();
    names.functions(&map);
    m.section(&names);
    m.finish()
}

/// `next`, `jump`, `call` or `ret`: go on in the target's region, or leave the exit to the host.
/// Nothing the guest or the host sees is changed before the last test has passed, so there is
/// nothing to undo.
fn transfer(kind: u32, code_map: u32) -> Function {
    const ST: u32 = 0;
    const PC: u32 = 1;
    const AT: u32 = 2;
    const NEXT_PC: u32 = 3;
    // The link's offset, S_LEFT, and by kind: the countdown (jump), S_SP and the pushed return
    // address's (call), S_SP - 1 (ret).
    let l = helper_params(kind) as u32;
    let (link, left, a, esp) = (l, l + 1, l + 2, l + 3);
    let esp_off = param_off(P_ESP);
    let mut f = Function::new([(4, ValType::I32)]);
    let mut e = |xs: &[I]| {
        for x in xs {
            f.instruction(x);
        }
    };
    let st = |off: u32| I::I32Load(ma(off, 2, 0));
    let set = |off: u32| I::I32Store(ma(off, 2, 0));
    let at_entry = |off: u32, align: u32| ma(off, align, 1);
    e(&[I::Block(BlockType::Empty)]);
    // Transfers left, and no store into a page of compiled code.
    e(&[
        I::LocalGet(ST),
        st(S_LEFT),
        I::LocalTee(left),
        I::I32Eqz,
        I::BrIf(0),
    ]);
    e(&[I::LocalGet(ST), st(S_CW), I::BrIf(0)]);
    // Address 0 marks a free link (E_PC), so it would find one.
    e(&[I::LocalGet(PC), I::I32Eqz, I::BrIf(0)]);
    if kind == RET {
        // The return address its call pushed: S_RETS[S_SP - 1], S_SP in 1..=RETS.
        e(&[
            I::LocalGet(ST),
            st(S_SP),
            I::I32Const(1),
            I::I32Sub,
            I::LocalTee(a),
            I::I32Const(RETS as i32),
            I::I32GeU,
            I::BrIf(0),
            I::LocalGet(ST),
            I::LocalGet(a),
            I::I32Const(2),
            I::I32Shl,
            I::I32Add,
            st(S_RETS),
            I::LocalGet(PC),
            I::I32Ne,
            I::BrIf(0),
        ]);
    }
    // The link: at the hash, or beside it.
    e(&[
        I::LocalGet(PC),
        I::I32Const(HASH as i32),
        I::I32Mul,
        I::I32Const(32 - (LINKS_LOG + ENTRY_LOG) as i32),
        I::I32ShrU,
        I::I32Const((LINK_BYTES as i32 - 1) & !((1 << ENTRY_LOG) - 1)),
        I::I32And,
        I::LocalTee(link),
        I::I32Load(at_entry(E_PC, 2)),
        I::LocalGet(PC),
        I::I32Ne,
        I::If(BlockType::Empty),
        I::LocalGet(link),
        I::I32Const(1 << ENTRY_LOG),
        I::I32Xor,
        I::LocalTee(link),
        I::I32Load(at_entry(E_PC, 2)),
        I::LocalGet(PC),
        I::I32Ne,
        I::BrIf(1),
        I::End,
    ]);
    // Its code checked at this epoch, and its vector registers in the state struct; or the host
    // sees to both (S_EPOCH is then the epoch it checked at).
    e(&[
        I::LocalGet(link),
        I::I64Load(at_entry(E_VALID, 3)),
        I::LocalGet(ST),
        I::I64Load(ma(S_EPOCH, 3, 0)),
        I::I64Ne,
        I::LocalGet(link),
        I::I32Load(at_entry(E_MASK, 2)),
        I::LocalGet(ST),
        st(S_HAVE),
        I::I32Const(-1),
        I::I32Xor,
        I::I32And,
        I::I32Or,
        I::If(BlockType::Empty),
        I::LocalGet(link),
        I::I32Load(at_entry(E_INDEX, 2)),
        I::Call(PREPARE),
        I::I32Eqz,
        I::BrIf(1),
        I::LocalGet(link),
        I::LocalGet(ST),
        I::I64Load(ma(S_EPOCH, 3, 0)),
        I::I64Store(at_entry(E_VALID, 3)),
        I::End,
    ]);
    match kind {
        JUMP => {
            // A back edge (`target <= at`) counts the poll countdown down, as one inside a region
            // does; the one it ends on is the host's, uncounted (runtime interp.rs back_edge).
            e(&[
                I::LocalGet(PC),
                I::LocalGet(AT),
                I::I32LeU,
                I::If(BlockType::Empty),
                I::LocalGet(ST),
                st(S_POLL),
                I::I32Const(1),
                I::I32Sub,
                I::LocalTee(a),
                I::I32Eqz,
                I::BrIf(1),
                I::LocalGet(ST),
                I::LocalGet(a),
                set(S_POLL),
                I::End,
            ]);
        }
        CALL => {
            // Room for the return address, and no compiled code on the page it is pushed to
            // (its map entry covers a push that runs into the next page).
            e(&[
                I::LocalGet(ST),
                st(S_SP),
                I::LocalTee(a),
                I::I32Const(RETS as i32),
                I::I32GeU,
                I::BrIf(0),
                I::LocalGet(ST),
                st(esp_off),
                I::I32Const(4),
                I::I32Sub,
                I::LocalTee(esp),
                I::I32Const(12),
                I::I32ShrU,
                I::I32Const(code_map as i32),
                I::I32Or,
                I::I32Load8U(ma(0, 0, 0)),
                I::BrIf(0),
                // Push it, on the guest's stack and on the chain's.
                I::LocalGet(esp),
                I::LocalGet(NEXT_PC),
                I::I32Store(ma(0, 0, 0)),
                I::LocalGet(ST),
                I::LocalGet(esp),
                set(esp_off),
                I::LocalGet(ST),
                I::LocalGet(a),
                I::I32Const(2),
                I::I32Shl,
                I::I32Add,
                I::LocalGet(NEXT_PC),
                set(S_RETS),
                I::LocalGet(ST),
                I::LocalGet(a),
                I::I32Const(1),
                I::I32Add,
                set(S_SP),
            ]);
        }
        RET => e(&[I::LocalGet(ST), I::LocalGet(a), set(S_SP)]),
        _ => {}
    }
    e(&[
        I::LocalGet(ST),
        I::LocalGet(left),
        I::I32Const(1),
        I::I32Sub,
        set(S_LEFT),
    ]);
    #[cfg(test)]
    e(&[
        I::LocalGet(link),
        I::LocalGet(link),
        I::I32Load(at_entry(E_RUNS, 2)),
        I::I32Const(1),
        I::I32Add,
        I::I32Store(at_entry(E_RUNS, 2)),
    ]);
    e(&[
        I::LocalGet(ST),
        I::LocalGet(link),
        I::I32Const(ENTRY_LOG as i32),
        I::I32ShrU,
        I::ReturnCallIndirect {
            type_index: 0,
            table_index: 0,
        },
        I::End,
    ]);
    // The host's.
    let k = match kind {
        NEXT => EXIT_NEXT,
        JUMP => EXIT_JUMP,
        CALL => EXIT_CALL,
        _ => EXIT_RET,
    };
    e(&[
        I::LocalGet(ST),
        I::I32Const(k as i32),
        set(S_KIND),
        I::LocalGet(ST),
        I::LocalGet(AT),
        set(S_AT),
        I::LocalGet(ST),
        I::I32Const(0),
        set(S_FRAME),
    ]);
    if kind == CALL {
        e(&[I::LocalGet(ST), I::LocalGet(NEXT_PC), set(S_NEXT)]);
    }
    e(&[I::LocalGet(PC), I::End]);
    f
}

/// `push`: the `n` (1..=PUSH_MAX) calls run inline around an exit become calls of the chain,
/// outermost first: 1; or 0, having done nothing, without room for them or outside a chain.
fn push() -> Function {
    const ST: u32 = 0;
    const N: u32 = 1;
    let (sp, at) = (5, 6);
    let mut f = Function::new([(2, ValType::I32)]);
    let mut e = |xs: &[I]| {
        for x in xs {
            f.instruction(x);
        }
    };
    let st = |off: u32| I::I32Load(ma(off, 2, 0));
    let set = |off: u32| I::I32Store(ma(off, 2, 0));
    e(&[
        I::LocalGet(ST),
        st(S_LEFT),
        I::I32Eqz,
        I::LocalGet(ST),
        st(S_SP),
        I::LocalTee(sp),
        I::I32Const((RETS as usize - PUSH_MAX) as i32),
        I::I32GtU,
        I::I32Or,
        I::If(BlockType::Empty),
        I::I32Const(0),
        I::Return,
        I::End,
        I::LocalGet(ST),
        I::LocalGet(sp),
        I::I32Const(2),
        I::I32Shl,
        I::I32Add,
        I::LocalSet(at),
    ]);
    // All three slots are free (sp <= RETS - PUSH_MAX); the ones past `n` hold nothing.
    for k in 0..PUSH_MAX as u32 {
        e(&[I::LocalGet(at), I::LocalGet(2 + k), set(S_RETS + 4 * k)]);
    }
    e(&[
        I::LocalGet(ST),
        I::LocalGet(sp),
        I::LocalGet(N),
        I::I32Add,
        set(S_SP),
        I::I32Const(1),
        I::End,
    ]);
    f
}

/// A store's helper instance: its link table, and the helpers its regions import.
pub(crate) struct Links {
    pub funcs: [Func; HELPERS.len()],
    table: Table,
    /// The link memory: LINK_BYTES bytes, which live as long as the store.
    mem: *mut u8,
}

impl Links {
    pub fn new<T: 'static>(
        store: &mut Store<T>,
        guest: Memory,
        prepare: Func,
        code_map: u32,
    ) -> wasmtime::Result<Links> {
        let engine = store.engine().clone();
        // Compiled once for the program's engine (the tests have others).
        static MODULE: OnceLock<Module> = OnceLock::new();
        let module = if Engine::same(&engine, crate::engine()) {
            match MODULE.get() {
                Some(m) => m.clone(),
                None => {
                    let m = Module::new(&engine, emit(code_map))?;
                    MODULE.get_or_init(|| m).clone()
                }
            }
        } else {
            Module::new(&engine, emit(code_map))?
        };
        let inst = Instance::new(
            &mut *store,
            &module,
            &[Extern::Memory(guest), Extern::Func(prepare)],
        )?;
        let missing = |n: &str| wasmtime::format_err!("the chain module exports no {n}");
        let mut funcs = Vec::new();
        for n in HELPERS {
            funcs.push(inst.get_func(&mut *store, n).ok_or_else(|| missing(n))?);
        }
        let mem = inst
            .get_memory(&mut *store, "links")
            .ok_or_else(|| missing("links"))?;
        assert_eq!(mem.data_size(&*store), LINK_BYTES);
        Ok(Links {
            funcs: funcs.try_into().map_err(|_| missing("helper"))?,
            table: inst
                .get_table(&mut *store, "table")
                .ok_or_else(|| missing("table"))?,
            mem: mem.data_ptr(&*store),
        })
    }

    #[cfg(test)]
    pub fn mem(&self) -> *mut u8 {
        self.mem
    }

    fn field(&self, link: u32, off: u32) -> *mut u8 {
        let link = link.min(LINKS - 1);
        // SAFETY: inside the link memory (LINK_BYTES).
        unsafe { self.mem.add(((link << ENTRY_LOG) + off) as usize) }
    }
    fn get(&self, link: u32, off: u32) -> u32 {
        // SAFETY: `field`; only the thread owning the store uses its memory.
        unsafe { (self.field(link, off) as *const u32).read() }
    }
    fn put(&self, link: u32, off: u32, v: u32) {
        // SAFETY: as in `get`.
        unsafe { (self.field(link, off) as *mut u32).write(v) }
    }

    /// Link the region `func` at `pc`, with its `index` (Jit::regions): its link's place; None if
    /// both of its places are taken (by another region at `pc` too), or at address 0, which marks
    /// a free link: it is then entered from the host only.
    pub fn insert<T: 'static>(
        &self,
        store: &mut Store<T>,
        pc: u32,
        index: usize,
        mask: u32,
        func: Func,
    ) -> Option<u32> {
        let h = home(pc);
        let link = [h, h ^ 1].into_iter().find(|&l| self.get(l, E_PC) == 0)?;
        if [h, h ^ 1].into_iter().any(|l| self.get(l, E_PC) == pc) || pc == 0 {
            return None;
        }
        self.table
            .set(&mut *store, link as u64, Ref::Func(Some(func)))
            .ok()?;
        self.put(link, E_INDEX, index as u32 + 1);
        self.put(link, E_MASK, mask);
        #[cfg(test)]
        self.put(link, E_RUNS, 0);
        self.set_valid(link, 0);
        self.put(link, E_PC, pc);
        Some(link)
    }

    /// The code of `link`'s region was found unchanged at `epoch` (0: not checked).
    #[inline]
    pub fn set_valid(&self, link: u32, epoch: u64) {
        // SAFETY: as in `get`; the field is 8-byte aligned.
        unsafe { (self.field(link, E_VALID) as *mut u64).write(epoch) }
    }

    /// What `link` passes to `prepare`.
    #[cfg(test)]
    pub fn index(&self, link: u32) -> u32 {
        self.get(link, E_INDEX)
    }

    /// The entries `link`'s region had from chains.
    #[cfg(test)]
    pub fn runs(&self, link: u32) -> u32 {
        self.get(link, E_RUNS)
    }

    /// Free `link`: no chain enters its region again.
    pub fn remove<T: 'static>(&self, store: &mut Store<T>, link: u32) {
        self.put(link, E_PC, 0);
        self.put(link, E_INDEX, 0);
        self.set_valid(link, 0);
        let _ = self.table.set(&mut *store, link as u64, Ref::Func(None));
    }
}

/// A memory a store of the JIT's engine defines that isn't the guest's: the link table's. It
/// must have the reservation and guard the engine's config promises the compiled code
/// (lib.rs `config`), of which the first `size` bytes can be accessed.
pub(crate) struct OwnMem {
    at: *mut u8,
    size: usize,
    len: usize,
}
// SAFETY: a private mapping, owned.
unsafe impl Send for OwnMem {}
unsafe impl Sync for OwnMem {}

unsafe extern "C" {
    fn mmap(at: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn munmap(at: *mut u8, len: usize) -> i32;
    fn mprotect(at: *mut u8, len: usize, prot: i32) -> i32;
}

impl OwnMem {
    pub fn new(size: usize, reserved: usize, guard: usize) -> Result<OwnMem, String> {
        const PROT_NONE: i32 = 0;
        const PROT_RW: i32 = 3;
        // MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE.
        const FLAGS: i32 = if cfg!(target_os = "macos") {
            0x2 | 0x1000 | 0x40
        } else {
            0x2 | 0x20 | 0x4000
        };
        let len = reserved.max(size) + guard;
        // SAFETY: a new private mapping, at an address the kernel picks.
        let at = unsafe { mmap(std::ptr::null_mut(), len, PROT_NONE, FLAGS, -1, 0) };
        if at as isize == -1 {
            return Err(format!("no {len} bytes of address space for a link table"));
        }
        let m = OwnMem { at, size, len };
        // SAFETY: its first `size` bytes.
        if unsafe { mprotect(at, size, PROT_RW) } != 0 {
            return Err("mprotect of a link table failed".to_string());
        }
        Ok(m)
    }
}

impl Drop for OwnMem {
    fn drop(&mut self) {
        // SAFETY: the mapping `new` made; the store that used it is gone.
        unsafe { munmap(self.at, self.len) };
    }
}

unsafe impl wasmtime::LinearMemory for OwnMem {
    fn byte_size(&self) -> usize {
        self.size
    }
    fn byte_capacity(&self) -> usize {
        self.size
    }
    fn grow_to(&mut self, new_size: usize) -> wasmtime::Result<()> {
        if new_size <= self.size {
            Ok(())
        } else {
            Err(wasmtime::format_err!("the link table doesn't grow"))
        }
    }
    fn as_ptr(&self) -> *mut u8 {
        self.at
    }
}
