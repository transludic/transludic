# Measuring tc LLVM against Rust and native code

For newer results, see the [weighted cycle rankings](tcir-gaps.md),
[Quake III calling-convention experiments](tcir-direct-calls.md) and
[audit of conditional and archived optimizations](tcir-optimization-audit.md).

The [MIR and LLVM follow-up](tcir-mir.md) isolates the cost of Rust inlining,
x87 stack handling and flag packing in selected hot functions. The full
survey below predates those experiments.

The LLVM backend used **12.3% fewer whole-process cycles than tc Rust** on the geometric mean of 132 programs. It won 44 of them. The median program cost 3.0% more than Rust, and 23 programs cost over 10% more. Two standalone Fibonacci programs account for most of the geometric mean advantage. Excluding both gives **0.986× Rust**.

The **VC 7.1 target remains open**. The translated programs beat the original executables when Wine startup is included. Subtracting an empty program leaves the translations 16.3% slower. Clang remains faster on both measures.

## LLVM test-suite results

Every ratio divides tc LLVM user-mode cycles by the comparison build's cycles. Lower is better. Each program has equal weight. These are geometric means of per-program ratios, calculated from [the measured medians](tcir-suite.tsv).

| Programs | Count | LLVM / Clang | LLVM / VC 7.1 | LLVM / Rust |
|---|---:|---:|---:|---:|
| All, whole process | 132 | 2.384 | 0.679 | 0.877 |
| All with positive counts after startup subtraction | 131 | 1.810 | 1.163 | 0.842 |
| Same normalized output in Clang and VC 7.1, whole process | 108 | 2.361 | 0.681 | 0.862 |
| Same output, startup subtracted | 107 | 1.811 | 1.129 | 0.822 |
| Exclude adaptive flops and shimmed partialsums, whole process | 130 | 2.375 | 0.671 | 0.876 |
| Exclude standalone Fibonacci, whole process | 130 | 2.650 | 0.745 | 0.986 |
| Exclude standalone Fibonacci, startup subtracted | 129 | 2.102 | 1.351 | 0.993 |
| Both native builds retire at least 100M instructions, whole process | 64 | 1.575 | 0.904 | 0.756 |
| Same long programs, startup subtracted | 64 | 1.422 | 0.844 | 0.688 |

The empty program cost 0.279M cycles with Clang, 2.506M with LLVM, 2.470M with Rust and 12.511M under Wine. Subtraction estimates work beyond startup. It is unreliable for very short programs. The VC 7.1 median for `Shootout__nestedloop` was 53,356 cycles below its empty control. The adjusted table drops this program from all columns. With all 132 positive pairs against Clang and Rust individually, the adjusted means are 1.830× and 0.843× respectively.

Two effects pull the mean in opposite directions.

* Clang 21 at `-O3` eliminated the repeated allocation and destruction loops in both C and C++ `objinst`. Its optimized main retains the small demonstration allocations. tc must preserve guest allocator effects, failure handling and callbacks. LLVM / Clang was 29,969× for C and 1,039× for C++. Removing just those two programs gives 2.115× Clang overall.
* tc recognizes a bounded recurrence and computes it in linear time while rebuilding the guest stack image. Clang retained the expensive recursion in `Shootout__fib2` and `Shootout-C++__fibo`. Removing both standalone Fibonacci and both object allocation tests gives 2.352× Clang and 0.984× Rust over the remaining 128.

Retired instructions tell a different story. Across the 132 full runs the ratios are 3.136× Clang, 1.060× VC 7.1 and 0.885× Rust. An instruction reduction can lose cycles through dependency chains, branch behavior or register pressure.

### How repeatable are small gaps?

The [eight-pair follow-up](tcir-pairs.tsv) covers 81 programs initially within 10% of Rust and under 4.5 billion cycles for each build, excluding adaptive flops and partialsums. Each row reports the median, minimum and maximum of eight individual LLVM/Rust ratios and the number of pairs won. Each build ran first four times. Rust won all eight pairs on 46 programs. LLVM won all eight on 11. Treat the others individually. For example, Stepanov abstraction split four to four with a 0.999 median. Floyd–Warshall lost all eight with a 1.072 median despite executing fewer instructions than Rust.

## Where the time goes

| Program | LLVM / Clang | LLVM / VC 7.1 | LLVM / Rust |
|---|---:|---:|---:|
| Adobe functionobjects | 2.068 | 1.351 | 0.943 |
| Adobe loop_unroll | 3.761 | 1.459 | 0.941 |
| Adobe simple_types_loop_invariant | 2.245 | 1.218 | 0.999 |
| Adobe stepanov_abstraction | 1.205 | 0.466 | 1.002 |
| Adobe stepanov_vector | 1.038 | 0.992 | 0.994 |
| BenchmarkGame Large-fasta | 1.653 | 1.000 | 0.893 |
| BenchmarkGame n-body | 1.429 | 0.706 | 0.847 |
| BenchmarkGame puzzle | 1.633 | 0.609 | 0.712 |
| BenchmarkGame recursive | 0.936 | 0.813 | 0.344 |
| Shootout C++ methcall | 2.456 | 2.073 | 0.782 |
| Shootout C methcall | 2.815 | 2.701 | 0.861 |
| Shootout C++ sieve | 1.401 | 1.178 | 1.048 |

The largest remaining cycle ratios against Rust are C++ moments (1.47), Stanford Queens (1.39), Richards (1.37), Whetstone (1.35), C++ hash2 (1.33) and C++ Ackermann (1.32). These workloads have different causes.

* **Calls and flags.** The first LLVM version of dispatch at `0x403720` retained eight parity population counts and three opaque calls. Rust removed all eight counts. tc now checks candidate targets against the dispatch cache, invalidates positive checks around calls that can rebind functions, and reconstructs flags on rejected calls. A probe compared all 16 MiB of guest memory. In C++ methcall, the old LLVM loop used 26.14B instructions. Recognizing callbacks installed in object fields reduced that to 17.34B. Forwarding registers privately and moving flag packing to the cold paths reduced it to 11.50B. Both objinst variants increased about 1.2% in instructions. Their cycles changed by less than 0.1%.
* **Indirect scheduling.** In Richards, masking dead flags on known jump-table edges reduced the full run from 1.895B to 1.649B instructions. The scheduler reads a callback installed by another function. Several callbacks make nested calls. Dispatch and generated wrappers still account for about a quarter of local instruction samples. Promoting those calls needs binding checks and a path that preserves guest state on re-entry.
* **Division.** The first attempt to defer flag packing on C++ sieve still executed the expression in the loop. LLVM merged it through a PHI with flags reloaded after a divide exception. Only when every consumer masks the arithmetic bits may the normal incoming value omit them. Carry the original comparison operand through a PHI, supply the full flags at the fault, and honor the handler's changes on resume. This cut 864M cycles to 658M. Rust took 628M.
* **Integer loops.** In Floyd–Warshall, entry dispatch hid a conditional minimum. Splitting the primary path restored SIMD generation. Overlapping matrix ranges often select the scalar fallback, so unrolling that path mattered. Instructions fell from 200M to 132M against Rust's 141M. On the pinned host 39.90M cycles still exceeded Rust's 37.27M. Nussinov fell from 17.2M to 14.4M cycles against 12.9M.
* **Floating-point loops.** A possible divide error elsewhere in a function used to prevent hoisting repeated TOP and control checks. A balanced local loop can check on entry and retain only the last writes to stale x87 slots. Checking wraparound once per positive-stride stream reduced the LU inner path from 41 to 22 x86 instructions per four elements. Rust emitted 29. The whole-program repeat still cost 2.4% more cycles. GEMM has a live x87 operand. Clang uses packed multiplication where tc still has to account for potentially overlapping guest matrices.
* **Recursion.** A sole direct self-call in a scalar function gives every pending frame the same continuation. The generated loop checks depth and interrupts at every call, retains guest pushes and handles redirected returns. BenchmarkGame recursive fell from 8.16B to 3.08B cycles. C Ackermann fell to 19.5M against Clang's 28.4M. C++ Ackermann has multiple continuations and still uses real calls. Collapsing them requires tracking which return PC belongs to each pending frame.

## What the n-body comparison can establish

The five-million-step program printed `-0.169075164` and `-0.169083134`. Whole-program LLVM needed 1.843B cycles, Clang 1.289B, the PE 2.610B and Rust 2.175B. Both the C source and tc use binary64 arithmetic here.

An isolated experiment called the update at `0x401000` one million times per measurement, taking the median of eleven samples on CPU 4. The C control preserved the guest evaluation order. Checks covered all 280 bytes of body data and, for the full-state variants, the CPU and guest stack image.

| Implementation | Median cycles per call |
|---|---:|
| Clang, ordered C | 292.15 |
| Same C with vectorizers disabled | 345.54 |
| Read guest arguments | 303.82 |
| Also write guest CPU, stack and stale x87 slots | 328.77 |
| Also check entry, TOP, control, bounds and disjoint ranges | 328.77 |
| tc guarded lowering | 343.34 |
| C specialized to five bodies with the checks | 253.44 |
| C specialized to five bodies without guest state | 237.84 |

The guarded C version gives an attainable comparison point for this input. It aborts on a failed precondition. Shipping it requires a correct fallback for other inputs. A five-body trial in the translated IR reduced instructions by only about 5%. Register allocation, rounding order, aliasing and stale-slot writes all matter. No single ratio is a universal lower bound on translation cost.

## Full engines and call kernels

The complete engine runs compare the final LLVM build at `aca94ed6f` with the corresponding tc Rust build and the original 32-bit PE under Wine. Values are medians of [the recorded samples](tcir-engines.tsv) in billions of user cycles. All three versions ran on CPU 2. The two call kernels used CPU 4 and seven alternating rounds. Each engine build ran three times. Q3 also has a separate six-pair check below.

| Workload | LLVM | Rust | PE | LLVM / Rust | LLVM / PE |
|---|---:|---:|---:|---:|---:|
| Quake III | 56.088 | 55.485 | 30.291 | 1.011 | 1.852 |
| Quake C | 3.975 | 5.062 | 2.233 | 0.785 | 1.780 |
| Quake assembly | 6.578 | 8.969 | 1.644 | 0.733 | 4.001 |
| Doom 3 SIMD | 96.937 | 219.526 | 56.862 | 0.442 | 1.705 |
| call_dispatch | 2.228 | 2.802 | 1.541 | 0.795 | 1.446 |
| call_fib | 0.062 | 2.013 | 1.180 | 0.031 | 0.052 |

Rust uses the supplied `c1b7c295a` controls except for Quake assembly. That row uses the frame-matched `0e4bcdce6` Rust translation. The other Rust build had different PC24 handling and failed the frame comparison.

* **Quake III** ran 20,000 frames on oa_dm4 with eight clients. The final hash was `51e5c657`, with 506 frags and travel of 4,073,777. Guarded promotion of the entity comparator saved 1.215B instructions in a matched build. The comparator can call an error routine. Its cache entry must be checked on every call, and a nested call can invalidate an earlier target check. LLVM retired 110.78B instructions against 115.95B for Rust. Rust won all six additional alternating pairs. The median LLVM/Rust cycle ratio was 1.010, ranging from 1.007 to 1.014.
* **Quake C** matched the original hash `d044ac99` and all 973 frames of demo1.
* **Quake assembly** has a pre-existing rendering discrepancy. Both translations match each other across all 973 frames with hash `2914bb6c`. The original PE has hash `7b43861c` and differs on 140 frames, 826 through 965. The difference was isolated to vertically positioned centered text. Treat this timing as diagnostic.
* **Doom 3 SIMD** reported 2,284 successes and zero failures with table `a1a376cf` and results `13802140`.
* **Call kernels** returned `01c273526c867fd7` for dispatch and `cd94bf3eaac46ad2` for Fibonacci in every run.

### Clang comparisons inside the engines

The full PE runs lack equivalent whole-engine Clang controls. Earlier isolated measurements used real engine functions from `7390fe330` against Clang 18.1.3 at `-O3 -ffp-contract=off -ffp-eval-method=double`. Five interleaved runs on logical CPU 2 of a shared i9-13900H included a repeated-call driver. The ratios measure individual kernels and have more timing noise than the full runs.

| Kernel | LLVM / Clang cycles |
|---|---:|
| Doom 3, 31×31 triangular solve / transposed solve / LDLT | 1.46 / 1.36 / 1.91 |
| Quake III brush trace, hit / miss / inside | 1.89 / 3.18 / 1.86 |
| Quake C, short / medium / long texture spans | 3.47 / 3.19 / 3.23 |

The probes matched the PE outputs. In the Quake C source control, retaining z as double matched the PE's x87 evaluation order. A straight source build differed in two bytes on long spans. There is no C equivalent of the Quake assembly projection. Source-level vectorization depends on array structure, alignment and independence that must be proved again for guest byte addresses. Quake III also spends significant time in a serial state checksum, callbacks and recursive walks. Address and flag simplification only cover part of this cost.

## Reproducing and interpreting the survey

The inventory is `SingleSource/Benchmarks` from llvm-test-suite at `95bd44e2419211961568c2df158db7c40f015595`, small workloads. The 132 runnable programs comprise 94 C and 38 C++ sources. Of 142 catalogued programs, ten lacked a usable comparison executable. These were spectral-norm, spirit, Large-sphereflake, aarch64-init-cpu-features, evalloop, lowercase, mandel, mandel-2, correlation and smallpt. MultiSource and external suites are outside this survey.

* VC 7.1 used `cl /O2 /G6` with static libc, compatibility headers and C++ exception and RTTI flags where needed. The original 32-bit PE ran under Wine 12 with services warmed. Both tc backends translated the same PE.
* Clang and Clang++ 21.1.8 compiled the original sources for x86-64 Linux with `-O3 -ffp-contract=off -DSMALL_PROBLEM_SIZE`, program-specific defines, includes and `-lm`. PolyBench used `SMALL_DATASET` and array dumps. There was no fast math or host-specific `-march`.
* Rust is the archived tc Rust-source translation at `68974e5c7`. Some older Rust builds use different x87 control-word handling. These comparisons measure the supplied binaries and include runtime differences.
* LLVM used `TC_IR=all`, default flag behavior, f64 x87, guest precision and rounding checks, LLVM 21 `opt -O2` and `llc -O2`, and release linking. tc still uses wrappers and fallbacks where lowering is unavailable. The survey combines 96 builds from the initial sweep at `c2bee4f2a` with 36 updated builds. The last TSV column identifies the corresponding change on this branch, including changes tested first in parallel worktrees. Profiling, code comparison and validation determined which programs to rebuild. The survey is a series of measurements, so small changes cannot be attributed to a single revision.
* All four modes ran on an i7-10850H with `taskset -c 4 perf stat --no-scale -e instructions:u,cycles:u`. Per-process counters include descendants and startup. Three rounds rotated execution order. Changed binaries were remeasured against unchanged controls. Each cell is the median of its own three runs. The startup row pools 33 empty-main samples per mode. To recompute a mean, divide each LLVM median by its comparator, average the logarithms and exponentiate. For the adjusted mean first subtract each column's startup median and keep rows with all four differences positive.
* All 1,584 program samples passed the output and exit-status checks. LLVM and Rust were compared against the PE oracle. Normalization covers CRLF, harness diagnostics and guest stderr merged into stdout. Deriche drops only an identical suffix after each complete 2,048-byte row. Richards intentionally exits with 1. Clang passed 99 text, 31 hash and two tolerance checks. Clang and the PE agreed exactly after normalization for 108 programs. The others include formatting, precision and compatibility differences. `Misc__flops` adapts to elapsed time and permits signed zero in its printed result. The VC vector shim in `BenchmarkGame__partialsums` changes the work. The sensitivity rows above exclude those two together.
* The engine and call-kernel comparisons have different inputs and reference builds. They are outside the 132-program means.

## What the optimizer can prove

LLVM sees an external call between many guest functions. The source backend can inline runtime code and get pointer attributes from Rust references. tc can see guest targets, call boundaries, flags, x87 stack depth and resume paths before emitting LLVM. Those facts enable more precise checks. A blanket `noalias` promise for guest memory and the Context would be unsafe because helpers can follow a pointer to the memory.

The largest opportunities for solver-assisted optimization are the guards. [ODeSSy](https://arxiv.org/abs/2611.17737) proves checks unreachable or finds a loop-invariant condition for a fast copy. A tc version has to account for guest wraparound, resumable faults, aliases and interrupt visibility. [Minotaur](https://arxiv.org/abs/2306.00229) searches for cheaper equivalent short SIMD expressions. Candidate areas include mask formation, shuffles and packed conversions in Doom 3. It relies on other passes to expose the vector operations. Neither research tool was used to generate the timed binaries.

Run `z3 doc/tcir-guards.smt2` for two independent checks of the rules used here.

1. The masked IDIV continuation cannot distinguish an incoming word with its arithmetic bits cleared if every consumer also discards those bits. Asking for a differing result is unsatisfiable. Allowing a use of carry yields a counterexample. The handler receives the complete state in both cases.
2. The address check biases the starting offset by the lowest displacement, including zero in the span. It then bounds the last offset plus the span width. For any advance from zero through the last iteration, a wrapped address is impossible under that guard. The product is bounded by `(2^32 - 1) * (2^31 - 1)` and its sum with the starting offset fits in 64 bits. This proves address arithmetic, leaving the memory effects in program order.

These models cover the stated algebraic conditions. The translator checks the matching operands and control flow, and differential execution tests exercise the code generator, including failures of the guards.

### Code-generation choices

* The default remains `opt -O2` and `llc -O2`. Global O3, extra GVN hoisting, flattening, interchange and loop versioning for LICM did not consistently improve the sampled workloads. Alignment, pointer validity and dereferenceability hints left 11 of 13 sampled assembly bodies identical and saved one static instruction overall. Targeted scalar fallback unrolling and guard hoisting were useful.
* x86-64 feature flags are forwarded to both LLVM stages and included in the object cache key. Ordered SSE and guarded conversion intrinsics retain guest behavior. The byte-load workaround protects live AH. Portable modules keep the fallback implementations. The wasm32 math probe resolved sin, cos, tan, atan2 and asin with the linked Rust runtime and ran in Node without external math imports.
* The optional `TC_IR_PE_FLAGS=abi` mode assumes ordinary PE calls and returns do not communicate arithmetic flags. A dispatch probe ended with flags zero instead of four under that setting. The performance survey uses the default.
* Outlined x87 helpers use the default calling convention and `noinline cold`. Arguments use unique LLVM parameter names and the branch-weight node is emitted only on use. Bug 2859's recursive comparison case rechecks TOP after a self-call. The caller now leaves 3.0 in slot 6 and the callee's 4.0 in slot 7.

## Verification at the combined revision

* JIT passed 348 tests, tc passed 186 and runtime passed 130 with three ignored under `interp,x64`. The recursive TOP regression and guarded x87 loop test passed. The final run also repeated the two subprocess tests whose earlier executable was replaced during a concurrent build.
* Re-emitted the 132 programs, four engines and call kernels on the combined branch. LLVM 21 parsed and verified all 38,843 generated module files, including target-specific variants. Verification checks IR validity. The timings for programs that were not rerun come from earlier builds.
* Compiled representative C++ method-call and sieve, recursive, n-body, LU, Floyd–Warshall and Quake III modules to 35 objects across x86-64 Linux, i686 Linux, AArch64 Linux, AArch64 Darwin and wasm32. Execution measurements above are x86-64.
