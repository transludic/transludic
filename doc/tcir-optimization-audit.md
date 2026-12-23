# Which translation optimizations stopped short of general use?

The best candidates for direct LLVM output are selective register forwarding at more calls, improved memory range proofs and profile-guided decisions about which code to duplicate. The original Rust frame experiment is easy to switch on in the Rust backend. Very few hot engine calls qualify for its simplest case. The LLVM experiments below tested the idea separately.

## Scope and evidence

This inventory follows code and history reachable from local refs, including archived experiments, through `c4a8d34c3` and `main` at `9473dcf91`. It includes relevant side branches and checks the companion deusex-web launchers, `NOTES.md`, `traces/jit-NOTES.md`, `traces/crender-NOTES.md` and `upstream/PR-PLAN.md`. The companion checkout was at `98d6fd14` with local notes. Entries marked **P** use that repository's commit IDs. Rewritten histories lose authorship and session metadata. This is an inventory of implementations and evidence, with no claim to identify the author of every change or recover deleted scratch experiments.

Figures in the history tables are prior observations from commit messages or companion notes. They cover different games, machines and runtimes. They do not enter the current [weighted scores](tcir-gaps.md). A supported, conditional optimization may have a good reason to remain conditional.

## Frame lifting and alias analysis in direct IR

The Rust [frame analysis](../tc/src/codegen/frame.rs) recognizes constant EBP offsets, rejects inconsistent or overlapping slots and tracks escapes and liveness. `TC_LIFT=1` uses write-through locals and reloads around operations that might invalidate them. `check` verifies them. Enabling the option also disables register masks in the Rust generator, even for functions it cannot lift. Enabling it does not activate the direct LLVM backend. That backend has handlers for `LoadSlot` and `StoreSlot` but no general guest-frame pass emitting them.

A temporary call to the same analysis during tc lowering produced this [census of four engines and 23 suite programs](tcir-frames.tsv). Static read and write sites can overlap. Plain frames have no detected escape. Invocation counts project a separate instrumented translation onto eligible guest PCs. Missing counts are unknown.

| Workload | Translated | Recognized | Escaping | Plain | Calls to plain / observed |
|---|---:|---:|---:|---:|---:|
| Quake III | 2,606 | 68 | 57 | 11 | 20,420 / 555,366,685 |
| Quake C | 1,111 | 30 | 25 | 5 | 2 / 40,364,196 |
| Quake assembly | 1,153 | 30 | 25 | 5 | unknown |
| Doom 3 SIMD | 793 | 64 | 38 | 26 | unknown |

* **Local reuse.** Replacing same-block dword reloads at 7 Quake III, 5 Quake C and 35 Doom sites gave byte-identical release executables after LLVM 21 O2. One hot escaping frame in Quake III, `44ea81`, passes a local address to `450c11`, then updates adjacent fields and writes a byte through a loaded pointer. Treating the pointed-to bytes as immutable would be unsound.
* **One-edge forwarding.** Carrying EBP slot values and validity into a successor retained original reads on alternate entries. On the serial test Doom gained 69 static branches and retired 1.23% more instructions. Quake III and Quake C changed by +0.003% and +0.009%. A separate ESP save/restore experiment changed 61 Quake III modules, increased text by 4,160 bytes and increased retired instructions from 100.499B to 100.603B. The engine checks passed. These are single-run instruction diagnostics. No cycle win was established and neither prototype ships.
* **Clang comparison.** Clang 21 and 24 at O2 both retained the two loaded entity numbers in SSA in the ordinary path of `SV_QsortEntityNumbers`. They reload on the exceptional path after `Com_Error`. In the PE translated as `41e880`, the second guest push can alias a previously read value. Restoring two saved registers through PHIs still left the comparison loads, a parallel check and alternate-entry code. The guest push must remain observable.
* **Passes.** In [128 high-traffic Quake III modules](tcir-aa.tsv), adding scalar-evolution AA to LLVM 21's standard analysis set gave identical optimized text. Loop-versioning LICM and an extra LICM pass changed 30 modules with no aggregate reduction in loads or stores. Loop versioning plus LICM produced alias scopes in just `44f790`, adding four memory operations. These counts do not measure dynamic executions. LLVM already eliminated both private register arrays in `427b90`. See LLVM's [default pipeline](https://github.com/llvm/llvm-project/blob/llvmorg-21.1.8/llvm/lib/Passes/PassBuilderPipelines.cpp#L2131-L2145), [SROA](https://releases.llvm.org/21.1.0/docs/Passes.html#sroa-scalar-replacement-of-aggregates) and [MemorySSA](https://releases.llvm.org/21.1.0/docs/MemorySSA.html).

### Facts the translator can expose safely

1. Separate private CPU fields, helper bookkeeping and guest storage where the runtime contract guarantees disjointness. Distinguish actual byte ranges, including partial-width register updates. Preserve control words and stale x87 slots when observable.
2. Track ESP and EBP as offsets from a known entry value. Propagate slots through dominated joins only with equal bases and full byte coverage. Invalidate on overlap, unknown stores, escaped addresses, callbacks and unproved calls. Preserve actual reads on independent dispatch or resume entries.
3. Record register and memory effects at direct calls and known helpers. Return SSA results where they avoid stores. For indirect calls, check live bindings and invalidate earlier proofs if nested calls can rebind. The [measured interface](tcir-direct-calls.md) forwards arguments with guest stores retained.
4. For loops, prove each strided access stays in a nonwrapping guest interval with its actual element width. Guard disjoint ranges at entry when static proof fails. Retain an ordinary copy for overlap, faults, modified code and shared-memory cases. Limit alias scopes to the checked path and its lifetime. LLVM uses analogous [runtime range checks](https://releases.llvm.org/21.1.0/docs/Vectorizers.html#runtime-checks-of-pointers).
5. Track immutable mapped data only while protection and remapping permit it. Stack, heap, mapped images and allocation identities need range and lifetime evidence. Account for free, reuse, pointer escape, thread visibility, 32-bit wrap, folded addresses and segment bases. A normal host calling convention alone supplies none of these guarantees.
6. Use private allocas or SSA for genuinely unobservable fields. Removing guest stores additionally requires proof about faults, handlers, unwind, external inspection and concurrent readers. Profiles can choose which condition to test. They cannot establish disjointness.

## Translator and runtime history

| Implementation | Last state and reason |
|---|---|
| Native register ABI, `refs/archive/args`, `ce8242b8a`, `c4c1d213a` | Passed ESP, ECX, EAX at calls. Native returned two packed words, Wasm just PC and ESP. The 84.1–84.2M instructions/frame comparison varied return packing only. `TC_REGARGS=0` retained the new signature. The archive does not establish a win against the original context ABI. |
| Writable EBP slots including arguments, `refs/archive/stack`, `3e8b59573`, `9383d79a6`, `c3a84f641`, `a06568870` | Initially default, later `TC_STACK=1` or `check`. Returned pointers, computed jumps and dirty liveness required fixes. About +1.5% instructions, +3% native text and +0.8% Wasm size with neutral cycles. |
| Write-through EBP lift, `183d0e3e6`, `e8ef15131`, `5c1a64303` | Opt-in from introduction. The 5,000-reload limit and slot liveness constrain it. Companion notes 932–938 and 1410–1422 report pal_span 14.1→6.5 ns, Liberty Island 24.3→22.3 fps. With masks, 21 nonescaping Render functions were flat and represented only 0.39% of samples. Including escaping frames raised native work by 0.9M instructions and slowed Chrome. |
| Escape handling, `8182b085e`, `6fb928774`, `cccbe63a7` | The unsafe `TC_LIFT_NO_STORE_CHECK` experiment still left SetTexture 7% above baseline instructions and was removed. The cross-block classifier of LEA uses runs only under `TC_LIFT_WHY`. There is no general optimization consuming that classification. |
| Interprocedural register liveness, `9684938d1`, `561b1084a`, `fc99fbdc7` | [Register flow](../tc/src/codegen/regflow.rs) computes backward liveness for `TC_DATAFLOW_STATS`. Rust masks use the clobber summaries. Per-site live-out filtering is missing. Notes 1349 estimated five of eight volatile reloads dead after indirect calls. Exit observability remains essential. |
| Callee-saved trust, `98226828e`, `ba1f6142f`, `cfb766ec7` | `--abi-trust` remains optional for 32-bit function mode and excludes masks. Chrome virtual call 43.0→31.6 ns. Stale EBX broke a nonlocal return. Fire.dll and Core violated assumptions. `TC_ABI=check` surveys violations. |
| ESP recovery and unchecked leaves, `refs/archive/esp`, `81a7b7e56`, `17e479107` | `TC_ESP_KNOWN` extended host live ranges, increasing pushes and pops. Leaf counter updates are skipped where proved, with interrupt and depth checks retained. Unconditional removal overflowed a Chrome worker stack. |
| One-entry indirect cache, `refs/archive/ic`, `7f41e0341` | About 80k calls/frame, 77% hit and unchanged speed. The shared 4,096-slot cache and thunk following already run. |
| Second cache, `tcperf-fixes`, `16f4dbcff`, `8c1c26c05` | Extra 16,384 entries, about 384 KiB per thread. Served about 98% of first-level misses in Crysis. Timing windows differed and one pair slowed. Recheck on identical frames. |
| Indexed call guards, `1cc3f9b46` → `e72e4aa85` | Twelve targets raised GNatives coverage from 72% to 95%, with little gain outside Chrome. `TC_CALL_GUARDS` retains two targets per eligible site. Companion launchers for UT99, RA and the demo check for local profile files that were absent in this checkout, P `816c2896` and `66470d1e`. |
| Full cold dispatcher, `c02f2af75`, `64891ad6c`, `58bca26e0` | Removed `TC_STRUCT=dual`. About 4% fewer instructions at 39% larger native text and overlapping cycles. Entry structuring and partial dispatch remain. Notes 955–971 also record unsound resume deletion, slower whole-game loop-header routing and neutral plain entry loads. |
| Modified branch dispatch, `cec678b63`, `164ecb244`, `264996b8b`, `183b1bd07`, `553b7aa42` | Direct internal branches remain. Recursive external dispatch from a retargeted loop could grow the host stack. External transfers use the interpreter exit. |

## JIT experiments and integration differences

The optional JIT, the Rust source generator and the direct LLVM backend have different lowering paths. The Wasm results below do not predict a native LLVM speedup.

| Work | Status |
|---|---|
| Direct forward branches, `jit10-tier2` `7086d7959` | Older Hitman Blood Money main-thread samples fell from 274.1 to 255.6 and 259.9 to 246.8 million cycles/present, ratio AM / GM 0.9411 / 0.9410. Recheck with virtual clock and tier two off. Both inspected heads still use the Wasm dispatcher on these edges. |
| Guarded tier-two inlining, `f5bf0a3af`, `d7cc218e0` | `THESEUS_JIT_TIER2=1` on the experiment, threshold 90%. Frequent exits and lost inline frames on replacement complicated it. Timing after the clock adjustment showed no convincing win. |
| Continue through builtins and re-form regions, `jit19-builtin` `317708d42`, `d898ef565` | Parked after a Wasm import arity failure. The 8–11M instructions/present figure came from replay. The fix and second stage still needed compilation and validation. |
| Code-page generations, `jit9-speed` `961c84eb6`, `57e7de6b3` | A summary bitmap reduced an older run from 302M to 276M cycles/frame. Parallel writers complicate invalidation. Main has its own entry epoch checks. `jit14-epochx` `463186df6` measured possible finer invalidation. |
| Adaptive workers and Cranelift options, `7516e78ae`, `e33403d03` | Four workers reduced interpreted entries during compilation but increased compiler CPU and memory. The cheaper codegen variants lost on Abe. Manual thread selection remains. |
| Dropped hot heads, `950c6166a` → `3e1a8143e` | Reverted after 0.5% less main work cost 9% additional compiler work. Sibling suppression `70f6cf235` remains on main. |
| x87 precision selection, `93fca54af`, `c2c65b81f`, `b698de1ee` | Main reverted per-operation checks after 42–118% more Rust kernel instructions. Segment checks `2d7664ce3` also cost work. Entry-mode selection `bc3d4b6fc`, `eeb76f540` and opt-in PC24 `e907bbdef`, `3fa30cce4` are on the integration line. The measured native branch still honors PC24. Directed copies here do not represent the later 53-bit default. |
| Spill policy, CPU64 boxing and NaN handling | Ordinary spills `12eb3ad36` ship for Wasm. Native keeps volatile Rust spills for store forwarding. Boxing `dc3b5dc3a` was undone by `3f532f8c6`. Packed and scalar NaN fixes `98837b288`, `996d6328a`, `b7437d094` were backed out after large kernel costs. Interpreter repairs later landed. Keep operand order and payload behavior in translated code. |

Main already uses JIT entry epochs, chaining, grouped store checks, unused vector-bank elision and self-loop flag liveness in applicable modes (`6d9c04c4e`, `3094652f0`, `5dbb2154b`, `f312403cf`, `f5c3385a8`). Their absence from an older branch is an integration difference. Register masks, flag liveness, structured loops and split x87 plans likewise have active users.

## Profiles, runtime and engine-specific work

| Work | Deployment and limits |
|---|---|
| Native PGO, P `74f2f61f`, `6b78e635`, `68911196` | Manual Rust experiment, notes 1278–1325. About 4.5–5.5% fewer cycles. Training and use builds took roughly an hour each. Only 13 indirect calls promoted, 270 missing targets. Historical runner directories are gone. Retest with current profiles and direct IR. |
| Native feedback in Wasm, `fbc8dbb41`, `f7fd4bc96` | Optional `WASM_RUSTFLAGS` plus P `tools/pgo_rename.py`. Initially 41.5% of counts matched. After toolchain and inlining changes Chrome instructions fell 4.4%, cycles stayed level. Outlining saved only 2.6 KB on Render. |
| Native replacement hooks, `d3c725b0c`, `a1be52aa8`, P `9161e7cf`, `e995874b` | The private per-function lift experiment reported 6–8% lower cycles/frame for OccludeBsp and passed 80 sampled checks. The generic hook exists. The implementation is game-specific and `THESEUS_LIFT` controls replacements independently of `TC_LIFT`. |
| Hot/cold module split, `6810558fe`, `f7b5a389c`, `b70d55da8` | `TC_KEEP_FUNCS` and `THESEUS_COLD` enable profile pruning and interpreter fallback while cold code loads. This targets browser startup. |
| Parallel execution, `5b2daeedc`, `721e9a15d`, `7f7f302a2` | Usually opt-in with `THESEUS_THREADS=parallel`. Some Crysis configurations use it. Guest locks and bot restrictions prevent a universal switch. Lock bypass, CAS and handoff work remains on side branches (`b9adf8db6`, `050adeb66`, `ec53a45b3`, `033130bbc`, `38b67a0fb`). |
| Polling handover, `970b95d6d`, `31fd594cc` | `THESEUS_LOCK_YIELD` can help a waiting producer but penalizes common nested critical sections. |
| D3D9 render thread and replica diffs, `1485a1177`, `02c870a2c`, `39a640ae7` | Deferral landed behind native `THESEUS_D3D9_CS`. Smaller row deltas remain on `d3d9cs-diff` at `0d9ef33fe` and `8359dc34f`. Signed-zero equality required the second fix. |
| WebGPU merging and arrays, `4bf8dd0f6`, `2b1237fd7`, `544d2793d` | `THESEUS_D3D9_MERGE` and `THESEUS_D3D9_TEXARRAY` helped one Halo page workload. Hitman results were inconclusive and allocations could double used layer size. Async pipelines `6387b5901` can skip draws, unlike normal cache warming. |
| Present and device resources | `THESEUS_PRESENT_WAIT` (`d31e6bf6f`) targets audio starvation. `THESEUS_D3D9_PACE` (`ddbe74374`, `c0b7dea4c`) can cap high-refresh displays. Discarding managed texture copies (`24c2f9233`, `7a8939b52`) trades memory against device-loss recovery. |
| Footprint and tools | CP936 reverse-table reconstruction `790bb327f`, `2876073ba`, `7fd61ae30` remains on `k32cpsz-fixes`. Global line-tables-only `f8905a37c` is a build-cost change already used on generated modules. The sampler `6d59831c8` was removed in `c8cf841a8` in favor of psample. The ideal x87 generator P `39fcbc59` is a benchmark model. |

Rust ThinLTO, optional Wasm size optimization, native NVIDIA threaded GL, D3D9 caching, applicable compressed textures and StarCraft SCode already have deployment paths. The newer direct LLVM ThinLTO option was measured separately in the [call study](tcir-direct-calls.md).
