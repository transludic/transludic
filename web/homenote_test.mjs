// The iPad home screen note (menu.ts showNote) must not swallow taps meant for the game: it sits
// over the bottom of the screen for up to 30 s, where Thief's Continue button is (issue 253).
// A tap on the note's text reaches the game's window listeners with the game's element as the
// target; a tap on its close button still closes it.
// Lays out the note with menu.ts's own STYLE in headless Chrome over a full-screen "game".
// Run: node web/homenote_test.mjs   (needs third_party/node's puppeteer-core and /usr/bin/google-chrome)
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const web = import.meta.dirname;
const src = readFileSync(join(web, "menu.ts"), "utf8");
const style = src.match(/const STYLE = `([\s\S]*?)`;/)?.[1];
assert.ok(style?.includes(".tmenu-note"), "menu.ts's STYLE has no .tmenu-note rule");

// third_party/node next to the deusex-web checkout this worktree lives in.
const req = createRequire(join(web, "../../node/package.json"));
const puppeteer = req("puppeteer-core");
const browser = await puppeteer.launch({ executablePath: "/usr/bin/google-chrome", headless: "new", args: ["--no-sandbox"] });
try {
  const page = await browser.newPage();
  await page.setViewport({ width: 1024, height: 768 });
  await page.setContent(`<!doctype html><style>${style}
    html, body { margin: 0; } #game { position: fixed; inset: 0; background: #000; }</style>
    <div id="game"></div>
    <div class="tmenu-note" role="status">To keep your saves and play offline, add this game to your Home Screen.
      <button class="close">✕</button></div>
    <script>
      window.hits = [];
      addEventListener("pointerdown", (e) => hits.push(e.target.id || e.target.className));
      document.querySelector(".close").addEventListener("click", (e) => e.target.parentElement.remove());
    </script>`);
  const box = await page.$eval(".tmenu-note", (n) => { const r = n.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; });
  assert.ok(box.y + box.h > 768 - 100, "the note isn't at the bottom of the screen any more; update this test");

  // A tap on the note's text, where a game's bottom button would be.
  await page.mouse.click(box.x + 20, box.y + box.h / 2);
  assert.deepEqual(await page.evaluate(() => hits), ["game"], "a tap on the note didn't reach the game");
  assert.ok(await page.$(".tmenu-note"), "the note went away on a tap through it");

  // Its close button still closes it.
  const close = await page.$eval(".tmenu-note .close", (b) => { const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }; });
  await page.mouse.click(close.x, close.y);
  assert.equal(await page.$(".tmenu-note"), null, "the close button didn't close the note");
} finally {
  await browser.close();
}
console.log("homenote_test: ok");
