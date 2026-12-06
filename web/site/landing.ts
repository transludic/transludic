// The landing page of a hosted build: only the games this build ships (config.ts GAMES), what
// each downloads at its first start, and a warning where the browser can't run them.
import { GAMES, INDEX_BASE, RELATIVE } from "../config.js";
import { isolationProblem, registerServiceWorker } from "../offline.js";

// A site whose server sends no COOP/COEP (GitHub Pages): the service worker isolates the page,
// after one reload on the first visit (offline.ts), so the landing page can say whether the games
// can run, and is kept for offline use.
async function main() {
  if (RELATIVE && !(await registerServiceWorker())) return;
  for (const card of document.querySelectorAll<HTMLElement>("[data-prog]")) {
    if (!GAMES.includes(card.dataset["prog"]!)) card.remove();
  }
  for (const size of document.querySelectorAll<HTMLElement>("[data-first]")) {
    fetch(`${INDEX_BASE}${size.dataset["first"]}-first.json`, { cache: "no-cache" })
      .then((r) => r.json())
      .then((first: { wasm: number; files: number }) => {
        size.textContent = `First start: about ${Math.round((first.wasm + first.files) / 2 ** 20)} MB to download; the rest comes in the background as you play.`;
      })
      .catch(() => {});
  }
  const warn = document.getElementById("warn")!;
  if (typeof WebAssembly !== "object" || typeof SharedArrayBuffer !== "function" || !window.crossOriginIsolated) {
    warn.textContent = (RELATIVE ? isolationProblem() : undefined) ?? "This browser can't run these games: they need WebAssembly with shared memory (SharedArrayBuffer), " +
      "which needs a recent browser and a cross-origin isolated page.";
    warn.style.display = "block";
  }
  if (RELATIVE) console.log(`landing: crossOriginIsolated=${window.crossOriginIsolated}`);
}
main();
