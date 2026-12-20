// Offline checks of the no-storage notice (storagenote.ts, issue 1598): shown once, at the top,
// as a status; it goes on a tap or after its time; nothing before the page has a body.
// Run: third_party/node22/bin/node web/storagenote_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "storagenote-test-"));
const src = readFileSync(new URL("./storagenote.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "storagenote.js"), (await transformWithOxc(src, "storagenote.ts", { lang: "ts" })).code);
const { showNoStorageNote, NO_STORAGE_TEXT } = await import(join(dir, "storagenote.js"));

// ---- a minimal document
function makeDoc(body = true) {
  const byId = new Map();
  const doc = {
    body: null,
    getElementById: (id) => byId.get(id) ?? null,
    createElement: () => {
      const el = {
        id: "", style: { cssText: "" }, attrs: {}, listeners: {}, parent: null, textContent: "",
        setAttribute(k, v) { this.attrs[k] = v; },
        addEventListener(t, f) { this.listeners[t] = f; },
        remove() { if (this.parent) { this.parent.children.splice(this.parent.children.indexOf(this), 1); byId.delete(this.id); this.parent = null; } },
      };
      return el;
    },
  };
  if (body) doc.body = { children: [], appendChild(el) { el.parent = this; this.children.push(el); byId.set(el.id, el); } };
  return doc;
}

let timers = [];
const later = (f, ms) => timers.push([f, ms]);

{
  const doc = makeDoc();
  const note = showNoStorageNote(doc, 15000, later);
  assert.equal(doc.body.children.length, 1);
  assert.equal(note.id, "no-storage");
  assert.equal(note.attrs.role, "status");
  assert.equal(note.textContent, NO_STORAGE_TEXT);
  assert.match(NO_STORAGE_TEXT, /saves last only until/);
  assert.match(note.style.cssText, /position:fixed/);
  assert.equal(showNoStorageNote(doc, 15000, later), note, "shown once");
  assert.equal(doc.body.children.length, 1);
  assert.equal(timers.length, 1);
  assert.equal(timers[0][1], 15000);
  timers[0][0]();
  assert.equal(doc.body.children.length, 0, "gone after its time");
  console.log("ok   shown once, as a status, gone after its time");
}
{
  timers = [];
  const doc = makeDoc();
  const note = showNoStorageNote(doc, 15000, later);
  note.listeners.click();
  assert.equal(doc.body.children.length, 0, "gone on a tap");
  timers[0][0](); // (the timer after a tap: nothing)
  console.log("ok   gone on a tap");
}
assert.equal(showNoStorageNote(makeDoc(false), 15000, later), null);
console.log("ok   no body: nothing");
console.log("all passed");
