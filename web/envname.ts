/** The names of configuration variables (host::env_var) on the page. The project was renamed Utsushi
 * (since renamed again, to Transludic; the prefix stays until the code rename), so a setting THESEUS_X can
 * also be given as UTSUSHI_X, e.g. `?env.UTSUSHI_TRACE=+`. The page
 * keeps one spelling, the old one, for every variable it passes to the program: the program's
 * defaults and `?env.` overrides then share a name, so the last set still wins whichever
 * spelling each used, and the page's own checks of a name (THESEUS_CMDLINE for ?args,
 * THESEUS_SCREEN=auto, THESEUS_TRACE in the worker) see both. The wasm reads either spelling too
 * (envvar::lookup), new first. */

const NEW = "UTSUSHI_";
const OLD = "THESEUS_";

/** The page's spelling of variable `name`: UTSUSHI_X as THESEUS_X; any other name as it is. */
export function envKey(name: string): string {
  return name.startsWith(NEW) ? OLD + name.slice(NEW.length) : name;
}

/** The variables `?env.NAME=value` sets, in the URL's order, with names as `envKey` spells them. */
export function envParams(params: URLSearchParams): [string, string][] {
  const out: [string, string][] = [];
  for (const [param, value] of params) {
    if (param.startsWith("env.")) out.push([envKey(param.slice(4)), value]);
  }
  return out;
}

/** Whether the URL sets variable `name` (either spelling), e.g. `?env.UTSUSHI_GL_STATS`. */
export function hasEnvParam(params: URLSearchParams, name: string): boolean {
  const key = envKey(name);
  return envParams(params).some(([k]) => k === key);
}

/**
 * The variables the page sets for how it is being run: THESEUS_UNATTENDED=1 under browser
 * automation (`navigator.webdriver`: Playwright, WebDriver), where nobody taps a dialog, so user32
 * runs a program's dialogs as the strict bounded loop (dialog_modal.rs `unattended`) instead of
 * waiting for a click. A player's browser never sets navigator.webdriver: nothing then.
 */
export function runEnv(nav: { webdriver?: boolean } | undefined): [string, string][] {
  return nav?.webdriver ? [["THESEUS_UNATTENDED", "1"]] : [];
}
