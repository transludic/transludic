/** How long ago an input event happened, in whole ms, for the program's messages (host.ts
 * serializeMessage, the fifth word; host/src/wasm.rs parse_message): the host stamps the event
 * with its own clock less this, so a key or button the page took late (its main thread busy)
 * still carries when it happened as DirectInput's dwTimeStamp and the message's time.
 * `timeStamp` is the event's (DOMHighResTimeStamp, on performance.now()'s clock); 0 when it is
 * unknown, in the future, or not a number. At most ten minutes: an older one is wrong. */
export function eventAge(timeStamp: number, now: number): number {
  const age = Math.round(now - timeStamp);
  return Number.isFinite(age) && age > 0 ? Math.min(age, 600_000) : 0;
}
