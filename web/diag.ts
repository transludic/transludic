// A LAN preview build's diagnostics (config.ts DIAG; publish/build.py --lan-preview): page and
// worker milestones and errors, posted to the preview server's /__diag, which logs them. For
// devices without a console (an iPad). Never in a production build: DIAG is a build-time constant.
import { DIAG } from "./config.js";

let seq = 0;
const where = typeof window === "undefined" ? (self as any).name || "worker" : "page";

/** Report `event` (and `data`) to the preview server. */
export function diag(event: string, data?: unknown) {
  if (!DIAG) return;
  let body: string;
  try {
    body = JSON.stringify({ seq: seq++, t: Math.round(performance.now()), where, event, data });
  } catch {
    body = JSON.stringify({ seq: seq++, t: Math.round(performance.now()), where, event, data: String(data) });
  }
  try {
    fetch(new URL("/__diag", self.location.href), { method: "POST", body, keepalive: body.length < 60000 }).catch(() => {});
  } catch {
    // Nowhere to report it.
  }
}

/** Report this context's uncaught errors, rejections and console.error. */
export function installDiag(what: string) {
  if (!DIAG) return;
  const g = self as any;
  g.addEventListener("error", (e: ErrorEvent) => diag("error", { what, msg: e.message, at: `${e.filename}:${e.lineno}:${e.colno}`, stack: e.error?.stack }));
  g.addEventListener("unhandledrejection", (e: PromiseRejectionEvent) => diag("unhandledrejection", { what, reason: String(e.reason), stack: e.reason?.stack }));
  const error = console.error;
  console.error = (...args: unknown[]) => {
    error(...args);
    diag("console.error", { what, text: args.map(String).join(" ").slice(0, 4000) });
  };
  diag("start", {
    what,
    ua: navigator.userAgent,
    url: self.location.href,
    isolated: g.crossOriginIsolated,
    sab: typeof SharedArrayBuffer,
    sw: typeof window !== "undefined" ? navigator.serviceWorker?.controller?.scriptURL ?? null : undefined,
  });
}
