//! Back-end comparison bench (JIT spike): the hottest blocks of a THESEUS_JIT_DUMP file, lowered
//! once to the block IR, then emitted and compiled three ways (wasm under wasmtime, JIT and
//! precompiled .cwasm; LLVM IR through rustc's own opt/llc/rust-lld; Rust text through rustc),
//! and each block run in a loop on a synthetic state. Prints compile times and TSC ticks per
//! guest instruction (and a TSC -> core cycle ratio from a dependent-add loop).
//!
//!   jitbench <dump> <top-n> <workdir>

use std::time::Instant;

use theseus_jit::{ir, llvm, rust, wasm};
use wasmtime::{Engine, Extern, Func, Instance, Module, Store, TypedFunc};

fn rdtsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Core cycles per TSC tick: JITBENCH_CORE_GHZ / JITBENCH_TSC_GHZ (default 5.1 / 2.995, the
/// i9-13900H's P-core turbo under quiet.sh and its TSC). Not a dependent-add loop: Golden Cove
/// and later fold add-immediate chains at rename, so such a loop runs faster than 1 add/cycle.
fn cycles_per_tick() -> f64 {
    let g = |k: &str, d: f64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    g("JITBENCH_CORE_GHZ", 5.1) / g("JITBENCH_TSC_GHZ", 2.995)
}

fn sh(cmd: &str) -> f64 {
    let t = Instant::now();
    let st = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .status()
        .expect("sh");
    assert!(st.success(), "failed: {cmd}");
    t.elapsed().as_secs_f64()
}

unsafe extern "C" {
    fn dlopen(path: *const i8, flags: i32) -> *mut u8;
    fn dlsym(h: *mut u8, name: *const i8) -> *mut u8;
}

type BlkFn = unsafe extern "C" fn(*mut u8, *mut u8) -> u32;

fn load_so(path: &str, names: &[String]) -> Vec<BlkFn> {
    let p = std::ffi::CString::new(path).unwrap();
    let h = unsafe { dlopen(p.as_ptr(), 2) };
    assert!(!h.is_null(), "dlopen {path}");
    names
        .iter()
        .map(|n| {
            let c = std::ffi::CString::new(n.as_str()).unwrap();
            let f = unsafe { dlsym(h, c.as_ptr()) };
            assert!(!f.is_null(), "{n}");
            unsafe { std::mem::transmute::<*mut u8, BlkFn>(f) }
        })
        .collect()
}

const SLOT: usize = 0xFFFF_0000;
const ITERS: u64 = 200_000;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (dump, top, dir) = (&a[1], a[2].parse::<usize>().unwrap(), &a[3]);
    std::fs::create_dir_all(dir).unwrap();
    let sysroot = String::from_utf8(
        std::process::Command::new("rustc")
            .args(["--print", "sysroot"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let bin = format!(
        "{}/lib/rustlib/x86_64-unknown-linux-gnu/bin",
        sysroot.trim()
    );

    // Blocks: hottest first, fallback-free ones measured.
    let mut blocks = Vec::new();
    for line in std::fs::read_to_string(dump).unwrap().lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let pc = u32::from_str_radix(f[0].trim_start_matches("0x"), 16).unwrap();
        let instrs: u64 = f[2].trim_start_matches("instrs=").parse().unwrap();
        let fallbacks: u32 = f[5].trim_start_matches("fallbacks=").parse().unwrap();
        let hex = f[7];
        let code: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        if fallbacks != 0 {
            continue;
        }
        let read = |x: u32| {
            let mut b = [0u8; 15];
            for (k, v) in b.iter_mut().enumerate() {
                *v = code.get((x - pc) as usize + k).copied().unwrap_or(0x90);
            }
            b
        };
        let d = ir::decode_block(pc, read, |x| x.wrapping_sub(pc) >= code.len() as u32);
        let low = ir::lower(&d);
        blocks.push((pc, instrs, d.instrs.len(), low.ops));
        if blocks.len() == top {
            break;
        }
    }
    let n = blocks.len();
    let names: Vec<String> = blocks.iter().map(|b| format!("blk_{:x}", b.0)).collect();
    println!(
        "bench: {n} fallback-free blocks, {} guest instrs, {} IR ops",
        blocks.iter().map(|b| b.2).sum::<usize>(),
        blocks.iter().map(|b| b.3.len()).sum::<usize>()
    );

    // ---- Sources.
    let mut rs = String::from(
        "#![allow(unused, clippy::all)]\n#[unsafe(no_mangle)]\npub extern \"C\" fn jit_fallback(_st: *mut u8, _k: u32) -> u32 { 0 }\n",
    );
    let mut ll = String::from(
        "define weak i32 @jit_fallback(ptr %s, i32 %k) {\n  ret i32 0\n}\ndeclare i32 @llvm.ctpop.i32(i32)\n",
    );
    let mut ll_chain = ll.clone();
    let set: std::collections::HashSet<u32> = blocks.iter().map(|b| b.0).collect();
    for (pc, _, _, ops) in &blocks {
        rust::emit(&mut rs, *pc, ops);
        llvm::emit(&mut ll, *pc, ops, &|_| false);
        llvm::emit(&mut ll_chain, *pc, ops, &|t| set.contains(&t));
    }
    ll += llvm::FOOTER;
    ll_chain += llvm::FOOTER;
    std::fs::write(format!("{dir}/blocks.rs"), &rs).unwrap();
    std::fs::write(format!("{dir}/blocks.ll"), &ll).unwrap();
    std::fs::write(format!("{dir}/chain.ll"), &ll_chain).unwrap();
    // One block alone: the per-compile latency floor.
    let (mut rs1, mut ll1) = (
        rs[..rs.find("#[unsafe(no_mangle)]\npub unsafe").unwrap()].to_string(),
        String::from(
            "define weak i32 @jit_fallback(ptr %s, i32 %k) {\n  ret i32 0\n}\ndeclare i32 @llvm.ctpop.i32(i32)\n",
        ),
    );
    rust::emit(&mut rs1, blocks[0].0, &blocks[0].3);
    llvm::emit(&mut ll1, blocks[0].0, &blocks[0].3, &|_| false);
    ll1 += llvm::FOOTER;
    std::fs::write(format!("{dir}/one.rs"), &rs1).unwrap();
    std::fs::write(format!("{dir}/one.ll"), &ll1).unwrap();

    // ---- Compile.
    let rustc = |src: &str, out: &str| {
        sh(&format!(
            "cd {dir} && rustc --edition 2024 --crate-type cdylib -C opt-level=3 -C panic=abort -C codegen-units=1 {src} -o {out}"
        ))
    };
    let llvmc = |src: &str, out: &str| {
        sh(&format!(
            "cd {dir} && {bin}/opt -O2 {src} -o {src}.bc && {bin}/llc -O2 -filetype=obj -relocation-model=pic {src}.bc -o {src}.o && {bin}/rust-lld -flavor gnu -shared {src}.o -o {out}"
        ))
    };
    let t_rs1 = rustc("one.rs", "libone_rs.so");
    let t_ll1 = llvmc("one.ll", "libone_ll.so");
    let t_rs = rustc("blocks.rs", "libblocks_rs.so");
    let t_ll = llvmc("blocks.ll", "libblocks_ll.so");
    let t_llc = llvmc("chain.ll", "libchain_ll.so");
    let musttails = std::fs::read_to_string(format!("{dir}/chain.ll"))
        .unwrap()
        .matches("musttail")
        .count();
    println!(
        "compile rust: one block {:.1} ms, {n} blocks {:.1} ms ({:.2} ms/block)",
        t_rs1 * 1e3,
        t_rs * 1e3,
        t_rs * 1e3 / n as f64
    );
    println!(
        "compile llvm (opt+llc+lld): one block {:.1} ms, {n} blocks {:.1} ms ({:.2} ms/block); chained variant {:.1} ms, {musttails} musttail exits",
        t_ll1 * 1e3,
        t_ll * 1e3,
        t_ll * 1e3 / n as f64,
        t_llc * 1e3
    );

    // Guest memory and wasmtime.
    let mem: &'static mut [u8] = Box::leak(unsafe {
        Box::<[u8]>::new_zeroed_slice((1usize << 32) + (64 << 10)).assume_init()
    });
    let base = mem.as_mut_ptr();
    theseus_jit::set_guest_base(base as usize);
    let engine: &Engine = theseus_jit::engine();
    let mut store = Store::new(engine, ());
    let wmem = theseus_jit::guest_memory(&mut store);
    let fb = Func::wrap(&mut store, |_k: i32| -> i32 { 0 });
    let (mut t_jit, mut t_pre, mut t_de, mut wbytes) = (0f64, 0f64, 0f64, 0usize);
    let mut jit_fns = Vec::new();
    let mut aot_fns = Vec::new();
    for (_, _, _, ops) in &blocks {
        let bytes = wasm::emit(ops, 0, false);
        wbytes += bytes.len();
        let t = Instant::now();
        let m = Module::new(engine, &bytes).unwrap();
        t_jit += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let cw = engine.precompile_module(&bytes).unwrap();
        if jit_fns.is_empty() {
            // The first block's machine code (an ELF): objdump it to see the accesses.
            std::fs::write(format!("{dir}/blk0.cwasm"), &cw).unwrap();
        }
        t_pre += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let m2 = unsafe { Module::deserialize(engine, &cw) }.unwrap();
        t_de += t.elapsed().as_secs_f64();
        for (mm, v) in [(&m, &mut jit_fns), (&m2, &mut aot_fns)] {
            let i =
                Instance::new(&mut store, mm, &[Extern::Memory(wmem), Extern::Func(fb)]).unwrap();
            let f: TypedFunc<i32, i32> = i.get_typed_func(&mut store, "b").unwrap();
            v.push(f);
        }
    }
    // All blocks in one module: the per-module cost paid once.
    let all: Vec<&[ir::Op]> = blocks.iter().map(|b| &b.3[..]).collect();
    let many = wasm::emit_many(&all, 0, false);
    let t = Instant::now();
    let _m = Module::new(engine, &many).unwrap();
    let t_many = t.elapsed().as_secs_f64();
    println!(
        "compile wasm, {n} blocks in one module: {:.1} us/block",
        t_many * 1e6 / n as f64
    );
    println!(
        "compile wasm: {:.0} bytes/block; Module::new {:.1} us/block; precompile (.cwasm) {:.1} us/block; deserialize {:.1} us/block",
        wbytes as f64 / n as f64,
        t_jit * 1e6 / n as f64,
        t_pre * 1e6 / n as f64,
        t_de * 1e6 / n as f64
    );
    // An empty wasm function: the host -> wasm call's own cost.
    let empty = {
        let wat = wasm::emit(
            &[
                ir::Op::Const(0),
                ir::Op::Exit(ir::Exit {
                    kind: 0,
                    at: 0,
                    count: 0,
                    pc: 0,
                }),
            ],
            0,
            false,
        );
        let m = Module::new(engine, &wat).unwrap();
        let i = Instance::new(&mut store, &m, &[Extern::Memory(wmem), Extern::Func(fb)]).unwrap();
        i.get_typed_func::<i32, i32>(&mut store, "b").unwrap()
    };

    let rs_fns = load_so(&format!("{dir}/libblocks_rs.so"), &names);
    let ll_fns = load_so(&format!("{dir}/libblocks_ll.so"), &names);

    // ---- Run.
    let st = unsafe { base.add(SLOT) };
    let init: [u32; 14] = [
        0x10_0000, 0x10_1000, 0x10_2000, 0x10_3000, 0x10_4000, 0x10_5000, 0x80_0000, 0x80_0100, 0,
        0, 0, 0, 0, 0x202,
    ];
    let reset =
        |st: *mut u8| unsafe { std::ptr::copy_nonoverlapping(init.as_ptr() as *const u8, st, 56) };
    let count = |st: *mut u8| unsafe { (st.add(ir::S_COUNT as usize) as *const u32).read() } as u64;
    let ratio = cycles_per_tick();
    println!("tsc: {ratio:.3} core cycles per TSC tick");
    let mut tot = [0f64; 5]; // ticks summed, weighted by the block's share of instructions in the run
    let mut wsum = 0f64;
    fn time(mut f: impl FnMut()) -> f64 {
        let t0 = rdtsc();
        for _ in 0..ITERS {
            f();
        }
        (rdtsc() - t0) as f64 / ITERS as f64
    }
    let ovh = time(|| {
        reset(st);
        std::hint::black_box(st);
    });
    let call_wasm = {
        let s = &mut store as *mut Store<()>;
        time(move || {
            reset(st);
            empty.call(unsafe { &mut *s }, SLOT as i32).unwrap();
        })
    };
    println!(
        "per call: loop+reset {ovh:.1} ticks, empty wasm call {:.1} ticks",
        call_wasm - ovh
    );
    println!(
        "block      instrs/exec  rust  llvm  wasm-jit  wasm-aot  wasm-net   (core cycles per guest instr)"
    );
    for (k, (pc, weight, _, _)) in blocks.iter().enumerate() {
        reset(st);
        unsafe { (ll_fns[k])(st, base) };
        let c = count(st).max(1);
        let s = &mut store as *mut Store<()>;
        let (rf, lf, jf, af) = (rs_fns[k], ll_fns[k], jit_fns[k].clone(), aot_fns[k].clone());
        let r = time(move || {
            reset(st);
            unsafe { rf(st, base) };
        }) - ovh;
        let l = time(move || {
            reset(st);
            unsafe { lf(st, base) };
        }) - ovh;
        let j = time(move || {
            reset(st);
            jf.call(unsafe { &mut *s }, SLOT as i32).unwrap();
        }) - ovh;
        let a2 = time(move || {
            reset(st);
            af.call(unsafe { &mut *s }, SLOT as i32).unwrap();
        }) - ovh;
        let net = j - (call_wasm - ovh);
        let per = |t: f64| t * ratio / c as f64;
        println!(
            "{pc:#x}  {c:>3}  {:>6.2} {:>6.2} {:>8.2} {:>8.2} {:>8.2}",
            per(r),
            per(l),
            per(j),
            per(a2),
            per(net)
        );
        let w = *weight as f64;
        for (i, t) in [r, l, j, a2, net].into_iter().enumerate() {
            tot[i] += w * per(t);
        }
        wsum += w;
    }
    println!(
        "weighted by run share: rust {:.2}, llvm {:.2}, wasm-jit {:.2}, wasm-aot {:.2}, wasm minus call overhead {:.2} cycles/instr",
        tot[0] / wsum,
        tot[1] / wsum,
        tot[2] / wsum,
        tot[3] / wsum,
        tot[4] / wsum
    );
}
