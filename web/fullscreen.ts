// Full screen while playing: the page (its root, so the game's canvas, which a GL game replaces,
// and the on-screen controls and menu stay in it) goes full screen at the first tap, click or key,
// which browsers require (on the hosted site that's the start screen's tap), and again at the
// next one after the player left it (Safari's ✕, Escape) while the setting is on. The menu's
// "Full screen" button turns the setting on or off, remembered (localStorage); ?fullscreen=0 turns
// it off for this visit. Where the page can't go full screen (iPhone Safari, and an installed
// home-screen app, which has no browser UI to hide anyway) nothing happens.
//
// The canvases follow the size change by themselves (screen.ts trackDevicePixels, a
// ResizeObserver; the GL canvas fills the viewport through CSS).

const KEY = "theseus-fullscreen";

type Fs = { request: (() => Promise<void> | void) | undefined; exit: (() => Promise<void> | void) | undefined; element: () => Element | null };

function api(): Fs {
  const root = document.documentElement as any;
  const doc = document as any;
  return {
    request: root.requestFullscreen
      ? () => root.requestFullscreen({ navigationUI: "hide" })
      : root.webkitRequestFullscreen
        ? () => root.webkitRequestFullscreen()
        : undefined,
    exit: doc.exitFullscreen ? () => doc.exitFullscreen() : doc.webkitExitFullscreen ? () => doc.webkitExitFullscreen() : undefined,
    element: () => doc.fullscreenElement ?? doc.webkitFullscreenElement ?? null,
  };
}

/** Whether the page can go full screen here. */
export function canFullscreen(): boolean {
  const doc = document as any;
  return !!api().request && (doc.fullscreenEnabled ?? doc.webkitFullscreenEnabled ?? true) !== false;
}

/** The remembered setting (on unless turned off), and ?fullscreen=0 for this visit. */
export function fullscreenWanted(): boolean {
  if (new URLSearchParams(location.search).get("fullscreen") === "0") return false;
  try {
    return localStorage.getItem(KEY) !== "off";
  } catch {
    return true;
  }
}

export function isFullscreen(): boolean {
  return !!api().element();
}

/** Go full screen (from a gesture) or leave it; `remember`: the setting follows. */
export async function setFullscreen(on: boolean, remember = true): Promise<void> {
  if (remember) {
    try {
      localStorage.setItem(KEY, on ? "on" : "off");
    } catch {}
  }
  const fs = api();
  try {
    if (on && !fs.element()) await fs.request?.();
    else if (!on && fs.element()) await fs.exit?.();
  } catch (e) {
    console.log(`full screen: ${e}`);
  }
}

/** Go full screen at each gesture while it's wanted and the page isn't (the first tap, and again
 * after the player left it). Called before anything waits for the player's first tap (host.ts
 * main, before the hosted start screen). */
export function setupFullscreen() {
  if (!canFullscreen()) return;
  const gesture = (e: Event) => {
    // Not from the page's own menu (its button toggles it).
    if ((e.target as Element | null)?.closest?.(".tmenu, .tmenu-button, .tmenu-note")) return;
    // Escape is how a desktop browser leaves full screen: its key-up mustn't enter it again.
    if (e instanceof KeyboardEvent && e.code === "Escape") return;
    if (fullscreenWanted() && !isFullscreen()) setFullscreen(true, false);
  };
  // Capture: before anything else handles the gesture (the hosted start screen's tap too), and in
  // the gesture's own task, as browsers require. pointerup/click/keyup: Safari counts the end of
  // a tap or key as the activation.
  for (const type of ["pointerup", "click", "keyup"]) window.addEventListener(type, gesture, { capture: true });
}

/** Call `f` when the page enters or leaves full screen. */
export function onFullscreenChange(f: (on: boolean) => void) {
  for (const type of ["fullscreenchange", "webkitfullscreenchange"]) document.addEventListener(type, () => f(isFullscreen()));
}
