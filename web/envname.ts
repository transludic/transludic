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

/** What `inputFromUrl` needs of a fetch answer (a `Response` has it). */
export interface RouteResponse {
  ok: boolean;
  status: number;
  body: ReadableStream<Uint8Array> | null;
}

/** The longest route THESEUS_INPUT_URL reads, in bytes (a long one is about 30 KB): a URL naming
 * some other file (a .wasm) isn't read whole as a route. */
export const ROUTE_MAX_BYTES = 1 << 20;
/** How long the route's fetch may take, its body included: the program waits for it to start. */
export const ROUTE_TIMEOUT_MS = 30_000;

/** The answer's text, refused as soon as it is longer than ROUTE_MAX_BYTES. */
async function routeText(body: ReadableStream<Uint8Array> | null): Promise<string> {
  if (!body) return "";
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let text = "";
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return text + decoder.decode();
    size += value.byteLength;
    if (size > ROUTE_MAX_BYTES) {
      reader.cancel().catch(() => {});
      throw new Error(`longer than ${ROUTE_MAX_BYTES} bytes, not a route`);
    }
    text += decoder.decode(value, { stream: true });
  }
}

/**
 * THESEUS_INPUT_URL=<url> (`?env.THESEUS_INPUT_URL=routes/crysis-h82.input`): THESEUS_INPUT's text
 * (user32 script.rs, the scripted input) from a file next to the page, for a route too long for a
 * URL: an inline route runs past 30 KB, and CDNs and HTTPS fronts cap a URL at about 16 KB. `env`
 * is the page's variables so far (the program's defaults and ?env.). Fetched before the program
 * starts, from the page's origin only (a redirect is refused: it could lead to another one); an
 * inline THESEUS_INPUT wins (nothing is fetched, and the console says so). A malformed URL, a
 * failed fetch, one longer than `timeoutMs`, an error status, another origin, an empty file, one
 * over ROUTE_MAX_BYTES or an HTML answer (a dev server's fallback page for a missing file) throws
 * with the variable and the URL in the message, which main() shows on the page.
 * Returns the entry to add: none or [["THESEUS_INPUT", text]].
 */
export async function inputFromUrl(
  env: [string, string][],
  base: string,
  fetchRoute: (url: string, init: RequestInit) => Promise<RouteResponse>,
  timeoutMs = ROUTE_TIMEOUT_MS,
): Promise<[string, string][]> {
  const given = env.filter(([k]) => k === "THESEUS_INPUT_URL").at(-1)?.[1];
  if (given === undefined) return [];
  if (env.some(([k]) => k === "THESEUS_INPUT")) {
    console.warn(`THESEUS_INPUT_URL ${given}: ignored, THESEUS_INPUT is set`);
    return [];
  }
  let url: URL;
  try {
    url = new URL(given, base);
  } catch {
    throw new Error(`THESEUS_INPUT_URL ${given}: not a valid URL`);
  }
  const what = `THESEUS_INPUT_URL ${url.href}`;
  if (url.origin !== new URL(base).origin) throw new Error(`${what}: not the page's origin (${new URL(base).origin})`);
  let response: RouteResponse;
  let text = "";
  try {
    response = await fetchRoute(url.href, { cache: "no-cache", redirect: "error", signal: AbortSignal.timeout(timeoutMs) });
    if (response.ok) text = (await routeText(response.body)).trim();
  } catch (e) {
    throw new Error(`${what}: ${e}`);
  }
  if (!response.ok) throw new Error(`${what}: HTTP ${response.status}`);
  if (text === "") throw new Error(`${what}: empty, no route in it`);
  if (text.startsWith("<")) throw new Error(`${what}: an HTML page, not a route (no such file?)`);
  return [["THESEUS_INPUT", text]];
}
