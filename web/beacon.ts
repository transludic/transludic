// The first-party event beacon (deusex-web plans/ANALYTICS.md §3): a hosted build with an events
// URL (config.ts EVENTS_URL; publish/build.py --events-url) counts how far visitors get, so the
// site can see who leaves before ever playing:
//   page_view → play (the start screen's tap) → first_frame → ready (the start screen gone) → leave
// Each event is one small JSON post (navigator.sendBeacon, a text/plain Blob: no CORS preflight,
// and it survives the page closing). What is sent, and nothing else (BeaconEvent):
// - no identifier of any kind, no cookie, nothing stored; no game log, no user agent (the Worker
//   derives the browser family and country itself and keeps no IP address);
// - coarse values only: a touch flag, the referrer's host, milliseconds to 100, seconds whole,
//   bytes to 0.1 MiB.
// The visitor's opt-out is the telemetry's (telemetry.ts telemetryAllowed: the stored
// theseus-telemetry=off of the start screen's "Turn off" or the privacy page's switch, ?notelemetry,
// Global Privacy Control, Do Not Track), checked at every send: turned off in the page, nothing
// more goes. Offline, events are dropped; a send never throws and never waits.
// web/beacon_test.mjs checks it.
import { telemetryAllowed } from "./telemetry.js";

/** Every event the page sends; the Worker (deusex-web publish/cloudflare/src/events.ts) takes
 * these and no others. */
export const EVENT_NAMES = ["page_view", "play", "first_frame", "ready", "leave", "gog_click"] as const;
export type EventName = (typeof EVENT_NAMES)[number];

/** How far the visitor got when the tab went away: the landing page; a game's start screen
 * (no tap); the download after the tap (no frame yet); the first frame drawn while the start
 * screen still shows; the game under way (the start screen gone); the game stopped by a failure
 * while the start screen showed (issue 1795: never "ready"). */
export type Stage = "landing" | "start" | "loading" | "frame" | "playing" | "crashed";

/** One post's body. `g`: the game's program (empty on the landing page). */
export interface BeaconEvent {
  v: 1;
  e: EventName;
  p: "landing" | "play";
  g: string;
  /** page_view: the referrer's host ("" when none or this site); a touch screen (0/1). */
  ref?: string;
  touch?: 0 | 1;
  /** play: the game's files were already in this browser's storage (0/1). */
  ret?: 0 | 1;
  /** ms since the tap (first_frame, ready). */
  ms?: number;
  /** Bytes received since the tap (the wasm module and the game files the start waits for), and
   * the first start's expected bytes (data/<game>-first.json), 0 when unknown. */
  bytes?: number;
  exp?: number;
  /** leave: the stage reached, seconds the page was shown, seconds playing (since ready). */
  stage?: Stage;
  vis?: number;
  play?: number;
}

/** What the beacon needs from the browser (a test passes its own). */
export interface BeaconEnv {
  /** Post a body; false or a throw: not sent (dropped). */
  send(url: string, body: string): boolean;
  /** Whether the visitor allows it now (telemetryAllowed). */
  allowed(): boolean;
  online(): boolean;
  now(): number;
}

/** Coarse values: ms to 100, bytes to 0.1 MiB, seconds whole. */
const ms = (n: number) => Math.max(0, Math.round(n / 100) * 100);
const mib = (n: number) => Math.max(0, Math.round(Math.round(n / 104857.6) * 104857.6));
const secs = (n: number) => Math.max(0, Math.round(n / 1000));

export class Beacon {
  /** How far the visitor got (leave reports it). */
  stage: Stage;
  /** Bytes received so far and expected (the start screen's counts; host.ts sets it). */
  bytes: () => [number, number] = () => [0, 0];
  private off = false;
  private left = false;
  private readonly shownAt: number;
  private tapAt: number | undefined;
  private readyAt: number | undefined;
  private sentFrame = false;
  private sentReady = false;

  constructor(private readonly url: string, private readonly page: "landing" | "play", private readonly game: string, private readonly env: BeaconEnv) {
    this.stage = page === "landing" ? "landing" : "start";
    this.shownAt = env.now();
  }

  /** The page is shown: `referrer` (document.referrer, reduced to its host here), `touch`. */
  pageView(referrer: string, ownHost: string, touch: boolean): void {
    let ref = "";
    try {
      const host = referrer ? new URL(referrer).hostname : "";
      ref = host === ownHost ? "" : host.slice(0, 64);
    } catch {}
    this.send({ e: "page_view", ref, touch: touch ? 1 : 0 });
  }

  /** The start screen's tap. `returning`: the game's files were in storage already. */
  play(returning: boolean): void {
    if (this.tapAt !== undefined) return;
    this.tapAt = this.env.now();
    this.stage = "loading";
    this.send({ e: "play", ret: returning ? 1 : 0, exp: mib(this.bytes()[1]) });
  }

  /** The game's first frame. */
  firstFrame(): void {
    if (this.sentFrame || this.tapAt === undefined) return;
    this.sentFrame = true;
    if (this.stage === "loading") this.stage = "frame";
    const [got, exp] = this.bytes();
    this.send({ e: "first_frame", ms: ms(this.env.now() - this.tapAt), bytes: mib(got), exp: mib(exp) });
  }

  /** The game stopped with a failure shown on the start screen: no ready follows, and the leave
   * reports the stage "crashed" (issue 1795). */
  failed(): void {
    if (this.sentReady || this.tapAt === undefined) return;
    this.stage = "crashed";
  }

  /** The start screen went: the game is under way. */
  ready(): void {
    if (this.sentReady || this.tapAt === undefined || this.stage === "crashed") return;
    this.sentReady = true;
    this.readyAt = this.env.now();
    this.stage = "playing";
    this.send({ e: "ready", ms: ms(this.readyAt - this.tapAt), bytes: mib(this.bytes()[0]) });
  }

  /** A "full game on GOG" link was followed, for `game`. */
  gogClick(game: string): void {
    this.send({ e: "gog_click", g: game.slice(0, 32) });
  }

  /** The tab went away (the first hidden visibilitychange or pagehide): once. */
  leave(): void {
    if (this.left) return;
    this.left = true;
    const now = this.env.now();
    const [got, exp] = this.bytes();
    this.send({
      e: "leave", stage: this.stage, vis: secs(now - this.shownAt), play: this.readyAt === undefined ? 0 : secs(now - this.readyAt),
      ...(this.page === "play" ? { bytes: mib(got), exp: mib(exp) } : {}),
    });
  }

  /** Whether events still go (not turned off in this page). */
  get sending(): boolean {
    return !this.off;
  }

  private send(fields: Partial<BeaconEvent> & { e: EventName }): void {
    if (this.off) return;
    try {
      // Turned off since (the start screen's or the privacy page's "Turn off"): for good.
      if (!this.env.allowed()) {
        this.off = true;
        return;
      }
      if (!this.env.online()) return;
      const body: BeaconEvent = { v: 1, p: this.page, g: this.game, ...fields } as BeaconEvent;
      this.env.send(this.url, JSON.stringify(body));
    } catch {
      // Dropped: the game never waits on, or fails by, a count.
    }
  }
}

/** The browser's BeaconEnv: sendBeacon with a text/plain Blob (a simple request: no preflight
 * cross-origin; the service worker answers only GETs, so the post passes it). */
export function browserEnv(allowed: () => boolean): BeaconEnv {
  return {
    send: (url, body) => navigator.sendBeacon(url, new Blob([body], { type: "text/plain" })),
    allowed,
    online: () => navigator.onLine !== false,
    now: () => performance.now(),
  };
}

/** A touch screen (iPad Safari reports a Mac's user agent, but has touch points). */
export function isTouch(): boolean {
  try {
    return (navigator.maxTouchPoints ?? 0) > 1 || matchMedia("(pointer: coarse)").matches;
  } catch {
    return false;
  }
}

/** Whether `game`'s files are in this browser's storage already (opfs.ts keeps the downloads
 * under <game>/cache; <game>/files holds what the game wrote): a return visit. False if unknown;
 * never waits more than 500 ms. */
export async function hasGameFiles(game: string): Promise<boolean> {
  const look = (async () => {
    try {
      const root = await navigator.storage.getDirectory();
      const cache = await (await root.getDirectoryHandle(game)).getDirectoryHandle("cache");
      for await (const _ of (cache as any).keys()) return true;
    } catch {}
    return false;
  })();
  return Promise.race([look, new Promise<boolean>((ok) => setTimeout(() => ok(false), 500))]);
}

/** Wires a beacon to the page: `leave` at the first hidden visibilitychange or pagehide (MDN:
 * the last moment a page reliably has). */
export function watchLeave(beacon: Beacon): void {
  const go = () => beacon.leave();
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") go();
  });
  addEventListener("pagehide", go);
}

/** The landing page's "full game on GOG" links (any link to gog.com in a game's card,
 * [data-prog]): each click counted. */
export function watchGogLinks(beacon: Beacon, root: ParentNode): void {
  root.addEventListener?.("click", (e: Event) => {
    const a = (e.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
    if (!a) return;
    let host = "";
    try {
      host = new URL(a.href).hostname;
    } catch {}
    if (host !== "gog.com" && !host.endsWith(".gog.com")) return;
    beacon.gogClick((a.closest("[data-prog]") as HTMLElement | null)?.dataset["prog"] ?? "");
  });
}

/** A hosted page's beacon, sending its page_view now and its leave when the tab goes: the play
 * page's for `game`, or the landing page's (game ""). Opt-out: telemetryAllowed, at every send. */
export function hostedBeacon(url: string, page: "landing" | "play", game: string, params: URLSearchParams): Beacon {
  const beacon = new Beacon(url, page, game, browserEnv(() => telemetryAllowed(params)));
  watchLeave(beacon);
  beacon.pageView(document.referrer, location.hostname, isTouch());
  return beacon;
}
