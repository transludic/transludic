# What a direct call costs in Quake III

Across 20,000 frames, forwarding registers and guest stack words saved 0.59% of user cycles. Forcing two hot callees inline cut their local instruction counts much further, but saved only another 0.04% of cycles on average. Default ThinLTO had the lowest mean cycle ratio. It left all eight hot calls in place.

## Whole-engine measurement

The reference is the LLVM translator before register recovery. All five builds use the same release runtime. Times, user cycles and retired instructions are medians. AM and GM are arithmetic and geometric means of the five same-round ratios to the reference. Lower is faster. This experiment has no matching Clang build of the whole engine, so it cannot establish a percentage of the gap closed to Clang.

| Translation | Seconds | Time AM / GM | Gcycles | Cycle AM / GM | G instructions | .text bytes |
|---|---:|---:|---:|---:|---:|---:|
| Reference | 15.044 | 1 / 1 | 53.441 | 1 / 1 | 104.280 | 14,317,986 |
| Registers | 14.994 | 0.99734 / 0.99733 | 53.313 | 0.99793 / 0.99792 | 103.526 | 14,344,130 |
| Registers + stack words | 14.944 | 0.99401 / 0.99400 | 53.103 | 0.99406 / 0.99405 | 103.500 | 14,345,234 |
| Both + ThinLTO | 14.944 | 0.99136 / 0.99135 | 53.010 | 0.99180 / 0.99180 | 102.650 | 14,380,890 |
| Both + forced inlining | 14.944 | 0.99335 / 0.99335 | 53.106 | 0.99370 / 0.99370 | 102.988 | 14,354,034 |

Against the stack-word build, forced inlining gave cycle AM / GM of 0.99965 / 0.99964 with individual ratios of 0.99519 to 1.00315. ThinLTO gave 0.99774 / 0.99773 with a range of 0.99184 to 1.00156. Neither increment consistently won. Elapsed time includes process startup and the measurement harness. Its roughly 50 ms resolution in these runs limits finer comparisons.

| Translation | Median blocked store forwards, M | Median L1I tag misses, M | Median instruction fetch stall cycles, M |
|---|---:|---:|---:|
| Reference | 35.29 | 1,568 | 2,553 |
| Registers | 39.68 | 1,570 | 2,630 |
| Registers + stack words | 40.10 | 1,553 | 2,560 |
| Both + ThinLTO | 40.64 | 1,566 | 2,568 |
| Both + forced inlining | 39.76 | 1,567 | 2,614 |

The increase in blocked forwards is a reason to investigate the remaining stores. These process-wide counters do not identify the instructions responsible.

## Coverage

A separate translation instrumented at guest call sites counted 469,657,790 direct calls (23,483 per frame) and 85,708,895 indirect calls (4,285 per frame). Of the direct calls, 213,501,509 were already cloned locally, 49,211,933 were self calls, 1,139,068 targeted shims and 205,805,280 crossed modules.

Matching this profile to emitted edges gives 20,003,977 dynamic register calls across 115 sites and 56 executed targets. That covers 9.72% of cross-module calls and 4.26% of all direct calls. Requiring the shared stack signature reduces coverage to 19,736,684 calls. Of these, 16,513,534 can forward at least one load, with 16,823,918 loads forwarded on the serial path. Counts are projected from an instrumented control at `03927b11a`. All timings use uninstrumented binaries.

Six calls from `415590` and one from `415380` scan strings in `44ec60`. Each executed 1,349,105 times. Their 9,443,735 calls account for all but 1,041 calls to that function. The fill loop in `40a360` ran 5,999,664 times from `40a3f0`. Together the eight sites executed 772 times per frame, or 7.50% of cross-module calls.

## Machine code at the eight busiest sites

The baseline spends about 69 instructions on the boundary of a 144-instruction string scan and 63 of 253 on a fill. The boundary approaches half of the cost for the scan. Neither case proves the boundary costs more than the body. The remainder still includes guest bookkeeping. The instruction counts below estimate dynamic averages on successful paths. An inlined call has a single combined region.

The paired columns count reads / writes. CPU covers guest registers and flags. Guest includes stack and data. Spill counts explicit host stack accesses outside incoming or outgoing arguments and frame pushes or pops. Args counts those host stack arguments. Frame counts host register pushes / pops. PC records a remaining continuation comparison.

### String scan at `44ec60`

| Build | Caller | Callee | Total | Boundary | CPU | Guest | Spill | Args | Frame | PC |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Reference | 29.71 | 114.41 | 144.12 | 68.71 | 12.71 / 11.57 | 8.5 / 4.04 | 0 / 0 | 0 / 0 | 5 / 5 | 1 |
| Registers | 24 | 88.52 | 112.52 | 43 | 6 / 6 | 5.51 / 3.95 | 0.86 / 0 | 2 / 2 | 4 / 4 | 1 |
| + stack words | 26 | 86.54 | 112.54 | 49 | 6 / 6 | 4.52 / 3.92 | 0.86 / 0 | 3 / 3 | 4 / 4 | 1 |
| + ThinLTO | 28.71 | 87.49 | 116.2 | 51.71 | 6 / 6 | 4.56 / 3.98 | 4 / 0 | 3 / 3 | 4 / 4 | 1 |
| + force inline | — | — | 77.14 | 16.86 | 0 / 6 | 2.61 / 4 | 1.86 / 0 | 0 / 0 | 0 / 0 | 0 |

### Dword fill at `40a360`

| Build | Caller | Callee | Total | Boundary | CPU | Guest | Spill | Args | Frame | PC |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Reference | 32 | 221.34 | 253.34 | 63 | 10 / 13 | 7.13 / 52.88 | 0 / 0 | 0 / 0 | 4 / 4 | 1 |
| Registers | 17 | 189.87 | 206.87 | 33 | 3 / 5 | 6.99 / 50.17 | 0 / 0 | 0 / 0 | 5 / 5 | 1 |
| + stack words | 17 | 189.51 | 206.51 | 36 | 3 / 5 | 6.02 / 50.19 | 0 / 0 | 0 / 1 | 5 / 5 | 1 |
| + ThinLTO | 17 | 190.23 | 207.23 | 34 | 3 / 5 | 6 / 53.27 | 0 / 0 | 0 / 1 | 4 / 4 | 1 |
| + force inline | — | — | 175.5 | 13 | 0 / 0 | 5.01 / 48.49 | 1 / 1 | 0 / 0 | 0 / 0 | 1 |

The scan saves 31.60 instructions with register arguments and the fill saves 46.47. Forwarding the stack word removes about one guest read in each, with a parallel-execution check and an extra host stack argument in the scan. With ThinLTO the six sites in `415590` have 3, 4, 5, 5, 5 and 5 explicit host reloads, up from 0, 1, 1, 1, 1 and 1. The forced-inline variant removed all 21 static calls to these targets. The scan loses the continuation check, but the fill can overwrite its own guest return address and still has to check it.

## What LLVM could prove

The [register summaries](../win32/pe-interp/jit/src/llvm_abi.rs) track read-before-definition, may-def, must-def and preservation. Only eligible direct calls get a specialized entry. The guest PC and one output travel back as two i32 values. The ordinary dispatcher remains available. [Guest stack forwarding](../win32/pe-interp/jit/src/llvm_args.rs) retains guest stores and uses ordinary reads when parallel execution makes forwarding unsafe.

The two optimized bodies measure 193 and 162 instructions against a default ThinLTO import threshold of 100. Letting LLVM import up to 200 still left inlining costs of 490 and 410 against a 225 threshold. An extra hint experiment at 525 removed all eight hot calls. Across four warm pairs against forwarding alone, cycle AM / GM was 0.99924 / 0.99924 and time AM / GM was 1.00023 / 1.00023. Retired instructions fell 1.33%. This evidence favors increasing the number of eligible edges over raising the threshold globally.

## Reproduction and limits

* [Build identifiers and hashes](tcir-direct-calls/binaries.tsv) and [all runs](tcir-direct-calls/runs.tsv) cover one warm-up and five retained rounds. Each build ran in each position once on CPU 3 of an i7-10850H. SMT sibling activity stayed at or below 0.13%. All 30 runs matched 20 checkpoints, ending at hash `51e5c657`, 506 frags and travel 4,073,777. The dedicated oa_dm4 server used eight clients, native game VM, 64 MiB hunk and q3bench.cfg with `-frames 20000 -every 1000 -vm native -quiet`.
* All five used the same Rust release runtime from `03927b11a`. LLVM 21.1.8 compiled the native x86-64 IR using `opt -passes='default<O2>,function(break-crit-edges,sink,simplifycfg)' -slp-min-tree-size=8` then `llc -O2 -filetype=obj -relocation-model=pic -fixup-byte-word-insts=false`. The forced-inline trial supplied only those two definitions with `alwaysinline` in callers. The ThinLTO trial sent all 2,606 guest modules with summary and hash to the final LLD link at LTO and codegen level 2. It imported 2,572 bodies into 1,124 modules. The later production option `TCIR_THINLTO=1` uses a separate relocatable link per PE and caches the native archives. It is a distinct experiment.
* [Sites](tcir-direct-calls/sites.tsv), [callees](tcir-direct-calls/callees.tsv), [cold paths](tcir-direct-calls/cold.tsv), [function sizes](tcir-direct-calls/functions.tsv) and [combined estimates](tcir-direct-calls/summary.tsv) come from disassembly and separate local profiling on CPU 10. The caller window starts after two scan or three fill argument stores, includes the guest return push, depth check and state traffic, and ends before the guest stack adjustment. Callee boundary counts include entry, frame, state, arguments, return, applicable flag and parallel checks. Required checks count as overhead here even when eliminating them would be incorrect.
* Branch stacks sampled every 60,013 retired taken branches gave instruction estimates between consecutive branches inside each symbol. Independent precise retired-instruction sampling every 110,017 instructions, normalized by the call counts, cross-checks the estimates. One baseline sample chunk was lost. Neither method measures per-call cycles. Use the separate whole-engine runs to judge speed.
