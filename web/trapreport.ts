// The failure a worker reports for a program that stopped without reporting why (a wasm trap,
// the host's stack overflowing, memory running out): worker.ts's `stopped`.

/** The report's fields for `err`: its kind ("stack", "oom" or "trap"), its message, the engine's
 * stack when it has one (the wasm functions' names: the build keeps them; it says where a trap
 * that isn't a reported panic came from: deusex-web issue 1860), and the guest's state `guest`
 * (host's crash_context, as JSON) when the program left one, which never overrides those. */
export function trapFields(err: unknown, guest?: Record<string, unknown>): Record<string, unknown> {
  const msg = String(err);
  const kind = err instanceof RangeError || /call stack|stack size|stack overflow|too much recursion/i.test(msg)
    ? "stack"
    : /out of memory|allocation failed|could not allocate/i.test(msg) ? "oom" : "trap";
  const stack = err instanceof Error && typeof err.stack === "string" ? err.stack.slice(0, 3000) : undefined;
  return { ...(guest ?? {}), kind, msg, ...(stack ? { stack } : {}) };
}
