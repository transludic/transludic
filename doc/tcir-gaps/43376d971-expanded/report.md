# Expanded baseline at 43376d971

Quake III and the ten string programs were translated from the newly supplied VC 7.1 binaries. The other rows reuse the original samples at this exact translator revision. Main Rust is frozen at `68974e5c7`. All numbers compare translated user cycles with the reference. Lower is faster. Use the [ranker](../rank.py) on the [raw samples](samples.tsv) to reproduce the [scores](scores.tsv), [category table](categories.tsv) and [individual comparisons](programs.tsv).

## Matched startup-adjusted comparisons

| Category | IR / VC 7.1 AM / GM | IR / Rust AM / GM | IR / Clang 21 AM / GM |
|---|---:|---:|---:|
| Engines | 1.39206 / 1.37794 | 0.54819 / 0.51893 | No matched full runs |
| Integer control flow and calls | 0.99648 / 0.90085 | 0.72795 / 0.68179 | 2.51032 / 1.57158 |
| Numerical loops | 0.90848 / 0.84793 | 0.79354 / 0.77576 | 1.76785 / 1.56906 |
| Strings and data structures | 1.87435 / 1.69921 | 0.92803 / 0.91547 | 3.04476 / 2.57233 |

Use the ratio of warm medians after subtracting the matching empty-program median. The primary comparison requires at least one million net cycles on both sides. Values for every positive pair and whole-program results are retained separately. Clang wins for tc count as 1 in both Clang means. Individual ratios retain the measured values. The updated set weights each engine 20, each new string program 3 and each remaining program 1. A reference missing from a row contributes no weight for that row.

The [dispersion table](dispersion.tsv) flags a run group if its sample standard deviation exceeds 2% of net cycles. This is a warning, independent of the one-million-cycle cutoff. The matched tables include 17 such pairs against Rust, 15 against VC and five against Clang. None of the primary engine or new string comparisons tripped the warning. The separate 32-bit Clang run of anagram had a 3.5% spread.

### Where the VC 7.1 mean comes from

Each program contributes its weight times its cycle ratio less one, divided by 194. Multiply by 100 to express the contribution in percentage points. Wins offset losses here. The [per-program table](programs.tsv) also shows the share of losses alone.

| Group | Programs | Weight | AM / GM | Percentage points above parity |
|---|---:|---:|---:|---:|
| Ten new strings | 10 | 30 | 2.14317 / 2.00980 | +17.678 |
| Matched engines | 3 | 60 | 1.39206 / 1.37794 | +12.126 |
| Other matched programs | 104 | 104 | 0.98888 / 0.90430 | −0.596 |
| Overall | 117 | 194 | 1.29207 / 1.16552 | +29.207 |

Quake III alone contributes 7.015 points, SQLite 3.992 and bc 3.213. These are whole-program gaps. Only a fraction is attributable to any particular optimization. The leading probes in the inventory account for an estimated 9.645 points across the suite. Closing the 31.207 points to the target will require investigating costs beyond the leading probe in each program.

## Quake III

Rebuild all three modes from [these inputs](q3b.sha256). Run the native game DLL for 20,000 frames with `-every 1000 -hash-every 1000`. Verify every frame line against `reference_output` and check the final record before accepting a sample. All 21 measured runs including warmups gave hash `f68cab83`, 506 frags and 4,073,777 travel. Rotate the order on X1 CPU 3 with one warmup per mode and six measured rounds. Use the same CPU's empty-program controls from the first string batch.

| Mode | Warm median user Gcycles | Paired IR / reference AM / GM before startup subtraction |
|---|---:|---:|
| VC 7.1 | 18.990 | 1.68022 / 1.68022 |
| Main Rust | 42.531 | 0.74942 / 0.74941 |
| IR | 31.894 | 1 / 1 |

With the new replay, the startup-adjusted ratios are **1.68045× vs VC** and **0.74987× vs Rust**. The original checker consumed 9.69% of local IR cycle samples and a much larger share of the VC run. Its zero-byte shortcut is still enabled. The other engines keep the prior measurements. Quake assembly still differs from the original on 925 of 973 frames under the shipped precision setting. Use a fixed translated reference for its trials and exclude it from the matched means.

No Clang Quake III full replay is matched. Independent substitution tests found that the first velocity difference at frame seven depends on x87 rounding and evaluation order. Matching the rounding exposed an additional uninitialized read in bot code at frame 384. Both 32-bit and 64-bit Clang runs diverge. Use output-matched kernels for comparisons.

## Branch-heavy strings

Each PE runs without arguments in a fresh working directory. Compare stdout, stderr and exit status against the supplied reference, with the suite's existing CRLF and runtime-log normalization. The packaged SQLite input stays fixed. Use the supplied static Clang binaries and separate static empty executables for each architecture. X1 CPU 3 ran an initial warmup and five rotating measured rounds for each mode. All 342 invocations including controls and warmups passed. The [group scores](string-scores.tsv) count x86-64 Clang once in the combined score. The i386 build has a separate group score of **2.45335× AM / 2.18484× GM**.

| Program | IR / VC 7.1 | IR / main Rust | IR / Clang 64 | IR / Clang 32 |
|---|---:|---:|---:|---:|
| sqlite3 | 3.582 | 0.761 | 5.852 | 4.419 |
| bc | 3.077 | 0.903 | 5.409 | 4.365 |
| p2c | 2.633 | 0.781 | 3.682 | 3.233 |
| gawk | 2.482 | — | — | — |
| spiff | 2.391 | 1.168 | 4.101 | 2.601 |
| treecc | 1.696 | 0.955 | 3.079 | 1.853 |
| anagram | 1.618 | 0.933 | 1.985 | 1.207 |
| lemon | 1.411 | 1.014 | 2.342 | 1.618 |
| trie | 1.322 | 1.112 | 1.414 | 1.461 |
| agrep | 1.220 | 1.008 | 1.460 | 1.323 |

[Individual measurements](strings.tsv) also include instruction and CPI ratios. Gawk has only the VC 7.1 comparison because main Rust produces a wrong result (2950). The delivered set includes p2c in place of office-stringsearch. The source code and executable inputs remain external. Building the translated strings after translation took 719 seconds with a warm Cargo cache and 5,225,968 KiB maximum process RSS under concurrent load.

## Work eliminated by existing optimizations

The [separate table](shortcuts.tsv) reports raw and startup-adjusted ratios for mandel-text, whetstone, fib2, fibo and recursive. No mean or ranking includes these programs. The translated fib2 and fibo times are below the primary cutoff. Treat their tiny net ratios as dominated by startup uncertainty. The earlier exclusions for self-calibrating flops and object instantiation remain in force.

## Which work is worth removing?

The [ranked inventory](opportunities.tsv) uses the exposure calculation from the [earlier analysis](../43376d971/analysis.md) with the new denominator of 194. It uses one probe per workload or a disjoint group of heap symbols. The [profiles](profiles.tsv) add the ten string programs and the new Quake III replay. This estimates the size of the opportunity. Paired trials below estimate how much specific changes actually recover.

| Hypothesis | Programs | Weighted Gcycles exposed | AM points |
|---|---:|---:|---:|
| Address induction and alias barriers | 12 | 82.946 | 1.373 |
| Recursion and return checks | 8 | 18.330 | 1.776 |
| Heap and library adapters | 8 | 5.664 | 2.120 |
| Indexed loads and branching | 11 | 4.002 | 1.559 |
| Indirect calls and state copies | 8 | 3.676 | 1.673 |
| Checked floating point and conversions | 6 | 1.664 | 0.679 |
| Guest CRT formatting | 4 | 0.671 | 0.465 |

The 57 ranked probes leave four unresolved suite rows and a Quake C kernel already ahead of VC. A large fraction of the first row comes from one Doom 3 SIMD function. For broad changes, look for the same cost elsewhere before writing a patch.

### Call boundaries

The [call counts](calls.tsv) use linker wrappers around the translated symbols during output-checked replays. Subtract entries where a generic wrapper jumps directly to its own `_ret` to avoid double counting. Inlined calls and calls that never reach the wrapped symbols are outside this count. These are separate runs from timing. For a first classification, assign each remaining entry to the first applicable category in the order nested call, REP, x87, other. The classification uses the region plan before code generation.

Quake III reached the explicit register result interface 235,790 times. Of 123.29 million remaining `_ret` entries, 90.77 million reached bodies with nested calls and 23.31 million more reached x87 code. Doom 3 had 43.36 million remaining entries and no typed return entries. Changing the result type alone in three hot Doom functions added 63 million instructions in a local experiment. A useful return contract must also eliminate state traffic. A faulting string operation still needs its complete incoming CPU state.

### String comparisons against main Rust

- **Spiff.** The translated 402650 took 26% of local cycle samples. Its optimized body contained 115 loads and 137 stores versus 74 and 78 in Rust. The linked bodies had 812 and 376 instructions including cold paths. Rust and VC compare initial bytes directly. Clang uses a library comparison. The previous tc scan paid page and scheduler checks even on first-byte mismatches.
- **Trie.** 401400 consumed 43.1% of tc and 41.6% of Rust samples. The tc primary return body had two parity calculations and 70 i32 stores. The main Rust bitcode had zero and 58. One parity calculation is already on the return-mismatch path. Moving more calculations out of common return paths grew the affected text 4.2% and lost cycles.
- **Lemon.** The work of compiler-generated helper bodies can move into the parent. Its tc parent 4088b0 accounted for 23.1% of samples, while 404ff0 led in Rust at 16.2%. The tc parent contains 23 parity calculations and Rust's parent has none. Static counts include cold exits and inlined work. Delaying flags across more return joins helped this one case but failed elsewhere.
- **Agrep.** The hot search body 408950 had 1,178 linked instructions versus 1,174 in Rust. Counts of optimized loads and stores were 120/170 versus 195/177. Fewer retired instructions failed to offset the higher cycles per instruction. The 0.8% loss remains open.

SQLite's bytecode interpreter computes flags ahead of a range branch and an indirect jump. Its table can be changed at runtime. Unknown targets, side entries and some cases need the incoming word. The body still had 91 parity calculations versus 50 in Rust. This motivates dataflow analysis of flag uses, with full reconstruction on observable exits. Gawk's expression evaluator, bc's heap management, treecc's formatting and anagram's recursive search have different leading costs. A single string-specific rule cannot explain this group.

### Trials and rejected approaches

The [paired trial samples](trials.tsv) use index 0 for warmup. These comparisons are changes to the same workload in each pair. The ratios below use warm user cycles before startup subtraction. The word-frequency case is dominated by startup.

| Experiment | Program | Warm pairs | AM / GM | Paired SD |
|---|---|---:|---:|---:|
| Delay a guarded byte scan to the first successful backedge | spiff | 9 | 0.97505 / 0.97503 | 0.00694 |
| Same | fldry | 9 | 0.99486 / 0.99484 | 0.00659 |
| Same | p2c | 9 | 1.00372 / 1.00368 | 0.00897 |
| Same | wordfreq | 9 | 1.00017 / 1.00011 | 0.01113 |
| Reconstruct flags at additional return joins | trie | 9 | 1.01025 / 1.01023 | 0.00694 |
| Same | lemon | 9 | 0.99346 / 0.99344 | 0.00632 |
| Skip unchanged register stores on return after REP | Doom 3 SIMD | 4 | 0.99790 / 0.99790 | 0.00124 |
| Defer a second flag update on return | Doom 3 SIMD | 4 | 1.00007 / 1.00007 | 0.00156 |
| Summarize pure x87 leaves at calls | Quake C | 12 | 0.99671 / 0.99670 | 0.00406 |
| Reuse unchanged registers across helper boundaries | Large-ray | 15 | 0.97254 / 0.97252 | 0.00562 |
| Same | Richards | 9 | 0.99235 / 0.99221 | 0.01683 |
| Same | SQLite | 7 | 1.01066 / 1.01064 | 0.00546 |
| Same | Quake III | 6 | 1.00196 / 1.00196 | 0.00314 |
| Repeat the return-only change after REP | Quake III | 6 | 1.00012 / 1.00012 | 0.00361 |
| Same | Doom 3 SIMD | 5 | 0.99757 / 0.99757 | 0.00206 |
| Same | SQLite | 7 | 1.00856 / 1.00855 | 0.00614 |
| Same | Large-ray | 15 | 1.00508 / 1.00490 | 0.01930 |

At the new weights, the scan experiment's spiff reduction corresponds to about 0.24 weighted billion cycles and 0.092 AM points. The REP return change alone would recover about 3.0 weighted billion cycles and 0.027 AM points on Doom. These extrapolations use the measured ratio and baseline cycles. They do not describe a complete new sweep.

- The scan moves an existing vector probe onto a proven successful edge. Four programs have seven sites. In a selected sample of 29 Crysis functions, 21 contained a guarded scan, representing seven distinct bodies after deduplication. This establishes static reach only. Changed object text grew by 78, 61, 156 and 90 bytes respectively in spiff, fldry, p2c and wordfreq. Six-build median compile time for spiff went from 0.630 to 0.545 seconds and peak RSS from 41,660 to 41,752 KiB.
- The broader flag reconstruction trial failed LLVM verification on a recursive return in treecc and lost time in trie. It was discarded. The narrower second-update trial also lacked cycle evidence.
- Giving each indirect site its own lookup stub produced no clear speedup in four noisy local comparisons. The emitted text grew by about 13–104 KiB per program. A predicted cross-DLL callback applied only to Quake III. It remains a narrow experiment. The same applies to assumptions about a particular recursive tree shape.
- The helper experiment (`rp74r` vs unmodified `rp74a`) removed redundant register stores in 13 Large-ray, 114 SQLite, 81 Quake III and two Richards functions. The Richards sites were library code. Selected copies in Halo, Crysis and Hitman also showed redundant state transfers. All 220 changed modules compiled for wasm32. Single-job compilation with the cache disabled took 32.60 s before and 30.95 s after, with peak process RSS of 99,920 and 99,528 KiB.
- This broader change stays out. SQLite retired 0.24% fewer instructions and lost 5,744 bytes of text, yet took 1.07% more cycles. Stack references in the affected bodies fell from 12,180 to 11,161. Quake III retired 0.16% fewer instructions and lost 10,064 bytes of text, with a cycle difference smaller than the paired spread. Blocked store forwards increased by 2.29% and L1 instruction cache misses by 2.10%. The measurements give no clear reason to set a function size limit. Trials against the return-only variant (`rp74b`) are kept separately in the raw data.
- The return-only repeat (`rp74b` vs `rp74a`) reached 45 independent functions in Quake III, eight each in Doom and Quake C, five in SQLite and two in Large-ray. The Quake assembly copy duplicates Quake C. All 76 changed modules compiled for wasm32. The cold single-job build took 23.35 s before and 22.69 s after, with peak RSS of 100,996 and 100,816 KiB. Doom used an archived release with just the eight objects replaced and a byte-identical control relink. Its small gain repeated, but SQLite lost time on X1 with virtually unchanged instruction counts. Across the four timed programs the estimated impact on the suite AM is a loss of 0.022 percentage points, within the uncertainty of the measurements. The return-only change also stays out.
- The detector for shared costs must count independent code origins. The review of 49 earlier rules classified 22 as benchmark-specific, 14 as narrow and 13 as general. The first two categories had 5 and 48 reported Halo hits and 0 and 8 UT99 hits. These are supplied audit counts, not percentages of development time.
