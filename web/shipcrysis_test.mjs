// The Crysis SP demo (cry_prog) in a hosted build only behind SHIP_CRYSIS (config.ts): publish/build.py
// sets VITE_THESEUS_SHIP_CRYSIS=1 for a local/LAN preview build that stages Crysis, and nothing else
// may carry its program entry. Builds the hosted page twice into temporary directories: without the
// flag no script may name cry_prog or its index; with it, the entry must be there (so its absence in
// the first build means something).
// Run: node web/shipcrysis_test.mjs   (needs web/node_modules; ~40 s)
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const web = import.meta.dirname;

function scripts(dir) {
  let text = "";
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) text += scripts(p);
    else if (name.endsWith(".js") || name.endsWith(".html")) text += readFileSync(p, "utf8");
  }
  return text;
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
    return scripts(out);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

const without = hostedBuild(false);
assert.ok(!without.includes("cry_prog"), "a hosted build without SHIP_CRYSIS names cry_prog");
assert.ok(!without.includes("crysis-index"), "a hosted build without SHIP_CRYSIS names crysis-index");
const withFlag = hostedBuild(true);
assert.ok(withFlag.includes("Crysis (SP demo)"), "a hosted build with SHIP_CRYSIS has no cry_prog entry (its title)");
console.log("shipcrysis_test: ok (cry_prog only behind SHIP_CRYSIS)");
