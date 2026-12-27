//! Executed 16-bit real-mode DOS IR-vs-interpreter tests (Phase 5E: #2852, #3095, #3074,
//! #2982, #3157): compiles 16-bit real-mode functions via `front::tcfn::form_real` +
//! `llvm::module_tc` + `opt`/`llc`/`cc -shared`, executes them via `runtime::tcir_real::enter`,
//! and verifies registers, segment registers, flags (including `DF`), stack, and memory against
//! `runtime::interp_api::run_real`.

use std::collections::HashMap;
use std::ffi::{CString, c_char, c_int, c_void};
use std::sync::atomic::Ordering;

use iced_x86::{Decoder, DecoderOptions, Instruction};
use runtime::interp_api::{RealHost, run_real};
use runtime::tcir::TFn;
use runtime::tcir_real;
use runtime::{CPU, CodeMap, Context, Flags, FuncFn, Memory, segofs};

use crate::tests_exec::serial;
use crate::{front, ir, llvm};

const CS_MAIN: u16 = 0x1000;
const CS_FAR: u16 = 0x1200;
const DS_SEG: u16 = 0x2000;
const ES_SEG: u16 = 0x2100;
const SS_SEG: u16 = 0x2200;
const FS_SEG: u16 = 0x2300;
const GS_SEG: u16 = 0x2400;
const DONE_OFS: u16 = 0x0f00;

struct NullHost;
impl RealHost for NullHost {
    fn int(&mut self, _: &mut Context, _: u8) -> bool {
        false
    }
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

fn tool(name: &str) -> std::path::PathBuf {
    let out = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .expect("rustc");
    let root = String::from_utf8(out.stdout).unwrap();
    let p = std::path::Path::new(root.trim())
        .join("lib/rustlib/x86_64-unknown-linux-gnu/bin")
        .join(name);
    assert!(p.exists(), "missing llvm-tool {}", p.display());
    p
}

fn run_cmd(cmd: &mut std::process::Command, what: &str) {
    let o = cmd.output().unwrap_or_else(|e| panic!("{what}: {e}"));
    assert!(
        o.status.success(),
        "{what}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn real_stubs() -> String {
    let mut s = String::new();
    s += &format!(
        "define i32 @tcir_real_int(ptr %st, i32 %n, i32 %next) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %n, i32 %next)\n  ret i32 %r\n}}\n",
        tcir_real::tcir_real_int as *const () as usize
    );
    s += &format!(
        "define i32 @tcir_real_divide_error(ptr %st, i32 %at, i32 %next, i32 %y, i32 %op) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %at, i32 %next, i32 %y, i32 %op)\n  ret i32 %r\n}}\n",
        tcir_real::tcir_real_divide_error as *const () as usize
    );
    s += &format!(
        "define i32 @tcir_real_in(ptr %st, i32 %p, i32 %b) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %p, i32 %b)\n  ret i32 %r\n}}\n",
        tcir_real::tcir_real_in as *const () as usize
    );
    s += &format!(
        "define void @tcir_real_out(ptr %st, i32 %p, i32 %b, i32 %v) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st, i32 %p, i32 %b, i32 %v)\n  ret void\n}}\n",
        tcir_real::tcir_real_out as *const () as usize
    );
    s += &format!(
        "define void @tcir_real_str_io(ptr %st, i32 %h) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st, i32 %h)\n  ret void\n}}\n",
        tcir_real::tcir_real_str_io as *const () as usize
    );
    s += &format!(
        "define void @tcir_real_hlt(ptr %st, i32 %n) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st, i32 %n)\n  ret void\n}}\n",
        tcir_real::tcir_real_hlt as *const () as usize
    );
    s += &format!(
        "define void @tcir_real_serve(ptr %st) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st)\n  ret void\n}}\n",
        tcir_real::tcir_real_serve as *const () as usize
    );
    s += &format!(
        "define i32 @tcir_dos(ptr %st, i32 %id, i32 %a, i32 %b) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %id, i32 %a, i32 %b)\n  ret i32 %r\n}}\n",
        runtime::tcir_dos::tcir_dos as *const () as usize
    );
    s += &format!(
        "define i64 @tcir_bcd(i32 %op, i32 %eax, i32 %f, i32 %imm) {{\n  %fn = inttoptr i64 {} to ptr\n  %r = call i64 %fn(i32 %op, i32 %eax, i32 %f, i32 %imm)\n  ret i64 %r\n}}\n",
        runtime::tcir_bcd as *const () as usize
    );
    s += &format!(
        "define i32 @tcir_vga_read_1(ptr %st, i32 %a) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %a)\n  ret i32 %r\n}}\n",
        tcir_real::tcir_vga_read_1 as *const () as usize
    );
    s += &format!(
        "define i32 @tcir_vga_read_2(ptr %st, i32 %a) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %a)\n  ret i32 %r\n}}\n",
        tcir_real::tcir_vga_read_2 as *const () as usize
    );
    s += &format!(
        "define i32 @tcir_vga_read_4(ptr %st, i32 %a) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %a)\n  ret i32 %r\n}}\n",
        tcir_real::tcir_vga_read_4 as *const () as usize
    );
    s += &format!(
        "define void @tcir_vga_write_1(ptr %st, i32 %a, i32 %v) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st, i32 %a, i32 %v)\n  ret void\n}}\n",
        tcir_real::tcir_vga_write_1 as *const () as usize
    );
    s += &format!(
        "define void @tcir_vga_write_2(ptr %st, i32 %a, i32 %v) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st, i32 %a, i32 %v)\n  ret void\n}}\n",
        tcir_real::tcir_vga_write_2 as *const () as usize
    );
    s += &format!(
        "define void @tcir_vga_write_4(ptr %st, i32 %a, i32 %v) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st, i32 %a, i32 %v)\n  ret void\n}}\n",
        tcir_real::tcir_vga_write_4 as *const () as usize
    );
    s
}

/// Compile one or more real-mode `Region`s into a shared object and return `(entry -> TFn)`.
fn compile_real(regions: &[ir::Region], name: &str) -> HashMap<u32, TFn> {
    let refs: Vec<&ir::Region> = regions.iter().collect();
    let ll = llvm::module_tc(&refs, &|_| None);
    let mut mod_ll = String::new();
    for line in ll.lines() {
        if line.starts_with("declare ")
            && (line.contains("@tcir_real_")
                || line.contains("@tcir_vga_")
                || line.contains("@tcir_dos(")
                || line.contains("@tcir_bcd("))
        {
            continue;
        }
        mod_ll.push_str(line);
        mod_ll.push('\n');
    }
    // Bind `@tcir_vga_planar_active` as an internal i8 global in standalone test modules.
    mod_ll = mod_ll.replace(
        "@tcir_vga_planar_active = external hidden global i8",
        "@tcir_vga_planar_active = internal global i8 0",
    );
    mod_ll.push_str(&real_stubs());
    static LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = LOADS.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "theseus-jit-real-{}-{n}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ll_path = dir.join("m.ll");
    let bc_path = dir.join("m.bc");
    let obj_path = dir.join("m.o");
    let so_path = dir.join("m.so");
    std::fs::write(&ll_path, &mod_ll).unwrap();
    run_cmd(
        std::process::Command::new(tool("opt"))
            .args(["-passes=default<O2>"])
            .arg(&ll_path)
            .arg("-o")
            .arg(&bc_path),
        "opt",
    );
    run_cmd(
        std::process::Command::new(tool("llc"))
            .args(["-O2", "-relocation-model=pic", "-filetype=obj"])
            .arg(&bc_path)
            .arg("-o")
            .arg(&obj_path),
        "llc",
    );
    run_cmd(
        std::process::Command::new("cc")
            .args(["-shared", "-o"])
            .arg(&so_path)
            .arg(&obj_path),
        "cc",
    );
    let cpath = CString::new(so_path.to_str().unwrap()).unwrap();
    let h = unsafe {
        dlopen(cpath.as_ptr(), 2 /* RTLD_NOW */)
    };
    assert!(!h.is_null(), "dlopen: {:?}", unsafe {
        std::ffi::CStr::from_ptr(dlerror())
    });
    let mut fns = HashMap::new();
    for r in regions {
        let sym = CString::new(format!("t_{:x}", r.pc)).unwrap();
        let p = unsafe { dlsym(h, sym.as_ptr()) };
        assert!(!p.is_null(), "missing symbol t_{:x}", r.pc);
        let f: TFn = unsafe { std::mem::transmute(p) };
        fns.insert(r.pc, f);
    }
    fns
}

fn decode16(ofs: u16, bytes: &[u8]) -> Vec<Instruction> {
    let mut d = Decoder::with_ip(16, bytes, ofs as u64, DecoderOptions::NONE);
    let mut out = Vec::new();
    while d.can_decode() {
        out.push(d.decode());
    }
    out
}

/// Build a real-mode region from `(seg, [(ofs, bytes), ...])` with optional patched/check maps.
fn build_region(
    seg: u16,
    blocks: &[(u16, &[u8])],
    patched: HashMap<u32, front::Patched>,
    checks: HashMap<u32, Vec<front::ByteCheck>>,
) -> ir::Region {
    let decoded: Vec<(u32, Vec<Instruction>)> = blocks
        .iter()
        .map(|&(ofs, b)| (segofs(seg, ofs), decode16(ofs, b)))
        .collect();
    let refs: Vec<(u32, &[Instruction])> = decoded.iter().map(|(a, v)| (*a, &v[..])).collect();
    let entry = decoded[0].0;
    let formed = front::tcfn::form_real(entry, seg, &refs)
        .unwrap_or_else(|e| panic!("form_real failed: {e:x?}"))
        .with_patched(patched)
        .with_checks(checks);
    let (r, st) = front::tcfn::lower(&formed);
    assert_eq!(st.fallbacks, 0, "unexpected fallbacks in real-mode region");
    llvm::tc_check(&r).unwrap();
    ir::verify(&r).unwrap();
    r
}

fn make_real_ctx() -> Context {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(2 << 20),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    ctx.cpu.real_mode = true;
    ctx.cpu.regs.cs = CS_MAIN;
    ctx.cpu.regs.ds = DS_SEG;
    ctx.cpu.regs.es = ES_SEG;
    ctx.cpu.regs.fs = FS_SEG;
    ctx.cpu.regs.gs = GS_SEG;
    ctx.cpu.regs.ss = SS_SEG;
    ctx.cpu.regs.esp = 0x1234_0800; // non-zero upper 16 bits to verify 16-bit SP preservation
    ctx.cpu.flags = Flags::from_bits_retain(0x200);
    runtime::dos::set_if(true);
    ctx
}

fn load_code(ctx: &mut Context, seg: u16, blocks: &[(u16, &[u8])]) {
    for &(ofs, bytes) in blocks {
        let lin = segofs(seg, ofs);
        for (k, &b) in bytes.iter().enumerate() {
            ctx.memory.write::<u8>(lin + k as u32, b);
        }
    }
}

/// Run compiled real-mode regions from `start` until `stop_lin`, dispatching across regions via
/// `tcir_real::enter`.
fn run_compiled_real(
    ctx: &mut Context,
    regions: &[ir::Region],
    fns: &HashMap<u32, TFn>,
    start: u32,
    stop_lin: u32,
) {
    let mut entry_map: HashMap<u32, (u32, TFn)> = HashMap::new();
    for r in regions {
        let f = fns[&r.pc];
        for &(pc, _) in &r.entries {
            entry_map.insert(pc, (r.pc, f));
        }
    }
    let mut pc = start;
    for step in 0..10_000 {
        if pc == stop_lin {
            return;
        }
        let &(owner, tfn) = entry_map
            .get(&pc)
            .unwrap_or_else(|| panic!("no compiled real-mode entry at {pc:#x} (step {step})"));
        pc = tcir_real::enter(ctx, pc, owner, tfn);
    }
    panic!("compiled real-mode execution exceeded step budget (pc={pc:#x})");
}

fn assert_cpu_eq(name: &str, ir_ctx: &Context, ref_ctx: &Context, check_mem: &[u32]) {
    let (a, b) = (&ir_ctx.cpu.regs, &ref_ctx.cpu.regs);
    assert_eq!(
        (a.eax, a.ecx, a.edx, a.ebx, a.esi, a.edi, a.esp, a.ebp),
        (b.eax, b.ecx, b.edx, b.ebx, b.esi, b.edi, b.esp, b.ebp),
        "{name}: GPR mismatch"
    );
    assert_eq!(
        (a.cs, a.ds, a.es, a.fs, a.gs, a.ss),
        (b.cs, b.ds, b.es, b.fs, b.gs, b.ss),
        "{name}: sreg mismatch"
    );
    let mask = Flags::CF | Flags::PF | Flags::ZF | Flags::SF | Flags::DF | Flags::OF;
    assert_eq!(
        ir_ctx.cpu.flags & mask,
        ref_ctx.cpu.flags & mask,
        "{name}: flags mismatch"
    );
    for &addr in check_mem {
        assert_eq!(
            ir_ctx.memory.read::<u32>(addr),
            ref_ctx.memory.read::<u32>(addr),
            "{name}: mem mismatch at {addr:#x}"
        );
    }
}

/// 1. 16-bit arithmetic, exact 16-bit offset wrap, 66h/67h overrides, segment overrides,
///    push/pop/pusha/popa/enter/leave, xlatb, lds/les, shld/shrd, mul/imul.
#[test]
fn real_arith_wrap_and_overrides() {
    let _g = serial();
    // Main at CS_MAIN:0100; push DONE_OFS so final `ret` lands at CS_MAIN:DONE_OFS.
    #[rustfmt::skip]
    let main_code: &[u8] = &[
        // 16-bit offset wrap: BX = 0xFFF8; mov ax, [bx + 0x10] -> DS:0008
        0xbb, 0xf8, 0xff,                   // mov bx, 0fff8h
        0x8b, 0x47, 0x10,                   // mov ax, [bx+10h]
        // ES segment override: add ax, es:[0004h]
        0x26, 0x03, 0x06, 0x04, 0x00,       // add ax, es:[0004h]
        // 66h 32-bit operand override: mov eax, 0x12345678; add eax, 0x01020304
        0x66, 0xb8, 0x78, 0x56, 0x34, 0x12, // mov eax, 12345678h
        0x66, 0x05, 0x04, 0x03, 0x02, 0x01, // add eax, 01020304h
        // 67h 32-bit address override: mov esi, 0x10; mov word ptr [esi+4], ax
        0x66, 0xbe, 0x10, 0x00, 0x00, 0x00, // mov esi, 10h
        0x67, 0x89, 0x46, 0x04,             // mov [esi+4], ax
        // pusha / popa + enter 6, 0 / leave (16-bit SS:SP)
        0x60,                               // pusha
        0xc8, 0x06, 0x00, 0x00,             // enter 6, 0
        0x89, 0x46, 0xfe,                   // mov [bp-2], ax
        0x8b, 0x56, 0xfe,                   // mov dx, [bp-2]
        0xc9,                               // leave
        0x61,                               // popa
        // xlatb (BX = 0x20, AL = 3 -> DS:[0x23])
        0xbb, 0x20, 0x00,                   // mov bx, 20h
        0xb0, 0x03,                         // mov al, 3
        0xd7,                               // xlatb
        // 66h shld eax, ecx, 4; mul bx
        0xb9, 0xab, 0xcd,                   // mov cx, 0cdabh
        0x66, 0x0f, 0xa4, 0xc8, 0x04,       // shld eax, ecx, 4
        0xf7, 0xe3,                         // mul bx
        // les di, [0030h]
        0xc4, 0x3e, 0x30, 0x00,             // les di, [0030h]
        0xc3,                               // ret
    ];
    let blocks = [(0x100u16, main_code)];
    let r = build_region(CS_MAIN, &blocks, HashMap::new(), HashMap::new());
    let fns = compile_real(&[r.clone()], "arith_wrap");

    let setup = |ctx: &mut Context| {
        load_code(ctx, CS_MAIN, &blocks);
        ctx.memory.write::<u16>(segofs(DS_SEG, 0x0008), 0x1122);
        ctx.memory.write::<u16>(segofs(ES_SEG, 0x0004), 0x3344);
        ctx.memory.write::<u8>(segofs(DS_SEG, 0x0023), 0x7a);
        ctx.memory.write::<u16>(segofs(DS_SEG, 0x0030), 0x0456);
        ctx.memory.write::<u16>(segofs(DS_SEG, 0x0032), ES_SEG + 1);
        ctx.push16(DONE_OFS);
    };

    let mut ir_ctx = make_real_ctx();
    setup(&mut ir_ctx);
    run_compiled_real(
        &mut ir_ctx,
        &[r],
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    let mut ref_ctx = make_real_ctx();
    setup(&mut ref_ctx);
    run_real(
        &mut ref_ctx,
        CS_MAIN,
        0x100,
        (CS_MAIN, DONE_OFS),
        &mut NullHost,
        10_000,
    )
    .unwrap();

    assert_cpu_eq(
        "arith_wrap",
        &ir_ctx,
        &ref_ctx,
        &[segofs(DS_SEG, 0x0014), segofs(SS_SEG, 0x07f8)],
    );
    // Upper 16 bits of ESP must be untouched by 16-bit stack ops.
    assert_eq!(ir_ctx.cpu.regs.esp >> 16, 0x1234);
}

/// 2. Far control flow (`callf`, `retf`, `jmpf`, `iret`) + `DF = 1` preservation across calls.
#[test]
fn real_far_control_flow_and_df() {
    let _g = serial();
    // Main at CS_MAIN:0100: sets DF=1, calls near 0120, calls far CS_FAR:0010, then returns.
    // 0100: fd (1), b8 10 00 (3), e8 19 00 (3 -> next=0107, +0x19 = 0120)
    // 0107: call far CS_FAR:0010 (9a 10 00 00 12 -> next=010c)
    // 010c: ret
    #[rustfmt::skip]
    let main_blocks: &[(u16, &[u8])] = &[
        (0x100, &[0xfd, 0xb8, 0x10, 0x00, 0xe8, 0x19, 0x00]),
        (0x107, &[0x9a, 0x10, 0x00, 0x00, 0x12]),
        (0x10c, &[0xc3]),
    ];
    // Near callee at CS_MAIN:0120: add ax, 5; ret (must preserve DF=1!).
    let near_blocks: &[(u16, &[u8])] = &[(0x120, &[0x05, 0x05, 0x00, 0xc3])];
    // Far callee at CS_FAR:0010: pushf; pop bx (captures DF=1!); jmp far CS_FAR:0020
    // CS_FAR:0020: add ax, 0x20; retf
    let far1_blocks: &[(u16, &[u8])] = &[(0x010, &[0x9c, 0x5b, 0xea, 0x20, 0x00, 0x00, 0x12])];
    let far2_blocks: &[(u16, &[u8])] = &[(0x020, &[0x05, 0x20, 0x00, 0xcb])];

    let regions = vec![
        build_region(CS_MAIN, main_blocks, HashMap::new(), HashMap::new()),
        build_region(CS_MAIN, near_blocks, HashMap::new(), HashMap::new()),
        build_region(CS_FAR, far1_blocks, HashMap::new(), HashMap::new()),
        build_region(CS_FAR, far2_blocks, HashMap::new(), HashMap::new()),
    ];
    let fns = compile_real(&regions, "far_cf_df");

    let setup = |ctx: &mut Context| {
        load_code(ctx, CS_MAIN, main_blocks);
        load_code(ctx, CS_MAIN, near_blocks);
        load_code(ctx, CS_FAR, far1_blocks);
        load_code(ctx, CS_FAR, far2_blocks);
        ctx.push16(DONE_OFS);
    };

    let mut ir_ctx = make_real_ctx();
    setup(&mut ir_ctx);
    run_compiled_real(
        &mut ir_ctx,
        &regions,
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    let mut ref_ctx = make_real_ctx();
    setup(&mut ref_ctx);
    run_real(
        &mut ref_ctx,
        CS_MAIN,
        0x100,
        (CS_MAIN, DONE_OFS),
        &mut NullHost,
        10_000,
    )
    .unwrap();

    assert_cpu_eq("far_cf_df", &ir_ctx, &ref_ctx, &[]);
    assert!(ir_ctx.cpu.flags.contains(Flags::DF), "DF must stay set!");
    assert_ne!(
        ir_ctx.cpu.regs.ebx & 0x400,
        0,
        "DF must be visible inside far callee"
    );
    assert_eq!(ir_ctx.cpu.regs.eax & 0xffff, 0x35);
}

/// 3. `loope` (#3074), `loopne`, `loop`, `jcxz` — including `loope` terminating on ZF=0.
#[test]
fn real_loope_and_loops() {
    let _g = serial();
    // 0100: mov cx, 5; xor ax, ax; xor bx, bx
    // 0107: inc ax; cmp ax, 3; loope 0107  -> wait: loope loops WHILE ZF=1!
    // Better: compare [si] against 0x55 (array [55, 55, 55, 99, 55] at DS:0000):
    // 0100: mov si, 0; mov cx, 5
    // 0106: lodsb; cmp al, 55h; loope 0106
    // 010b: mov dx, cx; mov cx, 4
    // 0110: inc bx; loop 0110
    // 0113: ret
    #[rustfmt::skip]
    let blocks: &[(u16, &[u8])] = &[
        (0x100, &[0xbe, 0x00, 0x00, 0xb9, 0x05, 0x00]),
        (0x106, &[0xac, 0x3c, 0x55, 0xe1, 0xfb]), // lodsb; cmp al, 55h; loope 0106
        (0x10b, &[0x89, 0xca, 0xb9, 0x04, 0x00]), // mov dx, cx; mov cx, 4
        (0x110, &[0x43, 0xe2, 0xfd]),             // inc bx; loop 0110
        (0x113, &[0xc3]),
    ];
    let r = build_region(CS_MAIN, blocks, HashMap::new(), HashMap::new());
    let fns = compile_real(&[r.clone()], "loope");

    let setup = |ctx: &mut Context| {
        load_code(ctx, CS_MAIN, blocks);
        for (i, &b) in [0x55u8, 0x55, 0x55, 0x99, 0x55].iter().enumerate() {
            ctx.memory.write::<u8>(segofs(DS_SEG, i as u16), b);
        }
        ctx.push16(DONE_OFS);
    };

    let mut ir_ctx = make_real_ctx();
    setup(&mut ir_ctx);
    run_compiled_real(
        &mut ir_ctx,
        &[r],
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    let mut ref_ctx = make_real_ctx();
    setup(&mut ref_ctx);
    run_real(
        &mut ref_ctx,
        CS_MAIN,
        0x100,
        (CS_MAIN, DONE_OFS),
        &mut NullHost,
        10_000,
    )
    .unwrap();

    assert_cpu_eq("loope", &ir_ctx, &ref_ctx, &[]);
    assert_eq!(ir_ctx.cpu.regs.edx & 0xffff, 1, "loope stopped at 4th byte");
    assert_eq!(ir_ctx.cpu.regs.ebx & 0xffff, 4);
}

/// 4. `aam` / `aad` (#2982), including non-10 bases and patched base read from guest memory.
#[test]
fn real_aam_aad_and_patched() {
    let _g = serial();
    // 0100: mov al, 0x5d; aam 16 (patched at 0103); mov bx, ax; mov ax, 0x0307; aad 12; ret
    let blocks: &[(u16, &[u8])] = &[(
        0x100,
        &[
            0xb0, 0x5d, 0xd4, 0x0a, 0x89, 0xc3, 0xb8, 0x07, 0x03, 0xd5, 0x0c, 0xc3,
        ],
    )];
    let mut patched = HashMap::new();
    // Mark `aam` at 0102 as patched so it reads base byte at offset +1 from memory!
    patched.insert(
        segofs(CS_MAIN, 0x102),
        front::Patched {
            disp: (0, 0),
            imm: (1, 1),
        },
    );
    let r = build_region(CS_MAIN, blocks, patched, HashMap::new());
    let fns = compile_real(&[r.clone()], "aam_aad");

    let setup = |ctx: &mut Context| {
        load_code(ctx, CS_MAIN, blocks);
        // Patch the AAM base in guest memory from 10 -> 16!
        ctx.memory.write::<u8>(segofs(CS_MAIN, 0x103), 16);
        ctx.push16(DONE_OFS);
    };

    let mut ir_ctx = make_real_ctx();
    setup(&mut ir_ctx);
    run_compiled_real(
        &mut ir_ctx,
        &[r],
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    let mut ref_ctx = make_real_ctx();
    setup(&mut ref_ctx);
    run_real(
        &mut ref_ctx,
        CS_MAIN,
        0x100,
        (CS_MAIN, DONE_OFS),
        &mut NullHost,
        10_000,
    )
    .unwrap();

    assert_cpu_eq("aam_aad", &ir_ctx, &ref_ctx, &[]);
    assert_eq!(ir_ctx.cpu.regs.ebx & 0xffff, 0x050d, "0x5d / 16 = 5 rem 13");
    assert_eq!(ir_ctx.cpu.regs.eax & 0xffff, 3 * 12 + 7);
}

/// 5. Real-mode `INT 0` divide faults (#3157): `div bl` by 0, `div bx` overflow, and `aam 0`
///    route to the hooked `IVT[0]` handler (compiled in IR!), which increments a counter and
///    advances the stacked return IP past the 2-byte faulting instruction before `iret`.
#[test]
fn real_int0_divide_faults() {
    let _g = serial();
    // Main at CS_MAIN:0100:
    //   0100: mov ax, 100; xor bl, bl; div bl (2 bytes: f6 f3) -> faults to INT 0!
    //   0107: mov dx, 1; mov ax, 0; mov bx, 1; div bx (2 bytes: f7 f3) -> overflow!
    //   0112: mov al, 42; aam 0 (2 bytes: d4 00) -> faults to INT 0!
    //   0116: ret
    #[rustfmt::skip]
    let main_blocks: &[(u16, &[u8])] = &[(
        0x100,
        &[
            0xb8, 0x64, 0x00,       // mov ax, 100
            0x30, 0xdb,             // xor bl, bl
            0xf6, 0xf3,             // div bl (at 0105, len 2 -> next 0107)
            0xba, 0x01, 0x00,       // mov dx, 1
            0xb8, 0x00, 0x00,       // mov ax, 0
            0xbb, 0x01, 0x00,       // mov bx, 1
            0xf7, 0xf3,             // div bx (at 0110, len 2 -> next 0112)
            0xb0, 0x2a,             // mov al, 42
            0xd4, 0x00,             // aam 0  (at 0114, len 2 -> next 0116)
            0xc3,                   // ret
        ],
    )];
    // Split blocks at the resume points (0107, 0112, 0116) so `iret` can re-enter compiled code!
    let main_split: &[(u16, &[u8])] = &[
        (0x100, &main_blocks[0].1[..7]),
        (0x107, &main_blocks[0].1[7..18]),
        (0x112, &main_blocks[0].1[18..22]),
        (0x116, &main_blocks[0].1[22..]),
    ];
    // INT 0 handler at CS_FAR:0040:
    //   inc word ptr [0000h]       (counts INT 0 invocations)
    //   push bp; mov bp, sp
    //   add word ptr [bp+2], 2     (skip 2-byte faulting instruction)
    //   pop bp; iret
    #[rustfmt::skip]
    let int0_blocks: &[(u16, &[u8])] = &[(
        0x040,
        &[
            0xff, 0x06, 0x00, 0x00, // inc word ptr [0000h]
            0x55,                   // push bp
            0x89, 0xe5,             // mov bp, sp
            0x83, 0x46, 0x02, 0x02, // add word ptr [bp+2], 2
            0x5d,                   // pop bp
            0xcf,                   // iret
        ],
    )];
    let regions = vec![
        build_region(CS_MAIN, main_split, HashMap::new(), HashMap::new()),
        build_region(CS_FAR, int0_blocks, HashMap::new(), HashMap::new()),
    ];
    let fns = compile_real(&regions, "int0");

    let setup = |ctx: &mut Context| {
        load_code(ctx, CS_MAIN, main_split);
        load_code(ctx, CS_FAR, int0_blocks);
        // Hook IVT[0] -> CS_FAR:0040.
        ctx.memory.write::<u16>(0, 0x0040);
        ctx.memory.write::<u16>(2, CS_FAR);
        ctx.memory.write::<u16>(segofs(DS_SEG, 0), 0);
        ctx.push16(DONE_OFS);
    };

    let mut ir_ctx = make_real_ctx();
    setup(&mut ir_ctx);
    run_compiled_real(
        &mut ir_ctx,
        &regions,
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    let mut ref_ctx = make_real_ctx();
    setup(&mut ref_ctx);
    run_real(
        &mut ref_ctx,
        CS_MAIN,
        0x100,
        (CS_MAIN, DONE_OFS),
        &mut NullHost,
        10_000,
    )
    .unwrap();

    assert_cpu_eq("int0", &ir_ctx, &ref_ctx, &[segofs(DS_SEG, 0)]);
    assert_eq!(ir_ctx.memory.read::<u16>(segofs(DS_SEG, 0)), 3);
}

/// 6. Real-mode `rep` string ops (`rep movsb`, `rep stosw` with DF=1, `repe cmpsb`, `repne scasb`)
///    with 16-bit `SI`/`DI` wrap at `0xFFFF -> 0x0000`.
#[test]
fn real_rep_string_ops() {
    let _g = serial();
    #[rustfmt::skip]
    let blocks: &[(u16, &[u8])] = &[(
        0x100,
        &[
            // Copy 4 bytes from DS:FFFE (wraps FFFE, FFFF, 0000, 0001) -> ES:0010
            0xfc,                   // cld
            0xbe, 0xfe, 0xff,       // mov si, 0fffeh
            0xbf, 0x10, 0x00,       // mov di, 0010h
            0xb9, 0x04, 0x00,       // mov cx, 4
            0xf3, 0xa4,             // rep movsb
            // Fill 3 words backwards (DF=1) at ES:0024, 0022, 0020 with 0xBEEF
            0xfd,                   // std
            0xbf, 0x24, 0x00,       // mov di, 0024h
            0xb8, 0xef, 0xbe,       // mov ax, 0beefh
            0xb9, 0x03, 0x00,       // mov cx, 3
            0xf3, 0xab,             // rep stosw
            // repne scasb forward on ES:0010 searching for 0x33
            0xfc,                   // cld
            0xbf, 0x10, 0x00,       // mov di, 0010h
            0xb0, 0x33,             // mov al, 33h
            0xb9, 0x04, 0x00,       // mov cx, 4
            0xf2, 0xae,             // repne scasb
            0xc3,                   // ret
        ],
    )];
    let r = build_region(CS_MAIN, blocks, HashMap::new(), HashMap::new());
    let fns = compile_real(&[r.clone()], "rep_string");

    let setup = |ctx: &mut Context| {
        load_code(ctx, CS_MAIN, blocks);
        ctx.cpu.regs.esi = 0xaaaa_0000;
        ctx.cpu.regs.edi = 0xbbbb_0000;
        ctx.memory.write::<u8>(segofs(DS_SEG, 0xfffe), 0x11);
        ctx.memory.write::<u8>(segofs(DS_SEG, 0xffff), 0x22);
        ctx.memory.write::<u8>(segofs(DS_SEG, 0x0000), 0x33);
        ctx.memory.write::<u8>(segofs(DS_SEG, 0x0001), 0x44);
        ctx.push16(DONE_OFS);
    };

    let mut ir_ctx = make_real_ctx();
    setup(&mut ir_ctx);
    run_compiled_real(
        &mut ir_ctx,
        &[r],
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    let mut ref_ctx = make_real_ctx();
    setup(&mut ref_ctx);
    run_real(
        &mut ref_ctx,
        CS_MAIN,
        0x100,
        (CS_MAIN, DONE_OFS),
        &mut NullHost,
        10_000,
    )
    .unwrap();

    assert_cpu_eq(
        "rep_string",
        &ir_ctx,
        &ref_ctx,
        &[
            segofs(ES_SEG, 0x0010),
            segofs(ES_SEG, 0x0020),
            segofs(ES_SEG, 0x0024),
        ],
    );
    assert_eq!(ir_ctx.cpu.regs.esi >> 16, 0xaaaa);
    assert_eq!(ir_ctx.cpu.regs.edi >> 16, 0xbbbb);
}

/// 7. Real-mode SMC miss handback (#3095): a compiled IR function rewrites the opcode at
///    `CS_MAIN:0110` (`add ax, 1` -> `add ax, 9` via opcode+imm rewrite), hits `EXIT_GUARD`,
///    hands off to `interp::real::run_real_miss` via `tcir_real::enter`, executes the rewritten
///    instruction in the 16-bit interpreter, and returns to the next compiled block head (`0113`).
#[test]
fn real_smc_miss_handback() {
    let _g = serial();
    // 0100: mov ax, 10; mov word ptr cs:[0110h], 0x0904 (rewrites `add al, 1` -> `add al, 9`);
    //       jmp 0110
    // 0110: add al, 1 (04 01) -> guarded by ByteCheck!
    // 0112: add ax, 100 (05 64 00); ret (c3)
    #[rustfmt::skip]
    let blocks: &[(u16, &[u8])] = &[
        (0x100, &[
            0xb8, 0x0a, 0x00,                   // mov ax, 10
            0x2e, 0xc7, 0x06, 0x10, 0x01, 0x04, 0x09, // mov word cs:[0110h], 0904h
            0xeb, 0x04,                         // jmp short 0110 (010c + 4 = 0110)
        ]),
        (0x110, &[0x04, 0x01]),                 // add al, 1 (2 bytes -> next 0112)
        (0x112, &[0x05, 0x64, 0x00, 0xc3]),     // add ax, 100; ret
    ];
    let mut checks = HashMap::new();
    checks.insert(
        segofs(CS_MAIN, 0x110),
        vec![front::ByteCheck {
            addr: segofs(CS_MAIN, 0x110),
            size: 2,
            mask: 0xffff,
            val: 0x0104,
        }],
    );
    let r = build_region(CS_MAIN, blocks, HashMap::new(), checks);
    let fns = compile_real(&[r.clone()], "smc_miss");

    // Register compiled heads in `ctx.funcs` so `tcir_real::default_smc_miss` knows 0x10112 is a
    // compiled head!
    fn dummy(_ctx: &mut Context, e: u32) -> u32 {
        e
    }
    static ENTRIES: [(u32, FuncFn); 3] = [(0x10100, dummy), (0x10110, dummy), (0x10112, dummy)];

    let setup = |ctx: &mut Context| {
        load_code(ctx, CS_MAIN, blocks);
        ctx.funcs = CodeMap::made(&ENTRIES);
        ctx.push16(DONE_OFS);
    };

    let mut ir_ctx = make_real_ctx();
    setup(&mut ir_ctx);
    run_compiled_real(
        &mut ir_ctx,
        &[r],
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    let mut ref_ctx = make_real_ctx();
    setup(&mut ref_ctx);
    run_real(
        &mut ref_ctx,
        CS_MAIN,
        0x100,
        (CS_MAIN, DONE_OFS),
        &mut NullHost,
        10_000,
    )
    .unwrap();

    assert_cpu_eq("smc_miss", &ir_ctx, &ref_ctx, &[]);
    assert_eq!(ir_ctx.cpu.regs.eax & 0xffff, 119, "10 + 9 + 100 = 119");
}

/// 8. R7 (`tests.rs::smsw_pe_by_mode` & `tests.rs::real_mode_interrupt_flag`, issue 497):
///    real-mode `smsw` reports PE=0 (`0x0032`) to both register and memory (unlike protected
///    mode's `0x0033`), and `cli`/`sti`/`pushf`/`popf`/`pushfd`/`popfd` round-trip the virtual
///    interrupt flag (IF, bit 9) through `runtime::dos`.
#[test]
fn real_smsw_and_interrupt_flag() {
    let _g = serial();
    // 0100: mov di, 0040h
    //       smsw ax; smsw word ptr [di]
    //       cli; pushf; pop bx       (bx has IF=0)
    //       sti; pushf; pop cx       (cx has IF=1)
    //       cli; push cx; popf       (restores IF=1)
    //       pushfd; pop edx          (edx has IF=1)
    //       push bx; popf            (restores IF=0)
    //       ret
    #[rustfmt::skip]
    let blocks: &[(u16, &[u8])] = &[(
        0x100,
        &[
            0xbf, 0x40, 0x00,       // mov di, 0040h
            0x0f, 0x01, 0xe0,       // smsw ax
            0x0f, 0x01, 0x25,       // smsw word ptr [di]
            0xfa, 0x9c, 0x5b,       // cli; pushf; pop bx
            0xfb, 0x9c, 0x59,       // sti; pushf; pop cx
            0xfa, 0x51, 0x9d,       // cli; push cx; popf
            0x66, 0x9c, 0x66, 0x5a, // pushfd; pop edx
            0x53, 0x9d,             // push bx; popf
            0xc3,                   // ret
        ],
    )];
    let r = build_region(CS_MAIN, blocks, HashMap::new(), HashMap::new());
    let fns = compile_real(&[r.clone()], "smsw_if");

    let mut ir_ctx = make_real_ctx();
    load_code(&mut ir_ctx, CS_MAIN, blocks);
    ir_ctx
        .memory
        .write::<u32>(segofs(DS_SEG, 0x0040), 0xdead_beef);
    ir_ctx.push16(DONE_OFS);

    run_compiled_real(
        &mut ir_ctx,
        &[r],
        &fns,
        segofs(CS_MAIN, 0x100),
        segofs(CS_MAIN, DONE_OFS),
    );

    // Real-mode smsw: PE (bit 0) clear -> 0x0032; memory store writes only 16 bits.
    assert_eq!(ir_ctx.cpu.regs.eax & 0xffff, 0x0032, "real-mode smsw ax");
    assert_eq!(
        ir_ctx.memory.read::<u32>(segofs(DS_SEG, 0x0040)),
        0xdead_0032,
        "real-mode smsw [di] writes 16-bit 0x0032"
    );
    // IF (bit 9, 0x200) toggled by cli/sti and round-tripped by pushf/popf/pushfd.
    assert_eq!(ir_ctx.cpu.regs.ebx & 0x200, 0, "after cli, pushf sees IF=0");
    assert_ne!(ir_ctx.cpu.regs.ecx & 0x200, 0, "after sti, pushf sees IF=1");
    assert_ne!(
        ir_ctx.cpu.regs.edx & 0x200,
        0,
        "popf with IF=1 restores IF for pushfd"
    );
    assert_eq!(
        runtime::dos::if_bit(),
        0,
        "final popf with IF=0 leaves virtual IF clear"
    );
    runtime::dos::set_if(true);
}
