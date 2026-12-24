# Eight new programs from bench-cats

The [raw samples](samples.tsv) cover the same eight VC 7.1 executable inputs translated by three compilers, plus the original VC executables and the two supplied Clang builds. The baseline IR translator was `43376d971`. The new IR translator was `819b3269c`. The Rust backend was built at main `68974e5c7`. Lower ratios are better. All 324 invocations matched the expected output and exit status, including controls and warmups. Bullet rounds its physics results, so the comparison can miss smaller differences.

## Effect of the compiler changes

| Program | New IR / VC 7.1 | New IR / Rust | New IR / Clang 64 | New IR / Clang 32 | New IR / baseline IR |
|---|---:|---:|---:|---:|---:|
| timberwolf | 2.048 | 0.816 | 3.665 | 2.989 | 1.0058 |
| bullet | 2.024 | 0.950 | 4.009 | 3.629 | 0.9967 |
| jpeg | 1.640 | 0.968 | 2.422 | 2.090 | 1.0072 |
| health | 1.519 | 0.996 | 2.212 | 2.173 | 1.0022 |
| lencod | 1.343 | 1.017 | 2.146 | 1.911 | 0.9895 |
| rijndael | 1.339 | 0.946 | 2.564 | 1.609 | 1.0061 |
| obsequi | 1.318 | 0.947 | 1.521 | 1.336 | 0.9970 |
| nbench | 1.069 | 0.952 | 2.084 | 1.617 | 0.9966 |
| **AM** | **1.53757** | **0.94890** | **2.57792** | **2.16911** | **1.00014** |
| **GM** | **1.50393** | **0.94717** | **2.46722** | **2.06220** | **1.00013** |

Four improved and four slowed relative to baseline IR. The aggregate change is too small to establish a speedup. Lencod is the only Rust loss among these eight. The [dispersion report](dispersion.tsv) flags the Rust build of rijndael at 3.91% of net cycles. No other new row exceeded 2%. The [individual comparisons](extension-programs.tsv) include both IR revisions. These eight remain validation inputs.

## Effect of adding the programs

All rows below use `43376d971`. Adding eight unit-weight inputs puts the total matched VC weight at 202. Earlier engines still weigh 20 each and the ten strings weigh three each. The earlier results retain the rebuilt Quake III replay and the five shortcut exclusions. There was no full-suite retiming at `819b3269c`.

| Reference | Earlier AM / GM | Combined AM / GM | Slower / matched | All guest functions lowered AM / GM | Slower / matched |
|---|---:|---:|---:|---:|---:|
| VC 7.1 | 1.29207 / 1.16552 | 1.30176 / 1.17734 | 70 / 125 | 1.20365 / 1.09442 | 66 / 121 |
| Rust | 0.73431 / 0.69323 | 0.74290 / 0.70194 | 5 / 125 | 0.73819 / 0.69250 | 5 / 122 |
| Clang 64 | 2.45355 / 1.88425 | 2.46181 / 1.91869 | 79 / 101 | 2.37135 / 1.85552 | 77 / 99 |

The [filtered comparison](all-lowered.tsv) excludes every program with a Rust-generated guest function in either translation, even if it never reached that entry. This drops bc, gawk, Quake III and Bullet where they had matched controls. Filtering changes the workload mix. In particular, it drops Quake III at weight 20. The difference between columns cannot be attributed to time in Rust. Both columns include the runtime, heap, helpers, dispatch and any interpreter work. See the [fallback handoff](fallbacks.md).

| Combined category | IR / VC 7.1 AM / GM | IR / Rust AM / GM | IR / Clang 64 AM / GM |
|---|---:|---:|---:|
| Engines | 1.39206 / 1.37794 | 0.54819 / 0.51893 | No matched replay |
| Integer control flow and calls | 1.01693 / 0.92490 | 0.74632 / 0.70080 | 2.47129 / 1.60513 |
| Numerical loops | 0.96452 / 0.88881 | 0.80288 / 0.78515 | 1.89092 / 1.66667 |
| Strings and data structures | 1.86638 / 1.69491 | 0.92958 / 0.91726 | 3.02480 / 2.56295 |

The five Rust losses at the fixed revision are spiff (1.168×), trie (1.112×), lencod (1.027×), lemon (1.014×) and agrep (1.008×). Gawk remains VC-only due to issue 2950. Quake assembly is unmatched. The [prior report](../43376d971-expanded/report.md) records earlier unmatched and noisy cases. The [combined categories](combined-categories.tsv) include each family. Faster-than-Clang ratios count as one in the Clang means only. Clang 32 is a separate comparison, outside the combined score.

## Reproduction

Use the supplied `~/claude-work/bench-cats/<name>/vc71/<name>.exe`, `clang32/<name>`, `clang64/<name>` and `reference_output`. Each program runs without arguments in a fresh working directory. Translate the PE with `--sse --scan-immediates` and the corresponding backend, leaving `THESEUS_X87_PC` unset. Build in release mode. Run six rotating modes on X1 CPU 3 with one discarded warmup and five measured rounds per mode. Interleave a matching empty executable for each mode. Compare stdout, stderr and exit code using the same normalization as the string suite. Divide each warm median user cycle count minus its own startup median by the corresponding net reference median.

The [score table](extension-scores.tsv) can be regenerated from the repository root with `python3 -B doc/tcir-gaps/rank.py --base 43376d971-expanded bench-cats`. The new samples use `previous` for the older IR build and `ir` for the new one. The combined calculation takes only the older IR build and checks that the revision agrees with the [original samples](../43376d971-expanded/samples.tsv).

| Translation | Translate seconds | Peak process KiB | Release build seconds | Peak process KiB | Total .text bytes |
|---|---:|---:|---:|---:|---:|
| IR 43376d971 | 124.87 | 149,532 | 278.64 | 1,435,568 | 52,818,960 |
| IR 819b3269c | 123.41 | 149,824 | 544.49 | 6,020,032 | 53,197,072 |
| Rust 68974e5c7 | 4.74 | 95,976 | 738.00 | 5,246,452 | 35,311,744 |

The three builds overlapped and reused different caches. These single runs record resource consumption. A controlled compiler speed comparison would require equal cache state and isolated workers. No benchmark sources or binaries are included.
