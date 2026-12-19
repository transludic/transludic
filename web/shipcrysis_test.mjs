// The Crysis SP demo (cry_prog) in a hosted build only behind SHIP_CRYSIS (config.ts): publish/build.py
// sets VITE_THESEUS_SHIP_CRYSIS=1 for a local/LAN preview build that stages Crysis, and nothing else
// may carry its program entry. Builds the hosted page twice into temporary directories: without the
// flag no emitted file (any type, its contents or its path) may mention Crysis or cry_prog in any case;
// with it, the same pattern must match (so its absence in the first build means something).
// Run: node web/shipcrysis_test.mjs   (needs web/node_modules; ~40 s)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const web = import.meta.dirname;

const CRYSIS = /crysis|cry_prog/i;

// Every emitted file's path and contents (latin1, so binary files are searched byte for byte).
function emitted(dir, rel = "") {
  const files = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    const r = rel ? `${rel}/${name}` : name;
    if (statSync(p).isDirectory()) files.push(...emitted(p, r));
    else files.push({ path: r, text: readFileSync(p, "latin1") });
  }
  return files;
}

function mentions(files) {
  return files.filter((f) => CRYSIS.test(f.path) || CRYSIS.test(f.text)).map((f) => f.path);
}

function hostedBuild(shipCrysis) {
  const out = mkdtempSync(join(tmpdir(), "theseus-shipcrysis-"));
  try {
    execFileSync(process.execPath, ["node_modules/vite/bin/vite.js", "build", "-c", "vite.host.config.js", "--logLevel", "error"], {
      cwd: web,
      stdio: ["ignore", "ignore", "inherit"],
      env: {
        ...Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("UTSUSHI_SITE_") && !k.startsWith("VITE_THESEUS_SHIP_"))),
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
        ...(shipCrysis ? { VITE_THESEUS_SHIP_CRYSIS: "1" } : {}),
      },
    });
    return emitted(out);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

const without = hostedBuild(false);
assert.ok(without.length > 0, "the hosted build emitted no files");
assert.deepEqual(mentions(without), [], "a hosted build without SHIP_CRYSIS mentions Crysis in these files");
const withFlag = hostedBuild(true);
assert.ok(mentions(withFlag).length > 0, "a hosted build with SHIP_CRYSIS has no Crysis mention (the positive control)");
assert.ok(withFlag.some((f) => f.text.includes("Crysis (SP demo)")), "a hosted build with SHIP_CRYSIS has no cry_prog entry (its title)");
console.log(`shipcrysis_test: ok (no Crysis mention in ${without.length} files without SHIP_CRYSIS; present with it)`);
