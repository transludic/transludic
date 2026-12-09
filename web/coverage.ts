// A hosted build's coverage variant (config.ts COVERAGE_GAMES): which visitors run it, and the
// upload of the blocks their run reached to the telemetry server (publish/cloudflare/, POST
// /api/coverage), which ORs them into one bitmap per build.
//
// - The pick is per browser and sticky: a number from 0 to 99 drawn once and kept in
//   localStorage, below COVERAGE_PERCENT runs the variant (the same visitor keeps one wasm in the
//   cache rather than downloading both). ?cov=0 turns it off for a page load; ?cov=1 turns it on
//   only in a browser whose visitor allowed such links (the telemetry notice's "Allow",
//   telemetry.ts linkAllowed), so someone else's link alone forces nothing. Never for a visitor
//   with telemetry off (Turn off, GPC, DNT: host.ts asks only while telemetry is on).
// - The upload: TestRun.coverage()'s dump (the same JSON a native run writes and
//   tools/coverage_report.py reads), gzipped with CompressionStream, every UPLOAD_MS, when the
//   page is hidden (the last chance a page reliably has: pagehide can't wait for the compression)
//   and right after a failure, each only if more blocks ran since the last. The body is bytes
//   with no Content-Type and the rest is in the query, so another origin's server gets it without
//   a CORS preflight; keepalive when it fits (64 KiB), so a post sent as the page goes survives.
//   At pagehide, which can't wait for the compression, the dump goes uncompressed with
//   sendBeacon (text/plain, no preflight either) if it fits.

import type { CoverageDump } from "./testrun.js";

/** localStorage's key for the visitor's draw (0-99). */
const BUCKET_KEY = "theseus-cov-bucket";
const UPLOAD_MS = 3 * 60 * 1000;

/** Whether this visitor runs the coverage variant of a program that has one. */
export function pickCoverage(params: URLSearchParams, percent: number, allowed: boolean): boolean {
  const forced = params.get("cov");
  if (forced === "1" && allowed) return true;
  if (forced === "0") return false;
  let bucket = NaN;
  try {
    bucket = Number(localStorage.getItem(BUCKET_KEY) ?? NaN);
    if (!(bucket >= 0 && bucket < 100)) {
      bucket = Math.floor(Math.random() * 100);
      localStorage.setItem(BUCKET_KEY, String(bucket));
    }
  } catch {
    // No storage (a private window): a draw for this load only.
    bucket = Math.floor(Math.random() * 100);
  }
  return bucket < percent;
}

export class CoverageUpload {
  private lastHit = -1;
  private busy = false;
  /** Uploads made (globalThis.coverageUploads, for test harnesses). */
  uploads = 0;

  constructor(
    private readonly url: string,
    private readonly session: string,
    private readonly build: string,
    private readonly exe: string,
    private readonly dump: () => CoverageDump | undefined,
  ) {
    setInterval(() => void this.upload(), UPLOAD_MS);
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") void this.upload();
    });
    addEventListener("pagehide", () => this.last());
    (globalThis as any).coverageUpload = () => this.upload();
  }

  /** The page is going: what ran since the last upload, uncompressed. */
  private last(): void {
    const dump = this.dump();
    if (!dump) return;
    const hit = dump.modules.reduce((n, m) => n + m.hit, 0);
    if (hit === this.lastHit) return;
    const json = JSON.stringify(dump);
    if (json.length >= 60000) return;
    if (navigator.sendBeacon(this.query(), new Blob([json], { type: "text/plain" }))) this.lastHit = hit;
  }

  private query(): string {
    const u = new URL(this.url, location.href);
    u.search = new URLSearchParams({ session: this.session, build: this.build, exe: this.exe }).toString();
    return u.href;
  }

  /** Post the blocks hit so far, if more than at the last post. Resolves to the HTTP status, or
   * undefined when nothing was sent. */
  async upload(): Promise<number | undefined> {
    if (this.busy) return;
    const dump = this.dump();
    if (!dump) return;
    const hit = dump.modules.reduce((n, m) => n + m.hit, 0);
    if (hit === this.lastHit) return;
    this.busy = true;
    try {
      const json = new Blob([JSON.stringify(dump)]).stream().pipeThrough(new CompressionStream("gzip"));
      const body = await new Response(json).arrayBuffer();
      const response = await fetch(this.query(), { method: "POST", body, keepalive: body.byteLength < 60000 });
      if (response.ok) this.lastHit = hit;
      this.uploads++;
      (globalThis as any).coverageUploads = this.uploads;
      return response.status;
    } catch {
      return undefined;
    } finally {
      this.busy = false;
    }
  }
}
