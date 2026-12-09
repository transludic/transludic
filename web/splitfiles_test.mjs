// Offline check of splitfiles.ts: the files a split program adds to the game's (the code modules
// and, since the Deus Ex demo's SoftDrv/IpDrv split, the DLL images, deusex-web plans/MODULE_USAGE.md).
// Run: node web/splitfiles_test.mjs (node 22)
import assert from "node:assert/strict";

if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const { splitFiles } = await import("./splitfiles.ts");
const url = (f) => `https://x/exe/dxd_prog/${f}`;

// Code modules and images: each a file under /theseus-split, with its size and hash (the page
// keeps files by hash) and its URL beside the program's module.
assert.deepEqual(
  splitFiles({
    modules: [{ name: "softdrv", file: "dxd_prog.softdrv.wasm", size: 10, hash: "aa" }],
    images: [{ name: "softdrv", file: "dxd_prog.softdrv.img", size: 7, hash: "bb" }],
  }, url),
  [
    ["theseus-split/softdrv.wasm", 10, "aa", "https://x/exe/dxd_prog/dxd_prog.softdrv.wasm"],
    ["theseus-split/softdrv.img", 7, "bb", "https://x/exe/dxd_prog/dxd_prog.softdrv.img"],
  ],
);

// A split.json from before images (Blood Money's published build): its modules only.
assert.deepEqual(
  splitFiles({ modules: [{ name: "m00", file: "hbm_prog.m00.wasm", size: 1, hash: "cc" }] }, url),
  [["theseus-split/m00.wasm", 1, "cc", "https://x/exe/dxd_prog/hbm_prog.m00.wasm"]],
);
console.log("splitfiles_test: ok");
