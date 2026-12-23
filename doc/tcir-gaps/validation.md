# Independent validation

## Eight additional programs

Keep timberwolf, bullet, jpeg, health, lencod, rijndael, obsequi and nbench
as independent transfer checks. Their supplied baseline is VC 7.1. Use weight
one per program. The [comparison](bench-cats/report.md) of `819b3269c` with
`43376d971` gives **1.00014× AM / 1.00013× GM** on the eight. No group gain
was demonstrated. Continue generalizing existing analyses before adding rules.
The programs were selected for losses against VC, so they test transfer to
difficult cases. They cannot estimate performance on a random application.

For the [fallback audit](bench-cats/fallbacks.md) we checked generated entry
counts, runtime interpreter counters and whether Bullet reached its single
Rust entry. No hotspot profiling or tuning used these programs. The three
reserved final programs remain separate and sealed.

## Split for the expanded baseline

Every profiled program belongs to tuning, including all ten new string
programs. Keep the following validation programs out of code inspection,
profiling, site counts and optimization choices. Replace a program if it
becomes a tuning example.

| Category | Tuning examples | Independent checks |
|---|---|---|
| Engines | Quake III, Quake C, Doom 3 SIMD | UT99 |
| Numerical loops | N-body, PolyBench | MiBench telecomm-FFT |
| Integer control flow and calls | Richards, Dhrystone | FreeBench fourinarow, Olden treeadd |
| Strings and data structures | The ten string programs, lists | Olden bisort, Olden tsp, Ptrdist ft |

The data-structure checks cover pointers and trees. This split still lacks
an independent text scanner. Keep the sealed final cases separate. Use small
extracted functions for game code generation checks and avoid full game builds.
Halo, Crysis and Hitman have supplied examples and count as tuning.

## Transfer from 43376d971 to dc09548f6

The six MultiSource programs measured **1.00149× AM and 1.00145× GM**
across 30 warm pairs on X1 CPU 3. The ratio of medians per program gives
1.00262× AM and 1.00259× GM. [Every output and exit status matched](43376d971-expanded/validation.tsv).
The timing includes startup. Four programs had effectively unchanged
instruction counts. The group showed no speedup. The next step is to
generalize the recent work and check transfer before adding new rules.

The six translations took 31.24 seconds with 36,440 KiB peak process RSS.
The release build used 532.41 seconds and 4,753,300 KiB peak process RSS
under concurrent load. The UT99 build was stopped when the scope changed
to selected game functions. No new UT99 score is available.

## Transfer of the paired byte scan change

Retranslating all six independent inputs took 23.12 seconds with 35,928 KiB
peak process RSS. SHA-256 comparisons by relative path found all 955 LLVM
modules and 36 generated Rust files identical to the `dc09548f6` translations.
No executable code changed for these inputs. The earlier measured results
therefore apply and no new timing samples were collected. The spiff speedup
has no demonstrated benefit on this validation set. Keep the next work focused
on generalizing existing analyses. The reserved final programs remain sealed.

## Reserved for the final comparison

Keep `Extra__lua_match`, `Extra__url_parser` and `Extra__vorbis_imdct` sealed until
the main targets are met. Run the same IR, Rust and native comparisons then.
Report every ratio separately. These cases contribute no weight to the
optimization score. Do not profile them or inspect source, IR or assembly.
Investigate build failures and incorrect output as correctness bugs. If a case
is ever used for tuning, disclose that and retire it from the holdout set.

## Earlier validation set at 43376d971

The six MultiSource cases together took **1.00266× AM and 1.00262× GM**
the cycles of `fb0819f96`. The gains on the main workloads did not carry over
to this set. All runs matched VC 7.1 output and exit status after the suite's
normalization, including merging the output streams for fourinarow.

The [paired samples](validation-pairs.tsv) include round zero for auditing.
The table excludes it. Alternate the order of the two builds on one core.
Divide the newer build's user cycles by the older build's in each round.
SD is the sample standard deviation of those ratios. Use equal weights here.
The MultiSource ratios include startup. The UT99 counters cover simulated
play after warmup. UT99 is separate because the host and timing method differ.

| Workload | Warm pairs | AM | GM | SD | Old .text bytes | New .text bytes |
|---|---:|---:|---:|---:|---:|---:|
| FreeBench__fourinarow | 7 | 1.00167 | 1.00167 | 0.00051 | 3,610,034 | 3,614,034 |
| MiBench__telecomm-FFT | 7 | 1.01525 | 1.01523 | 0.00664 | 3,445,666 | 3,447,746 |
| Olden__bisort | 7 | 1.00031 | 1.00031 | 0.00432 | 3,312,818 | 3,314,402 |
| Olden__treeadd | 7 | 1.00361 | 1.00361 | 0.00151 | 3,303,746 | 3,305,250 |
| Olden__tsp | 7 | 0.99775 | 0.99771 | 0.00960 | 3,450,034 | 3,452,114 |
| Ptrdist__ft | 7 | 0.99738 | 0.99733 | 0.01111 | 3,350,754 | 3,352,818 |
| UT99 | 5 | 1.00713 | 1.00448 | 0.08157 | 30,037,682 | 30,142,690 |

The MultiSource revision is `95bd44e2419211961568c2df158db7c40f015595`.
In table order, arguments were `test.in`, `8 32768 -i`, `700000`, `20`,
`102400` and `1500 100000`. Both translations consumed the same VC builds.
On UT99, the match on `DM-Deck16][` with 16 bots, rate 20, 10 seconds of
warmup and 600 measured virtual seconds produced identical 136,568-byte
ngStats logs and 12,245 ticks in all twelve runs. The cycle spread is too
large to infer a speed difference.

### Compiler resource use

These are single timed builds with concurrent work and reused caches. They
show resource consumption only. The two UT99 builds shared a target directory
and the newer revision ran first. Peak RSS is the high-water mark reported
by GNU time for a process in the command, in KiB. Parallel workers can use
more memory in total.

| Workload | Revision | Translate seconds | Peak RSS | Build seconds | Peak RSS |
|---|---|---:|---:|---:|---:|
| MultiSource, six programs | fb0819f96 | 54.95 | 36,000 | 493.41 | 846,452 |
| MultiSource, six programs | 43376d971 | 27.92 | 35,844 | 298.48 | 847,624 |
| UT99 | fb0819f96 | 266.73 | 306,000 | 283.85 | 4,673,380 |
| UT99 | 43376d971 | 294.41 | 305,528 | 835.90 | 4,694,224 |
