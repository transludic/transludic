// The AudioContext's state, published to the program through its ring's shared counters
// (host/src/wasm.rs Ring: write, read, running). While the flag is 0 the program's queue drains
// by the clock (host::RingQueue), so its sounds keep time as on Windows. The flag is 0 before the
// first tap, while suspended (a hidden page) and while iOS holds the context "interrupted" (a call,
// another app's audio).

export const WRITE = 0, READ = 1, RUNNING = 2;
/** Set once a closed stream's player has stopped and touches the ring no more: the program may
 * give the ring to its next stream (host/src/wasm.rs Ring.released, issue 963). */
export const RELEASED = 3;

/** Publish `state` to a ring's counters; whether it plays. On a switch to "running", skip what
 * was left in the ring when it stopped: the program counted it drained already, and doesn't write
 * the ring while the flag is 0, so this can't race with it. Another "running" leaves the ring alone. */
export function publishAudioState(state: string, counters: Int32Array): boolean {
  const running = state === "running";
  if (running && Atomics.load(counters, RUNNING) === 0) {
    Atomics.store(counters, READ, Atomics.load(counters, WRITE));
  }
  Atomics.store(counters, RUNNING, running ? 1 : 0);
  return running;
}
