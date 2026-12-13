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
  addEventListener(type: string, f: () => void): void;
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
  doc.addEventListener("visibilitychange", () => {
    if (doc.visibilityState !== "visible") set(false);
    // Shown again: active if it has the focus too (a tab switched back to has it; a page shown
    // behind another window waits for its focus event).
    else set(doc.hasFocus ? doc.hasFocus() : true);
  });
}
