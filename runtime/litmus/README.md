# x86-TSO litmus suite (issue 2460)

Guest code assumes x86-TSO. On an x86-64 host the hardware gives it. On ARM (Apple Silicon natively,
the iPad's wasm engine) it holds only as far as our lowering of guest memory operations orders
things. This directory checks that lowering with [herd7](https://github.com/herd/herdtools7)
(7.58): each classic x86 litmus test, written once in `gen.py`, is lowered through each mapping
below, and herd7 says whether the outcome x86 forbids is still forbidden.

    runtime/litmus/gen.py            write <mapping>/<test>.litmus (--check: are they current)
    runtime/litmus/run.sh [--print]  run herd7 on all of them; compare with expected.tsv
    cargo test -p runtime --lib litmus   the same, plus the mapping pins (runtime/src/litmus_tests.rs)

herd7 comes from `$HERD7` or `PATH`; without it run.sh exits 77 and the cargo test says SKIPPED.
At most `$LITMUS_JOBS` (default 4) herd7 runs at once; the suite takes about 40 s.

Threads only run at the same time in parallel mode (`THESEUS_THREADS=parallel`, opt-in, issue
2011). In the default mode guest threads take turns (winapi gil.rs), and each hand-over is a
lock release/acquire, so a guest sees sequential consistency whatever the lowering. Everything
below is about parallel mode.

## The mapping, from the code

| guest op | runtime / tc / interp (Rust) | cited | AArch64 (M1) | wasm32 |
|---|---|---|---|---|
| plain load | `read_unaligned` | runtime/src/memory.rs:312, 371; tc emits `ctx.memory.read` (tc/src/codegen/mod.rs:604) | `ldr` | `i32.load` |
| plain store | `write_unaligned` | memory.rs:336, 389; tc mod.rs:608 | `str` | `i32.store` |
| plain load, `tso-atomic` | `load(Acquire)` if aligned | memory.rs:307, 773-776 | `ldapr` | `i32.atomic.load` (seq_cst) |
| plain store, `tso-atomic` | `store(Release)` if aligned | memory.rs:333, 793-796 | `stlr` | `i32.atomic.store` (seq_cst) |
| mfence | `fence(SeqCst)` in parallel mode, nothing in turns | interp: runtime/src/interp_isa.rs:1431; tc: tc/src/codegen/misc.rs:203 (TC_ATOMICS) | `dmb ish` | `atomic.fence` |
| xchg [m], lock xchg (tc) | `atomic_swap` = `swap(SeqCst)` (+ `wasm_rmw_fence` on wasm32, #2848) | tc mod.rs:1194; memory.rs:547 | `swpal` | `atomic.fence` + `i32.atomic.rmw.xchg` + `atomic.fence` |
| lock xadd (tc) | `atomic_fetch_add` = `fetch_add(SeqCst)` (+ `wasm_rmw_fence` on wasm32, #2848) | tc mod.rs:1202; memory.rs:551 | `ldaddal` | `atomic.fence` + `i32.atomic.rmw.add` + `atomic.fence` |
| lock cmpxchg (tc), cmpxchg8b (tc, interp), InterlockedCompareExchange | `atomic_cmpxchg`: `compare_exchange(SeqCst, SeqCst)` (+ `wasm_rmw_fence` on wasm32, #2848), and on a failed compare a CAS writing back the value seen (issue 2846) | tc mod.rs:1218; interp_isa.rs:1181; win32/winapi/src/kernel32/sync.rs:565; memory.rs:629-637, 543 | `casal` (+ `casal` write-back) | `atomic.fence` + `i32.atomic.rmw.cmpxchg` + `atomic.fence` |
| other lock ops (tc: add, or, inc, bts, ...) | `atomic_load(SeqCst)` then a `compare_exchange(old, new)` loop (+ `wasm_rmw_fence` on wasm32, #2848) | tc mod.rs:1279-1286; memory.rs:538, 543 | `ldar` + `casal` | `i32.atomic.load` + `atomic.fence` + `i32.atomic.rmw.cmpxchg` + `atomic.fence` |
| every locked op (interp) | the same: `atomic_load` then CAS(old, new or old) loop, so a failed cmpxchg also writes | interp_isa.rs:728, 1226, 1236 | `ldar` + `casal` | as tc's |
| JIT plain load / store | wasm `i32.load` / `i32.store`, whatever `tso-atomic` says (issue 2849) | win32/pe-interp/jit/src/wasm.rs:1027, 1044 | (engine) | `i32.load` / `i32.store` |
| JIT lock ops, xchg [m], mfence | not lowered: the instruction falls back to the interpreter's arms above | jit/src/front.rs `jit_supported` refuses them (jit/src/tests_xchg_lock.rs) | as interp | as interp |
| IR (LLVM) plain load / store | `load`/`store ..., align 1`, whatever `tso-atomic` says (issue 2849) | jit/src/llvm.rs `Op::Load`, `Op::Store` | `ldr`/`str` | `i32.load`/`i32.store` |
| IR (tc) mfence (TC_ATOMICS) | `fence seq_cst`; same mapping as Rust mode. No store is forwarded to a load past it or past a locked op (issue 2902; jit/src/tests_tso_fence.rs) | jit/src/front.rs `Mfence`; llvm.rs `Op::Fence` | `dmb ish` | `atomic.fence` |
| IR (tc) xchg [m] | same mapping as Rust mode: `tcir_xchg` calls `atomic_swap` (+ `fence seq_cst` around call when `wasm`) | llvm.rs `Op::Swap`; runtime/src/tcir.rs | `swpal` | `atomic.fence` + `i32.atomic.rmw.xchg` + `atomic.fence` |
| IR (tc) lock cmpxchg, cmpxchg8b | same mapping as Rust mode: `tcir_cmpxchg`, `tcir_cmpxchg8b` call `atomic_cmpxchg` (+ `fence seq_cst` around call when `wasm`) | llvm.rs `Op::CmpXchg`, `Op::CmpXchg8`; tcir.rs | `casal` (+ `casal` write-back) | `atomic.fence` + `i32.atomic.rmw.cmpxchg` + `atomic.fence` |
| IR (tc) lock add, sub, and, or, xor, inc, dec, and lock xadd | same mapping as Rust mode's other lock ops: `tcir_locked` runs `atomic_load` then the `atomic_cas` loop (+ `fence seq_cst` around call when `wasm`). For lock xadd that is not Rust mode's `fetch_add` | llvm.rs `Op::Locked`; tcir.rs `locked_rmw` | `ldar` + `casal` | `i32.atomic.load` + `atomic.fence` + `i32.atomic.rmw.cmpxchg` + `atomic.fence` |

The instruction columns are what LLVM 21 makes of the Rust: `rustc --emit=llvm-ir` of each
primitive (the same orderings as above), compiled with `clang --target=arm64-apple-macos
-mcpu=apple-m1` (the CPU of rustc's aarch64-apple-darwin target: LSE and RCPC, hence `swpal`,
`casal`, `ldapr`) and `-mcpu=generic` (no LSE: every RMW becomes an `ldaxr`/`stlxr` loop and
acquire loads `ldar`), and with `rustc --target wasm32-unknown-unknown -C
target-feature=+atomics` (build-wasm.sh's flags). The aarch64 std isn't installed here, so
the AArch64 column is retargeted IR, not a Mac build.

How a wasm engine lowers wasm to ARM64 is not in our code and is **assumed**: plain accesses
`ldr`/`str`, atomic loads/stores `ldar`/`stlr`, `atomic.fence` `dmb ish`, RMWs either LSE (then
wasm on ARM is the `a64-tc` column) or `ldaxr`/`stlxr` (`wasm-arm-llsc`). herdtools7 has no wasm
model, and the wasm threads spec orders nothing between plain (unordered) accesses, so for
wasm only the engine lowering decides.

## Mappings (the litmus directories)

| dir | what |
|---|---|
| x86 | the guest, herd7's x86-TSO (its X86_64 front end: X86 has no cmpxchg) |
| a64-tc | tc native on M1, default build; also wasm on an LSE engine |
| a64-tc-tso | the same with `runtime/tso-atomic` |
| a64-interp | the interpreter on M1, and the JIT (which leaves locked ops and mfence to it) |
| a64-interp-tso | the interpreter with `tso-atomic` (not the JIT: 2849) |
| wasm-arm-llsc | wasm on an ARM engine that lowers RMWs to one `ldaxr`/`stlxr` try (assumed) |
| wasm-arm-tso | wasm with `tso-atomic` on ARM: every aligned access an atomic (`ldar`/`stlr`) |
| c11, c11-tso | the Rust/LLVM language level under rc11.cat, plain accesses as relaxed. Not wasm, and only informative: rc11 forbids LB outright, and a racing non-atomic is weaker than relaxed. run.sh doesn't hold these to x86 |

Locked ops become retry loops; a litmus test has one try, and its `exists` clause keeps only
runs where the try succeeded (`X8`, a store-exclusive's status, and `X9`, seen minus
expected, are 0). run.sh checks each such clause is reachable on its own, or reports VACUOUS.

## Tests

SB (Dekker: allowed on x86 without a fence), SB+mfences, SB+xchgs, SB+lockadds (`lock add
[private],0`, the `lock or [esp],0` fence idiom), SB+cas_lds (the other flag read by
`InterlockedCompareExchange(p,0,0)`), SB+cas_lds-fail (the same with the compare failing); MP,
MP+mfences, MP+xchg (flag published by xchg), MP+cas_ld; LB, LB+mfences, LB+xchgs; IRIW,
IRIW+mfences, IRIW+xchgs; 2+2W, 2+2W+mfences, 2+2W+xchgs.

## Results (expected.tsv)

Every outcome x86 forbids stays forbidden under `tso-atomic` (a64-tc-tso, a64-interp-tso,
wasm-arm-tso) and with mfence in every mapping. In the default build, plain accesses allow MP,
LB, IRIW and 2+2W (and MP+xchg, MP+cas_ld, IRIW+xchgs, where only one side is locked) on ARM.
That is parallel mode with plain accesses, the default build (turns mode runs one guest thread at a
time and is unaffected); strict ordering is the `runtime/tso-atomic` opt-in, made the default only
if it costs under 10% (issue 2847, which tracks the measurement; those rows' issue column says so).
On an LL/SC engine, xchg and lock add were not full fences (SB+xchgs, SB+lockadds) until
`wasm_rmw_fence` / wasm `fence seq_cst` bracketed Wasm RMWs: issue 2848. A failing lock cmpxchg was
not a barrier on
ARM (SB+cas_lds-fail) until memory.rs's write-back: issue 2846.

Not modelled: misaligned accesses and accesses over 8 bytes (with `tso-atomic` a plain access
between an acquire fence after a read and a release fence before a write: ordered, not
single-copy atomic, as on x86 for a split-line access; issue 2847), the split-lock path for
misaligned locked ops (a lock), and the compiler moving plain accesses around each other (LLVM
may, which only matters where the hardware column already allows it).
