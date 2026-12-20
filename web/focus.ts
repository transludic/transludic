/**
 * The page's focus as the program hears it (deusex-web issue 1626). Losing focus or being hidden
 * is one deactivation (user32: another application took the foreground: WM_NCACTIVATE(FALSE),
 * WM_ACTIVATE(WA_INACTIVE), WM_ACTIVATEAPP(FALSE), WM_KILLFOCUS). Being focused and visible
 * again is one activation (WM_ACTIVATEAPP(TRUE), WM_NCACTIVATE, WM_ACTIVATE, WM_SETFOCUS).
 * Each change is posted once: a blur followed by the page being hidden is one deactivation, and
 * coming back (a focus and a visibilitychange) is one activation.
 *
 * The program starts active (its window was shown and activated).
 */

interface Target {
  addEventListener(type: string, f: () => void, options?: AddEventListenerOptions): void;
}

interface Doc extends Target {
  visibilityState: string;
  hasFocus?(): boolean;
}

/**
 * Watch `win` and `doc`; `post(active)` is called on each change. `onBlur` runs on every blur,
 * a change or not (the page releases its held keys there).
 */
export function watchFocus(win: Target, doc: Doc, post: (active: boolean) => void, onBlur?: () => void) {
  let active = true;
  const set = (now: boolean) => {
    if (now === active) return;
    active = now;
    post(now);
  };
  win.addEventListener("blur", () => {
    onBlur?.();
    set(false);
  });
  win.addEventListener("focus", () => set(doc.visibilityState === "visible"));
  // Shown again: active if it has the focus too (a tab switched back to has it; a page shown behind
  // another window waits for its focus event). WebKit (an iPad app switch, a back-forward cache
  // restore) may show the page with hasFocus() still false and never send a focus event (issue
  // 1794): the program would stay inactive (Halo frozen). So hasFocus() is checked again a moment
  // later, and any touch, click or key on the shown page activates it (input reaches only the
  // page the player is using).
  let recheck: ReturnType<typeof setTimeout> | undefined;
  const shown = () => {
    if (doc.visibilityState !== "visible") return;
    const focused = () => (doc.hasFocus ? doc.hasFocus() : true);
    if (focused()) return set(true);
    if (recheck === undefined) recheck = setTimeout(() => {
      recheck = undefined;
      if (doc.visibilityState === "visible" && focused()) set(true);
    }, RECHECK_MS);
  };
  doc.addEventListener("visibilitychange", () => {
    if (doc.visibilityState !== "visible") set(false);
    else shown();
  });
  win.addEventListener("pageshow", shown);
  const input = () => {
    if (!active && doc.visibilityState === "visible") set(true);
  };
  for (const type of ["pointerdown", "touchstart", "keydown"]) win.addEventListener(type, input, { capture: true, passive: true });
}

/** How long after the page is shown without the focus hasFocus() is asked again. */
const RECHECK_MS = 500;
