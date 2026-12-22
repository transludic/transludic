# tc LLVM code generation compared with Rust and native code

On x86-64 the default LLVM backend retired fewer instructions than the Rust reference on 11 of the 15 programs in this comparison. Quake III and three Adobe workloads still favor Rust. The largest cycle improvement comes from recognizing bounded recurrences in the guest code. The engines and n-body still have substantial overhead relative to native code.

## Measured cycles

Each row gives the median of seven alternating runs per build on logical CPU 2 of an i9-13900H. The counter was user-mode core cycles. Both backends translated the same 32-bit Windows executable. Rust refers to tc's Rust source backend at the reference revision, compiled with rustc. The LLVM backend used `TC_IR=all` with its default flag handling, f64 x87 arithmetic and the guest precision and rounding checks enabled.

| Whole program | LLVM, million cycles | Rust, million cycles | LLVM / Rust | Pairs won by LLVM |
|---|---:|---:|---:|---:|
| call_dispatch | 2,839 | 3,103 | 0.915 | 7/7 |
| call_fib | 72 | 2,861 | 0.025 | 7/7 |
| n-body | 1,773 | 1,828 | 0.970 | 7/7 |
| Quake C | 5,492 | 6,151 | 0.893 | 6/7 |

A separate seven-pair comparison ran the five-million-step n-body program against the original C source compiled with Clang 18 at `-O3 -ffp-contract=off`. Both printed `-0.169075164` and `-0.169083134`. LLVM translation needed 1,731 million cycles and 4,643 million instructions. Clang needed 1,088 million cycles and 3,101 million instructions. That leaves a 1.59× cycle gap. Frequency and system contention varied across runs.

## Whole-program instruction counts

These are billions of retired user instructions including startup. Lower ratios favor LLVM. The two small Stepanov rows show millions explicitly. The larger engine runs use one count per build. The other new LLVM measurements use medians of three or seven runs. Native engine controls use the unmodified PE under Wine. Native Clang source measurements are separate.

| Workload | LLVM | Rust reference | LLVM / Rust |
|---|---:|---:|---:|
| call_dispatch | 4.963 | 5.301 | 0.94 |
| Adobe functionobjects | 5.883 | 4.298 | **1.37** |
| Adobe loop_unroll | 1.350 | 1.047 | **1.29** |
| Quake assembly, guest PC24 enabled | 16.145 | 24.018 | 0.67 |
| puzzle | 1.731 | 2.263 | 0.76 |
| Adobe simple_types_loop_invariant | 1.784 | 1.368 | **1.30** |
| Stepanov abstraction | 9.710 M | 21.665 M | 0.45 |
| Stepanov vector | 55.458 M | 158.665 M | 0.35 |
| Large-fasta | 5.715 | 6.294 | 0.91 |
| Quake III | 137.602 | 115.956 | **1.19** |
| Quake C | 11.625 | 13.023 | 0.89 |
| n-body | 4.643 | 4.778 | 0.97 |
| recursive | 24.280 | 27.461 | 0.88 |
| Doom 3 SIMD | 298.088 | 697.647 | 0.43 |
| call_fib | 0.210 | 4.206 | 0.05 |

The measurements cover a series of individually committed changes. The LLVM runs used `2cb9aa206` for the dispatch kernels and the three slower Adobe programs, `4492b79ed` for Stepanov and `cee18df93` for the engines and BenchmarkGame programs. The subsequent flag changes only affect promoted indirect calls. The engine and BenchmarkGame builds in the table had no such sites.

The Rust references mix revisions. For Adobe the matching Rust builds used `4492b79ed`. Puzzle uses a fresh branch Rust build. The other rows use the supplied `c1b7c295a` comparison binaries or counters. That revision has different Rust x87 control-word handling. A fresh branch build took 9.038 billion instructions on n-body and 6.601 billion on Large-fasta. The table uses the faster Rust comparison for both. Archived Stepanov Rust was also faster at 11.46 M and 73.50 M respectively. LLVM still wins both comparisons. These different baselines limit attribution of small changes to a specific pass.

For scale, the original PE runs under Wine retired approximately 42.76 billion instructions on Quake III, 4.33 billion on Quake C, 2.59 billion on Quake assembly and 126.93 billion on Doom 3. Each translation still has a substantial native gap. The instruction ratios are not cycle ratios.

All full runs checked output. The Quake III 20,000-frame result was `51e5c657`, 506 frags and travel 4,073,777. Quake C matched all 973 frames with hash `d044ac99`. Doom 3 passed 2,284 checks with results `13802140`. Quake assembly matched all 973 frames of the previous translation, including the existing differences from native on frames 826 through 965. Its final hash was `2914bb6c` against native `7b43861c`. In a separate control, disabling centered text eliminated the discrepancy. The older 1.76× LLVM/Rust comparison ran without guest PC24 handling and differed from native on 925 frames. The PC24 comparison above is the relevant one for this branch.

## What the optimized bitcode shows

The same PE input gives both backends the same guest instructions. rustc can infer attributes from Rust references and inline runtime code within its compilation units. tc emits one LLVM module per guest function. A plain external call hides the callee's state effects. tc can recover facts about guest control flow, flags, x87 stack depth, ranges and call targets before emitting LLVM. The following observations use optimized primary function bodies, including cold blocks in those bodies. Separate helpers and wrappers differ in scope between the two backends. A static count alone cannot predict runtime.

* **Dispatch at 0x403720.** The initial LLVM body retained eight parity population counts and three opaque dispatch calls. The Rust body retained zero population counts. The translator now inspects likely function tables, validates actual runtime targets and caches positive checks within a loop. It invalidates them around calls that can replace code. The depth and interrupt check still runs. Moving flag arithmetic to the blocked and fallback edges grew the static count to 32 population counts across all paths. The hot execution cost fell from 12.72 to 4.96 billion instructions. The dispatch checksum was `01c273526c867fd7`. A differential probe compared all 16 MiB of guest memory.
* **Quake III at 0x407b10.** Rust emitted 113 stores in the recursive tree walk. The LLVM count fell from 256 to 194 by using the CPU's x87 slots directly for recursive arithmetic. The translator still checks TOP and the control word on return. Deriving x87 field offsets from the target pointer size also allows LLVM to see field relationships. For the remaining gap, a diagnostic that dropped ordinary direct-call flag stores saved only 3.8 billion instructions. It was excluded because a blocked call can observe those flags.
* **Adobe functionobjects at 0x401050.** A call to a comparator previously forced parity and flag packing in the normal loop. Only integer computations that solely feed the call flags are duplicated on cold paths. Memory operands retain their original SSA values, including when a return push overwrites them. x87 slots are flushed before the guard. The sort probe fell from 530 M to 425 M instructions, preserving CPU state and memory.
* **Adobe loops.** The 0x4035b0 to 0x4020a0 and 0x401b90 to 0x4016a0 call chains benefited from bounded inlining. Full loop_unroll dropped from 1.430 to 1.350 billion instructions in the last round. In loop_invariant, the division helper at 0x40bb60 has fewer static loads and stores in LLVM than in Rust. Division error continuations, return-state updates and repeated calls still need dynamic measurement.
* **n-body at 0x401000.** The optimized LLVM body has 37 PHIs, 54 loads and 74 stores. The Rust body generated on this branch has 142 PHIs, 163 loads and 43 stores. The Clang source build retains array structure and vector arithmetic. Guarded affine address checks and load forwarding recover some of that structure. A further pass would need to preserve 32-bit wrapping, alias behavior, FP evaluation order and the guest state visible on a failed guard.
* **Recursion.** tc recognizes bounded overlapping self calls and folds them into a loop while preserving the required guest stack image. This accounts for the large call_fib win. The mixed recursive benchmark still executes other expensive guest code.

## Verification

The integrated JIT suite passed 313 tests and tc passed 184. Runtime passed 130 with three ignored using the interp and x64 features. The updated dispatch, x87 comparator caller and Quake III tree modules compiled to objects for AArch64 Darwin, AArch64 Linux, i686 Linux, x86-64 Linux and wasm32. Cross-target checks covered object emission only.

## Compiler options and next steps

The default pipeline stays at `opt -O2` and `llc -O2`. O3, extra GVN hoisting, loop flattening, interchange and loop versioning for LICM produced no consistent gains. Trying alignment, argument validity and dereferenceability annotations left 11 of 13 sampled assembly bodies identical and saved just one static instruction overall. Calling runtime code can expose guest memory via the Context, so assigning unconditional noalias attributes to both pointers would require a stronger contract.

The x86-64 build forwards selected target features to opt and llc and includes them in the object cache key. It uses ordered SSE lowering and guarded conversion intrinsics where appropriate. The x86 byte-load workaround protects live AH. The target-independent module retains portable fallbacks. The improvements above are passes on tc's guest IR and transformations during LLVM emission, with no external LLVM plugin required.

`TC_IR_PE_FLAGS=abi` is an optional translation-time setting. It clears outgoing flags on ordinary PE calls and returns, following the assumption used by Rust code generation. The default preserves them. A hand-written routine may communicate a result through carry. On call_dispatch the optional setting left final flags at zero versus four by default. It retired 3.739 billion instructions. Quake III retired 118.689 billion with the setting, still 2.4% above the Rust reference. Use the default for code that relies on flags across calls.

The largest remaining opportunity is a proof of which outgoing values can be observed after each call, including redirected returns, dispatch, interrupts, faults and resumed entries. A fast path could keep live guest values in SSA and materialize the full state on exceptional paths. This requires coordinated caller and callee changes, plus invalidation of cached callers when a callee summary changes. The full LLVM test-suite performance run remains gated on the four workloads still behind Rust.
