# Where LLVM optimization level matters

In a 20-program comparison, moving both LLVM stages to level 3 reduced warm cycles by about 0.5% and grew the selected machine code by 4.9%. The largest reproducible gain came from block placement in Reed–Solomon.

The [earlier engine measurements](../tcir-gaps.md#does-o3-explain-the-rust-gap) cover every module of each engine. The three engines with matching outputs had a cycle AM of 0.99862 and GM of 0.99860 at level 3 relative to level 2.

## Method

* Rust on main at `68974e5c7` uses Cargo release level 3 and ThinLTO. Cargo reported level 3 for both the generated C++ moments crate and its executable. Saving the post-optimization bitcode reproduced the reference build ID `b4e70dcd41aedae8a878a088f459407200db572e`.
* The [selected tc modules](opt59-selection.tsv) come from `cbaad7324` and include hot guest functions and nearby helpers. Both sides use the same non-LTO linker archive from a `bd54f5901` scratch build for the other objects and the same release binary for the startup control. This isolates the two LLVM stages. These mixed builds are excluded from full-release scores.
* The baseline uses LLVM 21.1.8, `opt -passes='default<O2>,function(break-crit-edges,sink,simplifycfg)'` and `llc -O2`. Each trial changes the default pipeline, the machine code optimization level or both. Both sides keep the same target, PIC, byte/word fixup workaround, SLP threshold and module-specific loop flags.
* The X1 rotated run order on CPU 3. All outputs matched. Discard round zero of each [experiment](opt59-pairs.tsv). The two digits in the level column give the `opt` and `llc` levels in that order. Each warm pair contributes its cycle ratio against level 22 in the same round. Within a trial every program has the same number of pairs and equal weight. For the adjusted column subtract the median warm startup cost for each level in its own trial before taking each ratio. Startup noise matters most on the shortest programs.

| Trial | Programs | Warm pairs each | Whole cycle AM / GM | Startup-adjusted AM / GM |
|---|---:|---:|---:|---:|
| Both at level 3 | 20 | 11 | 0.995038 / 0.994976 | 0.995647 / 0.995503 |
| Only `llc` at level 3 | 10 | 17 | 0.993064 / 0.992959 | 0.990826 / 0.990650 |
| Only `opt` at level 3 | 10 | 17 | 0.999080 / 0.999027 | 0.992751 / 0.992607 |

Of 125 selected objects, 112 had different `.text` bytes. Those sections totaled 341,903 bytes at level 2 and 358,529 at level 3 across all 125 objects. The table reports whole-process warm cycle AM / GM. A dash means that stage was not tested separately.

| Program | Both at level 3 | Only `llc` at level 3 | Only `opt` at level 3 |
|---|---:|---:|---:|
| `Adobe-C++__loop_unroll` | 1.003023 / 1.002960 | — | — |
| `BenchmarkGame__nsieve-bits` | 0.996301 / 0.996295 | — | — |
| `Misc__ReedSolomon` | 0.980063 / 0.980059 | 0.978202 / 0.978198 | 0.999902 / 0.999902 |
| `Misc__ffbench` | 0.999623 / 0.999615 | — | — |
| `Misc__perlin` | 1.003999 / 1.003991 | — | — |
| `Misc__whetstone` | 0.992952 / 0.992836 | 0.988461 / 0.988411 | 1.000505 / 1.000489 |
| `Polybench__2mm` | 0.982865 / 0.982846 | 0.997864 / 0.997800 | 0.999231 / 0.999152 |
| `Polybench__3mm` | 1.011157 / 1.011116 | 1.004335 / 1.004284 | 1.002593 / 1.002568 |
| `Polybench__adi` | 1.001455 / 1.001453 | — | — |
| `Polybench__doitgen` | 0.989258 / 0.989248 | 0.996222 / 0.996137 | 0.998058 / 0.998038 |
| `Polybench__floyd-warshall` | 0.994404 / 0.994402 | 0.994339 / 0.994335 | 1.003200 / 1.003189 |
| `Polybench__nussinov` | 0.991234 / 0.991187 | 0.986891 / 0.986876 | 0.991167 / 0.991106 |
| `Polybench__seidel-2d` | 0.999268 / 0.999268 | — | — |
| `Polybench__syr2k` | 0.997469 / 0.997436 | — | — |
| `Polybench__syrk` | 0.996959 / 0.996947 | — | — |
| `Polybench__trmm` | 0.995609 / 0.995560 | — | — |
| `Shootout-C++__EH-except` | 0.984184 / 0.984011 | 0.985810 / 0.985387 | 1.001230 / 1.001068 |
| `Shootout-C++__moments` | 0.993163 / 0.993142 | 1.000710 / 1.000689 | 0.997712 / 0.997680 |
| `Shootout-C++__strcat` | 0.998134 / 0.998098 | — | — |
| `Stanford__RealMM` | 0.989637 / 0.989589 | 0.997805 / 0.997763 | 0.997206 / 0.997132 |

## Reed–Solomon

In the optimized IR of guest `401220`, both pipelines produced 44 multiplies and 202 PHIs across the module. With the level-2 IR fixed, LLVM's machine pass dumps for `t_401220_ret` first diverged at `block-placement`. A conditional load and XOR jumped to a shared store, load, comparison and conditional branch. The level-3 placement pass duplicated this short tail on the incoming edges. The module's unconditional jump count fell from 38 to 24, while its text grew from 1,957 to 2,157 bytes.

Running `llc -O2 -tail-dup-placement-threshold=4` reproduced the level-3 text in all four tested modules. A threshold of three still produced the level-2 text in `401220` and `401410`. On the same inputs, changing only `llc` gave 0.978202 / 0.978198 cycles over 17 warm pairs. Changing only `opt` gave 0.999902 / 0.999902.

## Holding the Rust backend fixed

On nine selected programs, rebuilding **main Rust** at level 2 cost 0.15% in whole cycles and 0.28% after startup subtraction. Whole-cycle AM / GM were **1.001508 / 1.001495**. Startup-adjusted AM / GM were **1.002806 / 1.002784**. The measurements show a small aggregate effect on this sample. Individual results depend on the host.

Both builds use generated Rust from `68974e5c7`, the same release configuration and ThinLTO. The test build sets `CARGO_PROFILE_RELEASE_OPT_LEVEL=2` for the whole workspace, including the runtime. Compare with the unchanged level-3 release. For each [X1 run](rust-levels.tsv), the harness checked output, pinned to CPU 3, rotated order and discarded round zero. Each program contributes one ratio of warm medians to the means. The adjusted ratio subtracts the median cycles of a startup program built at the same level in the same batch on each side. The last column shows the distribution across pairs before startup subtraction.

| Program | Pairs | Whole 2 / 3 | Adjusted 2 / 3 | Paired cycle AM / GM |
|---|---:|---:|---:|---:|
| `Adobe-C++__loop_unroll` | 8 | 1.009864 | 1.010029 | 1.007177 / 1.007166 |
| `BenchmarkGame__n-body` | 8 | 0.999993 | 1.000006 | 0.998429 / 0.998313 |
| `Misc-C++__Large-ray` | 8 | 1.002533 | 1.002551 | 1.011070 / 1.010820 |
| `Misc-C++__stepanov_container` | 5 | 1.000714 | 1.000714 | 0.999977 / 0.999970 |
| `Misc__dt` | 11 | 1.000025 | 1.000040 | 1.000004 / 1.000004 |
| `Misc__flops-7` | 11 | 0.988976 | 0.988687 | 0.988761 / 0.988761 |
| `Misc__whetstone` | 11 | 1.003917 | 1.004251 | 1.005711 / 1.005691 |
| `Shootout-C++__moments` | 11 | 1.003254 | 1.004768 | 1.001642 / 1.001616 |
| `Stanford__RealMM` | 11 | 1.004300 | 1.014210 | 1.004974 / 1.004940 |

### Why the host matters for `flops-7`

For guest `401000`, saving the optimized ThinLTO bitcode reproduced both measured Rust build IDs. The level-2 function has 30 scalar double divides. At level 3, six two-lane divides replace 12 of them. The disassembly has the corresponding `divsd` and `divpd` counts. In both cases the accumulator still consumes the quotients in order.

The tc level-2 build at `eeb5a9cb8` keeps this chain scalar. In the [deeper SLP experiment](division-pairs.tsv), replacing `-slp-min-tree-size=8` with `-slp-recursion-max-depth=32` allowed 11 paired divides in the fast loop of 24 quotients. No reassociation was enabled. Each cell below compares with main Rust level 3 on the same machine. The local series used 28 warm pairs per candidate on CPU 10. X1 used 11, 5 and 18 respectively on CPU 3.

| Build | i9-13900H cycle AM / GM | X1 cycle AM / GM |
|---|---:|---:|
| Rust level 2 | 1.264287 / 1.263988 | 0.988761 / 0.988761 |
| tc level 2 | 1.264532 / 1.264296 | 0.987029 / 0.987029 |
| tc level 2 with deeper SLP | 0.876967 / 0.876343 | 1.006177 / 1.006177 |

The scalar lowering wins on the X1 and loses on the i9-13900H. A global change to the SLP policy would trade performance between these hosts.

### Rust engine builds

On the three engines with matching Rust and tc output, the level-2 Rust build took **0.986661× AM and 0.986524× GM** of level-3 Rust cycles. Doom 3 SIMD accounts for most of the difference. This experiment leaves main Rust at level 3 as the performance baseline.

The [engine runs](rust-engine-levels.tsv) used the same generated main Rust sources at `68974e5c7`, release ThinLTO, the default x87 precision setting and X1 CPU 3. Each engine contributes one ratio of warm medians. Discard round **one** in this file. Counts include startup. The last row compares the two Rust levels against main Rust's own frame log. Both agree with it, but 959 of the 973 frames differ from the [PC53 reference](asm-precision.md), so the row is excluded from the means.

| Engine | Warm pairs | Cycle median 2 / 3 | Instruction median 2 / 3 | Paired cycle AM / GM |
|---|---:|---:|---:|---:|
| `q3` | 4 | 0.998059 | 1.002990 | 0.998134 / 0.998133 |
| `qbench` | 8 | 0.998409 | 0.997454 | 0.999209 / 0.999208 |
| `d3simd` | 3 | 0.963514 | 0.966589 | 0.962771 / 0.962768 |
| `qbench_asm` | 8 | 0.999414 | 1.004654 | 1.000132 / 1.000130 |

#### Doom 3 SIMD at guest `43f630`

Saving the optimized ThinLTO bitcode reproduced each Rust executable's build ID. The level-2 entry uses scalar single-precision arithmetic. At level 3 the bitcode contains both two- and four-lane float multiplies and adds. In a hot loop, packing the values and extracting the results costs more instructions than the vector arithmetic saves.

| Build | Loop through first back edge | Static instructions | Arithmetic |
|---|---|---:|---|
| Rust 2 | `658a30–658bcc` | 89 | 8 `mulss`, 8 `addss` |
| Rust 3 | `6593f0–659602` | 125 | 2 `mulps`, 2 `addps` |
| tc 2 at `37330ce33` | `fc9e50–fc9e8e` | 16 | 2 `mulps`, 2 `addps` |

The Rust level-3 loop contains 12 `shufps`, 12 `movaps` and 24 `movd` instructions. The tc loop loads four vectors directly from guest memory and keeps the accumulator packed. These are instruction counts for one path. They do not establish how much of the whole-engine cycle change comes from this loop. Local CPU 6 cycle samples attributed 3,364 of 35,204 samples to the Rust level-2 entry and 4,422 of 37,030 to level 3.
