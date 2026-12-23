# Transludic LLVM backend handoff for Claude

The optimization campaign is paused. Work on `codex/tcir-native`. The last compiler change is `819b3269c`, the fallback audit is `dc05c081b` and the expanded benchmark report is `a5f7a02a4`. The WIP branches below are local archives. None should be merged wholesale. No new optimizer was started for this handoff. Preserve commit hashes for review.

**Start with whole-function stack and call facts.** First measure how much work they could remove in actual games. The active limitation is that independent pieces of the compiler establish facts for their own use and discard them. In particular, encountering a nested call can invalidate an entire function's register summary. That limits coverage even when the nested callee has a simple, provable contract.

## Next work in priority order

1. **Separate costs and correct the two live Rust fallbacks.** Use the bc evidence below to fix false code discovery. Report the before/after guest coverage and cycles separately from changes to LLVM lowering. Keep the shipped end-to-end score. Track heap, runtime entry, dispatch and REP helper costs separately so their time is assigned to the right component.
2. **Build one shared analysis over the function CFG and direct-call graph.** Start with diagnostic output only. Compute stack offsets, register effects, stack argument reads, captures, memory effects and normal return adjustments. Measure the dynamic coverage of each proof and its rejection reasons, including real game examples, before changing generated code.
3. **Forward proven values and promote stack slots.** Start with write-through, nonescaping slots and direct argument forwarding. Keep guest stores until the stronger observability proof is available. Reuse facts across calls with precise effects.
4. **Extend direct register and return contracts through nested calls.** Reuse the current specialized ABI, keep generic entries, and preserve precise recovery. Measure synchronization removed, spills introduced, code size and cycles separately.
5. **Use memory effects for wider alias analysis and dead stack stores.** Start with bounded ranges and disjoint frame objects. Only remove stores when all observers and faults have been accounted for. The user permits discarding values below ESP after return.
6. **Revisit inlining, devirtualization and LLVM passes after the interfaces improve.** Compare the same hot caller/callee pairs before and after each step. Prefer removing a shared optimizer barrier to another local pattern. The last two validation rounds provided no evidence of a group win.

## Rust and interpreter coverage

At both `43376d971` and `819b3269c`, `TC_IR=all` lowered **47,010 of 47,015** guest entries in 155 modules across all 154 benchmark programs. The same five entries fell back. We reconciled every `F` record in `funcs.map` with the union of `ir/lowered.txt` and `ir/unlowered.txt`, including unscored programs. The table gives hexadecimal guest addresses.

| Input | Rust function entry | First rejected instruction | Baseline runtime check | Diagnosis |
|---|---|---|---|---|
| bc parser, `_yyparse` | `401000` | `401fd8` LOCK ADC | **Hit**, 3.21% of local cycle samples | Table at `401fd0`, slot holds `4011f0` |
| bc lexer, `_yylex` | `405f60` | `406671` ARPL | **Hit**, 7.60% | Inside the slot at `406670` holding `40638b` |
| gawk | `4012f4` | `4012f4` IRETD | No hit | Slot in the jump table at `4012dc` |
| Quake III, `q3b.exe` | `416e6f` | `416ec5` JMP | No hit in 20,000 frames | Entry inside PUSH at `416e6d`, rejection inside CALL at `416ec1` |
| Bullet | `41e09a` | `41e0ae` IRETD | No hit | Supplied README identifies padding. Rounded output is a weaker check |

**How to reproduce the runtime checks.** Use the original translated `43376d971` binaries with symbols. Resolve each `::f_<entry>` with `nm -nC`. For a PIE, set a one-shot breakpoint at its relocated address after startup. Check the program runs to normal exit and compare the result against `reference_output`. Both bc entry breakpoints fired in the same run. No other entry breakpoint fired. The addresses in the rejection column are where lowering failed. Execution of a guest function does not imply execution of that instruction. A negative breakpoint result covers the out-of-line body and these inputs only.

Run bc, gawk and Bullet with no arguments in new directories. Use the rebuilt q3b, native game DLL and `-frames 20000 -every 1000 -hash-every 1000`. All 20 checkpoint lines and the final summary matched after omitting elapsed time, including hash `f68cab83`, 506 frags and travel 4,073,777. The current compiler was retranslated for the static census. The full debugger sweep was at the baseline. [Full reproduction and addresses](tcir-gaps/bench-cats/fallbacks.md) · [per-program coverage](tcir-gaps/bench-cats/coverage.tsv).

**Why bc matters.** The CALLs at `401fca` and `40664d` both reach the same CRT `_exit` at `4088a8`. Following an assumed normal return decodes padding and jump-table data. The real indexed jumps are at `401169` and `40611e`. Review [call continuation discovery](../tc/src/gather/block.rs#L458) and [scan candidate promotion](../tc/src/gather/mod.rs#L464). Prefer a verified nonreturning target or evidence that the bytes belong to a referenced data table. Preserve genuine direct targets, legal overlapping entries and the ability to resume if a prediction fails. Do not assume a name, an aligned byte sequence or an observed lack of returns proves anything. Test a stripped binary, a call that does return, an address-taken continuation and code adjacent to a table. Adding LOCK ADC or ARPL support would leave the false CFG intact.

**Separate runtime audit.** At `43376d971` all 154 output-checked executions ran with `THESEUS_IRCOUNT` on separate untimed runs. Only `Shootout-C++__EH-except` reported interpreter execution, 40,000 steps with reported entry `401184` inside block `[401181,401195)` of `401150`. The exception continuation loads that address at `40119b`. Check resumed interior entry handling. No run reported heap-code steps or a self-modification guard exit. Quake assembly has one guard at `416772` in `416760`. Ordinary binaries report interpreter steps and guard exits. To measure dynamic IR, helper and Rust **instruction** counts, translate separately with `TC_IR_COUNT=1` and run with `THESEUS_IRCOUNT=<file>`. Keep these instrumented builds out of timings.

The six independent MultiSource checks lowered 955/955 entries. The existing UT99 archive had one more Rust body in Core at `010bf575`, rejected at `010bf669` for OR, with 19,948/19,949 entries lowered. Its execution remains unverified. No new whole-game build was made for the audit.

## WIP branch register

Each row is a separate branch. The hash is its tip. “Drop” means leave archived for evidence. “Finish” means carry the sound part into the shared analysis after validation. The WIP commits preserve experimental code, including diagnostics and known failures. They have not been qualified as a combined build.

| Branch | Tip | State and disposition |
|---|---|---|
| `codex/tcir-wip-x87-summary` | `3aa5a89ac` | **Finish the effect classification** in the shared call model. Numeric x87 leaves can preserve registers. Quake C had 219 sites, Quake assembly 206, Doom 16, Large-ray and C++ moments two each. Quake C cycles were 0.99671 AM / 0.99670 GM with SD 0.00406. Large-ray instructions rose. Do not enable on this evidence alone. Based on `fac6271a6`, which includes other trials. Review only the tip delta. |
| `codex/tcir-wip-rep-return` | `7ec88b588` | **Drop standalone.** Reuses already committed registers on a straight return after REP. Includes reversed STOS, overlapping memory and intervening stores. Doom repeated a small win. Quake III was even and SQLite lost time. Same patch as the two commits ending at `0f108312a` on `codex/tcir-rep-known-state`. |
| `codex/tcir-wip-rep-state` | `47db1cf93` | **Finish the general proof only.** Wider register residency across helpers. Preserves the pre-fault publication. SQLite and Quake III results below rule out merging the patch as it stands. Alternative to the preceding branch, with overlapping code. |
| `codex/tcir-wip-return-flags` | `87ebab70e` | **Drop.** Delay a second flags update beyond a checked return. Doom 1.00007 / 1.00007. Isolated from the REP changes on `codex/tcir-dispatch72`. |
| `codex/tcir-wip-late-flags` | `7c452e02a` | **Drop, invalid LLVM.** Broader reconstruction across forward joins produced a missing incoming PHI value in treecc `t_40b230`. Retains the diagnostic print. Trie also regressed. |
| `codex/tcir-wip-fixed-tail` | `01ec7b267` | **Drop the special case.** Bounded x87 self-call continuations, with redirect and depth tests. Two focused tests passed. The promising earlier experiment transformed one Quake function on the obsolete replay. Reuse the tests for general continuation handling. |
| `codex/tcir-wip-copy-result` | `6173e0197` | **Drop.** Inlines short x87 computations ending in a result copy. Too little independent evidence and the experiment grew text. Preserve the normal state and depth frame around REP. |
| `codex/tcir-wip-loop-wrappers` | `da2b15d2d` | **Drop the early wrapper heuristic.** Old base `c4a8d34c3`. Compare the landed wrapper work including `ea574c458`. Save nested return and re-entry tests for call summaries. |
| `codex/tcir-wip-dot-count` | `f2d0f42d3` | **Drop.** Earlier staged version of the counted-dot proof. Production history includes `0ddf16488`. |
| `codex/tcir-wip-dot-offset` | `7ed04e181` | **Drop duplicate.** Follow-up on the preceding branch. Same patch ID as `14456dfc7`, already on native. |
| `codex/tcir-wip-static-callbacks` | `a9c2799d1` | **Finish only as a source of guarded predictions** if the general points-to analysis justifies it. Two WIP commits from `6b48c018b`, including the separate callback module. Two original focused tests passed. Startup assignments and field offsets alone cannot establish a unique live target. |
| `codex/tcir-wip-dll-callbacks` | `49ee37583` | **Drop.** Cross-DLL callback scanner on `50817bf1c`. Only Quake III qualified, 145 sites. Two warm local pairs gave 0.99152 / 0.99133 with SD 0.02724 and text grew 6,128 bytes. |

The original source worktrees for `codex/tcir-loop-wrappers`, `codex/tcir-fixed-tail`, `codex/tcir-dispatch72` and `codex/tcir-x87-dots` now point to the corresponding WIP branches. The original refs are preserved. The staged and unstaged dot changes were separated in dependency order. Generated outputs under `out/` stay outside Git. The saved scratch variants are research records. Apply no branch by name without checking its base.

Already integrated work includes the same-module profile guards `6b48c018b`, checked cross-module wrappers `dc09548f6` from `codex/tcir-profiled-primary` and byte-scan change `819b3269c` from `codex/tcir-paired-backedge`. `codex/tcir-slots` was the workspace for the wider REP trial. Its tracked tree was clean. There is no pending stack-slot implementation there.

## Design for shared stack, call and memory analysis

### Where facts exist and where to connect them

| Layer | Current evidence | Proposed change |
|---|---|---|
| [Front end](../win32/pe-interp/jit/src/front.rs#L1503) and [IR](../win32/pe-interp/jit/src/ir.rs#L167) | Calls start with `Conv::Unknown` and `stack_adj: None`. Regions start with zero local slots. Register SSA indices are local to a block. Edges carry the eight GPRs and flags. | Attach verified facts to regions and edges after discovery. Keep source instruction and guest PC associations for diagnostics. |
| [Rust frame lifting](../tc/src/codegen/frame.rs) | `TC_LIFT` identifies conventional EBP frames, computes slot liveness, writes through and reloads on possible interference. The file documents a limitation for concurrent writes through escaped pointers. | Reuse the CFG and eligibility ideas, including exclusion of exception registration records. A Rust-only toggle cannot implement LLVM promotion. |
| [Call planning](../win32/pe-interp/jit/src/llvm_indirect.rs#L376) and [register ABI](../win32/pe-interp/jit/src/llvm_abi.rs#L52) | A restricted primary-entry analysis computes live, may-def and must-def masks. Nested calls, exceptional effects and split regions are barriers. `Signature::new` separately establishes a constant ESP delta under additional cost and type restrictions. | Compute semantic summaries independently of whether the emitter chooses a specialized signature. A callee with no useful register result may still have valuable stack and memory effects. |
| [Arguments](../win32/pe-interp/jit/src/llvm_args.rs) | Selected direct calls forward a small number of caller words to loads in the primary block with serial-mode checks. The specialized interface has two optional stack words. | Use reaching definitions over the CFG and the callee's read-before-write summary. Keep a bounded host argument budget. |
| [Ranges](../win32/pe-interp/jit/src/llvm_ranges.rs#L876), [spill handling](../win32/pe-interp/jit/src/llvm_spill.rs) and [scalar caching](../win32/pe-interp/jit/src/llvm_scalar.rs) | The emitter already tracks some frame origins, guards ranges, emits alias scopes and caches selected scalar accesses. A checked base address does not establish an unchanged memory value. | Share frame origins, byte ranges and invalidations through one proof interface. Represent a proven address and a reusable load as distinct facts. |
| [LLVM slots](../win32/pe-interp/jit/src/llvm.rs#L4960) and [Wasm slots](../win32/pe-interp/jit/src/wasm.rs#L1682) | LLVM allocates one uninitialized i32 per slot. Wasm locals start at zero. Both lower the operations. | Require a dominating definition or a valid reload on every path. Verify this explicitly. Use scalar SSA or promotable allocas and let LLVM choose physical registers. |

**Integration point.** At [finish_ir](../tc/src/codegen/tcir.rs#L941) all translated regions of a PE module are available before individual LLVM objects are emitted. Construct an immutable analysis result there, before signature selection. Feed it to the existing indirect and direct-call planners and [module emission](../tc/src/codegen/tcir.rs#L1140). Keep it independent of the host target. Prefer a side table for the initial analysis so the JIT and unoptimized tc path can remain unchanged. Materialize `LoadSlot` and `StoreSlot` in a verified tc transform where justified.

Key facts by module, guest entry, block and operation index. Indexes alone do not identify SSA values across blocks. When splitting, cloning, reordering or inlining regions, remap the key and its proof or discard and recompute it. Avoid a whole-program LLVM module. Same-image summaries are the first scope. A different DLL needs an explicit, compatible export contract and live binding proof. Otherwise treat its calls as unknown. Include any imported signature or body dependency in caller invalidation. Test a changed callee with a warm object cache and independently rebuilt DLLs.

### 1. Recover stack locations across the whole CFG

Use a worklist seeded at the primary entry. For each incoming GPR track unreachable, a known origin plus displacement, or unknown. Origins include the entry stack, a known image range and a symbolic argument. Keep the identity of an unknown pointer separate from proof that it targets disjoint memory. Propagate moves, LEAs, constant adds, pushes, pops and stack restoration. Recognize a saved frame pointer only while the backing bytes are proven intact. A realignment can establish a fresh aligned origin while losing the old displacement.

Merge only agreeing facts. An unknown incoming edge can kill a proof. Iterate loops to convergence, widening changing offsets to unknown. Do not seed arbitrary resumed PCs with primary-entry facts. For each direct or resumed entry either prove its own relation, build a guarded entry that establishes it, or use the generic path. Include switch defaults, poll exits, exception continuations, shared chunks and the continuations of calls. A branch that never passes a proof's guard cannot inherit it.

Track guest displacements modulo 2³². Test overlap on full byte ranges, including accesses crossing zero. Use widened bounds checks before forming a single linear host range. Do not add `inbounds`, alignment, overflow flags or dereferenceability from guest arithmetic alone.

**Example.** Let `S` denote ESP just before a near CALL, after argument pushes. The callee sees `S−4`. Its `[esp+4]` is the caller's `[S]`. A balanced `ret 8` advances ESP by 12 from callee entry and by 8 from the caller's pre-CALL position. The existing `Signature.pop` is entry-relative. `Call.stack_adj` records only the 8 extra bytes. Prove that all normal exits agree, including explicit ESP changes. Keep the field unknown for contradictory returns, unproved pivots and unsupported far exits. Validate the actual continuation before applying the normal-return delta.

### 2. Compute interprocedural contracts

Build the graph from resolved direct calls, using one node per valid entry contract. Process strongly connected components from callees to callers. For recursion, start conservatively, iterate until stable and abandon facts that cannot be proved. A recursive cycle alone cannot establish a must-definition or normal return.

* Record registers and flag bits read before definition, may-write, must-write on every normal return, and proven identical on return. Union possible effects and intersect definite effects over reachable predecessors. A conditional output can also be an input. Model partial register writes, flags, XMM lanes, x87 TOP and control/status state explicitly or mark those components unknown.
* Record byte intervals read before write, may-read, may-write and captured pointer arguments. Track which slots are initialized, which saved registers are restored unchanged and which arguments are used as pointers. Distinguish a pointer passed transiently to a proven noncapturing callee from one stored into accessible memory, returned, converted beyond recognition or passed to unknown code.
* Include observation before normal return. A function can preserve a register yet expose its incoming value to a helper, exception or callback. Track state required at calls, faults, blocked depth checks, guards, redirects and unwinds separately. Unknown calls conservatively observe the whole CPU and can invalidate reachable memory. Treat implicit operations such as REP, atomics and wide floating-point stores as real effects.
* Translate callee memory intervals into caller coordinates before invalidating values. Instantiate argument-relative effects at the actual argument. On different possible targets union possible effects and intersect guarantees. A predicted target can use its specific contract only on a checked hit. A stale target, missing owner or miss must take the ordinary call with a complete state.

Populate `Call.conv` only where evidence distinguishes conventions. A plain RET does not distinguish cdecl from a zero-argument stdcall. ECX use alone cannot establish thiscall. Keep ambiguous labels unknown while consuming independently proved effects. Neither filling in labels nor changing a calling convention attribute by itself makes guest pointers disjoint.

### 3. Promote frame slots incrementally

1. Partition proven accesses by frame identity and byte interval. Begin with consistently sized, naturally represented 32-bit slots. Reject partial overlaps initially, including byte writes into words, wider SIMD loads, variable offsets, saved return addresses and exception records. Keep exact widths and bit patterns when widening support. Use the appropriate integer bit representation for floating-point copies.
2. Retain guest stores. Cache the result only after a successful access. Forward a later read if every path has a reaching definition, no overlapping write, no unmodelled visibility event and a reason the later access cannot introduce a new fault. Reload lazily at the original use after invalidation. Never insert speculative guest loads on paths that previously skipped the access.
3. Reuse slots across proven nonclobbering calls. Invalidate only affected intervals after known writes. Where legal, guard uncertain address ranges once on a dominating edge. Keep the fast control flow with ordinary memory accesses when parallel execution invalidates caching. Recheck after callbacks or scheduling boundaries. In parallel mode require proven thread privacy to reuse ordinary guest memory.
4. Add a definite-initialization check to IR verification before enabling production slots. The current slot bound check is insufficient. Audit optimizers that assume `r.slots == 0` and the helpers that copy or inline regions. Use the original load as an oracle only where a second read is safe. Compare normal, alternate-entry and recovery executions against the interpreter.
5. Separately eliminate stores to private, dead frame bytes. The exemption begins **after** the function returns. Before then the value can be observed by another load, a saved pointer, a fault handler, re-entry, a call or an unwind. Require byte-complete deadness on each exit, no observable omitted fault or page touch, and correct stack restoration. Keep stack probes, argument stores visible to a callee, return-address behavior and exception-chain writes. Prove frame membership by origin and stack lifetime, not a raw unsigned address comparison.

### 4. Recover arguments and results across direct calls

Keep the public `t_ADDR` and checked `_ret` entry points. Extend the existing [value interface](../win32/pe-interp/jit/src/llvm_abi.rs#L396) for verified primary calls. It already supports a pair containing the continuation and a guest register result. One canonical private signature per callee avoids incompatible declarations and uncontrolled cloning.

* Avoid storing registers that will be overwritten before any observation and reloading registers whose original values survive. A restored register needs proof that the saved bytes stayed intact. A register whose value can be read by a nested callee must be available to it. Preserve the guest return PC push, depth limit, blocked-call handling, structured exception state and direction flag.
* Forward actual caller SSA values to proven stack reads, retaining guest stores. Match the final reaching store to the complete byte range. Reject overlapping partial writes and unknown intervening effects. Extend beyond the callee's primary block only where the use is dominated and has the right stack version. A loop back to the entry can invalidate an argument.
* Return the smallest profitable set of values. Keep other outputs in guest state until evidence supports another result register. Materialize all necessary state on a redirect **before** control escapes. Never replay an already executed call on a miss discovered after return. Track private values through callbacks, x87 window exits and recursive depth failure.
* Measure host register pressure, stack arguments, spills, prologues, epilogues and continuation comparisons separately on x86-64, AArch64 and WebAssembly. Avoid assuming an aggregate stays in registers. Compare ordinary dispatch, register contracts, argument forwarding and then selective inlining or ThinLTO on the same base. Keep the generic wrapper and share the implementation where alternate entries allow it.

### 5. Supply LLVM with defensible memory regions

Use a small lattice of frame objects, argument-relative intervals, known image byte ranges, allocation identities with proven lifetimes and unknown guest memory. Track access width, read/write kind, volatility, atomics, alignment, fault behavior, capture and lifetime. A static guest address is still mutable unless the runtime enforces immutability. Two incoming pointers, a stack-derived address and an arbitrary integer address can alias. A heap pointer can be reused after free. Keep unioned provenance at ambiguous joins and drop precision on unmodelled integer manipulation.

Emit disjointness only for proven pairs. Use scalar SSA or private allocas for promoted objects. For remaining accesses extend the existing scoped alias machinery rather than putting a blanket `noalias` on a guest pointer. Dynamic range tests must dominate every annotated load and store, cover complete access widths and handle wrap, zero trips, reverse traversal and a changing extent. Keep scopes distinct on cloned paths, inline instances and recursive activations. Verify the serial and parallel paths independently. Never claim an external helper is memory-free when it can inspect CPU state, touch guest memory, call back or fault.

### 6. Validation and decision points

| Stage | Evidence before enabling | Near misses and failure cases |
|---|---|---|
| Analysis only | Report coverage by independent guest body and dynamic call count. Check zero IR changes with consumers disabled. | Multiple entries, mismatched stack deltas, split functions, loops, recursion without a known base case, unresolved imports |
| Slots | LLVM verification, slot initialization, interpreter agreement and actual reduction in optimized loads | Partial writes, address wrap, inaccessible page, SEH frames, EBP reuse, escaped local, parallel writer |
| Calls | Compare all observable registers, flags, memory, x87 state and continuation on normal and exceptional paths | `ret n`, changing stack cleanup, mismatched return PC, overwritten saves, blocked depth, target replacement, callbacks |
| Alias scopes and store removal | Prove each scope and store omission independently. Compare optimized IR and final machine code with the same build minus that one change. | Aliasing parameters, a pointer into a caller frame, overlapping ranges, writes through REP, interrupted copy and stack probes |
| Deployment | Run both library suites, cross-compile changed modules, check target execution where available and verify all outputs before interpreting cycles | Warm cache after a callee contract changes, absent DLL, old caller, stale prediction, alternate entries, new host CPU |

Begin with a **diagnostic-only commit**. For each rejection, report the first lost fact and its cause. Count dynamic direct calls, target checks, state stores and reloads, usable argument words and surviving frame loads. Then implement one consumer per commit, with an independent ablation. Compare optimized tc and Clang IR and machine code for the same work. Compare main Rust bitcode where Rust wins. The original VC assembly distinguishes translator overhead from source-level optimizations the original compiler missed.

## What the measurements justify

[Instrumented call counts](tcir-gaps/43376d971-expanded/calls.tsv) show why the first investigation should include nested calls. The counts refer to function entries, not exact opportunities or time. The classifier assigned bodies with multiple features to the first matching class in the order nested calls, REP, x87, other. Do not add specializations to the denominator or treat every nested call as removable.

| Workload | Remaining `_ret` entries | Entered bodies with calls | REP class | Value interface entries |
|---|---:|---:|---:|---:|
| Quake III | 123,285,382 | 90,773,692 | 3,197,498 | 235,790 |
| Doom 3 SIMD | 43,363,768 | 11,316,541 | 21,000,972 | 0 |
| Quake C | 5,860,432 | 4,333,637 | 34,444 | 4,281 |
| Quake assembly | 4,548,647 | 2,830,755 | 34,444 | 4,281 |

### Experiments that did not justify rollout

* **REP stores.** The broad trial saved cycles in Large-ray (0.97254 AM / 0.97252 GM), but SQLite lost (1.01066 / 1.01064) and Quake III was within noise (1.00196 / 1.00196). SQLite stack references fell, which weakened the register-pressure hypothesis. The return-only version gave Doom 0.99757 / 0.99757, Quake III 1.00012 / 1.00012 and SQLite 1.00856 / 1.00855. Fewer retired instructions alone failed to predict cycles. [Paired trials](tcir-gaps/43376d971-expanded/report.md)
* **Dispatch and returns.** A separate lookup stub per indirect site grew text by about 13–104 KiB per program without a clear cycle win. Changing only the result type in three Doom functions added about 63 million instructions. The caller and callee must actually eliminate synchronization. A preserve-none experiment lost time on the former Quake III replay. Do not count it toward current scores.
* **Flags and loops.** Broader flag reconstruction helped lemon but lost on trie and failed LLVM verification on treecc. Avoid reconstructing parity based on static operation counts alone. On the matched Doom LDLT kernel, extra unrolling cost 1.7% and removing alias scopes cost 4.1%. Clang and tc already had four ordered accumulators. Frame addressing and spills remained very different. [Kernel evidence](tcir-gaps/43376d971/analysis.md)
* **Superoptimization.** The Minotaur handoff reported mostly constant comparisons and extraction cleanups. The first three rescored shapes left LLVM 21 machine code unchanged. Use it as a focused equivalence check if warranted. It did not recover cross-call state, address provenance or x87 precision facts.
* **Coverage.** The landed byte-scan change saved about 2.5% in spiff. All 955 LLVM modules and 36 generated Rust files in the six independent checks stayed identical. The new eight measured 1.00014 AM / 1.00013 GM against prior IR. Treat the next task as generalization. Avoid more rules keyed to instruction order, algorithm shape, constants or block numbering.

### Score and guardrails

The goal remains unmet. Target a startup-adjusted weighted AM of **0.98× or better against VC 7.1**, match or beat main Rust overall and in each category, and minimize the gap to Clang. Document individual losses that would require narrow optimizations. The last comparable combined score uses **one fixed IR revision, `43376d971`**, with the new inputs added. The eight new programs were also timed at `819b3269c`. There is no fresh full-suite score at that tip. The table uses startup-adjusted user cycles. Lower is better.

| Reference | Combined AM / GM | Slower / matched | Excluding programs with any Rust guest entry, AM / GM |
|---|---:|---:|---:|
| VC 7.1 | 1.30176 / 1.17734 | 70 / 125 | 1.20365 / 1.09442 |
| Main Rust `68974e5c7` | 0.74290 / 0.70194 | 5 / 125 | 0.73819 / 0.69250 |
| Clang 64 | 2.46181 / 1.91869 | 79 / 101 | 2.37135 / 1.85552 |

The VC target is 0.98 AM. IR beats Rust overall and in each measured category. The five individual losses are spiff, trie, lencod, lemon and agrep. Filtering removes Quake III at weight 20 even though its Rust breakpoint never fired. The difference between columns cannot be interpreted as Rust overhead. The user's Rosetta breakdown also points to different costs in bc (heap), spiff (string helpers), SQLite (entry overhead) and anagram (translated code). Keep those measurements separate from the X1 results.

* Weight each engine 20, each of the ten strings three and the other programs one. Count faster-than-Clang cases at parity in the Clang means. Use main Rust `68974e5c7`. Keep gawk VC-only, unmatched Quake assembly outside matched means, divergent Clang engine replays on output-matched kernels, and mandel-text, whetstone, fib2, fibo and recursive outside the averages. Report old and new corpora separately.
* Discard warmup, rotate paired runs on one pinned core and subtract matching empty-program medians. Record AM and GM, category results, individual losses, variation, unmatched runs, compile time, peak RSS and text size. Check the default precision with `THESEUS_X87_PC` unset. Use identical inputs and compiler settings. Normal timing builds must have instrumentation off.
* Follow [AGENTS.md](../AGENTS.md). Demonstrate independent eligibility in at least three unrelated tuning programs including one outside the motivating examples. Deduplicate copied library code. Record names and counts in the commit. Check selected game functions from cached artifacts or small extracts. Avoid whole-game builds. Never skip benchmark work.
* Preserve [the validation split](tcir-gaps/validation.md). Keep the six MultiSource checks, UT99 and the eight bench-cats cases out of performance tuning. The three final checks `Extra__lua_match`, `Extra__url_parser` and `Extra__vorbis_imdct` remain sealed until the targets are met. No source, IR, assembly or profiling inspection. No restricted benchmark sources or binaries in Git.
* Reproduce the report with `python3 -B doc/tcir-gaps/rank.py --base 43376d971-expanded bench-cats` and `python3 -B doc/tcir-gaps/test_rank.py`. The last compiler change passed 701 JIT and 231 tc library tests. Six changed modules compiled to wasm32 and AArch64 Linux and Darwin objects. Those are compilation checks. WIP archives have no blanket test guarantee.

[Full benchmark report](tcir-gaps/bench-cats/report.md) · [ranked cost inventory before the eight validation additions](tcir-gaps/43376d971-expanded/opportunities.tsv) · [validation history](tcir-gaps/validation.md)
