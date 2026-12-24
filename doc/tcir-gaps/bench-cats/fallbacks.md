# Rust fallback handoff

**Start with bc.** Both active Rust bodies follow calls to the same CRT exit routine into embedded jump tables. Check control-flow discovery around calls that cannot return before adding instruction support.

## What fell back

The [coverage inventory](coverage.tsv) covers all 154 benchmark programs, including programs excluded from the averages. At both `43376d971` and `819b3269c`, `TC_IR=all` lowered 47,010 of 47,015 guest function entries across 155 PE modules. The five exceptions below have identical entry addresses, rejection addresses and reasons at both revisions. Addresses are guest virtual addresses in hexadecimal.

| Program and module | Entry | First rejected address | Diagnostic | Entry reached on the benchmark input |
|---|---:|---:|---|---|
| bc, `bc.exe`, `_yyparse` | 401000 | 401fd8 | unsupported lock, ADC | Yes |
| bc, `bc.exe`, `_yylex` | 405f60 | 406671 | unsupported, ARPL | Yes |
| gawk, `gawk.exe` | 4012f4 | 4012f4 | control flow, IRETD | No hit |
| Quake III, `q3b.exe` | 416e6f | 416ec5 | control flow, JMP | No hit in 20,000 frames |
| Bullet, `bullet.exe` | 41e09a | 41e0ae | control flow, IRETD | No hit |

The Quake III game DLL lowered all 1,138 entries. Doom 3 SIMD, Quake C, Quake assembly, spiff, SQLite and anagram also had complete guest function coverage.

## Where to look

* **bc parser.** `0x401fca` calls `0x4088a8`, identified as `_exit` in the supplied linker map. The discovered continuation starts at `0x401fcf` and runs into the table at `0x401fd0` used by the indexed jump at `0x401169`. The slot at `0x401fd8` contains target `0x4011f0`. Decoding that pointer as an instruction produces LOCK ADC.
* **bc lexer.** `0x40664d` calls the same `_exit`. The block starting at `0x406652` runs into the table at `0x406654` used by the indexed jump at `0x40611e`. The rejected byte is inside the slot at `0x406670`, whose target is `0x40638b`. The two Rust bodies had 3.21% and 7.60% of the [local cycle samples](../43376d971-expanded/profiles.tsv) respectively. These shares include useful computation. They do not estimate the speedup from IR lowering.
* **gawk.** The indexed jump at `0x4011b0` uses a table at `0x4012dc`. The apparent entry `0x4012f4` is a slot containing `0x4011cf`.
* **Quake III.** The apparent entry `0x416e6f` is inside the immediate of a PUSH starting at `0x416e6d`. The reported JMP begins inside the displacement of the CALL starting at `0x416ec1`. Check overlapping entry discovery.
* **Bullet.** The benchmark README identifies the entry as lying inside padding. We checked the translation record and whether the generated Rust entry ran. The supplied output rounds the physics results, so an output match gives weaker assurance here.

Review [call continuation discovery](../../../tc/src/gather/block.rs#L458), [scanned candidate promotion](../../../tc/src/gather/mod.rs#L464), [per-function selection](../../../tc/src/codegen/mod.rs#L1680) and [rejection reporting](../../../tc/src/codegen/tcir.rs#L1048). Preserve genuine indirect entries, calls that can return, and executable code following data. The linker maps provide diagnostics. A general fix needs to work on stripped inputs.

## Separate cases

* **Interpreter.** The baseline `Shootout-C++__EH-except` run reported 40,000 interpreter steps. Its one reported interpreter entry was `0x401184` inside the compiled block `[0x401181, 0x401195)` in function `0x401150`. An exception continuation at `0x40119b` loads that address before returning. All 591 guest functions lowered. This is a separate entry-coverage problem. The other 153 runs reported zero interpreter steps.
* **Self-modification.** Quake assembly has a guard in `0x416760` at `0x416772`. It recorded zero guard exits. The assembly replay was checked against the translated precision reference and remains outside the matched means.
* **Validation outside the 154.** The six independent MultiSource programs lowered all 955 entries. The archived UT99 translation at `43376d971` has one Rust entry in Core, `0x010bf575`, rejected at `0x010bf669` for unsupported OR. It lowered 19,948 of 19,949 entries in six modules. No UT99 execution check was done for this audit. The three sealed final programs were left untouched.
* **Helpers and runtime.** The translator classified 42,728 functions as inline and 4,282 as containing runtime helpers. No function was classified as containing an interpreter step. These classifications describe generated functions. Runtime work also includes heap management, memory copies, dispatch and function entry. Static counts cannot establish their cycle shares.

## Verification and inputs

Use the VC 7.1 inputs in `~/claude-work/bench-strings/{bc,gawk}/vc71`, the rebuilt `~/claude-work/bench-engines/q3b` and `~/claude-work/bench-cats/bullet/vc71`. Translate with `TC_IR=all`, `--sse --scan-immediates` and `THESEUS_X87_PC` unset. For each module, reconcile the F records of `funcs.map` with `ir/lowered.txt` and `ir/unlowered.txt`. This also checks for entries excluded before IR selection. The archived and current reports accounted for every entry.

For the execution check, set one-shot breakpoints on the five Rust `f_<entry>` bodies in the baseline binaries. Run the packaged inputs without arguments, and run q3b with the native game DLL, `-frames 20000 -every 1000 -hash-every 1000`. All outputs matched, including all Quake III checkpoints and final hash `f68cab83`. A missing hit only describes that execution and that out-of-line body. It cannot rule out other inputs or an inlined copy.

For the separate interpreter check, run each baseline binary with `THESEUS_IRCOUNT` set to a fresh report path and check the result. Ordinary builds record interpreter steps and guard exits. Measuring dynamic Rust and IR instruction counts requires a separate `TC_IR_COUNT=1` translation. See [the counter definitions](../../../runtime/src/ircount.rs). All coverage checks ran separately from timed comparisons.
