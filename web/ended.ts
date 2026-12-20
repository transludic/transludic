// The program ended after it started: it quit (the game's own Quit, ExitProcess, a DOS exit) or
// stopped on a failure. Its last frame would stay on screen with nothing answering, so a message
// goes over it, with a button that reloads the page. Saved games are in the browser's storage
// (OPFS) and survive the reload. Before the first frame a hosted build's start screen shows the
// failure instead (start.ts failed()).

const CSS = `
#ended { position: fixed; inset: 0; z-index: 11; display: flex; flex-direction: column;
  align-items: center; justify-content: center; gap: 16px; padding: 16px;
  background: rgba(0, 0, 0, 0.78); color: #ddd; text-align: center;
  font: 16px/1.4 system-ui, -apple-system, sans-serif; }
#ended h2 { margin: 0; font-size: 24px; font-weight: 600; color: #fff; }
#ended p { margin: 0; max-width: 34em; color: #aaa; }
#ended button { font: inherit; font-size: 20px; padding: 12px 32px; border-radius: 10px;
  border: 1px solid #6a8; background: #1d3b2a; color: #fff; cursor: pointer; }
#ended details { max-width: min(40em, 90vw); font-size: 12px; color: #777; text-align: left; }
#ended summary { cursor: pointer; text-align: center; }
#ended pre { white-space: pre-wrap; word-break: break-all; margin: 6px 0 0; }
`;

let shown = false;

/** The program ended: `quit` when it ended by itself, else it failed (`detail`: the report). */
export function showEnded(quit: boolean, detail?: string): void {
  if (shown) return;
  // Still on the start screen: that shows the failure itself.
  if (document.getElementById("start")) return;
  shown = true;
  (globalThis as any).theseusEnded = { quit, detail };
  if (document.pointerLockElement) document.exitPointerLock?.();
  const style = document.createElement("style");
  style.textContent = CSS;
  document.head.appendChild(style);
  const dom = document.createElement("div");
  dom.id = "ended";
  const h2 = document.createElement("h2");
  h2.textContent = quit ? "The game has ended" : "The game stopped unexpectedly";
  const p = document.createElement("p");
  p.textContent = "Your saved games are kept.";
  const button = document.createElement("button");
  button.textContent = quit ? "Play again" : "Reload";
  button.addEventListener("click", () => location.reload());
  dom.append(h2, p, button);
  // (A quit's report too: the exit code, the program's return addresses and its last window
  // messages say who ended it, deusex-web issue 1858.)
  if (detail) {
    const details = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "Details";
    const pre = document.createElement("pre");
    pre.textContent = detail.slice(0, 1500);
    details.append(summary, pre);
    dom.appendChild(details);
  }
  // Fingers and keys on it aren't the game's (host.ts listens on the window).
  for (const type of ["pointerdown", "pointerup", "touchstart", "touchend", "mousedown", "mouseup", "keydown", "keyup", "contextmenu"])
    dom.addEventListener(type, (e) => e.stopPropagation());
  document.body.appendChild(dom);
}
