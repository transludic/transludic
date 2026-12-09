// What unattended test runs (the tours looking for crashes) need from the page: the program's
// failures, its memory peak and, in a coverage build (tc TC_COVERAGE=1), which of its code ran.
// All of it goes to the page's console with fixed prefixes, to telemetry (?telemetry) and to
// globals, for a harness to read whichever way suits it:
// - `THESEUS_FAIL {json}`, once per failure, with `exe`, `t` (ms since page load) and `wasmMB`
//   added. From the program (winapi crash.rs, which documents the fields): unknown-addr, panic,
//   exit (ExitProcess, with `code`), fatal (its fatal error box), oom; from the worker when the
//   program stopped without saying why (worker.ts): trap, stack. globalThis.theseusFailures
//   lists them; telemetry gets {kind: "fail", fail: <kind>, ...the rest}.
// - `THESEUS_MEM {"wasmMB":N,"guestTopMB":G,"t":ms}` whenever the wasm memory or the guest memory
//   in use (runtime GUEST_TOP, what the guest size must cover) grew (checked every second), so the
//   last one has the peaks; globalThis.theseusMemoryMB() reads the first now.
// - `THESEUS_INTERP {"kind":"interp-entry","addr":"0x..","region":..}`, once per address the
//   program's code reached that the translation doesn't have, which the runtime's interpreter
//   ran instead (winapi interp.rs documents the regions; "image" addresses go to tc's
//   --entry-points-file for the next translation). globalThis.theseusInterpEntries lists them;
//   telemetry gets each as {kind: "interp-entry", addr, region, exe, t}.
// - `THESEUS_FAKED {"kind","area","what","n"}`, once per feature winapi fakes for the program
//   (winapi faked.rs: a refused or stubbed COM interface, an ignored flag, a stub), when the
//   program first hits it. globalThis.theseusFaked() returns the table with the latest counts;
//   telemetry gets it as {kind: "faked", faked: [...]} every FAKED_MS when it changed, and at the
//   end of the session (pagehide, theseusFinish).
// - globalThis.theseusCoverage(): a coverage build's blocks that ran so far, read straight out of
//   the shared memory (the worker may be busy or dead), as the JSON object a native run writes
//   (THESEUS_COVERAGE) and tools/coverage_report.py reads; undefined in other builds. The remote
//   control's "coverage" op returns the same.
// - globalThis.theseusFinish(): at the end of a run, posts the coverage and a summary to telemetry
//   (and waits for the server to take them), prints `THESEUS_SUMMARY {json}`, and resolves to
//   the summary.

import type { Telemetry } from "./telemetry.js";

/** Where a module's coverage array is (winapi crash.rs): one byte per block, nonzero once run. */
interface Region {
  name: string;
  base: string;
  hash: string;
  ptr: number;
  len: number;
}

export interface CoverageModule {
  name: string;
  base: string;
  /** Names the block list (out/<game>/<module>/coverage.map) the bits index. */
  hash: string;
  blocks: number;
  hit: number;
  /** Base64 bitmap: bit i (of byte i/8, least significant first) is block i. */
  bits: string;
}

export interface CoverageDump {
  format: "theseus-coverage/1";
  exe: string;
  source: "wasm";
  t: number;
  modules: CoverageModule[];
}

type Failure = Record<string, unknown> & { kind: string };

/** A feature winapi faked (faked.rs), with how often the program hit it. */
interface Faked {
  kind: string;
  area: string;
  what: string;
  n: number;
}

/** How often a changed table of faked features goes to telemetry. */
const FAKED_MS = 30000;

export class TestRun {
  readonly failures: Failure[] = [];
  readonly interpEntries: Record<string, unknown>[] = [];
  /** DLLs of the program that didn't load (load_failure reports). */
  readonly loadFailures: Record<string, unknown>[] = [];
  private readonly loadFailureKeys = new Set<string>();
  private regions: Region[] | undefined;
  private readonly faked = new Map<string, Faked>();
  private fakedChanged = false;
  private memoryMB = 0;
  private guestTopMB = 0;

  constructor(
    private readonly memory: WebAssembly.Memory,
    private readonly exe: string,
    private readonly telemetry: Telemetry | undefined,
  ) {
    const g = globalThis as any;
    g.theseusFailures = this.failures;
    g.theseusInterpEntries = this.interpEntries;
    g.theseusLoadFailures = this.loadFailures;
    g.theseusMemoryMB = () => this.checkMemory();
    g.theseusCoverage = () => this.coverage();
    g.theseusFinish = () => this.finish();
    g.theseusFaked = () => [...this.faked.values()];
    this.checkMemory();
    setInterval(() => this.checkMemory(), 1000);
    setInterval(() => this.postFaked(), FAKED_MS);
    if (telemetry) telemetry.beforeFinal = () => this.postFaked();
  }

  /** A report from the program (host's `report`) or the worker: "fail" or "coverage". */
  report(kind: string, json: string): void {
    let data: any;
    try {
      data = JSON.parse(json);
    } catch {
      data = { kind: "panic", msg: json };
    }
    if (kind === "coverage") this.regions = data.modules;
    else if (kind === "fail") this.fail(data);
    else if (kind === "interp") this.interp(data);
    else if (kind === "faked") this.fakedReport(data);
    else if (kind === "load_failure") this.loadFailure(data);
  }

  /** A DLL of the program that didn't load (winapi program.rs report_failure): its image
   * missing, an import failed, or its DllMain said FALSE. Logged, and sent to telemetry. */
  private loadFailure(data: any): void {
    // Once per module and reason: a game retrying a missing DLL every frame repeats it.
    const key = `${data.module}\u0000${data.why}`;
    if (this.loadFailureKeys.has(key)) return;
    this.loadFailureKeys.add(key);
    const entry = { ...data, kind: "load-failure", exe: this.exe, t: Math.round(performance.now()) };
    this.loadFailures.push(entry);
    console.warn(`THESEUS_LOAD_FAILURE ${JSON.stringify(entry)}`);
    this.telemetry?.sample(entry, true);
  }

  /** A faked feature's count (sent at its 1st, 2nd, 4th... hit): see the top of the file. */
  private fakedReport(data: any): void {
    const key = `${data.kind}\u0000${data.area}\u0000${data.what}`;
    const old = this.faked.get(key);
    const entry: Faked = { kind: String(data.kind), area: String(data.area), what: String(data.what), n: Number(data.n) || 1 };
    if (!old) console.warn(`THESEUS_FAKED ${JSON.stringify(entry)}`);
    if (!old || entry.n > old.n) {
      this.faked.set(key, entry);
      this.fakedChanged = true;
    }
  }

  /** The table of faked features to telemetry, if it changed since the last post. */
  private postFaked(): void {
    if (!this.fakedChanged || !this.telemetry) return;
    this.fakedChanged = false;
    this.telemetry.sample({ kind: "faked", exe: this.exe, faked: [...this.faked.values()] });
  }

  /** Code the translation missed, run by the interpreter (winapi interp.rs): once per address. */
  private interp(data: any): void {
    const entry = { ...data, kind: "interp-entry", exe: this.exe, t: Math.round(performance.now()) };
    this.interpEntries.push(entry);
    console.warn(`THESEUS_INTERP ${JSON.stringify(entry)}`);
    this.telemetry?.sample(entry, true);
  }

  private fail(data: any): void {
    const { _, ...fields } = data ?? {};
    const failure: Failure = {
      ...fields,
      kind: String(fields.kind ?? "panic"),
      exe: this.exe,
      t: Math.round(performance.now()),
      wasmMB: this.checkMemory(),
      n: this.failures.length + 1,
    };
    if (typeof failure.msg === "string" && failure.msg.length > 2000) failure.msg = failure.msg.slice(0, 2000);
    this.failures.push(failure);
    console.error(`THESEUS_FAIL ${JSON.stringify(failure)}`);
    const { kind, ...rest } = failure;
    this.telemetry?.sample({ kind: "fail", fail: kind, ...rest }, true);
  }

  /** The wasm memory's size in MB, which only grows: the peak so far. */
  private checkMemory(): number {
    const mb = Math.round(this.memory.buffer.byteLength / (1 << 20));
    const top = Number((globalThis as any).guestTopMB ?? 0);
    if (mb > this.memoryMB || top > this.guestTopMB) {
      this.memoryMB = Math.max(mb, this.memoryMB);
      this.guestTopMB = Math.max(top, this.guestTopMB);
      const t = Math.round(performance.now());
      console.log(`THESEUS_MEM ${JSON.stringify({ wasmMB: mb, guestTopMB: top, t })}`);
      this.telemetry?.sample({ kind: "memory", wasmMB: mb });
    }
    return this.memoryMB;
  }

  /** The coverage so far (see the top of the file), or undefined if this isn't a coverage build. */
  coverage(): CoverageDump | undefined {
    if (!this.regions) return undefined;
    const buffer = this.memory.buffer;
    const modules = this.regions.map((r) => {
      const bytes = new Uint8Array(buffer, r.ptr, r.len);
      const bits = new Uint8Array((r.len + 7) >> 3);
      let hit = 0;
      for (let i = 0; i < r.len; i++) {
        if (bytes[i]) {
          bits[i >> 3] |= 1 << (i & 7);
          hit++;
        }
      }
      return { name: r.name, base: r.base, hash: r.hash, blocks: r.len, hit, bits: base64(bits) };
    });
    return { format: "theseus-coverage/1", exe: this.exe, source: "wasm", t: Math.round(performance.now()), modules };
  }

  /** The end of a run: see the top of the file. */
  async finish(): Promise<Record<string, unknown>> {
    const dump = this.coverage();
    const summary = {
      exe: this.exe,
      t: Math.round(performance.now()),
      wasmMB: this.checkMemory(),
      failures: this.failures.length,
      kinds: [...new Set(this.failures.map((f) => f.kind))],
      faked: this.faked.size,
      ...(dump
        ? {
            coverage: {
              blocks: dump.modules.reduce((n, m) => n + m.blocks, 0),
              hit: dump.modules.reduce((n, m) => n + m.hit, 0),
              modules: dump.modules.map(({ name, blocks, hit }) => ({ name, blocks, hit })),
            },
          }
        : {}),
    };
    console.log(`THESEUS_SUMMARY ${JSON.stringify(summary)}`);
    if (this.telemetry) {
      if (dump) this.telemetry.sample({ kind: "coverage", dump });
      this.fakedChanged = true;
      this.postFaked();
      this.telemetry.sample({ kind: "summary", ...summary });
      await this.telemetry.flush();
    }
    return summary;
  }
}

function base64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i += 8192) s += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return btoa(s);
}
