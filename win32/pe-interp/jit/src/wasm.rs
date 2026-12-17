//! The wasm back end: one block -> one module with one function `(state: i32) -> i32` (the next
//! guest pc), importing the guest memory ("env" "mem") and the fallback ("env" "fallback",
//! `(k: i32) -> i32`). Every SSA value is a wasm local; register allocation is left to the
//! engine (Cranelift natively, the browser's compiler on the web).
//!
//! `guest_off` is the guest's offset in the imported memory: 0 natively (the memory is the
//! guest's 4 GiB), the runtime's static guest address on the web (it folds into each access's
//! memarg offset, as the runtime's own accesses do).

use wasm_encoder::{
    CodeSection, EntityType, ExportKind, ExportSection, Function, FunctionSection, ImportSection,
    Instruction as I, MemArg, MemoryType, Module, TypeSection, ValType,
};

use crate::ir::{Bin, Exit, Op, S_AT, S_COUNT, S_KIND};

fn ma(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        memory_index: 0,
    }
}

pub fn emit(ops: &[Op], guest_off: u64, shared: bool) -> Vec<u8> {
    emit_many(&[ops], guest_off, shared)
}

/// Several blocks in one module (function i + 1 exported as "b" for the first, "b<i>" for the
/// rest): wasmtime's per-module cost is paid once.
pub fn emit_many(blocks: &[&[Op]], guest_off: u64, shared: bool) -> Vec<u8> {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([ValType::I32], [ValType::I32]);
    types.ty().function([ValType::I32], [ValType::I32]);
    m.section(&types);
    let mut imports = ImportSection::new();
    imports.import(
        "env",
        "mem",
        EntityType::Memory(MemoryType {
            minimum: 65536,
            maximum: Some(65536),
            memory64: false,
            shared,
            page_size_log2: None,
        }),
    );
    imports.import("env", "fallback", EntityType::Function(1));
    m.section(&imports);
    let mut funcs = FunctionSection::new();
    for _ in blocks {
        funcs.function(0);
    }
    m.section(&funcs);
    let mut exports = ExportSection::new();
    for i in 0..blocks.len() {
        let name = if i == 0 {
            "b".to_string()
        } else {
            format!("b{i}")
        };
        exports.export(&name, ExportKind::Func, i as u32 + 1);
    }
    m.section(&exports);
    let mut code = CodeSection::new();
    for ops in blocks {
        code.function(&function(ops, guest_off));
    }
    m.section(&code);
    m.finish()
}

fn function(ops: &[Op], guest_off: u64) -> Function {
    // Local 0 is the state pointer; value v is local v + 1.
    let mut f = Function::new([(ops.len() as u32, ValType::I32)]);
    let l = |v: u32| v + 1;
    let exit = |f: &mut Function, e: &Exit| {
        for (off, val) in [(S_KIND, e.kind), (S_AT, e.at), (S_COUNT, e.count)] {
            f.instruction(&I::LocalGet(0));
            f.instruction(&I::I32Const(val as i32));
            f.instruction(&I::I32Store(ma(off as u64, 2)));
        }
        f.instruction(&I::LocalGet(l(e.pc)));
        f.instruction(&I::Return);
    };
    for (v, op) in ops.iter().enumerate() {
        let v = v as u32;
        match *op {
            Op::Const(c) => {
                f.instruction(&I::I32Const(c as i32));
                f.instruction(&I::LocalSet(l(v)));
            }
            Op::LoadState(off) => {
                f.instruction(&I::LocalGet(0));
                f.instruction(&I::I32Load(ma(off as u64, 2)));
                f.instruction(&I::LocalSet(l(v)));
            }
            Op::StoreState(off, x) => {
                f.instruction(&I::LocalGet(0));
                f.instruction(&I::LocalGet(l(x)));
                f.instruction(&I::I32Store(ma(off as u64, 2)));
            }
            Op::Bin(b, x, y) => {
                f.instruction(&I::LocalGet(l(x)));
                f.instruction(&I::LocalGet(l(y)));
                f.instruction(&match b {
                    Bin::Add => I::I32Add,
                    Bin::Sub => I::I32Sub,
                    Bin::And => I::I32And,
                    Bin::Or => I::I32Or,
                    Bin::Xor => I::I32Xor,
                    Bin::Shl => I::I32Shl,
                    Bin::ShrU => I::I32ShrU,
                    Bin::ShrS => I::I32ShrS,
                    Bin::Eq => I::I32Eq,
                    Bin::Ne => I::I32Ne,
                    Bin::LtU => I::I32LtU,
                    Bin::LtS => I::I32LtS,
                    Bin::LeU => I::I32LeU,
                    Bin::LeS => I::I32LeS,
                    Bin::GtU => I::I32GtU,
                    Bin::GtS => I::I32GtS,
                    Bin::GeU => I::I32GeU,
                    Bin::GeS => I::I32GeS,
                });
                f.instruction(&I::LocalSet(l(v)));
            }
            Op::Eqz(x) => {
                f.instruction(&I::LocalGet(l(x)));
                f.instruction(&I::I32Eqz);
                f.instruction(&I::LocalSet(l(v)));
            }
            Op::Popcnt(x) => {
                f.instruction(&I::LocalGet(l(x)));
                f.instruction(&I::I32Popcnt);
                f.instruction(&I::LocalSet(l(v)));
            }
            Op::Select(c, a, b) => {
                f.instruction(&I::LocalGet(l(a)));
                f.instruction(&I::LocalGet(l(b)));
                f.instruction(&I::LocalGet(l(c)));
                f.instruction(&I::Select);
                f.instruction(&I::LocalSet(l(v)));
            }
            Op::Load { size, signed, addr } => {
                f.instruction(&I::LocalGet(l(addr)));
                let a = ma(guest_off, 0);
                f.instruction(&match (size, signed) {
                    (1, false) => I::I32Load8U(a),
                    (1, true) => I::I32Load8S(a),
                    (2, false) => I::I32Load16U(a),
                    (2, true) => I::I32Load16S(a),
                    _ => I::I32Load(a),
                });
                f.instruction(&I::LocalSet(l(v)));
            }
            Op::Store { size, addr, val } => {
                f.instruction(&I::LocalGet(l(addr)));
                f.instruction(&I::LocalGet(l(val)));
                let a = ma(guest_off, 0);
                f.instruction(&match size {
                    1 => I::I32Store8(a),
                    2 => I::I32Store16(a),
                    _ => I::I32Store(a),
                });
            }
            Op::Fallback(k) => {
                f.instruction(&I::I32Const(k as i32));
                f.instruction(&I::Call(0));
                f.instruction(&I::If(wasm_encoder::BlockType::Empty));
                f.instruction(&I::I32Const(0));
                f.instruction(&I::Return);
                f.instruction(&I::End);
            }
            Op::ExitIf(c, ref e) => {
                f.instruction(&I::LocalGet(l(c)));
                f.instruction(&I::If(wasm_encoder::BlockType::Empty));
                exit(&mut f, e);
                f.instruction(&I::End);
            }
            Op::Exit(ref e) => exit(&mut f, e),
        }
    }
    f.instruction(&I::Unreachable);
    f.instruction(&I::End);
    f
}
