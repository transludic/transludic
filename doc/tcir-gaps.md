# What drives the remaining cycle gaps?

## Eight additional programs and the Rust fallback audit

At the fixed translator revision `43376d971`, adding eight programs changes the weighted IR / VC 7.1 mean from **1.29207× AM / 1.16552× GM** to **1.30176× AM / 1.17734× GM**. The target remains 0.98× AM. The new inputs alone measured **1.00014× AM / 1.00013× GM** at `819b3269c` relative to `43376d971`. They show no group speedup. The [comparison report](tcir-gaps/bench-cats/report.md) separates suite growth from compiler changes.

The primary measurements cover the complete translated application. Five guest entries in four programs stayed in Rust mode. See the [fallback handoff](tcir-gaps/bench-cats/fallbacks.md), the [154-program inventory](tcir-gaps/bench-cats/coverage.tsv) and the [sensitivity check excluding those programs](tcir-gaps/bench-cats/all-lowered.tsv). Both comparisons include time in helpers, dispatch and memory management.

## Expanded baseline at 43376d971

The weighted VC 7.1 score is **1.29207× AM / 1.16552× GM**. The target is 0.98× AM. The same revision on the earlier set, with identical scoring and the new Quake III replay, scores **1.13639× / 1.05495×**. The difference measures the change in workload mix. Each engine counts 20 times, each string program three times, and each other suite program once.

| Reference | Earlier set AM / GM | Expanded AM / GM | Slower / matched | Strings alone AM / GM |
|---|---:|---:|---:|---:|
| VC 7.1 | 1.13639 / 1.05495 | 1.29207 / 1.16552 | 62 / 117 | 2.14317 / 2.00980 |
| Main Rust at `68974e5c7` | 0.69750 / 0.65832 | 0.73431 / 0.69323 | 4 / 117 | 0.95932 / 0.95063 |
| Clang 21 x86-64 | 2.19489 / 1.64196 | 2.45355 / 1.88425 | 71 / 93 | 3.25825 / 2.89142 |

Against Rust, the four individual losses are spiff (1.168×), trie (1.112×), lemon (1.014×) and agrep (1.008×). All four categories and every measured family beat main Rust on both means. The ten new programs all trail VC 7.1.

See the [category results and replay protocol](tcir-gaps/43376d971-expanded/report.md), [estimated opportunities](tcir-gaps/43376d971/analysis.md), [validation split](tcir-gaps/validation.md), [hot-loop comparisons](tcir-gaps/hot-loop-comparisons.md) and [individual trials](tcir-gaps/recent-codegen.md). Reproduce the new scores with `python3 doc/tcir-gaps/rank.py 43376d971-expanded`.

## Historical comparisons

The following reports use the original every-frame checksum and include five programs whose translations skip repeated work. They predate the addition of the ten string programs. Use `--historical` solely to reproduce these reports.

## Full sweep at 43376d971

The matched VC 7.1 arithmetic mean was **1.05780×**, above the **0.98×** target. The 107 suite programs above the VC cutoff averaged 0.97131× AM and 0.87711× GM. The three matched engines averaged 1.21202× AM and 1.21087× GM. Each engine counts 20 times. Meeting the target at unchanged suite scores would require the engines to average about 0.9955×.

| Reference | Matched, ≥1M cycles | Slower | AM / GM | All positive matched pairs | Slower | AM / GM |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main | 111 | 0 | 0.67930 / 0.63841 | 132 | 0 | 0.67706 / 0.57406 |
| VC 7.1 | 110 | 52 | 1.05780 / 0.98485 | 131 | 66 | 1.11274 / 0.92132 |
| Clang 21 | 86 | 62 | 2.10377 / 1.48391 | 106 | 72 | 1.94748 / 1.11548 |

| Engine | tc / main Rust | tc / VC 7.1 |
|---|---:|---:|
| Doom 3 SIMD | 0.33001 | 1.26407 |
| Quake C | 0.56469 | 1.23166 |
| Quake III | 0.64242 | 1.14033 |

The smallest Rust lead above the cutoff was 0.28% on Stepanov v1p2. Treat that as a tie at this precision. Startup subtraction makes short tests especially sensitive to noise. The right half of the first table includes those tests when both medians remain positive. Quake assembly's image differs, so its 2.39273× ratio to VC is excluded. There is no output-matched whole-engine Clang result.

The suite uses paired builds on X1 CPU 3. The VC engine measurements use CPU 2 and the translated engines use CPU 3. Each score divides warm median user cycles after subtracting the corresponding startup median. Round zero is discarded. Quake III includes the frame checker and verifies 20 checkpoints in 20,000 frames. Later isolated trials are separate from these scores.

Run `python3 doc/tcir-gaps/rank.py --historical 43376d971` to reproduce the [scores](tcir-gaps/43376d971/scores.tsv) and [individual results](tcir-gaps/43376d971/programs.tsv) from the [raw samples](tcir-gaps/43376d971/samples.tsv). The individual table also retains unmatched rows for diagnosis. The `matched` and `matched_positive` rows of the scores table apply the output checks.

## Full sweep at fb0819f96

The 107 matched suite programs above the VC cutoff reached 0.97120× AM and 0.87751× GM. The three engines reached 1.22344× AM and 1.22274× GM. At 20× weight per engine the total still exceeds the target of 0.98× AM. Ratios compare tc user cycles with the reference. Lower is faster.

| Reference | Matched, ≥1M cycles | Slower | AM / GM | All positive matched pairs | Slower | AM / GM |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main | 111 | 0 | 0.68020 / 0.63974 | 132 | 1 | 0.67724 / 0.56966 |
| VC 7.1 | 110 | 49 | 1.06182 / 0.98859 | 131 | 64 | 1.15713 / 0.91179 |
| Clang 21 | 86 | 63 | 2.09675 / 1.47822 | 106 | 73 | 1.92094 / 1.06889 |

| Engine | tc / main Rust | tc / VC 7.1 |
|---|---:|---:|
| Doom 3 SIMD | 0.32798 | 1.25883 |
| Quake C | 0.57102 | 1.24554 |
| Quake III | 0.65719 | 1.16595 |

Each program ratio uses warm medians after startup subtraction. Quake III includes its [frame checker](tcir-gaps/hot-loop-comparisons.md#how-much-of-the-replay-is-verification). The VC engine references use X1 CPU 2. Other measurements use CPU 3. Quake assembly's unmatched VC ratio is 2.54186×. No whole-engine Clang comparison matches output.

BiCG was the only Rust loss. Its net time was 543,757 cycles versus 515,836. The LLVM loop in `401150` retained a multiply by 1.0 after each row update. Rust folded the memory operand into ADDSD and stored its result. The follow-up in `75753a857` reduced the adjusted tc / Rust ratio to 0.95613× AM and 0.95476× GM across 37 pairs, with a standard deviation of 0.05125. The table keeps the original sweep.

Run `python3 doc/tcir-gaps/rank.py --historical fb0819f96` to reproduce the [scores](tcir-gaps/fb0819f96/scores.tsv) and [individual results](tcir-gaps/fb0819f96/programs.tsv) from the [raw samples](tcir-gaps/fb0819f96/samples.tsv).

## Full sweep at 01fca2ff3

Each engine now counts as 20 suite programs. The VC 7.1 target is a startup-adjusted arithmetic mean of 0.98×. This sweep predates the Quake III zero-group shortcut, the register divisor changes and the indexed row update. It covers 132 suite programs and all four engines on one tc revision.

| Reference | Matched, ≥1M cycles | Slower | AM / GM | All positive matched pairs | Slower | AM / GM |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main | 111 | 0 | 0.70771 / 0.66766 | 132 | 5 | 0.72008 / 0.61557 |
| VC 7.1 | 110 | 48 | 1.11190 / 1.02716 | 132 | 65 | 1.31476 / 1.02022 |
| Clang 21 | 86 | 62 | 2.12865 / 1.48533 | 106 | 73 | 2.03444 / 1.17553 |

Quake III, Quake C and Doom 3 SIMD took 1.442×, 1.321× and 1.299× VC cycles respectively. The engine controls for VC use X1 CPU 2. The remaining measurements use CPU 3. No Clang whole-engine control matches output. The five Rust losses after startup subtraction were nestedloop (1.533×), GESUMMV (1.396×), revertBits (1.252×), MVT (1.042×) and BiCG (1.010×). Only GESUMMV also lost on whole cycles. The net Rust times for nestedloop and revertBits were just 28,073 and 40,207 cycles.

The [sample data](tcir-gaps/01fca2ff3/samples.tsv), [individual results](tcir-gaps/01fca2ff3/programs.tsv) and [scores](tcir-gaps/01fca2ff3/scores.tsv) include the warmup and the unfiltered comparisons. Run `python3 doc/tcir-gaps/rank.py --historical 01fca2ff3` to reproduce the reports. The snapshot records its own engine weight. Earlier snapshots retain the original weight of 10.

## Full sweep at eeb5a9cb8 with engines at 37330ce33

The three comparable game engines account for the entire weighted arithmetic mean gap against VC 7.1. At the one-million-cycle cutoff, the 107 suite programs alone measured **0.9996× AM and 0.8987× GM**. The engines measured **1.3656× AM and 1.3644× GM**. Giving each engine ten times the weight of a suite program brings the combined VC arithmetic mean to **1.0797×**. The target is 1.0×.

| Reference | At least 1M cycles | Slower | AM / GM | All positive pairs | Slower | AM / GM |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main | 111 | 0 | 0.7433 / 0.7082 | 132 | 4 | 0.7436 / 0.6250 |
| VC 7.1 | 110 | 52 | 1.0797 / 0.9848 | 131 | 68 | 1.1846 / 0.9322 |
| Clang 21 | 87 | 64 | 2.1724 / 1.5276 | 106 | 74 | 2.0361 / 1.1580 |

| Engine | IR / Rust | IR / VC 7.1 | Warm IR runs |
|---|---:|---:|---:|
| Quake III | 0.8162 | 1.4472 | 5 |
| Quake C | 0.6064 | 1.3228 | 8 |
| Doom 3 SIMD | 0.3463 | 1.3268 | 3 |

The four short Rust losses were C hello (1.445×), GESUMMV (1.235×), MVT (1.045×) and BiCG (1.040×). C hello retained just 57,256 IR cycles and 39,627 Rust cycles after subtracting startup. With startup included, IR was faster on hello and the other three ratios were 1.039×, 1.004× and 1.005× respectively.

The X1 used CPU 3 for the 132 suite programs, the IR engines and the Rust engines. The VC engine controls use the existing CPU 2 measurements. Each suite measurement used five warm runs after discarding round zero. Each ratio divides the median warm user cycles less the corresponding median startup by the reference measured the same way. The cutoff applies to both sides. [Quake assembly](tcir-gaps/asm-precision.md) has different image hashes across implementations and is excluded from the matched scores. Clang covers the suite only. The self-calibrating flops driver failed an output check and is excluded, as are the two object-instantiation cases.

Regenerate the [scores](tcir-gaps/eeb5a9cb8/scores.tsv) and [program rankings](tcir-gaps/eeb5a9cb8/programs.tsv) from the [raw samples](tcir-gaps/eeb5a9cb8/samples.tsv) with `python3 doc/tcir-gaps/rank.py --historical eeb5a9cb8`. The `matched` and `matched_positive` rows give the two views above. The `ranked` and `all_positive` rows include diagnostic comparisons with different outputs.

## Full sweep at cbaad7324

With matching outputs and at least one million cycles on both sides, 17 programs trailed Rust, down from 33 at `024b26c4c`. The largest gap was 7.0% in Whetstone. VC 7.1 still leads by both weighted means. Quake III, Quake C and Doom 3 SIMD accounted for 0.112 of the 0.183 excess arithmetic mean against VC. Each engine has weight 10 and each suite program has weight 1.

| Reference | At least 1M cycles | Slower | AM / GM | All positive pairs | Slower | AM / GM |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main | 112 | 17 | 0.8030 / 0.7712 | 131 | 20 | 0.8027 / 0.6783 |
| VC 7.1 | 111 | 57 | 1.1832 / 1.0746 | 131 | 74 | 1.4615 / 1.0430 |
| Clang 21 | 87 | 69 | 2.4316 / 1.6491 | 105 | 78 | 2.2905 / 1.2578 |

The X1 ran the suite on CPU 4 with a discarded warmup followed by five measured rounds. The tables use the median warm user cycles less that build's median startup cycles. The engine comparisons used CPU 3 for IR and Rust and the existing CPU 2 PE baseline for VC. The VC arithmetic mean for all positive pairs is sensitive to small denominators. For example, `Shootout-C++__sumcol` retained 25,488 VC cycles after subtraction and contributed a 15.29× ratio.

Quake III, Quake C and Doom 3 SIMD used 0.957×, 0.654× and 0.371× Rust cycles and 1.699×, 1.428× and 1.422× VC cycles. [Quake assembly's precision differences](tcir-gaps/asm-precision.md) exclude it from both matched views. The Clang comparison covers suite programs only. `Misc__flops` failed its warmup output check and passed all five measured runs. It remains excluded.

The [weighted scores](tcir-gaps/cbaad7324/scores.tsv) and [rankings](tcir-gaps/cbaad7324/programs.tsv) can be regenerated from the [recorded samples](tcir-gaps/cbaad7324/samples.tsv) with `python3 doc/tcir-gaps/rank.py --historical cbaad7324`.

## Full sweep at 024b26c4c

After the first run, each suite program ran five more times on X1 core 4. Each ratio divides the startup-adjusted median user cycles of tc by the corresponding reference. Each engine counts ten times as much as one suite program. Both views require matching output. The first also requires at least a million cycles on each side after subtraction.

| Reference | At least 1M cycles | Slower | AM / GM | All positive pairs | Slower | AM / GM |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main | 112 | 33 | 0.8386 / 0.8031 | 131 | 36 | 0.8165 / 0.6835 |
| VC 7.1 | 111 | 68 | 1.2237 / 1.1198 | 131 | 83 | 1.2560 / 1.0121 |
| Clang 21 | 87 | 69 | 2.5039 / 1.6976 | 105 | 77 | 2.3113 / 1.2637 |

Quake III, Quake C and Doom 3 SIMD took 0.956×, 0.662× and 0.371× main Rust cycles. Their VC ratios were 1.699×, 1.444× and 1.421×. Together these three contribute 0.113 to the VC arithmetic mean above parity in the longer sample. The engine comparisons use core 3 for IR and Rust and earlier measurements on core 2 for VC. There are no Clang engine rows. [Quake assembly has a precision mismatch](tcir-gaps/asm-precision.md) and appears only in the unfiltered results.

The [individual samples](tcir-gaps/024b26c4c/samples.tsv), [weighted scores](tcir-gaps/024b26c4c/scores.tsv) and [program rankings](tcir-gaps/024b26c4c/programs.tsv) describe this revision alone. Run `python3 doc/tcir-gaps/rank.py --historical 024b26c4c` to regenerate the scores and rankings.

## Follow-up sweep at bd54f5901

These are weighted cycle ratios on the X1. Each engine gets weight 10 and each suite program gets 1. The first run is discarded. Each ratio uses the medians of warm user cycles after subtracting the corresponding startup median. The first view requires at least one million cycles left on both sides. The second includes every positive pair. Both require comparable output, so Quake assembly is excluded. There is no Clang control for the engines.

| Reference | At least 1M cycles | Slower | AM / GM | All positive pairs | Slower | AM / GM |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main | 112 | 42 | 0.8708 / 0.8285 | 132 | 47 | 0.8545 / 0.7063 |
| VC 7.1 | 111 | 73 | 1.2579 / 1.1508 | 130 | 88 | 1.5300 / 1.0750 |
| Clang 21 | 86 | 70 | 2.5817 / 1.7488 | 106 | 80 | 2.3760 / 1.2867 |

The VC comparison remains above the 1.0 target in both views. For example, `Misc__revertBits` has 46,262 IR cycles and only 1,542 VC cycles left after startup subtraction. Its 30.0× ratio alone adds about 0.185 to the all-positive AM above parity. Among the longer programs, the three matched engines account for about 0.116 of the AM above parity. The comparable-output filters below also apply here.

The translator was frozen at `bd54f5901`. Runtime builds overlapped changes to copy handling in `cf22882a4` and `5c6ee9ca5`, so the revision in this sweep identifies the translator. The engine rows use the O2 controls from the optimization-level experiment below and the original VC replays. See the [warm and cold samples](tcir-gaps/bd54f5901/samples.tsv), [individual ratios](tcir-gaps/bd54f5901/programs.tsv), [summary](tcir-gaps/bd54f5901/scores.tsv) and [family rankings](tcir-gaps/bd54f5901/families.tsv). Run `python3 doc/tcir-gaps/rank.py --historical bd54f5901` to regenerate the tables. In the summary the two views above are `matched` and `matched_positive`.

## Original sweep at 833c4bad1

### Scores and coverage

Each pair is cycle **AM / GM**, the weighted arithmetic and geometric means of IR divided by the reference. Lower is faster. Each engine weighs 10 and each suite program weighs 1. The ranked view subtracts startup and requires at least one million remaining cycles on both sides. The all-positive view shows the effect of keeping short cases. Both exclude the two objinst programs and the self-calibrating flops driver. The numbered flops kernels stay in the data.

| Reference | Ranked programs | Slower | Over 10% slower | Ranked AM / GM | All positive AM / GM (n) | Whole process AM / GM (n) |
|---|---:|---:|---:|---:|---:|---:|
| Rust on main (68974e5c7) | 113 | 55 | 26 | 0.9885 / 0.9134 | 0.9589 / 0.7763 (132) | 0.9745 / 0.8404 (133) |
| VC 7.1 | 112 | 76 | 63 | 1.5058 / 1.3059 | 1.5507 / 1.1698 (130) | 1.1965 / 0.8327 (133) |
| Clang 21 | 103 | 89 | 81 | 2.7870 / 1.9215 | 2.5767 / 1.3670 (128) | 3.2174 / 2.0131 (129) |

### Output checks

The following stricter view also drops Quake assembly. Clang comparisons require matching normalized PE output and exclude partialsums, where VC uses a different vector shim. No complete engine matched its Clang control, so the Clang column has suite programs only.

| Reference | At least 1M cycles AM / GM (n) | Slower | All positive AM / GM (n) | Slower |
|---|---:|---:|---:|---:|
| Rust on main (68974e5c7) | 0.9045 / 0.8586 (112) | 54 | 0.8831 / 0.7277 (131) | 58 |
| VC 7.1 | 1.3017 / 1.1974 (111) | 75 | 1.3731 / 1.0758 (129) | 89 |
| Clang 21 | 2.7221 / 1.8336 (86) | 74 | 2.4882 / 1.3090 (105) | 83 |

[Every program and ratio](tcir-gaps/programs.tsv) · [Workload assignments](tcir-gaps/workloads.tsv) · [Scores and counts](tcir-gaps/scores.tsv) · [Ranked families](tcir-gaps/families.tsv) · [Counter breakdown](tcir-gaps/counters.tsv) · [Raw runs](tcir-gaps/samples.tsv) · [Recompute](tcir-gaps/rank.py)

## Ranking the excess

For ratio `r` and weight `w`, the arithmetic contribution is `w × max(r − 1, 0)`. The geometric contribution is `w × max(log r, 0)`. Divide each by the sum of positive contributions for the same reference. A fast row cannot hide a slow one. Percentages describe shares of excess. Each program belongs to just one family. The assignments group workloads for investigation. A given loop can have several bottlenecks.

The second table for each reference splits measured regressions by instruction count and cycles per instruction (CPI). A rise in CPI can reflect data dependencies, register pressure, front-end stalls, memory, branch behavior or scheduling. It takes an isolated code change to identify a specific cause.

### Against Rust on main (68974e5c7)

| Workload family | Slower rows | AM / log-GM share | Largest contributor | IR / reference |
|---|---:|---:|---|---:|
| Quake assembly | 1 | 63.4% / 55.9% | `qbench_asm` | 2.156× |
| Array and matrix loops | 29 | 19.4% / 23.7% | `Misc-C++__oopack_v1p8` | 1.354× |
| Floating point and math | 14 | 13.4% / 15.8% | `Misc__flops-6` | 1.450× |
| Copy-heavy ray tracer | 1 | 1.6% / 1.8% | `Misc-C++__Large-ray` | 1.286× |
| Containers, strings and allocation | 3 | 1.3% / 1.6% | `Shootout-C++__strcat` | 1.126× |
| Other | 6 | 0.9% / 1.1% | `Misc__ReedSolomon` | 1.055× |
| Calls, recursion and dispatch | 1 | 0.0% / 0.0% | `McGill__chomp` | 1.005× |

| Measured change on slower rows | Rows | AM / log-GM share |
|---|---:|---:|
| More instructions only | 20 | 74.5% / 69.5% |
| Both higher | 21 | 21.6% / 25.6% |
| Higher CPI only | 14 | 3.9% / 4.9% |

| Leading individual cases | IR cycles / reference | Instructions | CPI | AM / log-GM share |
|---|---:|---:|---:|---:|
| `qbench_asm` | 2.156 | 2.241 | 0.962 | 63.4% / 55.9% |
| `Misc__flops-6` | 1.450 | 1.084 | 1.337 | 2.5% / 2.7% |
| `Misc__flops-5` | 1.424 | 1.090 | 1.306 | 2.3% / 2.6% |
| `Misc-C++__oopack_v1p8` | 1.354 | 1.016 | 1.332 | 1.9% / 2.2% |
| `Shootout-C++__matrix` | 1.309 | 1.355 | 0.966 | 1.7% / 2.0% |
| `Misc__flops-2` | 1.304 | 1.228 | 1.062 | 1.7% / 1.9% |
| `Misc-C++__Large-ray` | 1.286 | 1.268 | 1.014 | 1.6% / 1.8% |
| `Shootout-C++__moments` | 1.255 | 1.381 | 0.909 | 1.4% / 1.7% |

### Against VC 7.1

| Workload family | Slower rows | AM / log-GM share | Largest contributor | IR / reference |
|---|---:|---:|---|---:|
| Quake assembly | 1 | 38.9% / 27.4% | `qbench_asm` | 4.322× |
| Array and matrix loops | 32 | 11.6% / 15.2% | `Polybench__gramschmidt` | 1.973× |
| Quake III | 1 | 8.6% / 10.3% | `q3` | 1.734× |
| Containers, strings and allocation | 11 | 8.5% / 9.7% | `Shootout-C++__strcat` | 2.350× |
| Calls, recursion and dispatch | 13 | 8.5% / 9.8% | `Stanford__Perm` | 2.395× |
| Floating point and math | 8 | 7.5% / 7.2% | `Misc__perlin` | 4.034× |
| Quake C | 1 | 7.2% / 8.9% | `qbench` | 1.610× |
| Doom 3 SIMD | 1 | 5.0% / 6.7% | `d3simd` | 1.427× |
| Dhrystone | 2 | 1.9% / 2.0% | `Dhrystone__fldry` | 2.370× |
| Copy-heavy ray tracer | 1 | 1.6% / 1.6% | `Misc-C++__Large-ray` | 2.369× |
| Other | 5 | 0.8% / 1.2% | `CoyoteBench__lpbench` | 1.204× |

| Measured change on slower rows | Rows | AM / log-GM share |
|---|---:|---:|
| More instructions only | 71 | 98.5% / 97.9% |
| Both higher | 4 | 1.4% / 1.9% |
| Higher CPI only | 1 | 0.1% / 0.2% |

| Leading individual cases | IR cycles / reference | Instructions | CPI | AM / log-GM share |
|---|---:|---:|---:|---:|
| `qbench_asm` | 4.322 | 6.737 | 0.642 | 38.9% / 27.4% |
| `q3` | 1.734 | 2.362 | 0.734 | 8.6% / 10.3% |
| `qbench` | 1.610 | 2.158 | 0.746 | 7.2% / 8.9% |
| `d3simd` | 1.427 | 1.944 | 0.734 | 5.0% / 6.7% |
| `Misc__perlin` | 4.034 | 8.479 | 0.476 | 3.6% / 2.6% |
| `BenchmarkGame__partialsums` | 2.559 | 10.643 | 0.240 | 1.8% / 1.8% |
| `Stanford__Perm` | 2.395 | 3.845 | 0.623 | 1.6% / 1.6% |
| `Dhrystone__fldry` | 2.370 | 3.358 | 0.706 | 1.6% / 1.6% |

### Against Clang 21

| Workload family | Slower rows | AM / log-GM share | Largest contributor | IR / reference |
|---|---:|---:|---|---:|
| Dhrystone | 2 | 30.6% / 9.2% | `Dhrystone__fldry` | 44.157× |
| Array and matrix loops | 30 | 26.3% / 36.7% | `Stanford__FloatMM` | 6.171× |
| Floating point and math | 21 | 16.6% / 19.8% | `Misc__perlin` | 10.679× |
| Containers, strings and allocation | 11 | 15.0% / 16.0% | `Shootout-C++__lists` | 8.637× |
| Calls, recursion and dispatch | 14 | 6.1% / 10.6% | `Stanford__Towers` | 3.277× |
| Other | 10 | 2.8% / 5.2% | `CoyoteBench__huffbench` | 2.679× |
| Copy-heavy ray tracer | 1 | 2.7% / 2.5% | `Misc-C++__Large-ray` | 5.995× |

| Measured change on slower rows | Rows | AM / log-GM share |
|---|---:|---:|
| More instructions only | 70 | 79.9% / 76.4% |
| Both higher | 19 | 20.1% / 23.6% |

| Leading individual cases | IR cycles / reference | Instructions | CPI | AM / log-GM share |
|---|---:|---:|---:|---:|
| `Dhrystone__fldry` | 44.157 | 98.253 | 0.449 | 23.1% / 5.4% |
| `Dhrystone__dry` | 14.933 | 40.413 | 0.370 | 7.5% / 3.8% |
| `Misc__perlin` | 10.679 | 18.239 | 0.586 | 5.2% / 3.4% |
| `Shootout-C++__lists` | 8.637 | 7.692 | 1.123 | 4.1% / 3.1% |
| `Shootout-C++__lists1` | 7.047 | 6.421 | 1.097 | 3.2% / 2.8% |
| `Shootout-C++__strcat` | 6.419 | 8.921 | 0.720 | 2.9% / 2.6% |
| `Stanford__FloatMM` | 6.171 | 7.034 | 0.877 | 2.8% / 2.6% |
| `Misc-C++__Large-ray` | 5.995 | 11.110 | 0.540 | 2.7% / 2.5% |

## Engines

| Engine | IR / Rust | IR / VC | Share of VC excess, AM / log-GM |
|---|---:|---:|---:|
| qbench_asm | 2.156 | 4.322 | 38.9% / 27.4% |
| q3 | 0.976 | 1.734 | 8.6% / 10.3% |
| qbench | 0.737 | 1.610 | 7.2% / 8.9% |
| d3simd | 0.369 | 1.427 | 5.0% / 6.7% |

Together the four engines account for **59.7% / 53.3%** of the measured VC excess. Quake C agrees at all 973 frames. Quake III ran 20,000 frames, hash `51e5c657`, 506 frags, travel 4,073,777. Doom 3 SIMD passed 2,284 checks with table `a1a376cf` and results `13802140`.

**Why Quake assembly is a diagnostic.** With `THESEUS_X87_PC` unset, IR at `833c4bad1` and the preceding IR agree at all 973 checkpoints, hash `25564991`. The original PE has hash `7b43861c`. IR differs on 925 images. Rust on main has hash `ee1dfdc7` and differs from IR on 959 images, even though their 973 state records agree. Main's `runtime/src/fpu.rs` does not apply directed rounding to x87 arithmetic. The integrated runtime honors rounding control even when it promotes a request for 24-bit precision to 53 bits. Using main's faster arithmetic in IR would change the results.

## Which differences survive optimization?

For flops-1 through flops-6 and both matrix programs, rebuilding the generated main Rust workspaces with `cargo rustc --offline --locked --release -p PACKAGE --bin PACKAGE -- -Csave-temps` produced the **same ELF build IDs** as the timed Rust programs. We inspected the translated crates' `*.thin-lto-after-pm.bc` with LLVM 21.1.8 and checked the assembly in the executables. For tc we used the object compiler's x86-64 pipeline on the corresponding guest modules, including any module-specific options. The [block counts](tcir-gaps/hot-loops.tsv) compare `68974e5c7` Rust, `833c4bad1` tc, and `bd54f5901` tc. Each vector instruction counts once.

* **flops-2, guest 401000**. The serial tc body promotes all memory accesses while Rust has 47 loads and 37 stores. Both issue ten scalar divides. The tc block contains eight extra canonicalizations and ordered SSE2 arithmetic. The canonicalizations lower to multiplies that can sit between dependent additions. Moving to O3 leaves this difference intact.
* **flops-5, guest 401000**. The original tc loop did 120 scalar multiplies, eight scalar divides and eight NaN canonicalizations. Rust had 60 packed multiplies, four packed divides and no canonicalizations. Propagating the obligation to quiet signaling NaNs through FADDP allows the terms to vectorize. The disassembly changes from scalar DIVSD to four DIVPD in the serial loop. An ESP bound proves that the frame lies above the constant operands. Moving the scheduler and alias choice outside the loop then allows LLVM to move every load and store out of the serial body. The updated block has the same packed operation counts as Rust, one final canonicalization and no memory operations. Rust still has 63 loads and seven stores in that block. The ordered version remains available for aliases and parallel threads.
* **flops-4 and flops-6, guest 401000**. The updated serial block of flops-4 has 32 packed multiplies, where Rust has seven packed and 52 scalar. For flops-6 both have 64 packed multiplies. The extra work for NaNs drops from eight canonicalizations to one in both programs. On flops-8 the same change takes the count of packed multiplies from 48 to 68, matching Rust. Its four packed conversions lower to three CVTDQ2PD plus a packed OR and SUBPD. Rust uses four CVTDQ2PD.
* **C and C++ matrix**. The guest dot products at 401000 and 4010d0 respectively are inlined into tc callers 401080 and 401940. Rust's direct bodies both carry two multiplies and six loads per conditional branch. At the first snapshot, tc carries one multiply and three loads per branch. The new callee uses an immediate guest argument as a length hint, checks the true count, the two address ranges and the scheduler mode, and supplies LLVM with a constant trip count and linear addresses. On the successful path the compiler emits ten straight-line products in C and thirty in C++. Neither path needs an inner loop branch. Each indirect guest access is still present.
* **Large-ray, guest 4012a0**. Rust carries the addition through a PHI to `llvm.sqrt.f64`. tc rechecked TOP and the precision setting, then reloaded the value from the x87 array. A guard shared across the leaf now feeds the sum to the square root in SSA. The fast body shrank from 1,498 to 779 bytes. The alternative rounding modes still have the original implementation.
* **OOPack, guest 401010**. Rust selects eight scalar maxima and branches on the final comparison. tc selected nine maxima and nine extra multiplies to quiet NaNs. Removing the extra multiplies alone did not reduce cycles. Building an independent ordered maximum and merging it into the live accumulator reduced the length of the dependency chain. Repeated values, signed zeros and unordered inputs require a strict comparison. The reported isolated change uses the earlier control. A later run at `bd54f5901` showed a separate regression in 401200 and 4013e0, where moving quieting to the only addition in the loop puts it on the next iteration's critical path. Keeping the quiet operation on the independent product recovered 26% on the X1. Unrolling eight iterations reduced instructions by another 23% but cycles by only 1.8%. The resulting program still took 11.2% more cycles than main Rust.
* **OOPack, guest 401120**. Rust unrolled the fixed inner dot product and vectorized across columns after checking for overlap. In tc, loop rotation interfered with full unrolling of that inner loop. Marking the nested fixed trip count and suppressing rotation only in affected modules produced 50 ADDPD instructions in the hot body. Together with the ordered SSE2 addition this took the ratio to main Rust to 0.91799 AM / GM. Moving invariant FNSTSW work out of the maximum reduction and shortening the dependency in the unrolled tail brought the program to 0.85051 AM and 0.85049 GM over nine warm pairs.
* **flops-2, guest 401000, follow-up**. Rust block 154 unrolls the addition and subtraction chain twice. The tc addition chain in block 5 originally had ten extra scalar multiplies. Guarding the addend allows ordered SSE2 additions on the common path while the two-NaN case retains x87 payload and sign selection. A related duplicate of ST(0) in block 7 can consume the already quiet sum. The program measured 0.72567 AM and 0.72548 GM against main Rust over eleven warm pairs.
* **C++ moments, guests 401e80, 4019e0 and 401450**. The append loop used 40 instructions against 29 in main Rust. Carrying the values through the guard removed five stack reloads and brought it to 33. Independent sums reduced a second loop from 24 to 19 instructions, matching Rust. Reusing the original predicate for reversed comparisons reduced status word assembly. These changes still leave the program at 1.04871 AM and 1.04868 GM against main Rust.
* **Seidel-2D, guest 401110**. Both Rust block 134 and tc block 6 did 32 additions and four multiplies. tc also quieted four intermediate values that had already passed through a store and were about to feed FADDP. Reusing the quiet value removed those four extra operations. The paired cycle AM / GM was 0.84127 / 0.84127 against the previous tc code and 1.02294 / 1.02294 against main Rust over 15 warm runs.
* **ADI, guest 401100**. The main Rust loops in blocks 329 and 772 fold their scaled coefficients into the recurrence. In tc block 7, four unrolled iterations included eight extra multiplies to quiet spilled coefficients. Reusing the quiet result of the scale after division reduced cycles to 0.93025 AM and 0.93024 GM against the earlier tc build. It still costs 1.01119 AM / GM against main Rust over 15 warm pairs.

* **Quake assembly, guest 4327bb**. Rust performs ordinary nearest arithmetic. tc's directed 53-bit body also calculates the rounding error and conditionally adjusts the result. Some multiplies use an out-of-line FMA on the generic target. At guest 432354, directed arithmetic runs inside an outlined window. These differences affect both speed and rendering, so a faster comparison against Rust cannot establish correctness.

To count a corresponding trio of blocks, use [compare_loops.py](tcir-gaps/compare_loops.py) with an optimized bitcode file or LLVM assembly file for each build. The function fragment and block name are recorded for every row. The script requires a unique match. Compiler versions and pipeline options can change block names.

```sh
python3 doc/tcir-gaps/compare_loops.py Misc__flops-5 \
    rust.thin-lto-after-pm.bc:f_40100017h:167 \
    before.opt.ll:t_401000_ret:b5 \
    after.opt.bc:t_401000_ret:b5.us
```

### Does O3 explain the Rust gap?

The [follow-up on 20 programs](tcir-gaps/optimization-levels.md) measured 0.99504 AM and 0.99498 GM for level 3 relative to level 2. It traces the Reed–Solomon improvement to machine block placement. The [precision controls](tcir-gaps/asm-precision.md) explain the Quake assembly image differences in the engine table.

These [X1 comparisons](tcir-gaps/opt-pairs.tsv) change only the listed modules at `bd54f5901`. They use tc's release linker inputs, with both the optimizer and code generator varied on identical input IR. The flops experiments replace 401000. Each matrix experiment replaces the caller and the dot product. Rust runtime and linker inputs are held fixed within each pair. The flops test links omit Rust LTO for faster iteration. The Rust reference always uses its normal release configuration. The first three columns divide by the same tc code at O2 for both stages. The final columns compare with Rust on main. Each cell gives cycle AM / GM over nine warm pairs with matching output. The two digits in the log identify opt and llc levels in that order.

| Program | opt O3 | llc O3 | Both O3 | Both O2 / main Rust | Both O3 / main Rust |
|---|---:|---:|---:|---:|---:|
| Misc__flops-1 | 1.0012 / 1.0012 | 0.9997 / 0.9997 | 1.0003 / 1.0003 | 0.9329 / 0.9329 | 0.9342 / 0.9341 |
| Misc__flops-2 | 0.9999 / 0.9999 | 1.0002 / 1.0002 | 1.0000 / 1.0000 | 1.0923 / 1.0921 | 1.1007 / 1.1007 |
| Misc__flops-3 | 1.0012 / 1.0012 | 1.0004 / 1.0004 | 1.0002 / 1.0002 | 0.8802 / 0.8802 | 0.8756 / 0.8756 |
| Misc__flops-4 | 0.9997 / 0.9997 | 0.9995 / 0.9995 | 0.9994 / 0.9994 | 0.6577 / 0.6577 | 0.6573 / 0.6572 |
| Misc__flops-5 | 0.9999 / 0.9999 | 1.0006 / 1.0006 | 1.0027 / 1.0027 | 0.8019 / 0.8019 | 0.7992 / 0.7992 |
| Misc__flops-6 | 0.9995 / 0.9994 | 0.9992 / 0.9992 | 0.9983 / 0.9983 | 0.8437 / 0.8437 | 0.8405 / 0.8404 |
| Shootout-C++__matrix | 0.9993 / 0.9993 | 1.0043 / 1.0043 | 1.0034 / 1.0034 | 0.7704 / 0.7703 | 0.7708 / 0.7708 |
| Shootout__matrix | 1.0001 / 1.0001 | 0.9900 / 0.9900 | 0.9903 / 0.9903 | 0.8094 / 0.8094 | 0.8010 / 0.8010 |
| Mean | 1.0001 / 1.0001 | 0.9992 / 0.9992 | 0.9993 / 0.9993 | 0.8486 / 0.8404 | 0.8474 / 0.8389 |

The engine experiment rebuilds every guest module with identical inputs to opt and llc. Quake III includes 1,468 q3b modules and 1,138 qagamex86 modules. All three variants ran on the same X1 core. The first round was discarded. See [per-run counters](tcir-gaps/experiments.tsv) for cycles, retired instructions, blocked store forwards and L1 instruction-cache misses.

| Engine | Experiment | Warm rounds | O3 / O2 cycles AM / GM | O2 / main Rust cycles AM / GM |
|---|---|---:|---:|---:|
| Quake III, 20,000 frames | q3all54 | 6 | 1.00231 / 1.00230 | 0.96209 / 0.96208 |
| Quake C | oqc54 | 7 | 0.99538 / 0.99536 | 0.67072 / 0.67071 |
| Doom 3 SIMD | od354 | 3 | 0.99817 / 0.99816 | 0.37251 / 0.37251 |
| Quake assembly, diagnostic | oasm54 | 7 | 0.99735 / 0.99734 | 1.85654 / 1.85649 |

Across the three matching engines, the O3 / O2 cycle AM was 0.99862 and GM was 0.99860, with equal weight per engine. The largest change in either direction was under 0.5%. Quake III O2 still had 27.75 million blocked store forwards versus 2.11 million for main Rust and 1.545 billion L1 instruction-cache misses versus 1.163 billion. Those counters warrant investigation even though the complete replay finished in fewer cycles. They cannot be added together to estimate time saved.


## Controlled changes since integration

These [suite pairs](tcir-gaps/suite-pairs.tsv) and [engine pairs](tcir-gaps/experiments.tsv) compare release executables on the X1. Each row takes the AM and GM of whole-process cycle ratios within rounds. The first run of each executable is omitted. Suite logs start at zero, engine logs at one. The two medians are in millions of cycles. Each change is measured in its indicated experiment. Effects can overlap, so these ratios should never be multiplied to predict the tip.

| Candidate | Program | Control | Warm pairs | Cycle AM / GM | SD | Median candidate / control (M) |
|---|---|---|---:|---:|---:|---:|
| 9cf75b7a0 | Misc__perlin | prior IR | 7 | 0.88612 / 0.88474 | 0.0512 | 7662.51 / 8864.63 |
| f8fff794f | Misc__perlin | 9cf75b7a0 | 7 | 0.98617 / 0.98617 | 0.0022 | 7551.33 / 7655.31 |
| 0d13cf1f7 | Misc__perlin | 9cf75b7a0 | 7 | 0.95992 / 0.95986 | 0.0108 | 7376.42 / 7652.11 |
| 0d13cf1f7 | Misc__perlin | main Rust | 9 | 1.00207 / 1.00199 | 0.0125 | 7383.14 / 7337.72 |
| 1fa447cd7 | Shootout-C++__matrix | prior IR | 6 | 0.83334 / 0.83334 | 0.0002 | 708.61 / 850.33 |
| 1fa447cd7 | Shootout__matrix | prior IR | 6 | 0.86233 / 0.86233 | 0.0006 | 881.01 / 1021.86 |
| unroll 4 | Shootout-C++__matrix | prior IR | 6 | 0.92813 / 0.92813 | 0.0010 | 789.25 / 850.37 |
| unroll 4 | Shootout__matrix | prior IR | 6 | 0.95101 / 0.95101 | 0.0006 | 971.58 / 1021.81 |
| f5386d4d7 | Shootout-C++__matrix | prior IR | 6 | 1.09916 / 1.09916 | 0.0007 | 934.97 / 850.33 |
| f5386d4d7 | Shootout__matrix | prior IR | 6 | 0.95184 / 0.95184 | 0.0005 | 972.58 / 1021.76 |
| 1fa447cd7 | Shootout-C++__matrix | main Rust | 8 | 1.08812 / 1.08810 | 0.0058 | 708.58 / 650.04 |
| 1fa447cd7 | Shootout__matrix | main Rust | 8 | 1.00960 / 1.00960 | 0.0036 | 880.98 / 871.39 |
| cf234df64 | Shootout-C++__ary2 | prior IR | 9 | 0.82647 / 0.82645 | 0.0055 | 8.92 / 10.81 |
| cf234df64 | Shootout-C++__ary2 | main Rust | 9 | 0.96453 / 0.96452 | 0.0049 | 8.96 / 9.28 |
| e4505915c | Misc__matmul_f64_4x4 | prior IR | 11 | 0.78580 / 0.78553 | 0.0205 | 145.54 / 184.38 |
| e4505915c | Misc__matmul_f64_4x4 | main Rust | 11 | 0.91665 / 0.91658 | 0.0119 | 147.56 / 159.85 |
| scoped aliases | BenchmarkGame__n-body | prior IR | 10 | 0.95967 / 0.95958 | 0.0134 | 2217.52 / 2302.75 |
| df97bf64b | BenchmarkGame__n-body | prior IR | 9 | 0.90706 / 0.90696 | 0.0133 | 2091.52 / 2303.72 |
| 18f201016 | BenchmarkGame__n-body | prior IR | 9 | 0.89864 / 0.89850 | 0.0156 | 2080.23 / 2303.33 |
| 18f201016 | BenchmarkGame__n-body | main Rust | 10 | 0.95750 / 0.95742 | 0.0124 | 2085.44 / 2174.46 |
| pair exchange | Stanford__Bubblesort | prior IR | 11 | 0.83350 / 0.83350 | 0.0024 | 65.22 / 78.22 |
| pair exchange | Stanford__Bubblesort | main Rust | 11 | 0.81938 / 0.81937 | 0.0019 | 65.15 / 79.45 |
| b77cb6038 | Misc__flops-4 | prior IR | 11 | 0.86912 / 0.86911 | 0.0026 | 64.74 / 74.39 |
| b77cb6038 | Misc__flops-5 | prior IR | 11 | 0.75213 / 0.75211 | 0.0045 | 55.38 / 73.43 |
| b77cb6038 | Misc__flops-6 | prior IR | 11 | 0.73445 / 0.73444 | 0.0031 | 50.32 / 68.70 |
| bd29b5576 | Misc__flops-4 | b77cb6038 | 11 | 0.73882 / 0.73881 | 0.0041 | 47.88 / 64.73 |
| bd29b5576 | Misc__flops-5 | b77cb6038 | 11 | 0.85702 / 0.85702 | 0.0009 | 47.45 / 55.39 |
| bd29b5576 | Misc__flops-6 | b77cb6038 | 11 | 0.87962 / 0.87959 | 0.0076 | 44.17 / 50.38 |
| eade5444a | Misc__flops-4 | bd29b5576 | 11 | 0.94601 / 0.94601 | 0.0007 | 45.29 / 47.87 |
| eade5444a | Misc__flops-5 | bd29b5576 | 11 | 0.88337 / 0.88332 | 0.0089 | 42.07 / 47.49 |
| eade5444a | Misc__flops-6 | bd29b5576 | 11 | 0.90631 / 0.90628 | 0.0068 | 40.21 / 44.17 |
| combined reductions | Misc__flops-4 | main Rust | 11 | 0.65656 / 0.65655 | 0.0033 | 45.29 / 68.88 |
| combined reductions | Misc__flops-5 | main Rust | 11 | 0.80218 / 0.80218 | 0.0014 | 42.09 / 52.50 |
| combined reductions | Misc__flops-6 | main Rust | 11 | 0.84630 / 0.84630 | 0.0006 | 40.20 / 47.51 |
| f80a5dbec with frame checks | Misc__flops-1 | frame checks | 11 | 0.86251 / 0.86244 | 0.0106 | 47.66 / 55.14 |
| f80a5dbec with frame checks | Misc__flops-3 | frame checks | 11 | 0.92175 / 0.92175 | 0.0005 | 77.10 / 83.66 |
| stack updates with frame checks | Misc__flops-1 | main Rust | 11 | 0.95825 / 0.95824 | 0.0056 | 47.62 / 49.75 |
| stack updates with frame checks | Misc__flops-3 | main Rust | 11 | 0.89973 / 0.89965 | 0.0120 | 77.02 / 85.65 |
| 341a78302 | Shootout-C++__matrix | main Rust | 9 | 0.76656 / 0.76655 | 0.0038 | 499.17 / 650.07 |
| 341a78302 | Shootout__matrix | main Rust | 9 | 0.80097 / 0.80096 | 0.0047 | 698.29 / 871.55 |
| 5f995bb04 | Misc-C++__Large-ray | prior IR | 7 | 0.92658 / 0.92654 | 0.0088 | 2340.58 / 2529.77 |
| 5f995bb04 | Misc-C++__Large-ray | main Rust | 7 | 1.13620 / 1.13612 | 0.0138 | 2340.44 / 2054.03 |
| ab59569c8 on bf53d455d | Misc-C++__oopack_v1p8 | bf53d455d | 9 | 0.81704 / 0.81704 | 0.0003 | 364.61 / 446.30 |
| ab59569c8 on bf53d455d | Misc-C++__oopack_v1p8 | main Rust | 9 | 1.10421 / 1.10421 | 0.0013 | 364.72 / 330.33 |
| 8d4239506 | Misc-C++__oopack_v1p8 | ab59569c8 | 9 | 0.73750 / 0.73750 | 0.0011 | 374.31 / 507.35 |
| 8d4239506 | Misc-C++__oopack_v1p8 | main Rust | 9 | 1.13189 / 1.13189 | 0.0014 | 374.03 / 330.33 |
| 08e941206 | Misc-C++__oopack_v1p8 | 8d4239506 | 9 | 0.98153 / 0.98153 | 0.0007 | 367.58 / 374.44 |
| 08e941206 | Misc-C++__oopack_v1p8 | main Rust | 9 | 1.11199 / 1.11199 | 0.0009 | 367.36 / 330.27 |
| 5c6ee9ca5 on 5f995bb04 | Misc-C++__Large-ray | 5f995bb04 | 7 | 0.95021 / 0.95018 | 0.0078 | 2225.93 / 2338.82 |
| 5c6ee9ca5 on 5f995bb04 | Misc-C++__Large-ray | main Rust | 7 | 1.07899 / 1.07883 | 0.0189 | 2231.34 / 2058.45 |
| 53f3743c7 | Shootout-C++__moments | bd54f5901 | 17 | 0.95900 / 0.95898 | 0.0059 | 21.44 / 22.37 |
| 53f3743c7 | Shootout-C++__moments | main Rust | 17 | 1.17480 / 1.17472 | 0.0137 | 21.43 / 18.29 |
| c4d3fde2e | Shootout-C++__moments | 53f3743c7 | 17 | 0.93671 / 0.93670 | 0.0049 | 20.12 / 21.46 |
| c4d3fde2e | Shootout-C++__moments | main Rust | 17 | 1.10003 / 1.10001 | 0.0063 | 20.06 / 18.23 |
| a0315a6a8 | Adobe-C++__functionobjects | c4d3fde2e | 11 | 1.00035 / 1.00035 | 0.0021 | 1859.38 / 1858.35 |
| a0315a6a8 | Misc-C++__stepanov_container | c4d3fde2e | 11 | 1.00084 / 1.00082 | 0.0052 | 20734.47 / 20764.52 |
| a0315a6a8 | Shootout-C++__moments | c4d3fde2e | 11 | 0.95111 / 0.95106 | 0.0097 | 19.09 / 20.07 |
| a0315a6a8 | Adobe-C++__functionobjects | main Rust | 11 | 0.95894 / 0.95894 | 0.0026 | 1859.90 / 1938.44 |
| a0315a6a8 | Misc-C++__stepanov_container | main Rust | 11 | 1.04490 / 1.04489 | 0.0031 | 20720.78 / 19831.47 |
| a0315a6a8 | Shootout-C++__moments | main Rust | 11 | 1.04871 / 1.04868 | 0.0078 | 19.23 / 18.25 |
| 7d36ca63a | Misc__flops-2 | bd54f5901 | 11 | 0.74406 / 0.74389 | 0.0161 | 68.00 / 92.82 |
| 7d36ca63a | Misc__flops-2 | main Rust | 11 | 0.82603 / 0.82583 | 0.0181 | 70.94 / 84.33 |
| 35fa06d01 | Misc__flops-2 | 7d36ca63a | 11 | 0.88979 / 0.88942 | 0.0256 | 60.40 / 68.39 |
| 35fa06d01 | Misc__flops-2 | main Rust | 11 | 0.72567 / 0.72548 | 0.0166 | 60.39 / 84.36 |
| 36e374e83 | Misc-C++__oopack_v1p8 | 08e941206 | 9 | 0.96326 / 0.96326 | 0.0010 | 353.97 / 367.38 |
| 36e374e83 | Misc-C++__oopack_v1p8 | main Rust | 9 | 1.07074 / 1.07074 | 0.0022 | 353.89 / 330.29 |
| 58391469e | Misc-C++__oopack_v1p8 | 36e374e83 | 9 | 0.85660 / 0.85660 | 0.0007 | 303.47 / 354.23 |
| 58391469e | Misc-C++__oopack_v1p8 | main Rust | 9 | 0.91799 / 0.91799 | 0.0010 | 303.20 / 330.30 |
| 35a28dabc on 08e941206 | Misc-C++__oopack_v1p8 | 08e941206 | 9 | 0.96375 / 0.96375 | 0.0012 | 354.10 / 367.43 |
| e170daffc | Misc-C++__oopack_v1p8 | 35a28dabc | 9 | 0.97251 / 0.97250 | 0.0009 | 281.65 / 289.48 |
| e170daffc | Misc-C++__oopack_v1p8 | main Rust | 9 | 0.85051 / 0.85049 | 0.0062 | 281.66 / 330.40 |
| 6b9705dc7 | Misc-C++__Large-ray | cf22882a4 | 9 | 0.96738 / 0.96723 | 0.0166 | 1958.79 / 2016.33 |
| eb78ee0e8 | Polybench__seidel-2d | bd54f5901 | 15 | 0.84127 / 0.84127 | 0.0011 | 21.65 / 25.74 |
| eb78ee0e8 | Polybench__seidel-2d | main Rust | 15 | 1.02294 / 1.02294 | 0.0015 | 21.66 / 21.18 |
| b6f405930 | Polybench__adi | bd54f5901 | 15 | 0.93025 / 0.93024 | 0.0029 | 13.86 / 14.90 |
| b6f405930 | Polybench__adi | main Rust | 15 | 1.01119 / 1.01119 | 0.0019 | 13.90 / 13.73 |
| ESP check | Misc__flops-5 | prior IR | 8 | 0.98584 / 0.98534 | 0.0308 | 73.76 / 73.98 |
| ESP check | Misc__flops-6 | prior IR | 8 | 1.01814 / 1.01813 | 0.0054 | 69.44 / 67.92 |
| ESP check | Misc__flops-1 | prior IR | 11 | 0.93557 / 0.93557 | 0.0015 | 54.24 / 57.98 |
| ESP check and SSE2 | Misc__flops-2 | prior IR | 11 | 0.84915 / 0.84915 | 0.0004 | 92.78 / 109.26 |
| 833c4bad1 | qbench_asm | 81cfd07fe | 6 | 0.59932 / 0.59932 | 0.0015 | 7051.09 / 11744.32 |
| 016a999da | qbench_asm | 833c4bad1 | 8 | 0.98607 / 0.98606 | 0.0043 | 6975.22 / 7056.79 |
| ba6da0a8d | qbench_asm | FMA disabled | 6 | 0.94249 / 0.94248 | 0.0014 | 6563.64 / 6970.82 |
| 261d081c9 | qbench | 833c4bad1 | 8 | 0.93784 / 0.93782 | 0.0056 | 3359.22 / 3580.15 |
| 0d7431a6e | qbench | 261d081c9 | 8 | 0.98206 / 0.98206 | 0.0023 | 3297.72 / 3357.66 |
| bf53d455d | qbench_asm | 18f201016 | 6 | 0.88109 / 0.88108 | 0.0038 | 6154.14 / 6990.65 |
| bf53d455d | qbench | 18f201016 | 7 | 0.99932 / 0.99932 | 0.0033 | 3245.21 / 3246.50 |
| d4370c96b | qbench_asm | bf53d455d | 6 | 0.98244 / 0.98244 | 0.0021 | 6041.47 / 6149.45 |
| d4370c96b | qbench | bf53d455d | 6 | 0.99789 / 0.99788 | 0.0043 | 3249.86 / 3256.54 |
| e1503babc | q3 | prior IR | 6 | 0.99377 / 0.99375 | 0.0057 | 52324.80 / 52509.55 |
| bd54f5901 | q3 | e1503babc | 6 | 0.99787 / 0.99786 | 0.0040 | 52159.80 / 52324.80 |
| pack two GPRs | q3 | e1503babc | 5 | 1.00105 / 1.00104 | 0.0047 | 52180.08 / 52212.34 |
| bd54f5901 O3 | qbench_asm | bd54f5901 O2 | 7 | 0.99735 / 0.99734 | 0.0058 | 6057.57 / 6045.33 |
| bd54f5901 O3 | qbench | bd54f5901 O2 | 7 | 0.99538 / 0.99536 | 0.0051 | 3235.08 / 3255.16 |
| bd54f5901 O3 | q3 | bd54f5901 O2 | 6 | 1.00231 / 1.00230 | 0.0034 | 51813.93 / 51711.05 |
| bd54f5901 O3 | d3simd | bd54f5901 O2 | 3 | 0.99817 / 0.99816 | 0.0022 | 81344.46 / 81370.91 |
| bd54f5901 O2 | q3 | main Rust | 6 | 0.96209 / 0.96208 | 0.0023 | 51711.05 / 53764.47 |
| bd54f5901 O2 | d3simd | main Rust | 3 | 0.37251 / 0.37251 | 0.0012 | 81370.91 / 217987.34 |
| bd54f5901 O2 | qbench | main Rust | 7 | 0.67072 / 0.67071 | 0.0030 | 3255.16 / 4845.81 |
| 50fffc6ca | qbench_asm | bd54f5901 | 8 | 0.98586 / 0.98585 | 0.0046 | 5972.63 / 6050.16 |
| 50fffc6ca | qbench | bd54f5901 | 8 | 0.99981 / 0.99980 | 0.0030 | 3228.26 / 3230.48 |
| bfd14a9bd | q3 | prior IR | 5 | 0.99797 / 0.99797 | 0.0021 | 51963.01 / 52045.11 |

## Earlier controlled changes

The [paired loop measurements](tcir-gaps/loop-pairs.tsv) and [engine measurements](tcir-gaps/experiments.tsv) compare individually controlled changes on CPU 3 of the same host. These are cycle ratios to the corresponding preceding **IR** build. They do not give a new suite mean. Each comparison excluded the first round. Only the Quake assembly trial lost a measured pair.

| Commit | Workload | Warm pairs | Cycle AM / GM | Evidence |
|---|---|---:|---:|---|
| `09578d661` | Misc flops-2 | 11 | 0.65629 / 0.65629 | Independent scalar accumulators on x86-64. Instruction ratio 0.89828. |
| `d78ffbf57` | C++ oopack | 13 | 0.80120 / 0.80120 | Nine MAXSD instructions replace compare/blend sequences in `401010`. Instruction ratio 0.84724. |
| `0398259b9` | PolyBench Nussinov | 13 | 0.87567 / 0.87565 | Unroll a short scalar conditional reduction at its invariant output. Instruction ratio 0.80425. |
| `344539af6` | Quake assembly | 10 | 0.97932 / 0.97925 | All but one pair faster. See the SMT sensitivity below. |
| `bc89e081c` | Quake III | 6 | 0.99486 / 0.99486 | Median cycles 52.292B → 52.015B. 13.07M dynamic calls to eligible wrappers. |

All comparisons use the same Intel i7-10850H. Each ratio divides the variant's user cycles by the control in the same round. First runs are excluded. The numbers in parentheses use only pairs with at most 1% activity on the pinned core's SMT sibling. [Engine counters](tcir-gaps/experiments.tsv) include both warm-ups and noisy pairs. No experiment replaces a ranked row.

| Experiment | Warm pairs | Cycle AM / GM | Interpretation |
|---|---:|---:|---|
| Quake assembly bounded x87 checks vs `3e1b2aeaa` | 10 | 0.97932 / 0.97925 (9 pairs, 0.97548 / 0.97548) | 9 wins. All 973 frames agree with the translated reference. 2.96% fewer instructions. |
| Quake III per-PE ThinLTO vs regular LLVM 21 | 4 | 0.98676 / 0.98676 | All four pairs faster. Available via `TCIR_THINLTO=1`. |
| Quake III LLVM 24 vs 21 | 5 | 0.99019 / 0.99018 | All five pairs faster. Same runtime and final native linker. |
| Quake C LLVM 24 vs 21 | 6 | 1.05202 / 1.04768 (3 pairs, 1.00366 / 1.00366) | Three pairs had heavy contention. No evidence of a speedup. |
| Quake C ThinLTO pilot | 6 | 0.99823 / 0.99822 | Small change. |
| Quake assembly ThinLTO pilot | 5 | 0.99285 / 0.99285 (4 pairs, 0.99255 / 0.99255) | Translated frames agree. |
| Doom 3 SIMD ThinLTO pilot | 3 | 0.99504 / 0.99502 | Only two of three pairs faster. |

The Quake III driver experiment uses `combo1driver0` and `combo1driver1`. The LLVM version experiment uses `combo1llvm24` versus the corresponding regular build, `combo1driver0` or `combo1combo1`. These builds use the ordinary guest IR at `0987a111b` or its unchanged codegen in `c4a8d34c3`, with the release runtime held fixed at `03927b11a`. LLVM 24 came from the local compiler image. All 2,606 Quake III modules and 1,111 Quake C modules were compiled to native objects before linking. The three earlier ThinLTO pilots are the `xv0thin` / `xv0llc` pairs at `dd8c54a61`. They use a separate experiment from the production per-PE link.

[Short REP MOVSD trial](tcir-gaps/copy.tsv), nine warm pairs per program. Combining the check, copy and bookkeeping in one runtime call with slice copying gave Large-ray cycle AM / GM 1.12176 / 1.12175. LLVM generated a range call and memmove. A fixed-width version generated wide moves and improved Large-ray to 0.98805 / 0.98802. Both Dhrystones slowed, to 1.00723 / 1.00723 and 1.02268 / 1.02267. Neither variant was retained. These local release builds disabled Rust LTO for iteration and shared the same control.

## Approximate engine controls for Clang

These [separate runs](tcir-gaps/approximate.tsv) provide scale only. The controls ran on CPU 3, with the first run discarded. The ratios here divide whole-process medians from two separate runs. Exact engine equivalence is still open.

| Engine | Clang median, Gcycles | IR median, Gcycles | IR / Clang | Why excluded |
|---|---:|---:|---:|---|
| Quake C | 1.498 | 3.510 | 2.34× | Native x86-64 Clang 21 O3, FP contraction off. Matching the PE's viewport calculation gave 62,264,834 identical pixels out of 62,272,000, 153 exact frames of 973, hash `78d87b45`. |
| Doom 3 SIMD | 44.029 | 82.206 | 1.87× | i686 Clang 21 O2, SSE3, MS assembly, `-fwrapv -fno-strict-aliasing`, with driver portability changes. All 2,284 checks and the table digest match. The results digest is `ef626d73`. VC reuses some PRNG values across vector components. |
| Quake III | — | — | — | The 32-bit Clang build ran 20,000 frames but ended at 491 frags and travel 3,798,823. The workload diverged. |
| Quake assembly | — | — | — | No equivalent Clang control. The C renderer cannot substitute for the assembly renderer. |


## Reproducing the scores

Run `python3 doc/tcir-gaps/rank.py --historical` with Python 3 to rebuild the scores and rankings from [samples.tsv](tcir-gaps/samples.tsv) and [workloads.tsv](tcir-gaps/workloads.tsv).

* The X1 is an Intel Core i7-10850H. We pinned the first seven suite programs to CPU 3 and the remaining 125 to CPU 4. The runs rotate the order of the four builds, drop round zero and take the median of five warm user-cycle counts per variant. Empty-program controls run in the same batch. The suite covers the selected 132 LLVM SingleSource programs.
* The engines use CPU 3 for translated builds and CPU 2 for the PE controls under Wine. These run separately from the suite. The logs renumber the first engine run to zero and retain three or more warm samples. They use the CPU 3 empty-program measurements for startup, a small approximation relative to billions of engine cycles. All tc IR runs use the default f64 configuration with `THESEUS_X87_PC` unset unless stated otherwise.
* Subtract the corresponding empty-program median before division. A zero or negative result on either side has no meaningful ratio. The whole-process view keeps startup. Very small positive denominators amplify noise. The all-positive table includes them and the one-million-cycle cutoff gives a separate sensitivity check. A ratio slightly above 1 counts as slower even if it lies within the observed spread.
* `AM_penalty` gives the weighted change in AM if each slower program in the group reached parity. `GM_factor` gives the factor by which GM would fall. These measure priority. They do not predict the benefit of a compiler change.

The [Quake III call-site sample](tcir-gaps/q3-sites.tsv) and [calling-convention study](tcir-direct-calls.md) cover direct and inlined calls. At the ranking snapshot Quake III retired enough work to beat main Rust on cycles despite about 34.4M blocked store forwards versus 2.1M and 1,591M versus 1,165M L1 instruction-cache tag misses. The subsequent register-write changes dropped blocked forwards from 34.47M to 30.28M and then 27.90M in one paired experiment. A separate attempt to pack adjacent recursive stores dropped the count from 30.28M to 24.11M but did not improve cycles. We left it out.
