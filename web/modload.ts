/** The program's module, fetched and compiled, tried again when the download breaks partway
 * (issue 1153: "WebAssembly compilation aborted: Network error: Failed to read from a
 * ReadableStream" ended the run on one dropped connection). Only a broken download is tried
 * again: a module that doesn't compile or link, or a server that answers with an error other than
 * 5xx, fails at once. */

/** Attempts in all (the first and the retries). */
export const MODULE_TRIES = 4;

/** Whether `e` is a download that broke (worth fetching again), not a bad module. */
export function brokenDownload(e: unknown): boolean {
  if (e instanceof WebAssembly.CompileError || e instanceof WebAssembly.LinkError || e instanceof WebAssembly.RuntimeError) return false;
  const text = String((e as any)?.message ?? e);
  if (/HTTP 5\d\d/.test(text)) return true;
  return e instanceof TypeError && /network|abort|failed to (read|fetch)|load failed|fetch/i.test(text);
}

/** `init(await fetch())`, again with a fresh download while it fails as a broken download, up to
 * `tries` attempts, `pause(attempt)` ms apart. */
export async function loadModule<S, T>(
  fetch: () => Promise<S>,
  init: (source: S) => Promise<T>,
  log: (text: string) => void,
  tries = MODULE_TRIES,
  pause = (attempt: number) => 500 * attempt,
): Promise<T> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await init(await fetch());
    } catch (e) {
      if (attempt >= tries || !brokenDownload(e)) throw e;
      log(`the program's module: ${e}; fetching it again (attempt ${attempt + 1} of ${tries})`);
      await new Promise((ok) => setTimeout(ok, pause(attempt)));
    }
  }
}
