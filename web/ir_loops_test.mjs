// web/ir_loops.py finds a loop in a tc IR-mode build's *.ll that can go round without its loop
// barrier (deusex-web issue 3037), and says which loops tc left out on purpose. The .ll here are
// written by hand, in the shape llvm.rs prints: no build, no toolchain.
// Run: node web/ir_loops_test.mjs   (node 22 and python3; no node_modules)
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = import.meta.dirname ?? fileURLToPath(new URL(".", import.meta.url));

const tmp = mkdtempSync(join(tmpdir(), "theseus-irloops-"));
const LOAD = "  %q = load atomic i32, ptr @tcir_safepoint_requests monotonic, align 4\n";

/** A function `name` whose entry switch reaches each `[pc, label]`, then `blocks`: [label, text]. */
function fn(name, entries, blocks) {
  const cases = entries.map(([pc, l]) => `i32 ${pc}, label %${l}`).join(" ");
  return (
    `define i64 @${name}(ptr %st, ptr %mem, i32 %pc_in) {\nentry:\n` +
    `  switch i32 %pc_in, label %noentry [ ${cases} ]\nnoentry:\n  ret i64 0\n` +
    blocks.map(([l, t]) => `${l}:\n${t}`).join("") +
    "}\n"
  );
}
/** Runs the check on one crate: its .ll / .ll-x86_64 files, and its loops.txt lines. */
let n = 0;
function check(ll, lines, lowered) {
  const crate = join(tmp, `c${n++}`);
  mkdirSync(join(crate, "ir"), { recursive: true });
  const stems = new Set();
  for (const [f, t] of Object.entries(ll)) {
    const file = f.includes(".") ? f : `t_${f}.ll`;
    writeFileSync(join(crate, "ir", file), t);
    stems.add(file.replace(/^t_/, "").replace(/\.ll(?:-x86_64)?$/, ""));
  }
  const entries = lowered ?? [...stems];
  writeFileSync(join(crate, "ir", "lowered.txt"), "# entry\n" + entries.map((f) => `${f} 1 1\n`).join(""));
  writeFileSync(join(crate, "ir", "loops.txt"), lines.map((l) => l + "\n").join(""));
  const list = join(crate, "list");
  const r = spawnSync("python3", ["-I", join(HERE, "ir_loops.py"), "--jobs", "1", "--list", list, crate], {
    encoding: "utf8",
  });
  const left = r.status === 2 ? "" : readFileSync(list, "utf8").replaceAll(/^c\d+ /gm, "");
  return { rc: r.status, out: r.stdout + r.stderr, left };
}

// 0x1000 -> the loop 0x1010..0x1020 -> 0x1030.
const E = [[4096, "b0"], [4112, "b1"], [4128, "b2"], [4144, "b3"]];
/** The loop; `head`: what its head block does before its code; `skip`: a second way round. */
const loop = (head, tail = "  br i1 %c, label %b1, label %b3\n", name = "t_1000") =>
  fn(name, E, [
    ["b0", "  br label %b1\n"],
    ["b1", head],
    ["b2", tail],
    ["b3", "  ret i64 1\n"],
  ]);
const BAR = `${LOAD}  br i1 %z, label %b1_bag1, label %b1_bas2, !prof !5\nb1_bas2:\n  call void @tcir_safepoint()\n  br label %b1_bag1\nb1_bag1:\n  br label %b2\n`;
const PLAIN = "  br label %b2\n";
const row = (what) => `1000 0:1000 1:1010:${what}:1020 2:1020 3:1030`;

try {
  // A barred loop with its barrier: covered.
  let r = check({ 1000: loop(BAR) }, [row("bar-call")]);
  assert.equal(r.rc, 0, r.out);
  assert.match(r.out, /1 barriers for 1 barred loops; loops without one: 0 left out by tc, 0 barred, 0 unseen/);

  // Native unchecked rows fold Op::Barrier into the per-thread attention poll at ATTN_OFF (-8).
  const ATTN_LOAD = "  %b1_aw = load atomic volatile i32, ptr %b1_ap monotonic, align 4, !tbaa !9\n";
  const ATTN_BAR =
    `  fence syncscope("singlethread") seq_cst\n  %b1_ap = getelementptr i8, ptr %st, i64 -8\n${ATTN_LOAD}` +
    "  %b1_az = icmp eq i32 %b1_aw, 0\n  br i1 %b1_az, label %b1_ago, label %b1_aslow, !prof !5\n" +
    "b1_aslow:\n  call void @tcir_attn_slow()\n  br label %b1_ago\nb1_ago:\n  br label %b2\n";
  r = check({ 1000: loop(ATTN_BAR, undefined, "tr_1000") }, [row("bar-call")]);
  assert.equal(r.rc, 0, r.out);
  assert.match(r.out, /1 barriers for 1 barred loops; loops without one: 0 left out by tc, 0 barred, 0 unseen/);
  // Control: GEP to -8 without the atomic load does not cover the loop.
  r = check({ 1000: loop(ATTN_BAR.replace(ATTN_LOAD, ""), undefined, "tr_1000") }, [row("bar-call")]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010 bar-call blocks$/m);
  // Control: an attention poll that one path around the loop skips does not cover it.
  const attnSkipped =
    `  br i1 %s, label %b1_on, label %b2\nb1_on:\n  %b1_ap = getelementptr i8, ptr %st, i64 -8\n${ATTN_LOAD}  br label %b2\n`;
  r = check({ 1000: loop(attnSkipped, undefined, "tr_1000") }, [row("bar-call")]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010/m);
  // Control (H121): loaded pointer name must match whole-name (`%x1` must not match `%x10`).
  const attnPrefixCollision =
    `  %x1 = getelementptr i8, ptr %st.1_0, i64 -8\n` +
    `  %w = load atomic volatile i32, ptr %x10 monotonic, align 4, !tbaa !9\n` +
    `  br label %b2\n`;
  r = check({ 1000: loop(attnPrefixCollision, undefined, "tr_1000") }, [row("bar-call")]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010 bar-call blocks$/m);

  // Real tc-generated .ll-x86_64 for a function with a compiled call inside a loop
  // (`bench/vcall.exe` 0x4011b0, emitted by `TC_IR=all TC_LOOP_BARRIER=1 tc --target native`):
  // `thread_state` renames `%st` to `%st.1_0` / `%st.1_1` / `%st.3_0` around the compiled call
  // `@tr_via`, so the loop-header attention poll uses `ptr %st.1_0, i64 -8` (H121).
  const realX8664 = readFileSync(join(HERE, "ir_loops_test_vcall_4011b0.ll-x86_64"), "utf8");
  const realLoops = "4011b0 0:4011b0 1:4011c0:bar-call:4011e5 2:4011e5 3:4011f0";
  const realGeneric = fn("t_4011b0", [[4198832, "b0"]], [
    ["b0", "  br label %b1\n"],
    ["b1", BAR],
    ["b2", "  br i1 %c, label %b1, label %b3\n"],
    ["b3", "  ret i64 1\n"],
  ]);
  r = check({ "t_4011b0.ll": realGeneric, "t_4011b0.ll-x86_64": realX8664 }, [realLoops]);
  assert.equal(r.rc, 0, r.out);
  assert.match(r.out, /2 barriers for 1 barred loops; loops without one: 0 left out by tc, 0 barred, 0 unseen/);
  // Control on the real tc-generated .ll-x86_64: deleting the atomic attention load must fail.
  const realLoadLine = "  %b1_aw = load atomic volatile i32, ptr %b1_ap monotonic, align 4, !tbaa !9\n";
  assert.ok(realX8664.includes(realLoadLine), "fixture must contain the real tc attention load");
  r = check(
    { "t_4011b0.ll": realGeneric, "t_4011b0.ll-x86_64": realX8664.replace(realLoadLine, "") },
    [realLoops],
  );
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING barred: \S+ 4011b0 4011c0 bar-call blocks$/m);

  // Control: the same with the barrier's load gone.
  r = check({ 1000: loop(BAR.replace(LOAD, "")) }, [row("bar-call")]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010 bar-call blocks$/m);

  // A barrier that one way round misses doesn't cover the loop.
  const skipped = `  br i1 %s, label %b1_on, label %b2\nb1_on:\n${LOAD}  br label %b2\n`;
  r = check({ 1000: loop(skipped) }, [row("bar-call")]);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010/m);

  // One copy of the function has the barrier, another (a different define) doesn't.
  r = check({ 1000: loop(BAR) + loop(PLAIN, undefined, "t_1000_windows") }, [row("bar-call")]);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010/m);
  // The same in another function's file, where this one is inlined.
  const other = fn("t_2000", [[8192, "b0"]], [["b0", "  ret i64 0\n"]]);
  r = check({ 1000: loop(BAR), 2000: other + loop(PLAIN) }, [row("bar-call"), "2000 0:2000"]);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010/m);

  // Left out by tc: no finding, listed with its reason.
  r = check({ 1000: loop(PLAIN) }, [row("left-scan-count-mem")]);
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1010 left-scan-count-mem blocks\n");

  // A loop tc has no line for; and a jump back it didn't count to a head it left out.
  r = check({ 1000: loop(PLAIN) }, ["1000 0:1000 1:1010 2:1020 3:1030"]);
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING unseen: \S+ 1000 1010 - blocks$/m);
  r = check({ 1000: loop(PLAIN) }, ["1000 0:1000 1:1010:left-scan-count:1010 2:1020 3:1030"]);
  assert.match(r.out, /^FINDING unseen: \S+ 1000 1010/m);
  // tc's own note of one.
  r = check({ 1000: loop(BAR) }, [`${row("bar-call")} !1020>1000`]);
  assert.match(r.out, /^FINDING unseen: \S+ 1000 1000/m);

  // The jump back 0x1020 -> 0x1010 led past the test at 0x1010: that loop's.
  const past = fn("t_1000", E, [["b0", "  br label %b1\n"], ["b1", PLAIN], ["b2", "  br i1 %c, label %b2, label %b3\n"], ["b3", "  ret i64 1\n"]]);
  r = check({ 1000: past }, [`${row("left-stores-count")} ~1020>1020>1010`]);
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1010 left-stores-count blocks\n");
  r = check({ 1000: past }, [`${row("bar-call")} ~1020>1020>1010`]);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010/m);
  r = check({ 1000: past }, [row("left-stores-count")]);
  assert.match(r.out, /^FINDING unseen: \S+ 1000 1020/m);

  // A function's calls of itself as jumps: 0x1010 calls, 0x1020 returns. No loop of the game's.
  // The same jumps in a function without that lowering are.
  const folded = (init) =>
    fn("t_1000", E, [["b0", "  br label %b1\n"], ["b1", "  br i1 %c, label %b1_descend1, label %b2\nb1_descend1:\n  br label %b0\n"],
      ["b2", "  br i1 %c, label %b2_resume1, label %b3\nb2_resume1:\n  br label %b2\n"], ["b3", "  ret i64 1\n"]]).replace("entry:\n", `entry:\n${init}`);
  const none = "1000 0:1000 1:1010 2:1020 3:1030";
  r = check({ 1000: folded("  %active = alloca i32, align 4\n") }, [none]);
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1000 recursion blocks\n");
  r = check({ 1000: folded("") }, [none]);
  assert.match(r.out, /^FINDING unseen: \S+ 1000 1000/m);
  assert.match(r.out, /^FINDING unseen: \S+ 1000 1020/m);

  // Through a switch (a jump table), over several lines.
  const sw = "  switch i32 %x, label %b3 [\n    i32 4144, label %b3\n    i32 4112, label %b1\n  ]\n";
  r = check({ 1000: loop(PLAIN, sw) }, [row("bar-global")]);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010/m);

  // A loop the lowering made ahead of the game's loop 0x1020 is that loop's.
  const scan = "  br label %b1_scan1\nb1_scan1:\n  br i1 %h, label %b1_scan1, label %b1_scan1done\nb1_scan1done:\n  br label %b2\n";
  const self = "  br i1 %c, label %b2, label %b3\n";
  r = check({ 1000: loop(scan, self) }, ["1000 0:1000 1:1010 2:1020:left-scan-count-mem:1020 3:1030"]);
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1020 left-scan-count-mem blocks,scan\n");
  r = check({ 1000: loop(scan, LOAD + self) }, ["1000 0:1000 1:1010 2:1020:bar-spin:1020 3:1030"]);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1020 bar-spin scan$/m);

  // A repeated string instruction's own loop, and a bounded rep movs/stos short loop (R23).
  r = check({ 1000: loop("  br i1 %c, label %b1, label %b2\n", "  br label %b3\n") }, ["1000 0:1000 1:1010:rep 2:1020 3:1030"]);
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1010 rep blocks\n");
  // End::RepLoop: b1 (0x1010) dispatches short counts to b4 (0x1010:rep-short), which loops on itself.
  const repShort = (b1Body, b2Back) =>
    fn("t_1000", E, [
      ["b0", "  br label %b1\n"],
      ["b1", b1Body],
      ["b2", b2Back],
      ["b3", "  ret i64 1\n"],
      ["b4", "  br i1 %more, label %b4, label %b2\n"],
    ]);
  const REP_BR = "  br i1 %short, label %b4, label %b2\n";
  const BAR_REP = BAR.replace("  br label %b2\n", REP_BR);
  r = check(
    { 1000: repShort(REP_BR, "  br label %b3\n") },
    ["1000 0:1000 1:1010 2:1020 3:1030 4:1010:rep-short"],
  );
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1010 rep-short blocks\n");
  // A barred outer loop whose head starts with rep stosd: b4's self-loop is rep-short,
  // while missing the outer loop's barrier on b1 still produces FINDING barred.
  r = check(
    { 1000: repShort(BAR_REP, "  br i1 %c, label %b1, label %b3\n") },
    ["1000 0:1000 1:1010:bar-call:1020 2:1020 3:1030 4:1010:rep-short"],
  );
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1010 rep-short blocks\n");
  r = check(
    { 1000: repShort(REP_BR, "  br i1 %c, label %b1, label %b3\n") },
    ["1000 0:1000 1:1010:bar-call:1020 2:1020 3:1030 4:1010:rep-short"],
  );
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING barred: \S+ 1000 1010 bar-call blocks$/m);
  // A left-out outer loop whose head starts with rep stosd: neither the outer loop nor b4 is unseen,
  // but an uncounted back edge from 0x1030 still fails.
  r = check(
    { 1000: repShort(REP_BR, "  br i1 %c, label %b1, label %b3\n") },
    ["1000 0:1000 1:1010:left-scan-count:1020 2:1020 3:1030 4:1010:rep-short"],
  );
  assert.equal(r.rc, 0, r.out);
  assert.equal(r.left, "1000 1010 left-scan-count blocks\n");
  r = check(
    {
      1000: fn("t_1000", E, [
        ["b0", "  br label %b1\n"],
        ["b1", "  br i1 %short, label %b4, label %b2\n"],
        ["b2", "  br i1 %c, label %b1, label %b3\n"],
        ["b3", "  br i1 %d, label %b1, label %b5\n"],
        ["b4", "  br i1 %more, label %b4, label %b2\n"],
        ["b5", "  ret i64 1\n"],
      ]),
    },
    ["1000 0:1000 1:1010:left-scan-count:1020 2:1020 3:1030 4:1010:rep-short 5:1040"],
  );
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /^FINDING unseen: \S+ 1000 1010 left-scan-count blocks$/m);

  // A loop in an outlined part that is no function of the game's.
  r = check({ 1000: loop(BAR) + fn("x87_slow_1000_3_x1", E, [["b0", "  br label %b0\n"], ["b1", PLAIN], ["b2", self], ["b3", "  ret i64 1\n"]]) }, [row("bar-call")]);
  assert.match(r.out, /^FINDING unseen: \S+ x87_slow_1000_3_x1/m);

  // What it can't follow is an error, never a pass: an unknown terminator, a lost label, a
  // missing file, a function without a line, addresses that disagree.
  const cant = (x) => assert.equal(x.rc, 2, x.out);
  cant(check({ 1000: loop("  indirectbr ptr %x, [label %b2]\n") }, [row("bar-call")]));
  cant(check({ 1000: loop("  %r = invoke i64 @f() to label %b2 unwind label %b3\n") }, [row("bar-call")]));
  cant(check({ 1000: loop("  br label %b9\n") }, [row("bar-call")]));
  cant(check({ 1000: loop(BAR) }, [row("bar-call"), "2000 0:2000"], ["1000", "2000"]));
  cant(check({ 1000: loop(BAR) }, []));
  cant(check({ 1000: loop(PLAIN) }, ["1000 0:1000 1:1011:bar-call:1020 2:1020 3:1030"]));
  console.log("ir_loops_test: ok");
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
