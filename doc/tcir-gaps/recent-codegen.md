# What changed in hot translated functions

The fastest change here for a full engine was the four-lane conversion in Doom 3 SIMD. Across four warm pairs it used 0.96139× the previous cycles by both arithmetic and geometric mean. In Quake III, keeping a branch before the next tree load saved 1.42% with almost no change in instructions. In the same engine the packed return comparison cut instructions by 0.63% but did not give a measurable cycle improvement.

## From bitcode to instructions

* In Quake III’s `405a10`, main Rust uses a double subtraction, `fcmp uge` and an offset select. Clang 21 on i386 compares two floats directly. VC 7.1 branches before loading a child. In the translated loop, `SUBSD`, `UCOMISD`, `SETA` and `LEA` serialize the next load behind the floating-point comparison. Keeping the two loads on different successors allows a predicted branch to start the next load earlier. A similar branch hint in the Stepanov search, where a direction byte is also written, increased cycles. The rule excludes that store.
* Doom 3 SIMD’s `40ab30` and `40af10` construct floating-point arrays from signed counters. The scalar implementation converted a counter per element. A checked prefix now uses four lanes. It reads the original spilled value separately and keeps the last trips scalar to reproduce the integer flags and the popped x87 slots. The checks cover thread mode, overlap, bounds and alignment.
* Quake assembly spends much of the replay rounding toward zero or up. Short conversion sequences can share a TOP and rounding check because FST and FIST conversions do not depend on the arithmetic precision. Exposing up to 16 arithmetic operations in the second change lets LLVM forward slot values across short transforms. With both changes, the 11-pair cycle ratio against the original control is 0.96846 AM and 0.96845 GM. All 973 frames passed the [precision-specific check](asm-precision.md).
* In Whetstone’s `401080`, main Rust folded a loop-carried tuple initialized to 2, 1 and 3. Resume entries obscured these constants in tc. Checking the initial values and keeping the real backedge let LLVM eliminate six integer multiplications and two index calculations. A separate x87 change checks for a bit-identical, finite state in a pure countdown loop, then runs the last iteration to preserve observable state.
* The Stepanov container searches at `404a20` and `404960` kept forming the x87 status inside the loop. The Rust search uses a single scalar floating-point comparison. Tracing the upper half of EAX through partial writes lets LLVM defer packing status bits. A full register overwrite, a continuation or a poll prevents using this proof.
* The short packed divisions in `flops-7` needed shuffles to feed a chain of ordered subtractions. Increasing the minimum SLP tree size on matching x86-64 modules removed that cost. Raising both [LLVM optimization levels](optimization-levels.md) alone gave 1.00044 AM and 1.00043 GM in this test.
* In Perlin, the VC runtime tests reserved bit 6 after loading the x87 control word. Echoing the word it wrote disabled its own SSE2 implementation. The control-word fix in `2437e522f` changes which guest path runs. The comparison for `106ecdad6` below uses the same corrected behavior on both sides and isolates the packed variable shift.

## What the compiler could prove

* In `Misc__dt` at `401000`, main Rust’s optimized loop uses eight scalar divides. LLVM generated a vector version for the original tc module, but its checks compared different offsets of the same array across all trips. The ranges overlap, so the measured path still used eight DIVSD instructions. The translator now checks the two complete arrays and proves an indexed denominator equals the expected element. On the serial edge, LLVM’s SLP vectorizer combines adjacent divisions into four DIVPD instructions. Ten X1 pairs used 0.50144× prior IR cycles and 0.50129× main Rust cycles by both means.
* A separate local test of `401000` used the same executable and changed only the hot object. Relative to the original at O2, the original at O3 used 0.99978× cycles, the new IR at O2 used 0.50131×, and the new IR at O3 used 0.50092×. AM and GM agree to five decimals across nine warm pairs per variant. These local observations are separate from the X1 tables.
* In `Stanford__RealMM`, `401160` pushes arguments for `401090`. Widening the stack base before adding offsets hid the equivalence with the wrapping guest addresses used by those pushes. Matching the address expressions lets LLVM forward four of the five words. The last load remains because an output pointer can alias the last argument. Full unrolling helps the serial copy of this short double-precision loop. It slowed the corresponding single-precision `FloatMM` trial, so the hint excludes it.
* Main Rust’s `mandel-text` function at `401000` retains a PHI initialized to 20. In the translated code an outer countdown resets its only written slot before any read. Once a complete trip has run with unchanged live inputs, serial execution can run the last trip directly. That still computes the final CPU state. Changes to an input register, a live x87 slot, or the location of a store prevent this shortcut.
* In Doom 3 SIMD’s `42c810`, main Rust indexes physical x87 slots between products. The tc loop can advance the two arrays with a single byte offset after checking their full extent against a counter in guest memory. Moving the cold slot stores to a helper removes four lane reversals per trip. The two trials use successive controls. The final integration in `baa7ad749` permits unrelated jump-table exits and reproduced the measured function’s machine code byte for byte. The relinked binary passed all 2,284 checks.
* Quake III at `2be7fa6fd` used 0.82749× AM and 0.82748× GM main Rust cycles over five warm 20,000-frame pairs. The median blocked store forwards were 36.95 million versus 2.06 million. L1 instruction-cache misses were 1.160 billion versus 1.157 billion. The cache comparison is close. There is still a large difference in store forwarding. A separate candidate that reduced blocked forwards from 37.1 million to 29.8 million gave 0.99914× AM and 0.99913× GM cycles with a paired standard deviation of 0.004. That change remains out.

## Reading the measurements

The [paired samples](recent-pairs.tsv) are X1 user-mode hardware counts on CPU 3. Each round pairs one candidate with one control. The first round is discarded and output is checked. For each metric, divide the candidate count by the control count in the same round. The table gives the arithmetic and geometric means of these ratios and the population standard deviation of the cycle ratios. A value below one favors the candidate.

These are whole-program warm counts including startup. The [release sweeps](../tcir-gaps.md) separately subtract startup and weight each engine tenfold. The changes below were measured at different revisions, sometimes by relinking only the affected objects. A commit identifies the optimization being tested. The prior IR column refers to the corresponding control for that trial. Main Rust always denotes `68974e5c7`. No cross-program average is meaningful for these overlapping trials.

## Engine comparisons

| Change | Program | Control | Pairs | Cycles AM / GM | Cycle SD | Instructions AM / GM |
|---|---|---|---:|---:|---:|---:|
| f1d7d89fb | qbench | prior IR | 10 | 0.98983 / 0.98982 | 0.0050 | 0.98038 / 0.98038 |
| 063cb6f5a | qbench | prior IR | 10 | 0.99310 / 0.99309 | 0.0045 | 0.99311 / 0.99311 |
| 5f2c57e2a | qbench | prior IR | 10 | 0.98952 / 0.98951 | 0.0029 | 0.98473 / 0.98473 |
| 2ec8a0def | q3 | prior IR | 5 | 0.99258 / 0.99258 | 0.0029 | 0.99123 / 0.99123 |
| 2ec8a0def | qbench_asm | prior IR | 9 | 0.98791 / 0.98790 | 0.0035 | 0.99672 / 0.99672 |
| 0632a78bc | qbench | prior IR | 11 | 1.00004 / 1.00004 | 0.0022 | 0.99636 / 0.99636 |
| 0632a78bc | q3 | prior IR | 6 | 1.00141 / 1.00141 | 0.0037 | 0.99367 / 0.99367 |
| 3a3aa1edb | d3simd | prior IR | 4 | 0.96139 / 0.96139 | 0.0007 | 0.94911 / 0.94911 |
| b2a9cc157 | q3 | prior IR | 6 | 0.98582 / 0.98582 | 0.0015 | 0.99999 / 0.99999 |
| 25f231c12 | qbench_asm | prior IR | 11 | 0.98687 / 0.98685 | 0.0050 | 0.97628 / 0.97628 |
| 58a41e92f | qbench_asm | prior IR | 11 | 0.98137 / 0.98135 | 0.0050 | 0.98290 / 0.98290 |
| 36b174480 | q3 | prior IR | 5 | 0.99685 / 0.99684 | 0.0034 | 0.99050 / 0.99050 |
| 146db40c6 | q3 | prior IR | 5 | 0.99690 / 0.99690 | 0.0015 | 0.99499 / 0.99499 |
| df959e60f | q3 | prior IR | 5 | 0.99558 / 0.99558 | 0.0030 | 0.99468 / 0.99468 |
| 0ddf16488 | d3simd | prior IR | 4 | 0.98011 / 0.98010 | 0.0025 | 0.98576 / 0.98576 |
| 14456dfc7 | d3simd | prior IR | 3 | 0.99745 / 0.99745 | 0.0007 | 0.99594 / 0.99594 |

## SingleSource comparisons

| Change | Program | Control | Pairs | Cycles AM / GM | Cycle SD | Instructions AM / GM |
|---|---|---|---:|---:|---:|---:|
| dd6667db6 | Polybench__ludcmp | prior IR | 19 | 0.97590 / 0.97589 | 0.0032 | 0.91100 / 0.91100 |
| 0a7023cc1 | Misc__himenobmtxpa | prior IR | 13 | 0.90093 / 0.90090 | 0.0078 | 0.96059 / 0.96059 |
| 0a7023cc1 | Linpack__linpack-pc | prior IR | 14 | 1.00101 / 1.00100 | 0.0041 | 1.00000 / 1.00000 |
| 69e0585ed | Misc__ffbench | prior IR | 15 | 0.99046 / 0.99046 | 0.0024 | 0.97441 / 0.97441 |
| 106ecdad6 | Misc__perlin | prior IR | 10 | 0.84609 / 0.84607 | 0.0054 | 0.86099 / 0.86099 |
| 333cd7f6f | Misc__perlin | prior IR | 10 | 0.93667 / 0.93632 | 0.0260 | 0.98705 / 0.98705 |
| 440800ca6 | Misc__perlin | prior IR | 10 | 0.99066 / 0.99066 | 0.0030 | 0.97688 / 0.97688 |
| dade6df13 | Shootout-C++__ary3 | prior IR | 15 | 0.95312 / 0.95311 | 0.0032 | 0.65449 / 0.65449 |
| dade6df13 | Shootout__ary3 | prior IR | 15 | 0.94514 / 0.94513 | 0.0036 | 0.62852 / 0.62852 |
| f420e4fcd | Shootout-C++__random | prior IR | 15 | 0.85281 / 0.85281 | 0.0007 | 0.84224 / 0.84224 |
| f420e4fcd | Shootout__random | prior IR | 15 | 0.84595 / 0.84595 | 0.0001 | 0.88934 / 0.88934 |
| 2e615de55 | Shootout-C++__strcat | prior IR | 15 | 0.98000 / 0.98000 | 0.0011 | 0.97934 / 0.97934 |
| 0632a78bc | Shootout-C++__hash | prior IR | 17 | 0.98919 / 0.98916 | 0.0069 | 0.98710 / 0.98710 |
| 0632a78bc | Shootout-C++__lists1 | prior IR | 17 | 0.98917 / 0.98915 | 0.0050 | 0.99092 / 0.99092 |
| 0632a78bc | Shootout__hash | prior IR | 17 | 0.98323 / 0.98321 | 0.0055 | 0.98528 / 0.98528 |
| 9f24aa9b1 | Shootout-C++__hash | prior IR | 21 | 0.99611 / 0.99610 | 0.0053 | 0.99401 / 0.99401 |
| 9f24aa9b1 | Shootout-C++__lists1 | prior IR | 21 | 0.97841 / 0.97835 | 0.0113 | 0.98197 / 0.98197 |
| 00a9409f2 | Shootout-C++__lists1 | prior IR | 14 | 0.97816 / 0.97815 | 0.0055 | 0.98142 / 0.98142 |
| 1bb709363 | Misc__flops-7 | prior IR | 17 | 0.98242 / 0.98242 | 0.0006 | 0.98833 / 0.98833 |
| 6216fe7e3 | Misc__whetstone | prior IR | 20 | 0.95312 / 0.95310 | 0.0065 | 0.92282 / 0.92282 |
| 42840db1d | Misc__whetstone | prior IR | 17 | 0.72014 / 0.72009 | 0.0087 | 0.79238 / 0.79238 |
| e237d8005 | Misc-C++__stepanov_container | prior IR | 8 | 0.99516 / 0.99513 | 0.0078 | 0.99015 / 0.99015 |
| a2246b090 | Shootout-C++__strcat | prior IR | 19 | 0.97764 / 0.97762 | 0.0064 | 0.97890 / 0.97890 |
| 1984495a8 | Shootout-C++__hash | prior IR | 15 | 0.98752 / 0.98744 | 0.0125 | 0.97534 / 0.97534 |
| 1984495a8 | Shootout__hash | prior IR | 15 | 0.95355 / 0.95340 | 0.0167 | 0.96476 / 0.96476 |
| 87a2a7ce0 | Shootout-C++__lists1 | prior IR | 17 | 0.98977 / 0.98976 | 0.0047 | 0.98665 / 0.98665 |
| 87a2a7ce0 | Shootout__hash | prior IR | 17 | 0.99245 / 0.99243 | 0.0049 | 0.99050 / 0.99050 |
| b97f3d3c8 | Polybench__gramschmidt | prior IR | 20 | 0.95797 / 0.95795 | 0.0059 | 0.92388 / 0.92388 |
| 2be7fa6fd | Dhrystone__dry | prior IR | 16 | 0.77886 / 0.77886 | 0.0024 | 0.71471 / 0.71471 |
| 2be7fa6fd | Dhrystone__fldry | prior IR | 16 | 0.88882 / 0.88864 | 0.0183 | 0.86863 / 0.86863 |
| 48ba423b7 | Dhrystone__fldry | prior IR | 19 | 0.88531 / 0.88520 | 0.0142 | 0.91035 / 0.91035 |
| 5ff3ce9f8 | Dhrystone__dry | prior IR | 19 | 0.86131 / 0.86116 | 0.0159 | 0.92197 / 0.92197 |
| 5ff3ce9f8 | Dhrystone__fldry | prior IR | 19 | 0.96244 / 0.96235 | 0.0138 | 0.97646 / 0.97646 |
| 7e0ab0aad | Misc__dt | prior IR | 10 | 0.50144 / 0.50144 | 0.0004 | 0.70129 / 0.70129 |
| c950a7fff | Shootout__methcall | prior IR | 14 | 0.92247 / 0.92247 | 0.0001 | 0.90225 / 0.90225 |
| 394aa9c64 | Misc-C++__mandel-text | prior IR | 22 | 0.22897 / 0.22897 | 0.0007 | 0.28753 / 0.28753 |
| d6edea7eb | Stanford__RealMM | prior IR | 39 | 0.98894 / 0.98891 | 0.0071 | 0.99967 / 0.99967 |
| eeb5a9cb8 | Stanford__RealMM | prior IR | 36 | 0.99748 / 0.99744 | 0.0080 | 0.98208 / 0.98208 |
| 018855c47 | Shootout-C++__lists | prior IR | 17 | 0.97594 / 0.97593 | 0.0041 | 0.97882 / 0.97882 |
| 018855c47 | Shootout-C++__lists1 | prior IR | 17 | 0.98211 / 0.98209 | 0.0070 | 0.98060 / 0.98060 |
| ea574c458 | Shootout-C++__lists | prior IR | 16 | 0.98387 / 0.98386 | 0.0040 | 0.97838 / 0.97838 |
| ea574c458 | Shootout-C++__lists1 | prior IR | 16 | 0.97898 / 0.97894 | 0.0097 | 0.98037 / 0.98037 |

## Comparisons with main Rust

| Change | Program | Control | Pairs | Cycles AM / GM | Cycle SD | Instructions AM / GM |
|---|---|---|---:|---:|---:|---:|
| 440800ca6 | q3 | main Rust | 5 | 0.86281 / 0.86281 | 0.0021 | 0.79486 / 0.79486 |
| 440800ca6 | qbench | main Rust | 9 | 0.61278 / 0.61278 | 0.0019 | 0.59372 / 0.59372 |
| 2be7fa6fd | q3 | main Rust | 5 | 0.82749 / 0.82748 | 0.0029 | 0.76853 / 0.76853 |
| dd6667db6 | Polybench__ludcmp | main Rust | 17 | 0.98908 / 0.98907 | 0.0030 | 0.90530 / 0.90530 |
| 69e0585ed | Misc__ffbench | main Rust | 12 | 0.97722 / 0.97722 | 0.0029 | 0.93697 / 0.93697 |
| f420e4fcd | Shootout-C++__random | main Rust | 15 | 0.85384 / 0.85384 | 0.0005 | 0.91147 / 0.91147 |
| f420e4fcd | Shootout__random | main Rust | 15 | 0.84625 / 0.84625 | 0.0001 | 0.84286 / 0.84286 |
| 2e615de55 | Shootout-C++__strcat | main Rust | 11 | 0.88274 / 0.88274 | 0.0010 | 0.96962 / 0.96962 |
| 9f24aa9b1 | Shootout-C++__hash | main Rust | 12 | 0.90327 / 0.90325 | 0.0061 | 0.92867 / 0.92867 |
| 9f24aa9b1 | Shootout-C++__lists1 | main Rust | 12 | 0.89929 / 0.89927 | 0.0073 | 0.86259 / 0.86259 |
| 1bb709363 | Misc__flops-7 | main Rust | 24 | 0.98775 / 0.98775 | 0.0012 | 0.83679 / 0.83679 |
| 42840db1d | Misc__whetstone | main Rust | 20 | 0.73145 / 0.73135 | 0.0119 | 0.82004 / 0.82004 |
| a2246b090 | Shootout-C++__strcat | main Rust | 14 | 0.86922 / 0.86902 | 0.0190 | 0.94917 / 0.94917 |
| 1984495a8 | Shootout-C++__hash | main Rust | 11 | 0.89154 / 0.89153 | 0.0045 | 0.90648 / 0.90648 |
| 1984495a8 | Shootout__hash | main Rust | 11 | 0.82972 / 0.82971 | 0.0032 | 0.85521 / 0.85521 |
| b97f3d3c8 | Polybench__gramschmidt | main Rust | 18 | 0.76791 / 0.76789 | 0.0048 | 0.82692 / 0.82692 |
| 2be7fa6fd | Dhrystone__dry | main Rust | 14 | 0.59185 / 0.59181 | 0.0073 | 0.56266 / 0.56266 |
| 2be7fa6fd | Dhrystone__fldry | main Rust | 14 | 0.55889 / 0.55886 | 0.0056 | 0.56534 / 0.56534 |
| 48ba423b7 | Dhrystone__fldry | main Rust | 14 | 0.49454 / 0.49450 | 0.0057 | 0.51465 / 0.51465 |
| 5ff3ce9f8 | Dhrystone__dry | main Rust | 13 | 0.51562 / 0.51544 | 0.0136 | 0.51875 / 0.51875 |
| 5ff3ce9f8 | Dhrystone__fldry | main Rust | 13 | 0.53695 / 0.53690 | 0.0071 | 0.55203 / 0.55203 |
| 7e0ab0aad | Misc__dt | main Rust | 10 | 0.50129 / 0.50129 | 0.0000 | 0.63840 / 0.63840 |
| c950a7fff | Shootout__methcall | main Rust | 11 | 0.51447 / 0.51445 | 0.0036 | 0.60246 / 0.60246 |
| 394aa9c64 | Misc-C++__mandel-text | main Rust | 19 | 0.22060 / 0.22059 | 0.0021 | 0.21730 / 0.21730 |
| eeb5a9cb8 | Stanford__RealMM | main Rust | 34 | 0.98885 / 0.98881 | 0.0085 | 0.89334 / 0.89334 |
