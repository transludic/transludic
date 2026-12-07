// Guest memory and the harness words for test harnesses on the page (remote.ts's `mem` and
// `words`): host lib.rs note_guest_memory publishes where the guest memory is in wasm memory
// (globalThis.guestWords.guest, guestSize), host.ts word() each word's reader.
// Test: node --experimental-strip-types web/guestmem_test.mjs

/** `len` bytes of guest memory at guest address `addr`, as hex. `g`: the page's globals
 * (guestWords, wasmMemory). */
export function readGuest(g: any, addr: number, len: number): string {
  const base = g.guestWords?.guest?.();
  const size = g.guestWords?.guestSize?.();
  const memory: WebAssembly.Memory | undefined = g.wasmMemory;
  if (base === undefined || !size || !memory) throw new Error("no guest memory yet");
  if (!(Number.isInteger(addr) && Number.isInteger(len) && addr >= 0 && len >= 0 && len <= 1 << 20 && addr + len <= size)) {
    throw new Error(`mem ${addr}+${len}: outside the guest's ${size} bytes`);
  }
  const bytes = new Uint8Array(memory.buffer, base + addr, len);
  let hex = "";
  for (const b of bytes) hex += b.toString(16).padStart(2, "0");
  return hex;
}

/** Every harness word's value now. */
export function readWords(g: any): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [name, read] of Object.entries(g.guestWords ?? {})) out[name] = (read as () => number)();
  return out;
}
