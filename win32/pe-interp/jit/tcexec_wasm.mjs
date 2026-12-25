#!/usr/bin/env node
// tc IR mode's executed tests on wasm: the driver (deusex-web issue 2957).
//
// theseus-jit's tests, run with TCEXEC_DUMP=<dir>, write what each `check_target` run did on
// the build host (src/tests_tcwasm.rs): the generic LLVM modules of each load, compiled for
// wasm32 with the generated crate's flags (m<k>.o), and for each run its start state, the
// compiled function's exit and the interpreter's end from the same start. This script repeats
// every run as wasm: it links a load's objects into a wasm module beside the runner
// (tcexec-wasm: the runtime, its interpreter and the entries compiled code calls), with the
// runner's memory and table, plays the tests' loader (the stubs' pointers and values), runs
// the function from the recorded start, and compares its end with the INTERPRETER's recorded
// end, in the fields and flags the test itself compares. Whether the end also equals the
// build host's compiled run is reported beside it, never used as the expectation.
//
// Three kinds of run aren't a plain pass or fail, and each is counted in the summary:
// - "platform_<name>": one of the differences listed in PLATFORM below, each with its issue: what
//   the runtime itself computes differently on wasm than on x86-64, in Rust mode as in IR mode
//   (the math library behind fsin, which of two NaNs a multiply keeps). A run counts as one only
//   if it stepped one of that entry's instructions and none of the runner's list (OPS) that the
//   entry doesn't name, its end differs from the build host's interpreter's in nothing but x87
//   or memory values of that entry's shape, and its end is the runner's own interpreter's from
//   the same start. Each is printed with its issue and the listed instructions the run stepped;
//   any other difference fails, whatever the runner's interpreter makes of it.
// - "skipped_beyond": the run started with nonzero bytes above the guest memory a record holds
//   (its first MiB, all that the other tests use). Natively the guest's allocation covers all
//   32 bits of addresses: tests put strings at its top for pointers that wrap, where a wasm
//   guest has no memory, and one puts them before a guard page at 2 MiB. The bytes stay, so the
//   later runs of the same load are left out with it.
// - "skipped_rebind": the test's divide-error handler swaps the program's functions.
//
// A run with loop barriers (the record has its loop heads) has a request pending, as on the
// build host: each barrier calls the runner's safepoint, which is the tests' own (it adds 1 to
// a word of guest memory, in the interpreter's runs too). The run must reach as many safepoints
// as the build host's interpreter ran loop heads, each with the guest's memory as the
// interpreter had it there ("safepoint_runs" and "safepoints" in the summary).
//
//   node tcexec_wasm.mjs --runner <tcexec_wasm.wasm> --dump <dir> --lld <rust-lld>
//        [--shard <i>/<n>] [--only <text in the load's directory name>] [--out <results.jsonl>]
//   node tcexec_wasm.mjs --runner <tcexec_wasm.wasm> --self-test platform
//        PLATFORM's rules on made-up ends (tcexec_wasm.sh runs it before the cases)
//
// Exit status 0: every recorded run passed and every load with runs was linked; 1: not so;
// 2: usage or a broken set-up. tcexec_wasm.sh runs the whole thing.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

function usage(why) {
  console.error(`tcexec_wasm.mjs: ${why}`);
  process.exit(2);
}

const opts = {};
for (let a = process.argv.slice(2); a.length; ) {
  const k = a.shift();
  if (!k.startsWith('--') || !a.length) usage(`argument ${k}`);
  opts[k.slice(2)] = a.shift();
}
for (const k of opts['self-test'] ? ['runner'] : ['runner', 'dump', 'lld']) if (!opts[k]) usage(`--${k} is required`);
const [shard, shards] = (opts.shard ?? '0/1').split('/').map(Number);
if (!(shards >= 1 && shard >= 0 && shard < shards)) usage(`--shard ${opts.shard}`);

// ---- A wasm binary's imported memory and table limits (the JS API doesn't give them). ----
function importLimits(bytes) {
  let at = 8;
  const leb = () => {
    let v = 0;
    for (let shift = 0; ; shift += 7) {
      const b = bytes[at++];
      v += (b & 0x7f) * 2 ** shift;
      if (!(b & 0x80)) return v;
    }
  };
  const name = () => {
    const n = leb();
    at += n;
    return Buffer.from(bytes.subarray(at - n, at)).toString();
  };
  const limits = () => {
    const flags = leb();
    const min = leb();
    return { min, max: flags & 1 ? leb() : undefined, shared: !!(flags & 2) };
  };
  const found = {};
  while (at < bytes.length) {
    const id = bytes[at++];
    const end = leb() + at;
    if (id === 2) {
      for (let n = leb(); n > 0; n--) {
        name();
        const field = name();
        const kind = bytes[at++];
        if (kind === 0) leb();
        else if (kind === 1) {
          at++;
          found.table = limits();
        } else if (kind === 2) found.memory = limits();
        else if (kind === 3) at += 2;
        else throw new Error(`import ${field}: kind ${kind}`);
      }
      break;
    }
    at = end;
  }
  return found;
}

// ---- The runner. ----
const runnerBytes = fs.readFileSync(opts.runner);
const runnerModule = new WebAssembly.Module(runnerBytes);
const runnerMemory = importLimits(runnerBytes).memory;
const PAGE = 65536;

/// A runner of its own memory, initialised.
function newRunner() {
  let memory;
  const env = {};
  if (runnerMemory) {
    // Room to grow, without reserving all of the 4 GiB the module allows for every instance.
    const maximum = Math.min(runnerMemory.max ?? 65536, runnerMemory.min + 1024);
    memory = new WebAssembly.Memory({ initial: runnerMemory.min, maximum, shared: runnerMemory.shared });
    env.memory = memory;
  }
  const instance = new WebAssembly.Instance(runnerModule, { env });
  const X = instance.exports;
  memory ??= X.memory;
  X.tcx_init();
  const table = X.__indirect_function_table;
  if (!table) throw new Error('the runner exports no table');
  return { X, memory, table };
}

function bytesIn(r, len) {
  const at = r.X.tcx_buf(len) >>> 0;
  return new Uint8Array(r.memory.buffer, at, len);
}
function give(r, bytes) {
  bytesIn(r, bytes.length).set(bytes);
}
function take(r, len) {
  return Buffer.from(bytesIn(r, len));
}
const text = (r, len) => take(r, len).toString();

// What every runner instance has alike: where a case's modules go, and the table's length.
const probe = newRunner();
const SIDE = probe.X.tcx_side() >>> 0;
const SIDE_LEN = probe.X.tcx_side_len() >>> 0;
const TABLE_BASE = probe.table.length;

// ---- Linking a load's objects beside the runner. ----
const linkArgs = [
  '-flavor', 'wasm', '--no-entry', '--import-memory', '--import-table',
  `--table-base=${TABLE_BASE}`, `--global-base=${SIDE}`, '-z', 'stack-size=1048576',
  '--export-all', '--allow-undefined', '--no-gc-sections',
];
if (runnerMemory?.shared) linkArgs.push('--shared-memory', '--max-memory=4294967296');
// The stack after the data, inside the region (LLVM 22's lld puts it first, at address 0,
// unless told; older ones don't know the option and put it after).
let stackFlag = ['--no-stack-first'];
function link(dir, objects) {
  const out = path.join(dir, 'case.wasm');
  for (;;) {
    const r = spawnSync(opts.lld, [...linkArgs, ...stackFlag, ...objects, '-o', out], { encoding: 'utf8' });
    if (r.error) throw r.error;
    if (r.status !== 0 && stackFlag.length && /unknown argument: --no-stack-first/.test(r.stderr)) {
      stackFlag = [];
      continue;
    }
    if (r.status !== 0 || r.stderr.trim()) throw new Error(`lld: ${r.stderr.trim()}`);
    return out;
  }
}

// Functions the modules' objects leave undefined that a generated crate's link resolves in
// Rust's own libraries: the C library's mathematics, from the runner's (`tcx_m_<name>`), and
// the memory functions.
const usedImports = new Map();
function importsFor(r, module) {
  const env = { memory: r.memory, __indirect_function_table: r.table };
  const u8 = () => new Uint8Array(r.memory.buffer);
  const own = {
    memcpy: (d, s, n) => (u8().copyWithin(d >>> 0, s >>> 0, (s >>> 0) + (n >>> 0)), d),
    memmove: (d, s, n) => (u8().copyWithin(d >>> 0, s >>> 0, (s >>> 0) + (n >>> 0)), d),
    memset: (d, c, n) => (u8().fill(c & 255, d >>> 0, (d >>> 0) + (n >>> 0)), d),
  };
  for (const i of WebAssembly.Module.imports(module)) {
    if (i.kind !== 'function') continue;
    const f = r.X[`tcx_m_${i.name.replace(/^__/, '')}`] ?? own[i.name];
    if (!f) throw new Error(`the modules call ${i.name}, which this runner doesn't give`);
    usedImports.set(i.name, (usedImports.get(i.name) ?? 0) + 1);
    env[i.name] = f;
  }
  return { env };
}

/// A fresh runner with the load's module beside it, set up as the tests' loader does.
function instantiate(load) {
  const r = newRunner();
  const need = load.limits.table?.min ?? 0;
  if (need > r.table.length) r.table.grow(need - r.table.length);
  const C = new WebAssembly.Instance(load.module, importsFor(r, load.module)).exports;
  const at = (name) => {
    const g = C[name];
    if (!(g instanceof WebAssembly.Global)) throw new Error(`the modules have no ${name}`);
    return g.value >>> 0;
  };
  const [lo, hi] = [at('__global_base'), Math.max(at('__heap_base'), at('__stack_high'))];
  const stack = at('__stack_low');
  if (lo !== SIDE || hi > SIDE + SIDE_LEN || stack < SIDE) {
    throw new Error(`the modules lie at ${lo}..${hi} (stack from ${stack}), outside ${SIDE}..${SIDE + SIDE_LEN}`);
  }
  C.__wasm_call_ctors?.();
  const dv = new DataView(r.memory.buffer);
  dv.setUint32(at('tcx_cb'), r.X.tcx_callee(), true);
  // What the stubs' tcir_safepoint calls.
  dv.setUint32(at('tcx_safepoint'), r.X.tcx_at_safepoint(), true);
  for (const name of Object.keys(C)) {
    if (!name.startsWith('tcx_p_')) continue;
    give(r, Buffer.from(name.slice(6)));
    const f = r.X.tcx_extern() >>> 0;
    if (!f) throw new Error(`the runner's runtime has no ${name.slice(6)}`);
    new DataView(r.memory.buffer).setUint32(at(name), f, true);
  }
  // The runtime's own layout, where the stubs have the build host's.
  const layout = ['tcir_xmm_off', 'tcir_fpu_cw_off', 'tcir_mmx_off', 'tcir_mmx_stride', 'tcir_func_cache_off'];
  layout.forEach((name, k) => {
    if (C[name]) new DataView(r.memory.buffer).setBigInt64(at(name), r.X.tcx_layout(k), true);
  });
  const state = {};
  for (const name of ['tcx_parallel', 'tcx_spins', 'tcir_count', 'tcx_limit', 'tcx_requests']) state[name] = at(name);
  return { ...r, C, state, bodies: load.bodies, st: r.X.tcx_st() >>> 0, mem: r.X.tcx_mem() >>> 0, memLen: r.X.tcx_mem_len() >>> 0 };
}

// ---- A run's end (tcexec-wasm state.rs `out`). ----
const OUT = [
  ['returned to', 0, 4], ['eax..ebp', 4, 32], ['cs..ss', 36, 12], ['flags', 48, 4],
  ['x87 top', 52, 4], ['st', 56, 64], ['control word', 120, 2], ['x87 cc', 122, 2],
  ['xmm0-7', 124, 128], ['mm0-7', 252, 64], ['data window', 316, 0x200], ['stack window', 828, 0x204],
];
const OUT_LEN = 828 + 0x204;
const X87_TOP = OUT.find(([n]) => n === 'x87 top')[1];
const hex = (b) => Buffer.from(b).toString('hex');

/// The first byte at which `got` and `want` differ, or -1: with `widths` (4, 8 or both, or'd),
/// not inside a float of such a width that is a NaN in both. The tests' `first_apart`
/// (tests_tcexec_fns.rs).
function firstApart(got, want, widths) {
  const nan = (b, o, w) => Number.isNaN(w === 4 ? b.readFloatLE(o) : b.readDoubleLE(o));
  bytes: for (let o = 0; o < got.length; ) {
    if (got[o] === want[o]) {
      o++;
      continue;
    }
    for (const w of [4, 8]) {
      if (!(widths & w)) continue;
      for (let s = Math.max(0, o + 1 - w); s <= o && s + w <= got.length; s++) {
        if (nan(got, s, w) && nan(want, s, w)) {
          o = s + w;
          continue bytes;
        }
      }
    }
    return o;
  }
  return -1;
}

/// Like `firstApart`, but allows differing NaN bit patterns ONLY at exact recorded FP store
/// slots `[off, w]` inside the data/stack windows (`base` is the offset of `got[0]` in the
/// combined data+stack window, P36).
function firstApartSlots(got, want, base, fp) {
  const nan = (b, o, w) => Number.isNaN(w === 4 ? b.readFloatLE(o) : b.readDoubleLE(o));
  bytes: for (let o = 0; o < got.length; ) {
    if (got[o] === want[o]) {
      o++;
      continue;
    }
    if (fp && fp.length) {
      const abs = base + o;
      for (const [s, w] of fp) {
        if (s >= base && abs >= s && abs < s + w && s - base + w <= got.length) {
          const rel = s - base;
          if (nan(got, rel, w) && nan(want, rel, w)) {
            o = rel + w;
            continue bytes;
          }
        }
      }
    }
    return o;
  }
  return -1;
}

/// The fields `got` and `want` differ in; the flags only in `mask`'s bits. With `nan` (a record's
/// widths of the NaNs that count as the same: in XMM registers, in memory) and `fp` (exact
/// recorded FP store slots `[off, width]` in data+stack memory) as the tests' `compare`:
/// the x87 registers in use only, any NaN there for a NaN; GPRs (`eax..ebp`) must match bit for
/// bit, and memory allows NaN differences only at recorded `fp` slots. With `skipBelowEsp`
/// (true only for the frame-promoted register form, P38), stack bytes strictly below ESP are
/// skipped; portable and non-frame forms compare every stack byte. Without `nan`, every bit.
function diff(got, want, mask, nan, fp, skipBelowEsp = false, ccMask = 0xffff) {
  if (got.length !== OUT_LEN || want.length !== OUT_LEN) return [`an end of ${got.length} bytes, want ${want.length}`];
  const bad = [];
  for (const [name, at, len] of OUT) {
    const [g, w] = [got.subarray(at, at + len), want.subarray(at, at + len)];
    if (name === 'flags') {
      const [a, b] = [g.readUInt32LE(0), w.readUInt32LE(0)];
      if (((a ^ b) & mask) >>> 0) bad.push(`flags ${a.toString(16)} want ${b.toString(16)}`);
    } else if (name === 'x87 cc') {
      const [a, b] = [g.readUInt16LE(0), w.readUInt16LE(0)];
      if ((a ^ b) & ccMask) bad.push(`x87 cc ${a.toString(16)} want ${b.toString(16)}`);
    } else if (!g.equals(w)) {
      let o;
      if (nan && name === 'st') {
        const live = 8 * Math.min(8, want.readUInt32LE(X87_TOP));
        o = firstApart(g.subarray(live), w.subarray(live), 8);
        if (o >= 0) o += live;
      } else if (name === 'stack window') {
        const esp = want.readUInt32LE(4 + 6 * 4);
        const STACK = 0xf0000;
        const STACK_LO = STACK - 0x200;
        const skip = skipBelowEsp && esp >= STACK_LO && esp <= STACK + 4 ? Math.min(esp, STACK) - STACK_LO : 0;
        o = nan && nan[1] ? firstApartSlots(g.subarray(skip), w.subarray(skip), 0x200 + skip, fp) : firstApart(g.subarray(skip), w.subarray(skip), 0);
        if (o >= 0) o += skip;
      } else if (name === 'data window') {
        o = nan && nan[1] ? firstApartSlots(g, w, 0, fp) : firstApart(g, w, 0);
      } else if (nan && name === 'xmm0-7') {
        o = firstApart(g, w, nan[0]);
      } else {
        o = firstApart(g, w, 0);
      }
      if (o < 0) continue;
      const from = Math.floor(o / 4) * 4;
      bad.push(`${name} +${from}: ${hex(g.subarray(from, from + 16))} want ${hex(w.subarray(from, from + 16))}`);
    }
  }
  return bad;
}

// ---- The recorded pages. ----
const pageCache = new Map();
function page(name) {
  let p = pageCache.get(name);
  if (!p) {
    p = fs.readFileSync(path.join(opts.dump, 'pages', name));
    if (p.length !== 4096) throw new Error(`page ${name}: ${p.length} bytes`);
    pageCache.set(name, p);
  }
  return p;
}

// The exit kinds and a result's decode are the runner's runtime's (runtime exit_kind.rs, by
// tcx_exit_kind and tcx_exit): no number or form of them is written here.
const EXIT = Object.fromEntries(['RET', 'NEXT', 'JUMP', 'GAP', 'GUARD'].map((name, k) => [name, probe.X.tcx_exit_kind(k) >>> 0]));
/// The result `x` (a BigInt of 64 bits) of a compiled function of the instance `m`: [its kind, its pc].
function exitOf(m, x) {
  const d = BigInt.asUintN(64, m.X.tcx_exit(x, m.bodies ? 1 : 0));
  return [Number(d >> 32n), Number(d & 0xffffffffn)];
}
// The deusex-web issues of PLATFORM's entries.
const ISSUE_FSCALE_NAN = 2989;
const ISSUE_LIBM = 2711;

/// `m` (an instance) at a recorded run's start: undefined, or why it isn't.
function startCase(m, c) {
  const { X } = m;
  const u8 = new Uint8Array(m.memory.buffer);
  u8.fill(0, m.mem, m.mem + m.memLen);
  for (const [k, name] of c.pages) u8.set(page(name), m.mem + k * 4096);
  give(m, Buffer.from(c.s0, 'hex'));
  X.tcx_restore();
  X.tcx_tsc(c.tsc[0], BigInt(c.tsc[1]));
  if (X.tcx_pc_force(c.pc_force) !== c.pc_force) return [`the x87 precision force ${c.pc_force} didn't take`];
  X.tcx_div(c.div[0], c.div[1]);
  const first = Buffer.from(c.first, 'hex');
  const started = diff(take(m, X.tcx_out(0)), first, 0xffffffff);
  if (started.length) return [`starts apart: ${started.join('; ')}`];
  const dv = new DataView(m.memory.buffer);
  dv.setUint8(m.state.tcx_parallel, c.parallel);
  dv.setUint32(m.state.tcx_spins, 0, true);
  for (let k = 0; k < 4; k++) dv.setBigUint64(m.state.tcir_count + 8 * k, 0n, true);
  dv.setUint32(m.state.tcx_limit, c.limit, true);
  // The loop barriers' request word, and the loop heads the runner's interpreter has its
  // safepoints at (none: a run without loop barriers).
  dv.setUint32(m.state.tcx_requests, c.requests, true);
  const heads = Buffer.alloc(4 * c.heads.length);
  c.heads.forEach((h, k) => heads.writeUInt32LE(h, 4 * k));
  give(m, heads);
  X.tcx_watch(c.heads.length);
  X.tcx_failure();
  X.tcx_panic();
  X.tcx_steps(1);
  return undefined;
}

/// This build's interpreter's end from a run's start (`stop`: the address it stops before, or
/// null), as the test has the build host's; null if it doesn't get there (a trap: `m` is
/// finished).
function ownEnd(m, c, stop) {
  if (startCase(m, c)) return null;
  m.X.tcx_ops(1);
  try {
    const ret = m.X.tcx_interp(c.e, 100000, stop === null ? 0 : 1, stop ?? 0) >>> 0;
    return take(m, m.X.tcx_out(ret));
  } catch {
    return null;
  }
}

// ---- The runtime's known differences on wasm. ----
// The runner's PLATFORM_OPS, in its order (tcx_ops' bits).
const OPS = ['fsin', 'fcos', 'fsincos', 'fptan', 'fpatan', 'fscale', 'fyl2x', 'fyl2xp1', 'f2xm1', 'fprem', 'fprem1'];
const f64 = (b) => b.readDoubleLE(0);
const stepped = (ops) => OPS.filter((_, k) => ops & (1 << k));
const PLATFORM = [
  {
    // The runtime's fscale (x87_fns.rs) is one multiply of st(0) by 2^trunc(st(1)), so with a
    // NaN on both sides the result is whichever NaN the build's multiply keeps: x86-64's keeps
    // its first operand's, and the compiler makes that the power; a wasm engine may keep
    // either. The x87 has its own rule (the QNaN before the SNaN, else the larger significand:
    // SDM vol. 1 table 4-7), which neither build follows by design. In the corpus
    // (tc_balanced_x87_scale, 14 runs) the wasm run under V8 on x86-64 ends as the x87 of an
    // i9-13900H does and the build host's interpreter doesn't; the issue has the rows. It is
    // closed as not a bug (a NaN's bits aren't a result a program is owed), so this entry is an
    // allowance that stays.
    name: 'fscale_nan',
    issue: ISSUE_FSCALE_NAN,
    what: 'which NaN fscale keeps when st(0) and st(1) are both NaNs',
    ops: ['fscale'],
    slot: (g, w) => Number.isNaN(f64(g)) && Number.isNaN(f64(w)),
  },
  {
    // The runtime takes these from the platform's math library: glibc's on the build host,
    // Rust's own port for wasm32. Neither is the x87's 64-bit-mantissa result. Finite values of
    // one sign at most 16 units in the last place apart: the corpus's largest difference is 8,
    // after a loop.
    name: 'libm',
    issue: ISSUE_LIBM,
    what: 'the last bits of fsin, fcos, fsincos, fptan, fpatan or f2xm1',
    ops: ['fsin', 'fcos', 'fsincos', 'fptan', 'fpatan', 'f2xm1'],
    slot: (g, w) => {
      const [a, b] = [g.readBigInt64LE(0), w.readBigInt64LE(0)];
      const apart = a > b ? a - b : b - a;
      return Number.isFinite(f64(g)) && Number.isFinite(f64(w)) && a < 0n === b < 0n && apart <= 16n;
    },
  },
];

/// How `got` differs from `want`: { other: [fields that aren't x87 registers or memory],
/// slots: [[where, got's 8 bytes, want's]] } for the x87 registers and the windows' 8-byte
/// slots, without what `diff` lets pass by `nan`.
function slots(got, want, mask, nan, fp, skipBelowEsp = false, ccMask = 0xffff) {
  const r = { other: [], slots: [] };
  for (const [name, at, len] of OUT) {
    const [g, w] = [got.subarray(at, at + len), want.subarray(at, at + len)];
    if (name === 'flags') {
      if (((g.readUInt32LE(0) ^ w.readUInt32LE(0)) & mask) >>> 0) r.other.push(name);
    } else if (name === 'x87 cc') {
      if ((g.readUInt16LE(0) ^ w.readUInt16LE(0)) & ccMask) r.other.push(name);
    } else if (g.equals(w)) {
      continue;
    } else if (name === 'st' || name === 'data window' || name === 'stack window') {
      const live = nan && name === 'st' ? 8 * Math.min(8, want.readUInt32LE(X87_TOP)) : 0;
      const esp = want.readUInt32LE(4 + 6 * 4);
      const STACK = 0xf0000;
      const STACK_LO = STACK - 0x200;
      const skip = name === 'stack window' && skipBelowEsp && esp >= STACK_LO && esp <= STACK + 4 ? Math.min(esp, STACK) - STACK_LO : 0;
      const base = name === 'stack window' ? 0x200 : 0;
      for (let o = live; o < len; o += 8) {
        if (o + 8 <= skip) continue;
        const from = Math.max(o, skip);
        const [a, b] = [g.subarray(from, o + 8), w.subarray(from, o + 8)];
        const ap = name === 'st'
          ? firstApart(a, b, nan ? 8 : 0)
          : nan && nan[1]
            ? firstApartSlots(a, b, base + from, fp)
            : firstApart(a, b, 0);
        if (ap < 0) continue;
        if (a.length < 8) r.other.push(`${name} +${from}`);
        else r.slots.push([`${name === 'st' ? 'st' : name} +${o}`, a, b]);
      }
    } else {
      r.other.push(name);
    }
  }
  return r;
}

/// The PLATFORM entry a run's difference is, or undefined: `ops` is what the runner's
/// interpreter stepped for the same run (tcx_ops). The entry names every listed instruction
/// the run stepped: with one it doesn't name, nothing says which made the difference.
function platformOf(got, want, mask, ops, nan, fp, skipBelowEsp = false, ccMask = 0xffff) {
  const d = slots(got, want, mask, nan, fp, skipBelowEsp, ccMask);
  const did = stepped(ops);
  if (d.other.length || !d.slots.length || !did.length) return undefined;
  const p = PLATFORM.find((e) => did.every((o) => e.ops.includes(o)) && d.slots.every(([, a, b]) => e.slot(a, b)));
  return p && { entry: p, why: d.slots.map(([where, a, b]) => `${where}: ${hex(a)} want ${hex(b)}`) };
}

/// PLATFORM's rules on made-up ends: what counts as a listed difference, and what must fail.
function selfTest() {
  const bit = (...names) => names.reduce((v, o) => v | (1 << OPS.indexOf(o)), 0);
  const ST = OUT.find(([n]) => n === 'st')[1];
  const [DATA, STACK] = ['data window', 'stack window'].map((w) => OUT.find(([n]) => n === w)[1]);
  const FLAGS = OUT.find(([n]) => n === 'flags')[1];
  // An end with the doubles `v` (as bits) at the offsets `at`.
  const end = (vals) => {
    const b = Buffer.alloc(OUT_LEN);
    for (const [at, v] of vals) b.writeBigUInt64LE(v, at);
    return b;
  };
  const kind = (got, want, ops, mask = 0xffffffff) => platformOf(end(got), end(want), mask, ops)?.entry.name;
  const one = 0x3ff0000000000000n;
  const [snan, qnan] = [0x7ff0000000000123n, 0xfff8123456789abcn];
  // The math library's last bits: finite, one sign, at most 16 units apart, in x87 registers
  // and the windows' 8-byte slots.
  assert.equal(kind([[ST, one + 1n]], [[ST, one]], bit('fsin')), 'libm');
  assert.equal(kind([[ST + 48, one]], [[ST + 48, one + 16n]], bit('fcos', 'fptan', 'fpatan', 'f2xm1', 'fsincos')), 'libm');
  assert.equal(kind([[DATA + 256, one + 8n], [STACK + 8, one]], [[DATA + 256, one], [STACK + 8, one + 1n]], bit('fsin')), 'libm');
  assert.equal(kind([[ST, one]], [[ST, one + 17n]], bit('fsin')), undefined);
  assert.equal(kind([[ST, 0n]], [[ST, 1n << 63n]], bit('fsin')), undefined);
  assert.equal(kind([[ST, 0x7fefffffffffffffn]], [[ST, 0x7ff0000000000000n]], bit('fsin')), undefined);
  assert.equal(kind([[ST, snan]], [[ST, snan | (1n << 51n)]], bit('fsin')), undefined);
  // Which of two NaNs fscale keeps: NaNs on both sides, whatever their bits.
  assert.equal(kind([[ST + 48, snan | (1n << 51n)]], [[ST + 48, qnan]], bit('fscale')), 'fscale_nan');
  assert.equal(kind([[ST + 48, one]], [[ST + 48, one + 1n]], bit('fscale')), undefined);
  assert.equal(kind([[ST + 48, qnan]], [[ST + 48, 0x7ff0000000000000n]], bit('fscale')), undefined);
  // The run stepped a listed instruction the entry doesn't name, or none at all: no entry.
  assert.equal(kind([[ST, one + 1n]], [[ST, one]], 0), undefined);
  assert.equal(kind([[ST, one + 1n]], [[ST, one]], bit('fsin', 'fyl2x')), undefined);
  assert.equal(kind([[ST, one + 1n]], [[ST, one]], bit('fsin', 'fscale')), undefined);
  assert.equal(kind([[ST, snan]], [[ST, qnan]], bit('fscale', 'fsin')), undefined);
  for (const o of ['fyl2x', 'fyl2xp1', 'fprem', 'fprem1']) assert.equal(kind([[ST, one + 1n]], [[ST, one]], bit(o)), undefined, o);
  // Anything else that differs fails the run: a register, a compared flag, a value that isn't
  // an 8-byte slot of its own (here the low half of one and the stack window's last 4 bytes).
  const eax = OUT.find(([n]) => n === 'eax..ebp')[1];
  assert.equal(kind([[ST, one + 1n], [eax, 1n]], [[ST, one]], bit('fsin')), undefined);
  assert.equal(kind([[ST, one + 1n], [FLAGS, 1n]], [[ST, one]], bit('fsin'), 1), undefined);
  assert.equal(kind([[ST, one + 1n], [FLAGS, 1n]], [[ST, one]], bit('fsin'), 0x8c4), 'libm');
  assert.equal(kind([[DATA + 4, one + 1n]], [[DATA + 4, one]], bit('fsin')), undefined);
  assert.equal(kind([[STACK + 0x1f8, one + 1n]], [[STACK + 0x1f8, one]], bit('fsin')), 'libm');
  assert.equal(kind([[STACK + 0x1fc, one + (1n << 32n)]], [[STACK + 0x1fc, one]], bit('fsin')), undefined);
  // Any NaN for a NaN (a record's `nan` and recorded `fp` memory slots): of the width said,
  // in XMM or recorded FP store slots only; GPRs and non-FP memory slots (e.g. -2 vs -3) must
  // match bit for bit (P36).
  const apart = (got, want, nan, fp) => diff(end(got), end(want), 0xffffffff, nan, fp).length;
  const [snan4, qnan4, inf4] = [0x7f800123n, 0xffc12345n, 0x7f800000n];
  const XMM = OUT.find(([n]) => n === 'xmm0-7')[1];
  assert.equal(apart([[XMM, snan]], [[XMM, qnan]], [8, 0]), 0);
  assert.equal(apart([[XMM, snan]], [[XMM, qnan]], [0, 8]), 1);
  assert.equal(apart([[XMM, snan]], [[XMM, qnan]], undefined), 1);
  assert.equal(apart([[XMM, snan4]], [[XMM, qnan4]], [4, 0]), 0);
  assert.equal(apart([[XMM, snan4]], [[XMM, qnan4]], [8, 0]), 1);
  assert.equal(apart([[XMM, inf4]], [[XMM, qnan4]], [4, 0]), 1);
  assert.equal(apart([[eax, 0xfffffffen]], [[eax, 0xfffffffdn]], [4, 4]), 1);
  assert.equal(apart([[DATA + 4, snan]], [[DATA + 4, qnan]], [0, 8], [[4, 8]]), 0);
  assert.equal(apart([[DATA + 4, snan]], [[DATA + 4, qnan]], [0, 8], []), 1);
  assert.equal(apart([[DATA + 4, 0xfffffffen]], [[DATA + 4, 0xfffffffdn]], [0, 4], [[16, 4]]), 1);
  assert.equal(apart([[DATA + 4, snan]], [[DATA + 4, qnan]], [8, 0], [[4, 8]]), 1);
  assert.equal(apart([[DATA + 4, snan], [DATA + 24, 1n]], [[DATA + 4, qnan]], [0, 8], [[4, 8]]), 1);
  // The x87's: any NaN, and only the registers in use (top 1: not st's first slot).
  const top = [X87_TOP, 1n];
  assert.equal(apart([top, [ST + 8, snan]], [top, [ST + 8, qnan]], [0, 0]), 0);
  assert.equal(apart([top, [ST, one]], [top], [0, 0]), 0);
  assert.equal(apart([top, [ST + 8, one]], [top], [0, 0]), 1);
  // Stack bytes strictly below ESP are skipped ONLY for frame-promoted runs (P38).
  const espAt = eax + 6 * 4;
  const withEsp = (vals) => {
    const b = end(vals);
    b.writeUInt32LE(0xf0000, espAt);
    return b;
  };
  assert.equal(diff(withEsp([[STACK + 0x1f8, 1n]]), withEsp([]), 0xffffffff, [0, 0], [], false).length, 1);
  assert.equal(diff(withEsp([[STACK + 0x1f8, 1n]]), withEsp([]), 0xffffffff, [0, 0], [], true).length, 0);
  const atEspGot = withEsp([]);
  atEspGot.writeUInt32LE(1, STACK + 0x200);
  assert.equal(diff(atEspGot, withEsp([]), 0xffffffff, [0, 0], [], true).length, 1);
  // What passes by it doesn't keep a listed difference from being one.
  assert.equal(platformOf(end([[ST, one + 1n], [ST + 8, snan]]), end([[ST, one], [ST + 8, qnan]]), 0xffffffff, bit('fsin'), [0, 0])?.entry.name, 'libm');
  // Equal ends are no platform difference either (the caller passes them).
  assert.equal(kind([[ST, one]], [[ST, one]], bit('fsin')), undefined);
  // Every entry has its issue, and names only instructions the runner reports.
  for (const e of PLATFORM) assert.ok(e.issue > 0 && e.ops.every((o) => OPS.includes(o)), e.name);
  console.log('tcexec_wasm.mjs: self-test ok');
}

/// Builtins called at the depth bound and with an interrupt requested, by the runner's runtime
/// (tcexec-wasm/src/bound.rs; issue 3048), in a runner of its own.
function boundTest() {
  const r = newRunner();
  let n;
  try {
    n = r.X.tcx_bound();
  } catch (e) {
    console.log(`tcexec_wasm.mjs: a builtin at the depth bound: ${e.message}; ${text(r, r.X.tcx_panic())}`);
    process.exit(1);
  }
  assert.equal(n, 12);
  console.log(`tcexec_wasm.mjs: builtins at the depth bound ok (${n} cases)`);
}
if (opts['self-test']) {
  selfTest();
  boundTest();
  process.exit(0);
}

/// One recorded run in `m` (an instance): { skip: why } for a run a wasm guest can't have, else
/// { fail: [why...], platform: { entry, why }, apart: [vs the build host's compiled run...],
/// trapped }. `platform`: see PLATFORM. After a trap `m` is finished: its stacks were left
/// mid-way.
function runCase(m, c) {
  // Bytes above the recorded memory (natively the test has all 32 bits of addresses).
  if (c.beyond) return { skip: 'beyond' };
  // A divide-error handler that swaps the program's functions for the test's own.
  if (c.div === null) return { skip: 'rebind' };
  const { X, C } = m;
  const bad = startCase(m, c);
  if (bad) return { fail: bad };
  let dv;
  const want = Buffer.from(c.i, 'hex');
  const host = c.c === null ? want : Buffer.from(c.c, 'hex');
  const t = C[c.sym];
  if (typeof t !== 'function') return { fail: [`the modules have no ${c.sym}`] };

  let x;
  let kind;
  let pc;
  let exitPc;
  try {
    x = BigInt.asUintN(64, t(m.st, m.mem, c.e));
    [kind, pc] = exitOf(m, x);
    exitPc = pc;
    if (kind === EXIT.RET) {
      // Returned.
    } else if ((kind === EXIT.NEXT || kind === EXIT.JUMP) && c.leaves) {
      pc = X.tcx_interp(pc, 100000, 0, 0) >>> 0;
    } else if (kind === EXIT.GAP && c.leaves) {
      // The interpreter's state at the trap is the one to match.
    } else if (kind === EXIT.GUARD && c.sites.includes(pc)) {
      // Left at a rewritten instruction's guard.
    } else {
      return { fail: [`exit kind ${kind} at ${pc.toString(16)}`] };
    }
  } catch (e) {
    // A trap: the runtime panicked (tcir_trap), as the interpreter did from this start.
    const got = text(m, X.tcx_panic());
    const n = X.tcx_failure();
    const failure = n ? text(m, n).split('\t') : null;
    if (c.trap === undefined) return { fail: [`trapped (${e.message}; panic "${got}"), the test's run didn't`], trapped: true };
    const fail = [];
    if (got !== c.trap) fail.push(`trapped with "${got}" (${e.message}), want "${c.trap}"`);
    const wantFailure = c.failure ? [c.failure[0], String(c.failure[1])] : null;
    if (JSON.stringify(failure) !== JSON.stringify(wantFailure)) fail.push(`reported ${JSON.stringify(failure)}, want ${JSON.stringify(wantFailure)}`);
    const end = take(m, X.tcx_out(c.failure ? c.failure[1] : 0));
    const skipBelowEsp = Boolean(c.frames);
    fail.push(...diff(end, want, c.mask, c.nan, c.fp, skipBelowEsp).map((d) => `at the trap: ${d}`));
    return { fail, apart: diff(end, host, 0xffffffff, c.nan, c.fp, skipBelowEsp), trapped: true };
  }
  if (c.trap !== undefined) return { fail: [`returned ${x.toString(16)}, the test's run trapped ("${c.trap}")`] };
  const fail = [];
  if (c.safe) {
    // As the tests' `watch_apart`: the safepoints of the compiled run (and of the interpreter
    // after an exit) against the build host's interpreter's loop heads.
    const n = X.tcx_safepoints();
    const at = (k) => BigInt.asUintN(64, X.tcx_safepoint_windows(k, c.safe[k][0])).toString(16).padStart(16, '0');
    if (n !== c.safe.length) {
      fail.push(`${n} safepoints, the build host's interpreter ran loop heads ${c.safe.length} times`);
    } else {
      const k = c.safe.findIndex(([, want], k) => at(k) !== want);
      if (k >= 0) fail.push(`safepoint ${k} of ${n}: the guest's memory isn't the build host's interpreter's there`);
    }
  }
  dv = new DataView(m.memory.buffer);
  if (c.spin !== null) {
    const spins = dv.getUint32(m.state.tcx_spins, true);
    if (spins !== c.spin) fail.push(`${spins} tcir_spin calls, want ${c.spin}`);
  }
  const called = X.tcx_steps(0);
  if (c.count !== null && (kind === EXIT.RET || kind === EXIT.GUARD)) {
    const [inline, helper] = [dv.getBigUint64(m.state.tcir_count, true), dv.getBigUint64(m.state.tcir_count + 8, true)];
    if (inline + helper + called !== BigInt(c.steps) || helper !== BigInt(c.count)) {
      fail.push(`counted ${inline} inline + ${helper} by helpers + ${called} in callees, want ${c.steps} in all, ${c.count} by helpers`);
    }
  }
  const end = take(m, X.tcx_out(pc));
  const skipBelowEsp = Boolean(c.frames);
  const ccMask = c.cc_mask ?? 0xffff;
  const apart = diff(end, host, 0xffffffff, c.nan, c.fp, skipBelowEsp, 0xffff);
  const state = diff(end, want, c.mask, c.nan, c.fp, skipBelowEsp, ccMask);
  if (state.length && !fail.length) {
    const own = ownEnd(m, c, kind === EXIT.GAP || kind === EXIT.GUARD ? pc : null);
    if (own === null) return { fail: [...state, "this build's interpreter doesn't finish the run"], trapped: true };
    const ops = X.tcx_ops(0);
    const same = !diff(end, own, c.mask, c.nan, c.fp, skipBelowEsp, ccMask).length;
    const platform = same ? platformOf(end, want, c.mask, ops, c.nan, c.fp, skipBelowEsp, ccMask) : undefined;
    if (platform) return { fail, platform: { ...platform, ops: stepped(ops) }, apart };
    state.push(`(this build's interpreter ${same ? 'ends the same way' : 'ends another way'}; of PLATFORM's instructions it stepped ${stepped(ops).join(', ') || 'none'}: not a difference PLATFORM lists)`);
  }
  fail.push(...state);
  if (kind !== c.x[0] || exitPc !== c.x[1]) apart.push(`exit ${x.toString(16)}, the build host's (${c.x[0]}, ${c.x[1].toString(16)})`);
  if (BigInt(c.called) !== called) apart.push(`${called} interpreter steps in callees, the build host's ${c.called}`);
  return { fail, apart, safepoints: c.safe?.length };
}

// ---- Every load. ----
const dirs = fs.readdirSync(opts.dump, { withFileTypes: true })
  .filter((d) => d.isDirectory() && fs.existsSync(path.join(opts.dump, d.name, 'load.json')))
  .map((d) => d.name)
  .filter((d) => !opts.only || d.includes(opts.only))
  .sort()
  .filter((_, k) => k % shards === shard);

const total = { loads: 0, loads_without_runs: 0, loads_run: 0, loads_broken: 0, runs: 0, passed: 0, ...Object.fromEntries(PLATFORM.map((p) => [`platform_${p.name}`, 0])), failed: 0, traps: 0, skipped_beyond: 0, skipped_rebind: 0, equal_to_host_compiled: 0, apart_from_host_compiled: 0, safepoint_runs: 0, safepoints: 0 };
const outFile = opts.out ? fs.openSync(opts.out, 'w') : null;
const report = (o) => outFile !== null && fs.writeSync(outFile, JSON.stringify(o) + '\n');
const shown = { fail: 0, apart: 0, platform: 0 };

for (const name of dirs) {
  const dir = path.join(opts.dump, name);
  const info = JSON.parse(fs.readFileSync(path.join(dir, 'load.json'), 'utf8'));
  total.loads++;
  const casesFile = path.join(dir, 'cases.jsonl');
  if (!fs.existsSync(casesFile)) {
    total.loads_without_runs++;
    report({ load: name, test: info.name, runs: 0 });
    continue;
  }
  const cases = fs.readFileSync(casesFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
  const res = { load: name, test: info.name, generic_of_native: info.generic_of_native, runs: 0, passed: 0, platform: [], failed: [], apart: [], traps: 0, skipped: {} };
  let load;
  let m;
  try {
    const objects = [];
    for (let k = 0; k < info.modules; k++) objects.push(path.join(dir, `m${k}.o`));
    const file = link(dir, objects);
    const bytes = fs.readFileSync(file);
    load = { module: new WebAssembly.Module(bytes), limits: importLimits(bytes), bodies: info.bodies };
    m = instantiate(load);
  } catch (e) {
    total.loads_broken++;
    res.broken = String(e.message ?? e);
    console.log(`BROKEN ${name}: ${res.broken}`);
    report(res);
    continue;
  }
  total.loads_run++;
  for (const c of cases) {
    let r;
    try {
      m ??= instantiate(load);
      r = runCase(m, c);
    } catch (e) {
      r = { fail: [`the driver: ${e.stack ?? e}`], trapped: true };
    }
    if (r.trapped) {
      m = undefined;
      total.traps++;
      res.traps++;
    }
    if (r.skip) {
      total[`skipped_${r.skip}`]++;
      res.skipped[r.skip] = (res.skipped[r.skip] ?? 0) + 1;
      continue;
    }
    total.runs++;
    res.runs++;
    const what = `${c.f}, run ${c.k}`;
    if (r.fail.length) {
      total.failed++;
      res.failed.push({ case: c.f, k: c.k, why: r.fail });
      if (shown.fail++ < 40) console.log(`FAIL ${name}: ${what}: ${r.fail.join('; ')}`);
      continue;
    }
    if (r.platform) {
      const p = r.platform.entry;
      total[`platform_${p.name}`]++;
      res.platform.push({ case: c.f, k: c.k, kind: p.name, issue: p.issue, ops: r.platform.ops, why: r.platform.why });
      if (shown.platform++ < 20) console.log(`platform ${name}: ${what}: ${p.what} (issue ${p.issue}; stepped ${r.platform.ops.join(', ')}): ${r.platform.why.join('; ')}`);
      continue;
    }
    total.passed++;
    res.passed++;
    if (r.safepoints !== undefined) {
      total.safepoint_runs++;
      total.safepoints += r.safepoints;
    }
    if (r.apart?.length) {
      total.apart_from_host_compiled++;
      res.apart.push({ case: c.f, k: c.k, why: r.apart });
      if (shown.apart++ < 10) console.log(`apart ${name}: ${what}: ${r.apart.join('; ')}`);
    } else {
      total.equal_to_host_compiled++;
    }
  }
  report(res);
}

total.imports = Object.fromEntries([...usedImports].sort());
total.shard = `${shard}/${shards}`;
console.log(`summary ${JSON.stringify(total)}`);
if (outFile !== null) fs.closeSync(outFile);
const ok = total.failed === 0 && total.loads_broken === 0 && total.runs > 0;
process.exit(ok ? 0 : 1);
