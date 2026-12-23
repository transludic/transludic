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
