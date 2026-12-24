# Cycle evidence at 43376d971

This is the inventory for the original workload set. The [expanded baseline](../43376d971-expanded/report.md) supersedes its scores and uses a different Quake III executable.

## Which causes recur?

The [per-program inventory](opportunities.tsv) assigns one leading hypothesis to each slower program. Multiply the positive excess over VC 7.1 by the sampled share and workload weight. Divide each result by the reference cycles and multiply by 100/167 to express the impact on this set's arithmetic mean in percentage points. These estimates prioritize investigation. Only an isolated measurement can establish the cost recoverable by a change.

| Candidate cause | Ranked rows | Weighted billion cycles exposed | AM points |
|---|---:|---:|---:|
| Address induction and alias barriers | 13 | 87.130 | 1.678 |
| Indirect calls and state copies | 5 | 1.330 | 0.936 |
| Recursion and return checks | 6 | 0.184 | 0.880 |
| Heap and library adapters | 7 | 1.338 | 0.849 |
| Checked floating point and conversions | 6 | 1.664 | 0.789 |
| Indexed loads and branching | 7 | 1.693 | 0.571 |
| Guest CRT formatting | 3 | 0.087 | 0.292 |

The ranking excludes 14 short cases, four unresolved samples, the unmatched assembly replay and a Quake C kernel that was already ahead of the original. A long program can dominate the raw cycles while a short one has the same weight in the mean. Engines receive weight 20.

The [63 suite profiles](profiles.tsv) and [engine profiles](engine-profiles.tsv) use user-cycle samples from a separate local CPU 6 run after warmup. Repeated short cases can still have too few samples. Each selected tc body was optimized with the LLVM 21 module pipeline. The nearest Clang 21 body uses O3 with contraction disabled. Static IR counts include 32-to-64-bit extensions, guest and CPU address calculations, memory operations and calls. Machine-code counts use the body up to the next symbol. Inlining, split regions and CRT substitutions limit comparisons of function lengths. The compile seconds, maximum process KiB and text bytes cover one tc module or one Clang source unit. Their scopes differ.

- Richards spent 95.3% in the scheduler. The translated body has 158 zero extensions, 147 guest address calculations and seven runtime calls. The translated, VC and Clang symbols have 1,715, 88 and 68 instructions respectively. Dispatch and state synchronization are candidates for isolation.
- Large-ray spent 46.2% in the group intersection routine. Repeated copies cross the CPU boundary. The separate MOVSD helper accounted for another 19.2% of this short sample.
- Perlin noise spent 71.7% in a body with 71 extensions and 68 guest address calculations. Its translated, VC and Clang symbols have 1,155, 349 and 388 instructions. The translated addressing overhead compounds the missed source optimizations.
- Permute spent 79.5% in a recursive body with 387 translated instructions versus 39 VC and 40 Clang. Gram-Schmidt spent 34.6% in output formatting, so that sample provides weak evidence for optimizing the numerical loop.

## Checking the estimates against paired trials

The [raw pairs](engine-pairs.tsv) start at 1. Exclude pair 1 as warmup. Apply the measured relative cycle reduction to the baseline program's cycles and weight to estimate recoverable cycles. These separate experiments can overlap. Do not add the estimates.

| Revision | Change | Warm pairs | AM / GM | Estimated weighted Gcycles saved |
|---|---|---:|---:|---:|
| b93fb72e2 | Reuse checked frame addresses | 4 | 0.989429 / 0.989421 | 15.21 |
| 3959dc3dd | Shorter stream bounds checks | 4 | 0.996077 / 0.996077 | 5.64 |
| 6c5e0462a | Rebuild an index on recovery | 5 | 0.993253 / 0.993253 | 9.70 |
| 383af5c51 | Reuse earlier spill alias checks | 12 | 0.997201 / 0.997199 | 0.15 |

### Matched kernel checks

Doom 3 SIMD's LDLT function accounted for 27.18% of the local sample. The [isolated kernel](ldlt.tsv) matched all 16,640 output bytes. Over 31 warm pairs its LDLT phase took 1.59201× AM / 1.59198× GM against Clang and 1.66983× / 1.66978× against the original. Clang and tc both have four sums, eight terms, packed double pairs and three ordered horizontal additions. Neither contracts or reassociates. Removing alias scopes cost 4.1%, and extra unrolling cost 1.7%. Disabling Clang vectorization cost 39.5%. Reusing one dominated frame-address proof reduced measured general-register spill accesses in the fixture from 7,135 to 5,282. Clang had 151. The [object builds](ldlt-builds.tsv) record compile time, peak memory and text size.

In Quake III the original collision kernel at 406af0 accounted for 4.92% of cycles. Matched hits, misses and inside cases took 1.43442 / 1.43441, 3.04326 / 3.04310 and 1.48899 / 1.48890 AM / GM versus double-evaluation Clang. The Quake C span renderer accounted for about 21–23%. A noisy mixed-span trial measured 0.95665 / 0.94596 against the original and 1.56227 / 1.53344 against Clang. That is an example where tc recovered part of an optimization missed by the old compiler while leaving a gap to Clang.
