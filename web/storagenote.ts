// The notice for a browser that gives the page no storage (issue 1598: Safari's and WebKit's
// private browsing, where navigator.storage.getDirectory fails with UnknownError). The game runs
// from memory then (opfs.ts ProgramFiles.open), so it says only that saves won't last: a small
// note at the top that goes away when tapped or after `ms`.

export const NO_STORAGE_TEXT = "Private browsing: this browser gives the page no storage, so saves last only until the tab closes.";

/** Shows the notice in `doc` (once: a second call returns the one shown); null if there's no body
 * yet. */
export function showNoStorageNote(doc: Document, ms = 15000, later: (f: () => void, ms: number) => unknown = setTimeout): HTMLElement | null {
  const shown = doc.getElementById("no-storage");
  if (shown) return shown;
  if (!doc.body) return null;
  const note = doc.createElement("div");
  note.id = "no-storage";
  note.setAttribute("role", "status");
  note.textContent = NO_STORAGE_TEXT;
  note.style.cssText = "position:fixed;left:50%;top:8px;transform:translateX(-50%);z-index:1000;" +
    "padding:6px 14px;border-radius:6px;background:rgba(0,0,0,.8);color:#fff;font:13px system-ui,sans-serif;" +
    "max-width:90vw;text-align:center;cursor:pointer";
  const remove = () => note.remove();
  note.addEventListener("click", remove);
  doc.body.appendChild(note);
  later(remove, ms);
  return note;
}
