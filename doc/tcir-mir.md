# Which Rust optimizations matter to tc?

Turning off Rust MIR optimizations increased cycles by 1.98% on the arithmetic
mean and 1.91% on the geometric mean of eight programs. C++ moments accounts
for most of that effect. Its inlining experiment reproduced almost the entire
increase. The largest change in the other seven programs was 1.6%. For those
programs, a general MIR optimization deficit would be a poor explanation of
the larger gaps between the two tc backends.

These are diagnostic comparisons on one x86-64 host. They cover a selection
of difficult cases. The [cycle and instruction counts](tcir-mir.tsv) include
each measured pair. The earlier [suite survey](tcir-performance.md) uses
different revisions and a different build configuration.

## Two separate experiments

Each cell divides the median user cycles for the test by the median for its
control. Lower is faster. Each row has nine warm runs per build.

* **MIR0** compares two builds of the same generated Rust with MIR optimization
  level 0 and level 2. Both use optimized LLVM code generation.
* **Sink** compares the same tc LLVM modules with the extra passes in
  `e89cff662` and with the original O2 pipeline. The extra passes run after O2.

| Program | MIR0 / MIR2 | Sink / O2 |
|---|---:|---:|
| BenchmarkGame n-body | 1.00010 | 0.99125 |
| C++ Large-ray | 1.01091 | 0.98954 |
| ffbench | 1.00297 | 0.99400 |
| Richards | 1.01211 | 0.94436 |
| Whetstone | 1.00270 | 1.00615 |
| Shootout C++ hash2 | 0.99591 | 0.97197 |
| Shootout C++ moments | 1.11751 | 0.89399 |
| Stanford Puzzle | 1.01592 | 1.03572 |
| **Arithmetic mean** | **1.01977** | **0.97837** |
| **Geometric mean** | **1.01911** | **0.97753** |

Puzzle did less work by instruction count and took more cycles. The table
retains this regression. The subsequent paired-scan change in `621e80726`
uses all 16 bits of the mask on the first input and keeps scalar conditional
reads on the second input.

## C++ moments

The capacity check at guest PC `0x401f0e` in `0x401e80` uses the carry from
`cmp eax,ecx`. The Rust emitter's flag liveness analysis clears all five
arithmetic flags on both successor edges. At this PE call boundary Rust can
therefore discard the parity, sign, zero and overflow calculations. In the
direct LLVM backend a possible call consumes the packed flag word through a
PHI. LLVM O2 leaves the entire calculation above the conditional branch.

Splitting critical edges gives LLVM a place to compute the packed word on
just the path that needs it. The common path branches on the unsigned
comparison. The exceptional path still observes the original flags. The
assumption behind `TC_IR_PE_FLAGS=abi` is unnecessary for this optimization.

The same loop converts an integer to double, conditionally adds a correction,
then stores the result. Setup and output calls outside the loop had kept tc
from using a fixed x87 stack. The cost estimate in `4dcd31084` considers
the loop's own work. The existing stack proof and the return guards remain
in force. LLVM can now keep the converted value in SSA across the join.

The following means use the ratio for each individual warm pair. These are
different controls. The last row directly measures the remaining gap.

| Experiment | Test / control | Pairs | AM | GM |
|---|---|---:|---:|---:|
| MIR0-single | MIR level 0 / level 2 | 13 | 1.11840 | 1.11837 |
| NoInline | MIR inlining disabled / normal | 13 | 1.11109 | 1.10920 |
| NoGVN | MIR global value numbering disabled / normal | 13 | 0.99841 | 0.99840 |
| Stack | New x87 selection / prior selection | 17 | 0.88325 | 0.88323 |
| StackSink | Extra passes / O2, both with new x87 selection | 17 | 0.91557 | 0.91553 |
| BothVsRust | Both changes / optimized Rust | 13 | 1.04084 | 1.04081 |

With both changes tc retired 49.73 million instructions versus Rust's 58.22
million, yet still took 22.48 million cycles versus 21.59 million. The
MIR experiment identifies a benefit to Rust inlining in this program.
It does not attribute the remaining gap to a particular call site.

## Quake III

The separate `Sink-Q3` test rebuilt all 2,606 translated modules using the
same link inputs. Six warm pairs of 20,000 frames gave 0.99296 AM and 0.99296
GM for cycles. Median cycles fell from 55.206 billion to 54.856 billion.
The executable's `.text` shrank from 14,375,874 to 14,321,714 bytes. Every run
matched the expected hash `51e5c657`, 506 frags and travel of 4,073,777.
This measures the pass sequence in isolation. Suite comparisons give each
engine weight ten and each LLVM program weight one.

## Reproducing the comparisons

* Use the same VC 7.1 PE inputs as the survey. Pin alternating builds to one
  core on the i7-10850H. Record `cycles:u` and `instructions:u` with perf
  stat. Check output and exit status and discard the first run of each build.
  The figures here include process startup.
* For the program diagnostics use release builds with
  `CARGO_PROFILE_RELEASE_LTO=off` and `CARGO_PROFILE_RELEASE_DEBUG=0`.
  Apply rustc 1.94.1's `-Zmir-opt-level=0` or `-Zmir-opt-level=2` only to
  translated Rust libraries. Use `-Zmir-enable-passes=-Inline` or
  `-Zmir-enable-passes=-GVN` separately for the single-pass experiments.
  These unstable flags require a compiler that accepts them. Keep all
  runtime dependencies and the final executable's options fixed in each pair.
* For inspection, emit Rust LLVM IR twice with `--emit=llvm-ir`, once
  with `-Cno-prepopulate-passes` and once without. Use `-Zdump-mir` for
  the selected function. Compare the generated function body as well as
  its entry wrapper. Inspect assembly after linking to check which loads,
  flag calculations and calls actually survived.
* The Rust inputs were generated at `9854a82d5` and the eight-program
  direct LLVM inputs at `b6955c8d7`. The stack and Quake III experiments
  start at `b6d38aed3`. Use default f64 windows and strict call flags.
  Compare LLVM 21.1.8 `opt -O2` with
  `opt -passes='default<O2>,function(break-crit-edges,sink,simplifycfg)'`
  and use the same `llc -O2` settings for both builds.
