# What changed in the hot loops

The largest Quake III gain comes from the benchmark driver. The linker map places `q3b_hashframe` at guest `413c00`. After each timed frame, the driver hashes entity and player state. This work is part of the measured replay. A game that omits that verification would see a different speedup.

## Quake III

* In main Rust at `68974e5c7`, the optimized direct-call form of `413c00` reads six bytes and carries a chain of XORs and multiplies by 16,777,619. The x86-64 loop at `95dae4` still has six dependent `imul` instructions. The original tc loop has the same dependency.
* A diagnostic run found 407,599,905 all-zero groups among 452,984,832 groups of six bytes. When all operands are zero, the low 32 bits of the chain are the accumulator times the product of its constants. The shortcut tests values already read and keeps the full arithmetic for mixed groups. It applies to long read-only loops with five to eight stages. The reported speedup depends on the input.
* The branch matters more than instruction count. Shortening the dependent chain in `fb0819f96` saved 18.6% of warm cycles while reducing instructions by 1.0%. Packing the first four consecutive byte values in `ed5344645` saved another 1.34% of cycles relative to the first version. The integer zero test is independent of byte order.
* The separate change in `2dd4bef46` avoids reloading two individually written registers as a wider pair. In five warm pairs, median blocked store forwards fell from 34.60 million to 16.95 million. The cycle reduction was just 0.4%. This counter alone is a poor predictor of elapsed work.

### How much of the replay is verification?

The [X1 samples](quake-verification.tsv) separate the frame checker from the rest of the unmodified 20,000-frame replay. The checker accounts for about 8.28 billion of the 8.42 billion cycles saved between the two tc builds. The rest of the replay still takes about 69% more cycles than the VC 7.1 executable under Wine.

| Build | Total Gcycles | Checker Gcycles | Outside Gcycles | `fb0819f96` / build total AM / GM | Outside AM / GM |
|---|---:|---:|---:|---:|---:|
| tc `fb0819f96` | 35.52 | 2.95 | 32.57 | 1 / 1 | 1 / 1 |
| tc `01fca2ff3` | 43.93 | 11.24 | 32.70 | 0.80864 / 0.80864 | 0.99610 / 0.99610 |
| Rust `68974e5c7` | 54.06 | 11.24 | 42.82 | 0.65717 / 0.65717 | 0.76060 / 0.76059 |
| VC 7.1 | 30.45 | 11.21 | 19.26 | 1.16665 / 1.16665 | 1.69198 / 1.69198 |

Each column of cycles uses independent medians. Ratios pair the four warm rounds, rotating the order on CPU 3 and discarding round zero. All 20 checkpoints matched on every run, ending at hash `51e5c657`. The counter records total user cycles. A simultaneous `perf record` sampled user cycles every 470,387 + 258 × round events. The checker share is the sum of periods in the translated `413c00` symbols or original guest interval `[413c00, 413e92)` divided by all sampled periods. Multiply total cycles by one minus this share to estimate cycles outside the checker.

Sampling can attribute work to nearby instructions. The residual includes the driver, startup and runtime, and cannot predict frame rate with verification disabled. The weighted comparison still uses the full replay.

## Other workloads

* In Doom 3 SIMD, `42c810` and `42bb40` finish dot products with a variable number of terms. Checking the remaining address range before dispatch makes constant offsets visible to LLVM. Copying at most eight terms into the suffix arms permits packed loads and arithmetic while preserving accumulation order. The two hot text sections grew by 37 bytes in total. The tests cover NaNs in either input. As before, two distinct simultaneous NaNs can produce a different payload from the interpreter in nearest mode.
* Quake C converts an x87 value into two integer words. Recognizing the carry chain and high-word reload allows a host truncating conversion. The next change joins the two stores where alignment is proven. The ordinary conversion and memory paths remain available.
* In Stanford Permute, a separate recursive base return with unused arithmetic flags can resume a matching parent without searching the common unwind path. Mismatched return addresses still unwind. A further experiment forwarded the first pushed argument. LLVM already converted that load to a PHI in the hot loop, so the explicit forwarding was dropped.
* In GESUMMV and MVT, the x87 loop guard proves a register divisor safe before entering a copy with a cheaper integer remainder. This proof excludes guest memory divisors. In 29 X1 pairs against main Rust, startup-adjusted cycle AM / GM were 0.95085 / 0.92557 for GESUMMV and 0.88420 / 0.88087 for MVT. GESUMMV was particularly sensitive to startup subtraction.

## How to read the tables

Each [warm pair](hot-loop-pairs.tsv) is one output-checked run of each variant on CPU 3 of the X1. The first run is discarded. For each pair divide the candidate count by its control, then calculate the arithmetic and geometric means of those ratios. SD is the population standard deviation of the cycle ratios. Lower ratios are faster. The tables include startup. The [release scores](../tcir-gaps.md) instead subtract startup and weight each engine tenfold.

These isolated comparisons use different baselines. Some relink only the affected objects. The change column identifies the implementation corresponding to the trial. For Quake assembly, `THESEUS_X87_PC` is unset and all 973 hashes must match the [53-bit reference](asm-precision.md). Its output differs from main Rust.

## Engine comparisons

| Change | Program | Control | Pairs | Cycles AM / GM | Cycle SD | Instructions AM / GM |
|---|---|---|---:|---:|---:|---:|
| c5811ced9 | qbench_asm | prior IR | 9 | 0.99592 / 0.99592 | 0.0016 | 0.99167 / 0.99167 |
| 0cd8dbfdf | d3simd | prior IR | 4 | 0.99382 / 0.99381 | 0.0013 | 0.99334 / 0.99334 |
| 27f2a231b | qbench_asm | prior IR | 7 | 0.98367 / 0.98365 | 0.0061 | 1.00677 / 1.00677 |
| 4eb6736dd | d3simd | prior IR | 3 | 0.99383 / 0.99383 | 0.0017 | 0.99343 / 0.99343 |
| 246818def | d3simd | prior IR | 3 | 0.97951 / 0.97951 | 0.0010 | 0.98419 / 0.98419 |
| 20fffe03a+53f2fc25c | qbench | prior IR | 9 | 0.95962 / 0.95961 | 0.0053 | 0.96998 / 0.96998 |
| 1851fdec0 | qbench | prior IR | 8 | 0.99216 / 0.99213 | 0.0068 | 0.99030 / 0.99030 |
| 2dd4bef46 | q3 | prior IR | 5 | 0.99604 / 0.99603 | 0.0018 | 0.99982 / 0.99982 |
| 8eef9fbc1 | q3 | prior IR | 5 | 0.99829 / 0.99829 | 0.0017 | 0.99372 / 0.99372 |
| d24161865 | qbench_asm | prior IR | 8 | 0.99192 / 0.99191 | 0.0017 | 0.98959 / 0.98959 |
| fb0819f96 | q3 | prior IR | 5 | 0.81388 / 0.81388 | 0.0034 | 0.99017 / 0.99017 |
| ed5344645 | q3 | prior IR | 5 | 0.98663 / 0.98663 | 0.0041 | 0.96552 / 0.96552 |

## SingleSource comparisons

| Change | Program | Control | Pairs | Cycles AM / GM | Cycle SD | Instructions AM / GM |
|---|---|---|---:|---:|---:|---:|
| 1660f558a | Stanford__FloatMM | prior IR | 15 | 0.92093 / 0.92015 | 0.0394 | 0.90077 / 0.90077 |
| 1660f558a | Stanford__RealMM | prior IR | 15 | 0.97460 / 0.97452 | 0.0126 | 0.94705 / 0.94705 |
| 44cfcbb98 | Shootout__methcall | prior IR | 18 | 0.91627 / 0.91627 | 0.0021 | 0.92367 / 0.92367 |
| 44cfcbb98 | Shootout-C++__methcall | prior IR | 13 | 0.88914 / 0.88866 | 0.0282 | 0.92663 / 0.92663 |
| 5b7ff5827 | Polybench__gesummv | prior IR | 29 | 0.93571 / 0.93567 | 0.0085 | 0.77681 / 0.77681 |
| 5b7ff5827 | Polybench__mvt | prior IR | 29 | 0.95529 / 0.95495 | 0.0265 | 0.84226 / 0.84226 |
| 44257bddf | Dhrystone__fldry | prior IR | 15 | 0.97354 / 0.97350 | 0.0089 | 0.97753 / 0.97753 |
| 7b83a9704 | Misc__perlin | prior IR | 13 | 0.91681 / 0.91672 | 0.0128 | 0.86281 / 0.86281 |
| 358f3147d | Stanford__Perm | prior IR | 25 | 0.94816 / 0.94815 | 0.0010 | 0.94978 / 0.94978 |
| 5b7ff5827 | Polybench__gesummv | main Rust | 29 | 0.98214 / 0.98028 | 0.0559 | 0.89796 / 0.89796 |
| 5b7ff5827 | Polybench__mvt | main Rust | 29 | 0.97319 / 0.97308 | 0.0143 | 0.92830 / 0.92830 |
| 358f3147d | Stanford__Perm | main Rust | 15 | 0.45939 / 0.45939 | 0.0008 | 0.56962 / 0.56962 |
