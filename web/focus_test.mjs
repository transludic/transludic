// Offline checks of the page's focus as the program hears it (focus.ts, deusex-web issue 1626):
// a blur or the page hidden is one deactivation, focused and visible again one activation, never
// twice in a row; held keys are let go at every blur.
// Run: third_party/node22/bin/node web/focus_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "focus-test-"));
const src = readFileSync(new URL("./focus.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "focus.mjs"), (await transformWithOxc(src, "focus.ts", { lang: "ts" })).code);
const { watchFocus } = await import(join(dir, "focus.mjs"));

function page() {
  const lists = { win: new Map(), doc: new Map() };
  const on = (m) => (type, f) => (m.get(type) ?? m.set(type, []).get(type)).push(f);
  const win = { addEventListener: on(lists.win) };
  const doc = { visibilityState: "visible", focused: true, addEventListener: on(lists.doc), hasFocus() { return this.focused; } };
  const posted = [];
  let blurs = 0;
  watchFocus(win, doc, (a) => posted.push(a ? "activate" : "deactivate"), () => blurs++);
  const fire = (m, type) => (m.get(type) ?? []).forEach((f) => f());
  return {
    posted,
    blurs: () => blurs,
    blur() { doc.focused = false; fire(lists.win, "blur"); },
    focus() { doc.focused = true; fire(lists.win, "focus"); },
    hide() { doc.visibilityState = "hidden"; fire(lists.doc, "visibilitychange"); },
    show() { doc.visibilityState = "visible"; fire(lists.doc, "visibilitychange"); },
    // WebKit's return to the page (iPad app switch, issue 1794): shown, focus already back as far as
    // hasFocus() goes or not, and no window focus event.
    webkitShow(hasFocus) { doc.focused = hasFocus; doc.visibilityState = "visible"; fire(lists.doc, "visibilitychange"); fire(lists.win, "pageshow"); },
    input(type) { fire(lists.win, type); },
    setFocused(f) { doc.focused = f; },
    setVisible() { doc.visibilityState = "visible"; },
  };
}

// Starts active: a focus or a shown page with nothing lost before posts nothing.
{
  const p = page();
  p.focus();
  p.show();
  assert.deepEqual(p.posted, []);
}

// Another window takes the focus and gives it back.
{
  const p = page();
  p.blur();
  assert.deepEqual(p.posted, ["deactivate"]);
  p.focus();
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
  assert.equal(p.blurs(), 1);
}

// A tab switch: blur then hidden is one deactivation; shown then focus is one activation.
{
  const p = page();
  p.blur();
  p.hide();
  assert.deepEqual(p.posted, ["deactivate"]);
  p.show(); // (Chrome: visibilitychange first, with the focus already back)
  p.focus();
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
}

// Hidden without a blur (a phone's app switch), then shown without the focus yet: nothing until it
// is focused.
{
  const p = page();
  p.hide();
  assert.deepEqual(p.posted, ["deactivate"]);
  p.focus(); // focused while still hidden: not active
  assert.deepEqual(p.posted, ["deactivate"]);
  p.blur();
  p.show(); // shown behind another window
  assert.deepEqual(p.posted, ["deactivate"]);
  p.focus();
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
}

// Held keys go at every blur, a change or not.
{
  const p = page();
  p.blur();
  p.blur();
  assert.equal(p.blurs(), 2);
  assert.deepEqual(p.posted, ["deactivate"]);
}

// Issue 1794: WebKit shows the page again with no window focus event. hasFocus() false then: the
// first touch or key on the page activates it (a frozen Halo is woken by the player's tap).
{
  const p = page();
  p.hide();
  p.webkitShow(false);
  assert.deepEqual(p.posted, ["deactivate"]);
  p.input("pointerdown");
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
  p.input("keydown");
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
}
{
  const p = page();
  p.hide();
  p.webkitShow(false);
  p.input("keydown");
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
}
// hasFocus() turns true a little after the visibilitychange, still with no focus event: a recheck
// activates without any input.
{
  const p = page();
  p.hide();
  p.webkitShow(false);
  p.setFocused(true);
  await new Promise((ok) => setTimeout(ok, 700));
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
}
// A pageshow alone (back-forward cache restore) with the focus: active.
{
  const p = page();
  p.hide();
  p.setFocused(true);
  p.setVisible();
  p.input("pageshow");
  assert.deepEqual(p.posted, ["deactivate", "activate"]);
}
// Input while hidden activates nothing.
{
  const p = page();
  p.hide();
  p.input("pointerdown");
  assert.deepEqual(p.posted, ["deactivate"]);
}

console.log("focus_test: ok");
