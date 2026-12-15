// Offline check of keys.ts (deusex-web issue 1797): the keys a US-only table dropped reach the
// program with Windows' set-1 scan codes and VKs (extended: DirectInput's DIK_* = scan | 0x80).
// Run: third_party/node22/bin/node web/keys_test.mjs (needs web/node_modules: vite's oxc transform)
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { transformWithOxc } from "vite";

const dir = mkdtempSync(join(tmpdir(), "keys-test-"));
const src = readFileSync(join(import.meta.dirname, "keys.ts"), "utf8");
writeFileSync(join(dir, "keys.mjs"), (await transformWithOxc(src, "keys.ts", { lang: "ts" })).code);
const { KEYS } = await import(join(dir, "keys.mjs"));

const want = {
  IntlBackslash: [0x56, 0xe2, false], // the ISO <> key: VK_OEM_102, DIK_OEM_102 0x56
  NumpadEqual: [0x59, 0x92, false], // set-1 0x59, VK_OEM_NEC_EQUAL ("'=' key on numpad")
  Pause: [0x45, 0x13, true], // VK_PAUSE, DIK_PAUSE 0xc5 (NumLock is DIK_NUMLOCK 0x45)
  PrintScreen: [0x37, 0x2c, true], // VK_SNAPSHOT, DIK_SYSRQ 0xb7
};
for (const [code, v] of Object.entries(want)) assert.deepEqual(KEYS[code], v, code);
// No two keys share a scan code and extended flag (DirectInput tells keys apart by those).
const seen = new Map();
for (const [code, [scan, , ext]] of Object.entries(KEYS)) {
  const k = scan | (ext ? 0x80 : 0);
  assert.ok(!seen.has(k), `${code} and ${seen.get(k)} share DIK 0x${k.toString(16)}`);
  seen.set(k, code);
}
console.log("keys_test: ok");
