// The hosted build (vite.host.config.js, VITE_THESEUS_HOSTED=1) carries no remote control: ?remote
// (remote.ts, which can press keys in the program and read its memory) and ?telemetry are for
// the dev server's pages only, and a public page mustn't be drivable or readable through a URL
// parameter. Builds the hosted page into a temporary directory and looks for the remote
// control's code in every script it wrote; also checks the markers are in the sources (so their
// absence means something). (host.ts imports remote.ts statically and uses it only under
// !HOSTED, which the bundler folds away; a dynamic import() there would still emit remote.ts as
// a chunk of the site, which this catches.)
// Run: node web/hosted_gate_test.mjs   (needs web/node_modules; ~20 s)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const web = import.meta.dirname;
// Strings only the remote control's modules have (remote.ts, guestmem.ts).
const MARKERS = ["/next?exe=", "no guest memory yet", "outside the guest's", "no frame within 5 s"];
const sources = readFileSync(join(web, "remote.ts"), "utf8") + readFileSync(join(web, "guestmem.ts"), "utf8");
for (const m of MARKERS) assert.ok(sources.includes(m), `marker ${m} isn't in the sources`);

const out = mkdtempSync(join(tmpdir(), "theseus-hosted-"));
try {
  execFileSync(process.execPath, ["node_modules/vite/bin/vite.js", "build", "-c", "vite.host.config.js", "--logLevel", "error"], {
    cwd: web,
    stdio: ["ignore", "ignore", "inherit"],
    env: {
      // Without the new spellings of what's set here, which vite.host.config.js would read first.
      ...Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("UTSUSHI_SITE_"))),
      THESEUS_SITE_OUT: out,
      VITE_THESEUS_HOSTED: "1",
      VITE_THESEUS_DATA: "./",
      VITE_THESEUS_INDEX: "data/",
      VITE_THESEUS_EXE: "exe/",
      VITE_THESEUS_WASM: "exe/test/",
      VITE_THESEUS_RELATIVE: "1",
      THESEUS_SITE_BASE: "./",
      VITE_THESEUS_GAMES: "",
      VITE_THESEUS_BUILD: "test",
    },
  });
  const scripts = [];
  const walk = (d) => {
    for (const f of readdirSync(d)) {
      const p = join(d, f);
      if (statSync(p).isDirectory()) walk(p);
      else if (/\.(m?js|html)$/.test(f)) scripts.push(p);
    }
  };
  walk(out);
  assert.ok(scripts.some((p) => p.endsWith(".js")), "the hosted build wrote no scripts");
  for (const p of scripts) {
    const text = readFileSync(p, "utf8");
    for (const m of MARKERS) assert.ok(!text.includes(m), `the hosted build carries the remote control: ${m} in ${p}`);
  }
  console.log(`hosted gate: ok (${scripts.length} files, no remote control)`);
} finally {
  rmSync(out, { recursive: true, force: true });
}
