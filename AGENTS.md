# Working on Transludic

Transludic translates x86 games for native hosts and WebAssembly. A change is
useful when it helps real programs and preserves what the guest can observe.

## Working in the repository

- Check the branch, worktree and local edits first. Preserve other people's
  changes. Keep experiments in scratch space and stage only the intended files.
- Read the relevant code and tests before editing. Fix the cause at the layer
  that owns it. Change generators at the source and regenerate affected output.
  Keep commercial games, restricted benchmark sources and build products out of Git.
- Keep changes small and reviewable. Commit each proven optimization separately
  with its tests and evidence. Preserve review history. Omit AI attribution lines.
- When sharing work, give each agent a distinct question and scope. Share build
  artifacts, profiles and negative results. Coordinate use of the timing host.
  Report the result, uncertainty and remaining work without dumping build logs.

## Correctness and tests

- State the invariant that makes the change safe. Check guest address wrap,
  aliasing, faults, callbacks, concurrent execution, alternate entries and
  unexpected returns where relevant. Preserve observable register, flag and
  floating-point state. Keep a correct fallback when a prediction fails.
- Test changed behavior against the interpreter or another independent oracle.
  Check output and side effects. Include variants with different registers,
  widths, constants and block order, plus near misses that must take the fallback.
- Start with focused tests. For translator changes run the applicable suites
  with `cargo test -p theseus-jit --lib` and `cargo test -p tc --lib`.
  Check affected native and WebAssembly targets. State what remains unverified.

## Before implementing a performance change

1. Describe the wasted work and a general rule for removing it without naming
   a program. Look for an existing analysis or narrow rule to generalize first.
   Avoid recognizing entire functions, algorithms, benchmark constants, block
   layouts or fixed instruction sequences. Never skip the benchmark's work.
2. Check profiles, optimized IR and machine code for the same work. Compare
   with Clang and, where IR loses, Rust bitcode. Separate translator costs from
   missed optimizations already present in the original executable.
3. Count eligible sites cheaply in at least three unrelated tuning programs,
   including one outside the motivating examples. Count identical library
   copies once. Check representative game functions using cached artifacts or
   small extracts. Avoid whole-game builds for this investigation.
4. Prioritize shared causes by estimated recoverable weighted cycles. If the
   proof, independent coverage or hot-path evidence is weak, record the narrow
   case in the inventory and move on. Apply this check before delegating a fix.

## Measuring and deciding

- Compare one change at a time on the same base with identical inputs and
  settings. Verify output, discard warmup and alternate paired runs pinned to
  one core. Decide by cycles. Use instruction counts and hardware events to
  explain the result. Track compile time, peak memory and generated code size.
- Keep tuning and validation programs separate in every category. At milestones
  measure untouched validation programs without profiling or tuning them. Move
  any profiled case to tuning and replace it. If gains fail to transfer, pause
  new optimizations and generalize the recent work.
- Report arithmetic and geometric means, category results, individual losses,
  noisy and unmatched rows, and the effect of changing the corpus. Include
  program names, independent site counts and measured effects in the commit
  message. Keep the scoring protocol and results in [the performance report](doc/tcir-gaps.md).
