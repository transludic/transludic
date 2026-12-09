// The page's own menu, over the game: a small button at the top centre opens it (and pauses the
// game while it's open). It has:
// - Download for offline (offline.ts): all the game's files into OPFS, the page into the cache,
//   persistent storage asked for, with progress;
// - Export saves / Import saves (saves.ts): what the game wrote, as a zip archive;
// and on an iPad or iPhone not running the page from the home screen, a one-time note suggesting
// Add to Home Screen.
//
// ?nomenu: no button (test harnesses; globalThis.theseusMenu still works).
import type { IoRequest } from "./io.js";
import type { Pause } from "./lifecycle.js";
import { archiveName, cleanPaths, unzip, zip } from "./saves.js";
import { linkManifest, precache } from "./offline.js";
import { SCALE_CHOICES, scaleChoice, setScaleChoice } from "./renderscale.js";
import { canFullscreen, isFullscreen, onFullscreenChange, setFullscreen } from "./fullscreen.js";

type Offline = { have: number; total: number };
type Downloaded = Offline & { failed: string[] };
type Req = IoRequest extends infer R ? (R extends IoRequest ? Omit<R, "req"> : never) : never;

/** Requests to the file worker (io.ts) and their answers. */
export class IoClient {
  private next = 1;
  private waiting = new Map<number, { ok: (v: any) => void; fail: (e: Error) => void }>();
  /** Download progress (`offline` messages). */
  onOffline: ((p: Offline) => void) | undefined;

  constructor(private worker: Worker) {}

  request<T>(r: Req, transfer: Transferable[] = []): Promise<T> {
    const req = this.next++;
    return new Promise<T>((ok, fail) => {
      this.waiting.set(req, { ok, fail });
      this.worker.postMessage({ ...r, req }, transfer);
    });
  }

  /** A message from the file worker: an answer, or download progress. */
  answer(m: { reply?: number; result?: unknown; error?: string; offline?: Offline }) {
    if (m.offline) return this.onOffline?.(m.offline);
    const w = this.waiting.get(m.reply!);
    if (!w) return;
    this.waiting.delete(m.reply!);
    if (m.error !== undefined) w.fail(new Error(m.error));
    else w.ok(m.result);
  }
}

/** An iPad or iPhone (iPadOS Safari presents itself as a Mac; its touch points give it away). */
const APPLE_MOBILE =
  /iPad|iPhone/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);
/** Running from the home screen (an installed web app). */
const STANDALONE = (navigator as any).standalone === true || matchMedia("(display-mode: standalone), (display-mode: fullscreen)").matches;
const MB = (n: number) => `${Math.round(n / 2 ** 20)} MB`;

const STYLE = `
.tmenu-button { position: fixed; z-index: 4; top: calc(env(safe-area-inset-top) + 4px); left: 50%; transform: translateX(-50%);
  width: 44px; height: 22px; border-radius: 11px; border: 1px solid rgba(255,255,255,0.35); background: rgba(0,0,0,0.35);
  color: rgba(255,255,255,0.8); font: 600 14px/18px system-ui, -apple-system, sans-serif; padding: 0; touch-action: manipulation; }
.tmenu { position: fixed; z-index: 5; top: calc(env(safe-area-inset-top) + 32px); left: 50%; transform: translateX(-50%);
  width: min(360px, calc(100vw - 32px)); box-sizing: border-box; padding: 14px; border-radius: 12px;
  background: rgba(20,20,24,0.94); color: #eee; font: 14px/1.35 system-ui, -apple-system, sans-serif;
  box-shadow: 0 6px 30px rgba(0,0,0,0.6); -webkit-user-select: none; user-select: none; }
.tmenu[hidden], .tmenu-note[hidden] { display: none; }
.tmenu h2 { margin: 0 0 10px; font-size: 15px; }
.tmenu button { display: block; width: 100%; margin: 6px 0; padding: 10px; border-radius: 8px; border: none;
  background: #2d5bd7; color: #fff; font: 600 14px system-ui, -apple-system, sans-serif; touch-action: manipulation; }
.tmenu button.secondary { background: #3a3a40; }
.tmenu button:disabled { opacity: 0.5; }
.tmenu .setting { display: block; margin: 10px 0 4px; font-size: 13px; color: #ccc; }
.tmenu .setting[hidden] { display: none; }
.tmenu .setting span { display: block; margin-bottom: 4px; }
.tmenu .setting input[type=range] { width: 100%; }
.tmenu .setting select { width: 100%; padding: 8px; border-radius: 8px; background: #3a3a40; color: #fff; border: none; font: 14px system-ui, -apple-system, sans-serif; }
.tmenu progress { width: 100%; height: 8px; margin-top: 4px; }
.tmenu .status { min-height: 1.35em; margin-top: 8px; font-size: 13px; color: #bbb; white-space: pre-wrap; -webkit-user-select: text; user-select: text; }
.tmenu-note { position: fixed; z-index: 5; left: 50%; bottom: calc(env(safe-area-inset-bottom) + 16px); transform: translateX(-50%);
  width: min(420px, calc(100vw - 32px)); box-sizing: border-box; padding: 12px 40px 12px 14px; border-radius: 12px;
  background: rgba(20,20,24,0.94); color: #eee; font: 14px/1.35 system-ui, -apple-system, sans-serif; box-shadow: 0 6px 30px rgba(0,0,0,0.6);
  pointer-events: none; }
.tmenu-note .close { position: absolute; top: 6px; right: 6px; width: 28px; height: 28px; border: none; border-radius: 14px;
  background: #3a3a40; color: #fff; font-size: 14px; padding: 0; pointer-events: auto; }
`;

/** The menu for program `name` (its file worker's client `io`, none for a program without
 * files: then only the home screen note). */
export function setupMenu(name: string, io: IoClient | undefined, index: string | undefined, log: (text: string) => void, pause: Pause | undefined, lookSetting?: HTMLElement) {
  linkManifest(name);
  const params = new URLSearchParams(location.search);
  const style = document.createElement("style");
  style.textContent = STYLE;
  document.head.appendChild(style);

  const el = (tag: string, props: Record<string, any> = {}, ...children: (Node | string)[]) => {
    const e = Object.assign(document.createElement(tag), props);
    e.append(...children);
    // Not the game's input (its keys are the window's; pointer events on these don't reach the canvas).
    for (const type of ["pointerdown", "pointerup", "keydown", "keyup"]) e.addEventListener(type, (ev: Event) => ev.stopPropagation());
    return e;
  };
  const status = el("div", { className: "status" });
  const bar = el("progress", { hidden: true, max: 1, value: 0 }) as HTMLProgressElement;
  const say = (text: string) => {
    status.textContent = text;
    log(text);
  };

  // Download for offline.
  let downloading: Promise<Downloaded> | undefined;
  const download = async (): Promise<Downloaded> => {
    if (!io) throw new Error("this program has no files to download");
    // Ask first: Safari may say no, then storage can be cleared when space is short (or, outside
    // the home screen, after 7 days without a visit).
    const persisted = (await navigator.storage.persist?.().catch(() => false)) ?? false;
    const { usage = 0, quota = 0 }: StorageEstimate = (await navigator.storage.estimate?.().catch(() => ({}))) ?? {};
    say(`Caching the page…`);
    const page = await precache(name, index);
    if (page.failed.length) console.warn("offline: not cached:", page.failed);
    bar.hidden = false;
    io.onOffline = ({ have, total }) => {
      [bar.value, bar.max] = [have, total || 1];
      status.textContent = `Downloading the game: ${MB(have)} of ${MB(total)}`;
      offlineProgress = { have, total };
    };
    const done = await io.request<Downloaded>({ op: "download" });
    const failed = done.failed.length ? `\n${done.failed.length} files failed (try again): ${done.failed.slice(0, 3).join(", ")}` : "";
    say(`${done.have === done.total && !done.failed.length ? "Ready to play offline" : "Not complete"}: ${MB(done.have)} of ${MB(done.total)} here.` +
      `\nStorage: ${MB(usage)} used of ${MB(quota)} before; ${persisted ? "kept (persistent)" : "the browser may clear it when space is short"}.` + failed);
    try {
      localStorage.setItem(`theseus-offline-${name}`, JSON.stringify({ at: Date.now(), complete: !failed && done.have === done.total }));
    } catch {}
    return done;
  };
  let offlineProgress: Offline | undefined;

  // Saves.
  const exportZip = async (): Promise<{ blob: Blob; name: string; count: number }> => {
    if (!io) throw new Error("this program has no files");
    const files = await io.request<[string, Uint8Array][]>({ op: "export" });
    return { blob: zip(files), name: archiveName(name), count: files.length };
  };
  const importZip = async (data: Uint8Array, reload = true) => {
    if (!io) throw new Error("this program has no files");
    const files = cleanPaths(await unzip(data), name);
    const { failed } = await io.request<{ failed: string[] }>({ op: "import", files }, files.map(([, d]) => d.buffer as ArrayBuffer));
    if (failed.length) throw new Error(`couldn't store ${failed.join(", ")}`);
    if (reload) location.reload();
    return files.map(([p]) => p);
  };
  const save = (blob: Blob, fileName: string) => {
    // On an iPad the share sheet ("Save to Files"); elsewhere a download.
    const file = new File([blob], fileName, { type: "application/zip" });
    if (APPLE_MOBILE && navigator.canShare?.({ files: [file] })) return navigator.share({ files: [file] }).catch(() => {});
    else saveFile(blob, fileName);
    return undefined;
  };
  const saveFile = (blob: Blob, fileName: string) => {
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = fileName;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
  };

  // For test harnesses.
  (globalThis as any).theseusMenu = {
    download: () => (downloading ??= download().finally(() => (downloading = undefined))),
    progress: () => offlineProgress,
    exportZip: async () => new Uint8Array(await (await exportZip()).blob.arrayBuffer()),
    importZip: (data: Uint8Array, reload = false) => importZip(data, reload),
    showNote: () => showNote(true),
  };

  // The home screen note. It sits over the bottom of the game for up to 30 s, where games put
  // buttons (Thief's Continue), so taps on it go through to the game (pointer-events: none);
  // only its close button takes them. web/homenote_test.mjs.
  const showNote = (force = false) => {
    const key = "theseus-home-screen-note";
    try {
      if (!force && (localStorage.getItem(key) || STANDALONE || !APPLE_MOBILE)) return;
      localStorage.setItem(key, String(Date.now()));
    } catch {
      if (!force) return; // without storage it would show at every start
    }
    const close = el("button", { className: "close", textContent: "✕", ariaLabel: "Close" });
    const note = el("div", { className: "tmenu-note", role: "status" },
      "To keep your saves and play offline, add this game to your Home Screen: tap Share, then “Add to Home Screen”. Then open it from there and use ⋯ › Download for offline.",
      close);
    close.addEventListener("click", () => note.remove());
    document.body.appendChild(note);
    setTimeout(() => note.remove(), 30_000);
  };
  if (params.has("a2hs")) setTimeout(() => showNote(true), 3000);
  else setTimeout(() => showNote(), 8000);

  if (params.has("nomenu")) return;
  const fileInput = el("input", { type: "file", accept: ".zip,application/zip", hidden: true }) as HTMLInputElement;
  const offlineButton = el("button", { textContent: "Download for offline" }) as HTMLButtonElement;
  const exportButton = el("button", { textContent: "Export saves", className: "secondary" }) as HTMLButtonElement;
  const importButton = el("button", { textContent: "Import saves…", className: "secondary" }) as HTMLButtonElement;
  const closeButton = el("button", { textContent: "Back to the game", className: "secondary" }) as HTMLButtonElement;
  // Full screen (fullscreen.ts): on at the first tap unless turned off here (remembered).
  const fullButton = el("button", { className: "secondary", hidden: !canFullscreen() }) as HTMLButtonElement;
  const fullLabel = () => (fullButton.textContent = isFullscreen() ? "Leave full screen" : "Full screen");
  fullLabel();
  onFullscreenChange(fullLabel);
  fullButton.addEventListener("click", () => setFullscreen(!isFullscreen()).then(fullLabel));
  for (const b of [offlineButton, exportButton, importButton]) b.disabled = !io;
  try {
    const last = JSON.parse(localStorage.getItem(`theseus-offline-${name}`) ?? "null");
    if (last?.complete) status.textContent = `Downloaded for offline play on ${new Date(last.at).toLocaleDateString()}.`;
  } catch {}
  // Settings: the drawing resolution of OpenGL games (renderscale.ts; shown once the game draws
  // with GL), the touch controls' settings (touchui.ts: look speed, the stick).
  const scaleSelect = el("select") as HTMLSelectElement;
  for (const [value, label] of SCALE_CHOICES) scaleSelect.append(el("option", { value, textContent: label }));
  scaleSelect.value = scaleChoice(name);
  scaleSelect.addEventListener("change", () => {
    setScaleChoice(name, scaleSelect.value);
    say("Render scale: applies when the game next starts (reload the page).");
  });
  const scaleSetting = el("label", { className: "setting", hidden: true }, el("span", { textContent: "Render scale (sharpness)" }), scaleSelect);
  if (lookSetting) for (const type of ["pointerdown", "pointerup", "keydown", "keyup"]) lookSetting.addEventListener(type, (ev) => ev.stopPropagation());
  const panel = el("div", { className: "tmenu", hidden: true },
    el("h2", { textContent: document.title || name }), fullButton, scaleSetting, ...(lookSetting ? [lookSetting] : []), offlineButton, bar, exportButton, importButton, fileInput, closeButton, status);
  const button = el("button", { className: "tmenu-button", textContent: "⋯", ariaLabel: "Menu" });
  const open = (on: boolean) => {
    panel.hidden = !on;
    pause?.set("menu", on);
    if (on) scaleSetting.hidden = !document.querySelector("canvas.game");
    // Closing: the ⋯ button or a panel control keeps the focus, and their keydown/keyup stop
    // propagation (see el), so a hardware keyboard's keys would never reach the game's window
    // listeners again. Hand the focus back to the page.
    else if (document.activeElement instanceof HTMLElement && (document.activeElement === button || panel.contains(document.activeElement))) document.activeElement.blur();
  };
  button.addEventListener("click", () => open(panel.hidden));
  closeButton.addEventListener("click", () => open(false));
  offlineButton.addEventListener("click", async () => {
    offlineButton.disabled = true;
    try {
      await (globalThis as any).theseusMenu.download();
    } catch (e) {
      say(`Download failed: ${e}`);
    } finally {
      offlineButton.disabled = false;
    }
  });
  let prepared: { blob: Blob; name: string } | undefined;
  exportButton.addEventListener("click", async () => {
    try {
      // Safari shares only straight from a tap: the archive is made at the first, shared at the second.
      if (prepared) {
        await save(prepared.blob, prepared.name);
        prepared = undefined;
        exportButton.textContent = "Export saves";
        return;
      }
      const z = await exportZip();
      if (!z.count) return say("The game hasn't saved anything yet.");
      if (APPLE_MOBILE) {
        prepared = z;
        exportButton.textContent = `Save ${z.name}`;
        say(`${z.count} files ready: tap again to save them.`);
      } else {
        save(z.blob, z.name);
        say(`Exported ${z.count} files as ${z.name}.`);
      }
    } catch (e) {
      say(`Export failed: ${e}`);
    }
  });
  importButton.addEventListener("click", () => fileInput.click());
  fileInput.addEventListener("change", async () => {
    const file = fileInput.files?.[0];
    fileInput.value = "";
    if (!file) return;
    try {
      const files = cleanPaths(await unzip(new Uint8Array(await file.arrayBuffer())), name);
      if (!confirm(`Import ${files.length} files from ${file.name}? Files with the same names are replaced, and the game restarts (unsaved progress is lost).`)) return;
      say("Importing…");
      await importZip(new Uint8Array(await file.arrayBuffer()));
    } catch (e) {
      say(`Import failed: ${e}`);
    }
  });
  document.body.append(button, panel);
}
