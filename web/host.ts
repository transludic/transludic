// Note that the specific exe here doesn't matter, we just need the same types found in all of them.
import type * as exe from "./exe/basicdd/basicdd.js";
import type * as worker from "./worker.js";
import { closeAudio, openAudio } from "./audio.js";
import { KEYS } from "./keys.js";
import { discreteWheel, WheelNotches } from "./wheel.js";
import { eventAge } from "./eventage.js";
import { Gamepads, layoutFor, type PadSink } from "./gamepad.js";
import { TouchControls, holdOrdersOn, holdRightChoice, onTouchSettings, touchLayoutFor, touchSettings, type TouchLayout } from "./touchui.js";
import { renderScale, watchScale } from "./renderscale.js";
import type { IoInit } from "./io.js";
import { WebGL } from "./webgl.js";
import { MAGIC as WEBGPU_MAGIC, WebGPUPlayer, requestGpu } from "./webgpu.js";
import { frameShown, framesShown, pressHeld } from "./frames.js";
import { WakeLock } from "./wakelock.js";
import { watchFocus } from "./focus.js";
import { d3d9Backend, type D3d9Backend } from "./d3d9backend.js";
import { linkAllowed, Telemetry, telemetryAllowed, telemetryNotice, telemetrySampled } from "./telemetry.js";
import { CoverageUpload, pickCoverage } from "./coverage.js";
import { TestRun } from "./testrun.js";
import { Remote, type Shot } from "./remote.js";
import { mouseSlider, mouseSpeed, setMouseProgram } from "./mousespeed.js";
import { draw2d, frameBox, gameSize, setGameSize, trackDevicePixels } from "./screen.js";
import { hasGameFiles, hostedBeacon } from "./beacon.js";
import { EVENTS_URL } from "./config.js";
import { Presenter, unknownSurface } from "./present.js";
import { setGammaTable, shownCanvas, shownPixels } from "./gamma.js";
import { isPostedFrame, Surfaces } from "./surfaces.js";
import { DROPPED_2D, draws2d } from "./gdicanvas.js";
import { BUILD, COVERAGE_BUILD, COVERAGE_GAMES, COVERAGE_PERCENT, D3D9_BACKENDS, DATA_BASE, exeVariant, GAMES, HOSTED, INDEX_BASE, setVariant, SHIP_CRYSIS, SHIP_DUKE, SHIP_RA, SHIP_SC, SHIP_UT, TELEMETRY_FRAMES, TELEMETRY_URL, wasmBase } from "./config.js";
import { StartScreen, startScreenHooks } from "./start.js";
import { showEnded } from "./ended.js";
import * as load from "./loading.js";
import { diag, installDiag } from "./diag.js";
import { splitEnv, splitFiles as splitFileList } from "./splitfiles.js";
import { Pause } from "./lifecycle.js";
import { programTime } from "./pauseclock.js";
import { IoClient, setupMenu } from "./menu.js";
import { showNoStorageNote } from "./storagenote.js";
import { isolationProblem, registerServiceWorker } from "./offline.js";
import { setupFullscreen } from "./fullscreen.js";
import { envKey, envParams, hasEnvParam, inputFromUrl, runEnv } from "./envname.js";
import { DEVICE_WORD, gpuLoss, setGpuTelemetry, showGpuBlocked, verifyWebGL, verifyWebGpu, watchRejections, watchWebGpu } from "./gpuloss.js";

class MessageQueue implements PadSink {
  private messages: Event[] = [];
  private waiter: ((value: Event) => void) | undefined;
  /** The worker's count of queued messages (an i32 in wasm memory), so it only asks when
   * there are some, and can wait for some (see host/src/wasm.rs poll_message, wait_input). */
  pending: { view: Int32Array; index: number } | undefined;
  /** When each queued message arrived (performance.now()), beside `messages`. */
  private arrived: number[] = [];
  /** How long input waited in the queue for the program to take it (globalThis.inputStats, for
   * test harnesses): events, total and longest ms. */
  inputStats = ((globalThis as any).inputStats = { events: 0, waitedMs: 0, maxMs: 0 });

  poll(): Event | undefined {
    const e = this.messages.shift();
    if (e !== undefined) {
      const waited = performance.now() - (this.arrived.shift() ?? performance.now());
      this.inputStats.events++;
      this.inputStats.waitedMs += waited;
      this.inputStats.maxMs = Math.max(this.inputStats.maxMs, waited);
      if (this.pending) Atomics.sub(this.pending.view, this.pending.index, 1);
    }
    return e;
  }

  queued(): number {
    return this.messages.length;
  }

  /** While paused (lifecycle.ts), one more message than there is, so a program that spins asks
   * for it (poll_message), and waits there: the page holds the answer. */
  private nudged = false;
  nudge(on: boolean) {
    if (!this.pending || on === this.nudged) return;
    this.nudged = on;
    if (on) Atomics.add(this.pending.view, this.pending.index, 1);
    else Atomics.sub(this.pending.view, this.pending.index, 1);
  }

  wait(): Promise<Event> {
    const msg = this.poll();
    if (msg !== undefined) {
      return Promise.resolve(msg);
    }
    const { promise, resolve } = Promise.withResolvers<Event>();
    this.waiter = resolve;
    return promise;
  }

  /** Input behind a mouse release that waits (a short click's, see `other`), until it goes. */
  private holdBack: Event[] | undefined;
  private enqueue = (e: Event) => {
    // Keys (held for walking, repeating) don't move the cursor, nor do the mouse's own buttons;
    // other input may. As it comes, not as it goes to the program (a release held back, below).
    // (A mouse button's release counted: the next move rebased and the next click homed,
    // turning a 3D view, whenever the release reached the queue before them, issue 331.)
    if (e.type !== "pointerto" && !(e instanceof KeyboardEvent) && !isMouseButton(e)) this.following = false;
    if (this.holdBack) {
      e.preventDefault();
      this.holdBack.push(e);
      return;
    }
    this.deliver(e);
  };
  private deliver = (e: Event) => {
    e.preventDefault();
    if (this.waiter) {
      this.waiter(e);
      this.waiter = undefined;
    } else {
      this.messages.push(e);
      this.arrived.push(performance.now());
      if (this.pending) {
        Atomics.add(this.pending.view, this.pending.index, 1);
        // A program waiting while idle (host/src/wasm.rs wait_input) wakes for it.
        Atomics.notify(this.pending.view, this.pending.index);
      }
    }
  };
  private discard = (e: Event) => {
    e.preventDefault();
  };

  listen(dom: HTMLCanvasElement) {
    this.canvas = dom;
    // Pointer events cover mouse, trackpad, pen and touch (iPad). A mouse or trackpad click
    // takes pointer lock where there is one, so the game gets unbounded motion for
    // mouse-look. Without it (iPad Safari; ?nolock; and on any browser while the lock isn't held:
    // before the first click, after Escape released it, or when the browser refused it), the
    // pointer's positions go as MouseTo, which user32 turns into the motion that puts a cursor the game draws itself
    // (from relative motion, as Deus Ex does) under the pointer. Touch is direct too: the
    // cursor goes under the finger, and a tap clicks what is there.
    dom.style.touchAction = "none";
    dom.onpointerdown = (e) => {
      debug(e);
      if (e.pointerType === "mouse") {
        this.mouseDownAt = performance.now();
        this.mouseButtons = e.buttons;
        // A mouse has no implicit capture: without it the release lands on whatever is under
        // the pointer by then (the menu button, a touch chip) and the game's button stays down
        // (issue 956). Under pointer lock every event comes here anyway.
        if (document.pointerLockElement !== dom) {
          try {
            dom.setPointerCapture(e.pointerId);
          } catch {
            // (No such pointer any more: nothing to capture.)
          }
        }
        if (!NO_LOCK && document.pointerLockElement !== dom) {
          try {
            (dom.requestPointerLock() as any)?.catch?.(() => {});
          } catch {
            // No pointer lock after all: mouseRelative handles motion.
          }
        }
        // Without pointer lock, the button acts where the pointer is: the game's cursor is
        // put there first (see pointerTo). (The lock asked for above comes later, if at all.)
        // Homed only the first time after its position went stale (a rebase, other input): a
        // homing turns a 3D view (Halo, a DirectInput program: a far move up and left), and
        // after it the moves keep the cursor under the pointer (user32 cursor_to), so a click
        // while playing (firing, with an iPad's trackpad) doesn't turn the view.
        if (!mouseRelative(dom)) return this.enqueue(e);
        const homeNow = !this.aligned || !this.following || this.fresh;
        this.pointerTo(...canvasPos(dom, e.clientX, e.clientY), homeNow);
        this.aligned = true;
        this.fresh = false;
        this.enqueue(e);
        // Moves while the button is held follow on from here (drags), never homing.
        this.following = true;
        return;
      }
      // A second finger on the game: Escape (the game's menu; skips cutscenes), for touch-only
      // devices, unless on-screen controls (touchui.ts) offer it; fingers on those don't count.
      if (TOUCH_RELATIVE ? this.finger !== undefined : !e.isPrimary) {
        if (TOUCH_RELATIVE && this.twoFingerScroll) {
          if (this.scroll || this.finger === undefined) return; // a third finger
          // Not a tap or a drag by the first finger: let go of what it pressed, and scroll.
          if (this.tap) {
            clearTimeout(this.tap.press);
            this.disarm(this.tap);
            if (this.tap.held) this.touch(() => this.touchButton(false), 0);
            [this.tap.moved, this.tap.held] = [true, false];
          }
          const at = new Map<number, [number, number]>([
            [this.finger, this.fingerAt],
            [e.pointerId, [e.clientX, e.clientY]],
          ]);
          // (Game pixels, as the cursor's positions are: the canvas may be at the screen's.)
          const [w, h] = gameSize(dom);
          const rest = this.tap?.from ?? [w / 2, h / 2];
          this.scroll = { at, from: centroid(at), last: centroid(at), rest, ended: false };
          return;
        }
        if (!this.secondFingerEscape) return;
        // Not a tap or a drag by the first finger, then.
        if (this.tap) {
          clearTimeout(this.tap.press);
          this.disarm(this.tap);
          if (this.tap.held) this.touch(() => this.touchButton(false), 0);
          [this.tap.moved, this.tap.held] = [true, false];
        }
        for (const type of ["keydown", "keyup"]) this.touch(() => this.enqueue(new KeyboardEvent(type, { code: "Escape" })), TOUCH_STEP_MS, type === "keyup");
        return;
      }
      if (TOUCH_RELATIVE) {
        // Touch is direct: the game's cursor jumps under the finger (homed: in a 3D view it
        // doesn't turn) and follows it. Lifting a finger that stayed put clicks there; holding
        // it still for a moment presses the button, so the drag that follows drags (a slider,
        // an inventory item). A finger that moves right away moves the cursor or turns the view.
        this.finger = e.pointerId;
        this.fingerAt = [e.clientX, e.clientY];
        const pos = canvasPos(dom, e.clientX, e.clientY);
        if (this.touchLook === undefined || this.lookTapsMove) this.touch(() => this.pointerTo(...pos, true), 0);
        this.lookAt = [e.clientX, e.clientY];
        const press = setTimeout(() => {
          // (Looking (touchLook): a finger held still doesn't press; Fire is a button.)
          if (this.tap?.press !== press || this.tap.moved || this.touchLook !== undefined) return;
          // (Order: the tap is a right click when it lifts. Hover: nothing presses.)
          if (this.touchMode !== "select") return;
          if (this.holdRight && holdOrdersOn() && !this.inHud(dom, pos)) {
            if (this.holdRight === "lift") {
              // Armed (the page shows a ring): an order when it lifts, a drag if it moves.
              this.tap.armed = true;
              this.onTouchArmed?.(this.fingerAt);
              return;
            }
            // "now": a right click where the finger is; what the finger does next only moves the
            // cursor. (One-shot modifiers let go after it.)
            this.tap.moved = true;
            this.touch(() => this.touchButton(true, 2), 0);
            this.touch(() => this.touchButton(false, 2));
            if (this.onTouchClick) this.touch(() => this.onTouchClick?.());
            return;
          }
          this.tap.held = true;
          this.touch(() => this.touchButton(true), 0);
        }, TOUCH_HOLD_MS);
        this.tap = { from: pos, moved: false, held: false, armed: false, hover: false, press };
        return;
      }
      this.touch(() => this.enqueue(new PointerEvent("pointermove", e)));
      this.touch(() => this.enqueue(e));
    };
    /** `cancelled`: the browser took the touch over (iOS: a system gesture, a scroll), so a
     * held press is let go but nothing is clicked. */
    const other = (e: PointerEvent, cancelled = false) => {
      debug(e);
      const touch = e.pointerType !== "mouse";
      if ((touch ? TOUCH_RELATIVE : mouseRelative(dom)) && e.type === "pointermove") {
        if (touch && this.scroll) {
          if (this.scroll.at.has(e.pointerId)) {
            this.scroll.at.set(e.pointerId, [e.clientX, e.clientY]);
            if (this.scrollView) this.scrollViewBy(e.timeStamp);
            else if (this.scrollKeys) this.scrollByKeys();
            else this.scrollEdge();
          }
          return;
        }
        // Only the first finger, while down, drags the cursor (and the view).
        if (touch && e.pointerId !== this.finger) return;
        if (touch) this.fingerAt = [e.clientX, e.clientY];
        const [x, y] = canvasPos(dom, e.clientX, e.clientY);
        if (touch) {
          const tap = this.tap;
          if (!tap) return;
          // Jitter within a few pixels of where the finger landed is still a tap.
          if (!tap.moved && Math.hypot(x - tap.from[0], y - tap.from[1]) < TOUCH_SLOP) return;
          if (!tap.moved) {
            // A drag starts: no longer an armed long-press, and the touch mode is read now (a
            // mode button pressed later in the drag doesn't change it).
            this.disarm(tap);
            tap.hover = this.touchMode === "hover";
          }
          if (!tap.moved && this.dragPresses && !tap.held && this.touchMode !== "select") {
            // Order: a drag does nothing (no button; the cursor follows). Hover: the same, and a
            // click when the finger lifts.
            clearTimeout(tap.press);
            tap.moved = true;
          } else if (!tap.moved && this.dragPresses && !tap.held) {
            // Press where the finger landed (the cursor is there), and move a step later, so the
            // game sees the press before the drag.
            clearTimeout(tap.press);
            tap.moved = tap.held = true;
            this.touch(() => this.touchButton(true), 0);
            this.touch(() => this.pointerTo(x, y, false));
            return;
          }
          tap.moved = true;
          if (this.touchLook !== undefined) {
            // Looking: the finger's motion turns the view, scaled (touchui.ts sets the scale).
            const [lx, ly] = this.lookAt;
            this.lookAt = [e.clientX, e.clientY];
            const [dx, dy] = this.lookShape?.(e.clientX - lx, e.clientY - ly, e.timeStamp) ?? [e.clientX - lx, e.clientY - ly];
            this.touch(() => this.look(dx, dy), 0);
            return;
          }
          if (this.tapSelect) return;
          this.touch(() => this.pointerTo(x, y, false), 0);
        } else {
          // A mouse or trackpad: the game's cursor follows the pointer exactly (a 3D view
          // turns by as much as the pointer moves). Where the pointer was before is stale once
          // it (re)entered the game, the page got the focus back, the lock was released or other
          // input came: the first move after any of those is a fresh reference
          // (rebase), no motion, not the pointer's distance from where it was last seen (that
          // threw Halo's view at the sky). Never a homing MouseTo: for a program that draws its
          // cursor from DirectInput's motion (Halo) that is a far move up and left, which turned its
          // view by 70-200 px at every move after a rest (a click still homes: pointerdown).
          if (e.buttons === 0 && (this.fresh || !this.following)) this.rebase(x, y);
          else this.pointerTo(x, y, false);
          this.fresh = false;
          this.following = true;
        }
        return;
      }
      if (TOUCH_RELATIVE && touch && e.type === "pointerup") {
        if (this.scroll) {
          // The first finger up ends the scroll; the other's moves wait for it to lift too.
          if (!this.scroll.at.delete(e.pointerId)) return;
          if (this.scrollView && !this.scroll.ended) this.glide();
          this.scroll.ended = true;
          if (!this.scrollKeys && !this.scrollView) this.setScrollEdge(undefined);
          if (this.scroll.at.size === 0) [this.scroll, this.finger, this.tap] = [undefined, undefined, undefined];
          return;
        }
        if (e.pointerId !== this.finger) return;
        this.finger = undefined;
        const tap = this.tap;
        this.tap = undefined;
        if (!tap) return;
        clearTimeout(tap.press);
        if (cancelled) {
          this.disarm(tap);
          if (tap.held) this.touch(() => this.touchButton(false), 0);
          return;
        }
        // The button is chosen once for the tap, as it lifts: the right one for an armed
        // long-press or in Order mode (a mode button released before the click's own release,
        // a step later, doesn't split it).
        const button = tap.armed || this.touchMode === "order" ? 2 : 0;
        this.disarm(tap);
        if (tap.held) {
          this.touch(() => this.touchButton(false), 0);
        } else if (!tap.moved || tap.hover) {
          // A tap: a click where the cursor already is, down and up a frame or more apart.
          this.touch(() => this.touchButton(true, button), 0);
          this.touch(() => this.touchButton(false, button), TOUCH_STEP_MS, true);
        } else {
          // (A finger that moved (tapSelect: no drag) clicks nothing, but its touch put the
          // cursor under it: parked too.)
          if (this.tapSelect && this.touchLook === undefined) this.park();
          return;
        }
        if (this.tapSelect && this.touchLook === undefined) this.park();
        // After the click or drag has gone to the game (one-shot modifiers let go then).
        if (this.onTouchClick) this.touch(() => this.onTouchClick?.());
        return;
      }
      if (!touch && e.type === "pointerup") {
        this.mouseButtons = e.buttons;
        return this.mouseRelease(e);
      }
      if (!touch && e.type === "pointermove" && document.pointerLockElement === dom) {
        // Scaled by the player's mouse speed (mousespeed.ts; the fractions carry over).
        const k = mouseSpeed();
        return this.lockedMotion(e.movementX * k, e.movementY * k);
      }
      if (!touch) return this.enqueue(e);
      if (e.isPrimary) this.touch(() => this.enqueue(e), TOUCH_STEP_MS, e.type === "pointerup");
    };
    dom.onpointerup = other;
    // The pointer (re)enters the game: where it was is stale (see rebase).
    dom.onpointerenter = () => {
      this.fresh = true;
    };
    dom.onpointermove = (e) => {
      other(e);
      // A second mouse button pressed or released while another is held comes as a pointermove
      // whose `button` names it (pointer events send pointerdown/up only for the first down and
      // the last up): the game gets that button's change, after the motion (issue 955).
      // Only when that button's bit flipped (a browser reporting 0 for plain moves would
      // otherwise press or release the left button at every move).
      if (e.pointerType !== "mouse") return;
      const bit = e.button >= 0 ? (BUTTON_BITS[e.button] ?? 0) : 0;
      const flipped = (e.buttons ^ this.mouseButtons) & bit;
      this.mouseButtons = e.buttons;
      if (!flipped) return;
      if (e.buttons & bit) {
        this.mouseDownAt = performance.now();
        this.enqueue(new PointerEvent("pointerdown", e));
      } else {
        this.mouseRelease(new PointerEvent("pointerup", e));
      }
    };
    dom.onpointercancel = (e) => other(new PointerEvent("pointerup", e), true);
    dom.oncontextmenu = this.discard;
    // The wheel (and two-finger trackpad scrolling) in notches: Deus Ex switches belt items,
    // lists scroll. One browser click is one notch (wheel.ts, issue 1796).
    dom.onwheel = (e) => {
      e.preventDefault();
      // (deltaMode first: Firefox reports lines only to a page that reads it before deltaY.)
      const mode = e.deltaMode;
      const notches = -this.wheelNotches.take(e.deltaY, mode, discreteWheel(e, mode));
      if (notches) this.wheel(notches);
    };
  }
  private wheelNotches = new WheelNotches();
  /** Motion under pointer lock, taken as it arrives (not as the lock is when the program polls).
   * Moves the program hasn't taken yet add up into one message: each message is a round trip
   * from the program's worker to the page, and a fast mouse sends more moves than the program has
   * frames (DirectInput adds them up anyway). Firefox reports fractional movementX/Y:
   * serializeEvent carries what isn't a whole pixel over to the next move. */
  private lockedMotion(dx: number, dy: number) {
    if (!dx && !dy) return;
    // (Behind a release that waits, the last held: never a move from before it, see holdBack.)
    const queue = this.holdBack ?? this.messages;
    const last = queue[queue.length - 1];
    if (last?.type === "pointerrel" && LOCKED_MOTION.has(last)) {
      const d = (last as CustomEvent).detail as number[];
      d[0] = d[0]! + dx;
      d[1] = d[1]! + dy;
      return;
    }
    const e = new CustomEvent("pointerrel", { detail: [dx, dy] });
    LOCKED_MOTION.add(e);
    this.enqueue(e);
  }
  /** When a mouse button last went down (performance.now()). */
  private mouseDownAt = 0;
  /** The mouse's buttons as last seen (PointerEvent.buttons): which one a chorded move changed. */
  private mouseButtons = 0;
  /** A mouse button's release. A click whose press and release land in the same frame can be
   * lost under ?fps (the game samples its buttons once a frame): the release waits until the
   * press is TOUCH_STEP_MS old, as a tap's does. */
  private mouseRelease(e: PointerEvent) {
    // (Behind a release already waiting: in order, after it.)
    if (this.holdBack) {
      e.preventDefault();
      return void this.holdBack.push(e);
    }
    const wait = this.mouseDownAt + TOUCH_STEP_MS - performance.now();
    if (wait <= 0) return this.enqueue(e);
    // Input after it waits too, so it comes after the release, in order (issue 965: a move
    // overtook it, and the click became a drag).
    e.preventDefault();
    const held: Event[] = (this.holdBack = []);
    setTimeout(() => {
      this.holdBack = undefined;
      this.deliver(e);
      for (const h of held) {
        // A release among them waits its own step, and what follows it waits behind it.
        if (h.type === "pointerup" && (h as PointerEvent).pointerType === "mouse") this.mouseRelease(h as PointerEvent);
        else if (this.holdBack) (this.holdBack as Event[]).push(h);
        else this.deliver(h);
      }
    }, wait);
  }

  /** The game's cursor to the bottom-right corner (tapSelect), after the tap's click. Not on a
   * timer: user32 (MessageQueue::cursor_to) holds the move back until the program has read the
   * click where the tap was, however slowly it reads (an iPad at 10 fps). */
  private park() {
    this.touch(() => {
      const [w, h] = this.canvas ? gameSize(this.canvas) : [640, 480];
      this.pointerTo(w - 1, h - 1, false);
    }, 0);
  }
  /** Put the game's cursor at canvas pixel (x, y): user32 drives a cursor the game draws itself
   * there (host::Message::MouseTo); `home` re-finds it first. */
  private pointerTo(x: number, y: number, home: boolean) {
    this.enqueue(new CustomEvent("pointerto", { detail: [x, y, home ? 1 : 0] }));
  }
  /** The remote control's cursor (remote.ts), at canvas pixel (x, y). */
  cursorTo(x: number, y: number, home = true) {
    this.pointerTo(x, y, home);
  }

  // PadSink: a gamepad's input (gamepad.ts), as keys and mouse buttons the program knows.
  key(code: string, down: boolean) {
    this.enqueue(new KeyboardEvent(down ? "keydown" : "keyup", { code }));
  }
  /** Mouse buttons a gamepad holds (MouseEvent.buttons bits). */
  private padButtons = 0;
  mouse(button: 0 | 1 | 2, down: boolean) {
    const bit = [1, 4, 2][button]!;
    this.padButtons = down ? this.padButtons | bit : this.padButtons & ~bit;
    this.enqueue(new CustomEvent("mousebutton", { detail: [down, button, this.padButtons] }));
  }
  wheel(notches: number) {
    this.enqueue(new CustomEvent("mousewheel", { detail: 120 * notches }));
  }
  motion(dx: number, dy: number) {
    this.relative(dx, dy);
  }
  /** Touch looking: the game's mouse counts per page pixel a finger moves, or undefined when touch
   * acts as a mouse (the cursor under the finger). Set by the on-screen controls (touchui.ts). */
  touchLook: number | undefined;
  /** Shapes a looking finger's motion at its event time (the acceleration curve), set with
   * touchLook (touchui.ts). */
  lookShape: ((dx: number, dy: number, t: number) => [number, number]) | undefined;
  /** Where the looking finger was last (page px), and the fraction of a count not sent yet. */
  private lookAt: [number, number] = [0, 0];
  private lookRest: [number, number] = [0, 0];
  /** A finger moved (dx, dy) page pixels while looking: turn the view by touchLook times that.
   * Fractions carry over, so a slow drag still turns. */
  look(dx: number, dy: number) {
    const k = this.touchLook ?? 1;
    const [fx, fy] = [this.lookRest[0] + dx * k, this.lookRest[1] + dy * k];
    const [ix, iy] = [Math.trunc(fx), Math.trunc(fy)];
    this.lookRest = [fx - ix, fy - iy];
    if (ix || iy) this.relative(ix, iy);
  }

  /** The finger down (TOUCH_RELATIVE): where it landed, whether it has moved off there, whether it
   * holds the button down (pressed and held still), and the timer that presses it. */
  private tap: { from: [number, number]; moved: boolean; held: boolean; armed: boolean; hover: boolean; press: number } | undefined;
  /** What a finger on the game does, set by the on-screen controls (touchui.ts) while a mode button
   * is held. "select": the default, taps and drags with the left button. "order": a tap is a right
   * click (a strategy game's move/attack order) and a drag does nothing. "hover": a moving finger
   * only moves the cursor, and the left button clicks where it lifts (placing a building). Read
   * when a tap lifts and when a drag starts. */
  touchMode: "select" | "order" | "hover" = "select";
  /** A finger held still on the map (TOUCH_HOLD_MS; not in `touchHud`) right-clicks instead of
   * pressing the left button (Program.holdRight), a strategy game's order where a drag already
   * selects: "now", at once, and what the finger does next only moves the cursor (StarCraft);
   * "lift", it arms an order (the page shows a ring) that is a right click there when it lifts,
   * and moved, it is a drag as any other (WC2R). The player can turn either off (holdOrdersOn:
   * the ⋯ menu's Long-press orders); then a held finger presses the left button, as without. */
  holdRight: "now" | "lift" | undefined;
  /** The game's own HUD, where a long-press doesn't order (TouchLayout.hud). */
  touchHud: TouchLayout["hud"];
  /** A long-press armed at this page point (the page shows a ring there), or undefined: no
   * longer (lifted, moved, a second finger). */
  onTouchArmed: ((at: [number, number] | undefined) => void) | undefined;
  /** A touch's click or drag has been sent to the game. */
  onTouchClick: (() => void) | undefined;
  private disarm(tap: { armed: boolean }) {
    if (!tap.armed) return;
    tap.armed = false;
    this.onTouchArmed?.(undefined);
  }
  /** Whether the game pixel `pos` is in `touchHud`. */
  private inHud(canvas: HTMLCanvasElement, [x, y]: [number, number]): boolean {
    const hud = this.touchHud;
    if (!hud) return false;
    const [w, h] = gameSize(canvas);
    const [ux, uy] = hud.per === "height" ? [h, h] : [w, h];
    const [x0, y0, x1, y1] = hud.rect;
    return x >= x0 * ux && x < x1 * ux && y >= y0 * uy && y < y1 * uy;
  }
  /** Whether a second finger on the game's canvas sends Escape. */
  secondFingerEscape = true;
  /** While looking (touchLook), a finger that lands moves the game's cursor under it first (a cursor the
   * game draws from motion it doesn't turn by: Deus Ex). False where that motion would turn the view
   * (Blood Money: its cursor and camera both take DirectInput's motion): a tap then clicks where the
   * cursor is. Set by the on-screen controls (touchui.ts). */
  lookTapsMove = true;
  /** A finger that moves holds the left button from where it landed (Program.dragPresses), so a
   * drag drags at once (a strategy game's selection box) instead of only moving the cursor. */
  dragPresses = false;
  /** Touch selects (Program.tapSelect): a tap warps the game's cursor under the finger and clicks
   * there; a finger that moves doesn't steer it (outside Play mode's looking); and after each tap
   * the cursor is parked in the bottom-right corner, its arrow off the screen. For a game whose
   * menus are made for a mouse cursor it draws itself (Halo): on a phone a cursor to steer is
   * worse than none. */
  tapSelect = false;
  /** Two fingers scroll (Program.twoFingerScroll), the map following them as on a touch map
   * (fingers moving left show what lies to the right): the game's cursor waits on the screen's
   * edge on that side, where games of the time scroll (Red Alert: only on the edge pixel, and not
   * with the arrow keys), while the fingers stay moved from where they landed. */
  twoFingerScroll = false;
  /** Two fingers scroll with the arrow keys instead (Program.scrollKeys): each move of the
   * fingers holds the arrow keys for as many of the game's frames as it takes to scroll the map
   * that far, at `perFrame` game pixels a frame (horizontal, vertical), so the map follows the
   * fingers one to one whatever the frame rate. */
  scrollKeys: { perFrame: [number, number] } | undefined;
  /** Two fingers move the program's view directly (Program.scrollView): their motion in game
   * pixels goes to the program (host::Message::ViewScroll), which moves its view that far, the
   * map following the fingers; on release it glides on, slowing down. */
  scrollView = false;
  /** What of the fingers' motion hasn't been sent (fractions of a game pixel), and the recent
   * moves (time, dx, dy in game pixels) the glide's speed comes from. */
  private viewRest: [number, number] = [0, 0];
  private viewMoves: [number, number, number][] = [];
  private glideFrame: number | undefined;
  /** Frames the program has presented (Host.renderStats), which the arrow keys' time counts in. */
  framesPresented: () => number = () => 0;
  /** Frames of arrow key still owed on each axis (signed: + is right or down), and the keys
   * held now. */
  private keyOwed: [number, number] = [0, 0];
  private keyHeld: [string | undefined, string | undefined] = [undefined, undefined];
  private keyTick: number | undefined;
  private keyTickAt = 0;
  /** While two fingers scroll: where each is (page px), the centre they started from, where the
   * cursor was (canvas px) and goes back to, the edge it waits on, and whether a finger has lifted
   * (scrolling stopped). */
  private scroll:
    | {
        at: Map<number, [number, number]>;
        from: [number, number];
        /** Where the fingers' centre was at the last move (scrollKeys). */
        last: [number, number];
        rest: [number, number];
        edge?: [number, number];
        ended: boolean;
      }
    | undefined;
  /** Where the first finger is (page px), for a scroll a second finger starts. */
  private fingerAt: [number, number] = [0, 0];
  private canvas: HTMLCanvasElement | undefined;

  /** scrollView: the fingers' motion since the last move, sent as view scrolling (whole game
   * pixels; the rest kept for the next). */
  private scrollViewBy(t: number) {
    const s = this.scroll!;
    if (s.ended || !this.canvas) return;
    if (this.glideFrame !== undefined) {
      cancelAnimationFrame(this.glideFrame);
      this.glideFrame = undefined;
    }
    const [x, y] = centroid(s.at);
    const box = frameBox(this.canvas);
    const [dx, dy] = [-(x - s.last[0]) / box.scale, -(y - s.last[1]) / box.scale];
    s.last = [x, y];
    this.viewMoves.push([t, dx, dy]);
    while (this.viewMoves.length && t - this.viewMoves[0]![0] > 80) this.viewMoves.shift();
    this.sendView(dx, dy);
  }

  private sendView(dx: number, dy: number) {
    const [rx, ry] = [this.viewRest[0] + dx, this.viewRest[1] + dy];
    const [ix, iy] = [Math.trunc(rx), Math.trunc(ry)];
    this.viewRest = [rx - ix, ry - iy];
    if (ix || iy) this.enqueue(new CustomEvent("viewscroll", { detail: [ix, iy] }));
  }

  /** After the fingers lift: keep scrolling at their last speed (over the last 80 ms), slowing
   * by GLIDE_DECAY a display frame, until it is under a pixel a frame. */
  private glide() {
    const m = this.viewMoves;
    this.viewMoves = [];
    if (m.length < 2) return;
    const ms = Math.max(16, performance.now() - m[0]![0]);
    let vx = m.reduce((a, e) => a + e[1], 0) / ms;
    let vy = m.reduce((a, e) => a + e[2], 0) / ms;
    let last = performance.now();
    const step = (t: number) => {
      const dt = Math.min(50, t - last);
      last = t;
      this.sendView(vx * dt, vy * dt);
      vx *= GLIDE_DECAY;
      vy *= GLIDE_DECAY;
      this.glideFrame = Math.hypot(vx, vy) * 16 < 1 ? undefined : requestAnimationFrame(step);
    };
    this.glideFrame = requestAnimationFrame(step);
  }

  /** scrollKeys: the fingers' motion since the last move, owed as arrow-key time. The map
   * follows the fingers: moving them left shows what lies to the right (Right held). */
  private scrollByKeys() {
    const s = this.scroll!;
    if (s.ended || !this.canvas || !this.scrollKeys) return;
    const [x, y] = centroid(s.at);
    const [dx, dy] = [x - s.last[0], y - s.last[1]];
    s.last = [x, y];
    // Page pixels to game pixels: the frame is letterboxed in the canvas.
    const box = frameBox(this.canvas);
    const [rx, ry] = this.scrollKeys.perFrame;
    this.keyOwed[0] -= dx / box.scale / rx;
    this.keyOwed[1] -= dy / box.scale / ry;
    if (this.keyTick === undefined) {
      this.keyTickAt = this.framesPresented();
      this.keyTick = window.setInterval(() => this.keyStep(), 8);
      this.keyStep();
    }
  }

  /** Hold each axis's arrow key while frames are owed on it, then let go. */
  private keyStep() {
    const now = this.framesPresented();
    const elapsed = now - this.keyTickAt;
    this.keyTickAt = now;
    const KEYS: [[string, string], [string, string]] = [["ArrowLeft", "ArrowRight"], ["ArrowUp", "ArrowDown"]];
    let busy = false;
    for (const axis of [0, 1] as const) {
      const held = this.keyHeld[axis];
      // Frames already presented with a key down pay off what is owed in its direction.
      if (held) this.keyOwed[axis] += held === KEYS[axis][1] ? -elapsed : elapsed;
      const owed = this.keyOwed[axis];
      // Less than a frame's worth isn't worth a press; it stays owed for the next move.
      const want = Math.abs(owed) < 1 ? undefined : KEYS[axis][owed > 0 ? 1 : 0];
      if (want !== held) {
        if (held) this.key(held, false);
        if (want) this.key(want, true);
        this.keyHeld[axis] = want;
      }
      if (want) busy = true;
    }
    if (!busy && this.keyTick !== undefined) {
      clearInterval(this.keyTick);
      this.keyTick = undefined;
    }
  }

  private scrollEdge() {
    const s = this.scroll!;
    if (s.ended || !this.canvas) return;
    const [x, y] = centroid(s.at);
    const [dx, dy] = [x - s.from[0], y - s.from[1]];
    const [w, h] = gameSize(this.canvas);
    const [right, bottom] = [w - 1, h - 1];
    const ex = dx < -SCROLL_SLOP ? right : dx > SCROLL_SLOP ? 0 : undefined;
    const ey = dy < -SCROLL_SLOP ? bottom : dy > SCROLL_SLOP ? 0 : undefined;
    this.setScrollEdge(ex === undefined && ey === undefined ? undefined : [ex ?? s.rest[0], ey ?? s.rest[1]]);
  }

  /** Put the cursor on `edge`, or back where it was. */
  private setScrollEdge(edge: [number, number] | undefined) {
    const s = this.scroll!;
    if (edge?.[0] === s.edge?.[0] && edge?.[1] === s.edge?.[1]) return;
    s.edge = edge;
    const [x, y] = edge ?? s.rest;
    this.touch(() => this.pointerTo(x, y, true), 0);
  }
  /** The finger on the game's canvas (TOUCH_RELATIVE), by pointerId. */
  private finger: number | undefined;
  /** A mouse button (the left one unless said), pressed or released by touch, where the game's
   * cursor is. */
  private touchButton(down: boolean, button: 0 | 2 = 0) {
    const at = { button, buttons: down ? (button === 2 ? 2 : 1) : 0, pointerType: "touch" };
    this.enqueue(new PointerEvent(down ? "pointerdown" : "pointerup", at));
  }
  /** The game's cursor is where the last pointer move put it: only pointer moves came since
   * (mouseRelative; see enqueue). */
  private following = false;
  /** The pointer's last position is stale (it entered the game, the page got the focus back, the
   * lock changed): its next move is a rebase. True as the game starts. */
  private fresh = true;
  /** The game's cursor was homed under the pointer by a click since the last rebase (see
   * onpointerdown). */
  private aligned = false;
  /** A fresh reference for the game's cursor at canvas pixel (x, y), with no motion
   * (host::Message::MouseRebase: bit 1 of MouseTo's flags; a program from before it takes a plain
   * MouseTo there, as before). */
  private rebase(x: number, y: number) {
    this.aligned = false;
    this.enqueue(new CustomEvent("pointerto", { detail: [x, y, 2] }));
  }
  /** Relative motion, in steps of at most 32 pixels (few enough for a DirectInput buffer). */
  private relative(dx: number, dy: number) {
    const n = Math.max(1, Math.ceil(Math.max(Math.abs(dx), Math.abs(dy)) / 32));
    let [sx, sy] = [0, 0];
    for (let i = 1; i <= n; i++) {
      const [tx, ty] = [Math.round((dx * i) / n), Math.round((dy * i) / n)];
      if (tx !== sx || ty !== sy) this.enqueue(new CustomEvent("pointerrel", { detail: [tx - sx, ty - sy] }));
      [sx, sy] = [tx, ty];
    }
  }

  /** Touch input, in order, each step a frame or two after the last (see listen). A `release`
   * (of a button or key pressed by an earlier step) also waits for two frames shown since the
   * step before it (frames.ts), so a program drawing a few frames a second still sees the press;
   * moves don't, so a drag doesn't back up. */
  private touchSteps: Promise<void> = Promise.resolve();
  private touchFrame = 0;
  private touch(step: () => void, ms = TOUCH_STEP_MS, release = false) {
    this.touchSteps = this.touchSteps
      .then(async () => {
        if (release) await pressHeld(this.touchFrame, performance.now(), ms);
        else if (ms > 0) await new Promise((ok) => setTimeout(ok, ms));
        step();
        this.touchFrame = framesShown();
      })
      // One step that throws is logged; the chain goes on (a rejected one dropped every later
      // tap until a reload, issue 966).
      .catch((e) => console.error(`touch input: ${e}`));
  }

  /** Keys held, by KeyboardEvent.code, released if the page loses focus. */
  private held = new Set<string>();
  private lastEscape = 0;
  /** When a key other than Escape last went down. */
  private lastOtherKey = 0;

  listenKeys() {
    const key = (e: KeyboardEvent) => {
      if (!(e.code in KEYS)) return;
      if (e.type === "keydown") this.held.add(e.code);
      else this.held.delete(e.code);
      if (e.code === "Escape") this.lastEscape = performance.now();
      // (Not a held key's auto-repeat: holding W, Escape would never count as the lock's loss.)
      else if (e.type === "keydown" && !e.repeat) this.lastOtherKey = performance.now();
      this.enqueue(e);
    };
    window.addEventListener("keydown", key);
    window.addEventListener("keyup", key);
    // The page losing focus or hidden, and focused and shown again: the program hears it lost and
    // got back the activation (user32: WM_ACTIVATEAPP and the rest, issue 1626), once per change
    // (focus.ts). A program that went inactive stops drawing until it hears it is back (Halo, back
    // at its menu on a MacBook, 2026-12-06). Keys held are released at every blur.
    watchFocus(window, document, (active) => {
      this.enqueue(new CustomEvent(active ? "activate" : "deactivate"));
      if (active) this.fresh = true;
    }, () => {
      for (const code of this.held) this.enqueue(new KeyboardEvent("keyup", { code }));
      this.held.clear();
    });
    // The browser takes Escape to release the pointer and doesn't pass it on; the game's
    // Escape (its menu) is what the player meant, so send one. But only for a loss Escape explains:
    // Firefox also drops the lock on its own (seen at a Return, typing StarCraft's ID name), and an
    // Escape there cancelled the dialog; nor when the page lost focus or was hidden.
    // (Nor when the locked canvas left the page: gl_run's swap to the GL canvas, issue 1793.)
    let locked: Element | null = null;
    document.addEventListener("pointerlockchange", () => {
      this.fresh = true;
      const was = locked;
      locked = document.pointerLockElement;
      if (locked) return;
      if (was && !was.isConnected) {
        console.log("pointer lock lost with its canvas replaced: no Escape sent to the game");
        return;
      }
      const now = performance.now();
      if (now - this.lastEscape < 200) return;
      if (now - this.lastOtherKey < 300 || document.hidden || !document.hasFocus()) {
        console.log("pointer lock lost, not by Escape: no Escape sent to the game");
        return;
      }
      for (const type of ["keydown", "keyup"]) this.enqueue(new KeyboardEvent(type, { code: "Escape" }));
    });
  }
}

/** A page position as a pixel of the game's frame, which is shown scaled and letterboxed in its
 * canvas (by screen.ts at the screen's pixels, or object-fit: contain). */
function canvasPos(canvas: HTMLCanvasElement, clientX: number, clientY: number): [number, number] {
  const { left, top, scale, w, h } = frameBox(canvas);
  const clamp = (v: number, max: number) => Math.min(Math.max(Math.floor(v), 0), max - 1);
  return [clamp((clientX - left) / scale, w), clamp((clientY - top) / scale, h)];
}

/** Motion under pointer lock (MessageQueue.lockedMotion), which may be fractional. */
const LOCKED_MOTION = new WeakSet<Event>();

/** ?nolock: never take pointer lock (as on iPad Safari, which has none). */
const NO_LOCK = new URLSearchParams(window.location.search).has("nolock") || !("requestPointerLock" in Element.prototype);
/** Without pointer lock: pointer and touch positions as MouseTo (?absolute: plain positions). */
const ABSOLUTE = new URLSearchParams(window.location.search).has("absolute");
/** A mouse's positions go as MouseTo (pointerto) unless the canvas holds the pointer lock: not only
 * where there is no lock (?nolock, iPad Safari), but also on a desktop browser while it isn't held
 * (before the first click on the game, after Escape released it, a request the browser refused).
 * Sent as plain positions instead (WM_MOUSEMOVE at the pointer), they broke every program that
 * re-centres the cursor and reads motion from there (Deus Ex, Thief): each move counted as the
 * pointer's whole distance from the centre (the menu cursor jumped off, the view spun). */
function mouseRelative(canvas: HTMLCanvasElement): boolean {
  return !ABSOLUTE && document.pointerLockElement !== canvas;
}
/** Touch is handled the same way whether or not the browser has pointer lock (which is for a
 * mouse): the cursor under the finger, taps, holds, two-finger scrolling, looking (?absolute:
 * plain positions). */
const TOUCH_RELATIVE = !ABSOLUTE;

/** Time between a tap's button down and up (?touchstep=ms): long enough for the game to see
 * each in its own frame. */
const TOUCH_STEP_MS = Number(new URLSearchParams(window.location.search).get("touchstep") ?? 40);
/** Page px two fingers move before they scroll. */
const SCROLL_SLOP = 24;
/** How much of its speed a glide (MessageQueue.glide) keeps from one display frame to the next. */
const GLIDE_DECAY = 0.9;
const centroid = (at: Map<number, [number, number]>): [number, number] => {
  const ps = [...at.values()];
  return [ps.reduce((a, p) => a + p[0], 0) / ps.length, ps.reduce((a, p) => a + p[1], 0) / ps.length];
};
/** How long a finger held still presses the button for a drag (?touchhold=ms). */
const TOUCH_HOLD_MS = Number(new URLSearchParams(window.location.search).get("touchhold") ?? 350);
/** How far (canvas pixels) a finger may wander and still tap. */
const TOUCH_SLOP = 10;

/** An iPad or iPhone. iPadOS Safari presents itself as a Mac; its touch points give it away. */
const APPLE_MOBILE =
  /iPad|iPhone/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);
/** ?fps=N: run the program at most N frames a second (see Host.gl_run), to save battery; 0 is
 * uncapped. 60 by default on iPads and iPhones, where Deus Ex otherwise runs 300+ frames a second
 * on battery. */
const FPS = Number(new URLSearchParams(window.location.search).get("fps") ?? (APPLE_MOBILE ? 60 : 0));
/** The shortest interval between refreshes counted for a program that waits for them (see
 * refresh_counter), ms: a 90 Hz display's every one, a 120 Hz one's every other. */
const REFRESH_MIN_MS = 10;
/** ?env.THESEUS_GL_STATS (or UTSUSHI_GL_STATS): log the time the page spends running GL
 * commands, as the worker logs its side (opengl32's remote.rs). */
const GL_STATS = hasEnvParam(new URLSearchParams(window.location.search), "THESEUS_GL_STATS");
const ONE_PIXEL = new Uint8Array(4);


/** ?debug: show the last pointer event (to diagnose input on devices without a console). */
const debugDom = new URLSearchParams(window.location.search).has("debug") ? document.createElement("div") : undefined;
function debug(e: PointerEvent) {
  if (!debugDom) return;
  if (!debugDom.isConnected) {
    debugDom.id = "debug";
    document.body.appendChild(debugDom);
  }
  debugDom.innerText = `${e.type} ${e.pointerType} button=${e.button} buttons=${e.buttons} client=${Math.round(e.clientX)},${Math.round(e.clientY)} movement=${e.movementX},${e.movementY} lock=${document.pointerLockElement ? "yes" : "no"}`;
}

/** The answer to a call the worker waits for that failed (threw, or its promise did): host/src/wasm.rs
 * FAILED, which no call answers otherwise (no message for poll_message and wait_message, no surface
 * or window, a file call that failed). */
const SYNC_FAILED = -1;

/** A mouse's button press or release (not its motion, nor a touch). */
function isMouseButton(e: Event): boolean {
  return (e.type === "pointerdown" || e.type === "pointerup") && (e as PointerEvent).pointerType === "mouse";
}

/** PointerEvent.buttons' bit for each PointerEvent.button (left, middle, right, back, forward). */
const BUTTON_BITS = [1, 4, 2, 8, 16];

/** MouseEvent.buttons (1 left, 2 right, 4 middle) as host::MouseButton (1 left, 2 middle, 4 right). */
function hostButtons(b: number): number {
  return (b & 1) | ((b & 4) >> 1) | ((b & 2) << 1);
}

/** A 2D surface (no WebGL 2, or ?2d): a canvas off the page, drawn into the window (render). */
function canvasSurface(width: number, height: number): HTMLCanvasElement {
  const surface = document.createElement("canvas");
  surface.width = width;
  surface.height = height;
  return surface;
}

class Host implements exe.WasmHost {
  consoleDom = document.createElement("pre");
  consoleOutputDecoder = new TextDecoder();
  consoleOutput = "";
  window_: HTMLCanvasElement | undefined;

  /** The window's surfaces: the presenter's, or 2D canvases (surfaces.ts). */
  private surf = new Surfaces<Presenter, HTMLCanvasElement>(
    () => (this.window_ ? Presenter.create(this.window_, (text) => this.console_write(text + "\n")) : undefined),
    canvasSurface,
    // For test harnesses: switching scalers (presenter.scaler) while a game runs.
    (presenter) => ((globalThis as any).presenter = presenter),
  );
  get surfaces(): Map<number, HTMLCanvasElement> {
    return this.surf.canvases;
  }
  /** Draws the window's frames with WebGL through a scaler (present.ts, ?scale=), unless
   * there's no WebGL2 (or ?2d): then `surfaces` are canvases, drawn with draw2d. */
  private get presenter(): Presenter | undefined {
    return this.surf.presenter;
  }
  messageQueue = new MessageQueue();
  constructor(public wasmMemory: WebAssembly.Memory) {
    this.consoleDom.id = "console";
    document.body.appendChild(this.consoleDom);
    this.messageQueue.listenKeys();
    const refresh = () => {
      this.renderStats.refreshes++;
      this.renderStats.drawn = this.presenter?.draws ?? 0;
      requestAnimationFrame(refresh);
    };
    requestAnimationFrame(refresh);
  }

  /** The worker's last call, and whether it still waits for the answer (telemetry, when frames
   * stop: a game blocked on the page, or busy by itself). */
  lastCall = { func: "", at: 0, waiting: false };

  /** Pauses the program while the page is hidden (lifecycle.ts). */
  pause: Pause | undefined;

  /** Calls from the worker this page has no method for, reported once each. */
  private unknownCalls = new Set<string>();

  onMessage(e: MessageEvent<exe.Msg>) {
    // Paused: the call waits, and the program with it if it waits for the answer.
    // A frame posted with a fifth argument 1 (host/src/wasm.rs post_indexed) has an answer slot,
    // but the program goes on without waiting for it, so holding it doesn't stop the program.
    const posted = isPostedFrame(e.data);
    if (this.pause?.hold(() => this.onMessage(e), !!e.data.retAddr && !posted)) return;
    const msg = e.data;
    this.lastCall = { func: msg.func, at: performance.now(), waiting: !!msg.retAddr };
    if (typeof (this as any)[msg.func] !== "function") {
      // A call this page doesn't have (a newer worker than the page: a hosted build pairing an
      // older page with newer wasm): logged once by name; one waited for gets a failure.
      if (!this.unknownCalls.has(msg.func)) {
        this.unknownCalls.add(msg.func);
        console.warn(`the worker called ${msg.func}, which this page doesn't have: ignored`);
        this.telemetry?.error(`unknown host call: ${msg.func}`);
      }
      if (msg.retAddr) this.finishSync(msg.retAddr, SYNC_FAILED);
      return;
    }
    let ret;
    try {
      ret = (this as any)[msg.func](...msg.args);
    } catch (err) {
      // Answer anyway (failure, as for a promise that fails): the worker would wait forever.
      console.error(`${msg.func}: ${err}`);
      this.telemetry?.error(`${msg.func}: ${err}`);
      if (msg.retAddr) this.finishSync(msg.retAddr, SYNC_FAILED);
      return;
    }
    if (msg.retAddr) {
      if (ret instanceof Promise) {
        // The worker waits for an answer, also from a call that fails.
        ret.then(
          (ret) => this.finishSync(msg.retAddr, ret),
          (e) => {
            console.error(`${msg.func}: ${e}`);
            this.finishSync(msg.retAddr, SYNC_FAILED);
          },
        );
        return;
      }
      this.finishSync(msg.retAddr, ret);
    }
  }

  finishSync(retAddr: number, ret: number | number[]): void {
    this.lastCall.waiting = false;
    const arr = Array.isArray(ret) ? ret : [ret];
    if (!Number.isFinite(arr[0]) || arr[0] == 0) {
      // For synchronization to work, we must put a non-zero value in the first slot.
      // If this hits we messed up the sync/non-sync ness of some API.
      throw new Error();
    }
    const ints = new Int32Array(this.wasmMemory.buffer, retAddr, arr.length);
    ints.set(arr);
    Atomics.notify(ints, 0, 1);
  }

  /** ?telemetry: measurements posted to the server (telemetry.ts). */
  telemetry: Telemetry | undefined;
  /** The input taken since the last "input" sample (serializeMessage). */
  private inputLog: number[][] = [];
  private inputLogAt = 0;

  /** Screenshots asked for (?remote, remote.ts), answered with the next frame drawn: a WebGL
   * canvas can only be read in the task that drew it (gl_run). */
  private captures: ((shot: Shot) => void)[] = [];
  capture(): Promise<Shot> {
    const canvas = this.window_;
    if (!canvas) return Promise.reject(new Error("no window yet"));
    if (canvas !== this.glCanvas) {
      // A 2D program's frame at its own size, whose pixels remote commands use (the canvas is
      // at the screen's pixels, and the presenter's WebGL canvas reads blank after its frame).
      const f = this.shownFrame();
      if (!f) return Promise.reject(new Error("no frame yet"));
      const c = document.createElement("canvas");
      [c.width, c.height] = [f.w, f.h];
      const rgba = new Uint8ClampedArray(f.rgba);
      for (let i = 3; i < rgba.length; i += 4) rgba[i] = 255;
      c.getContext("2d")!.putImageData(new ImageData(rgba, f.w, f.h), 0, 0);
      return Promise.resolve(shotOf(c));
    }
    return new Promise((ok) => this.captures.push(ok));
  }

  /** Failures, memory and coverage for test runs (testrun.ts). */
  testRun: TestRun | undefined;

  /** A report from the program or the worker (host's `report`, worker.ts): see testrun.ts. */
  report(kind: string, json: string): void {
    diag("report", { kind, json: json.slice(0, 4000) });
    if (kind === "fail") this.onWorkerError?.(json);
    this.testRun?.report(kind, json);
    // The program ended (an exit, or a failure in any of its workers other than its fatal error
    // box): its threads go with it. A thread that stopped holding the turn would leave the
    // others waiting for good.
    if (kind === "exit" || (kind === "fail" && !/"kind":"fatal"/.test(json))) this.endThreads();
    if (kind === "exit") this.wakeLock?.release();
    // Over its last frame, a message that it ended, with a reload (ended.ts). (The program's own
    // fatal error box is on screen already; its exit follows when it's closed.)
    if (kind === "exit" || /"kind":"exit"/.test(json)) {
      this.wakeLock?.release();
      showEnded(true, json);
    } else if (kind === "fail" && !/"kind":"fatal"/.test(json)) {
      // (A DOS program built before the dos crate reported its exit ends in a panic that says so.)
      showEnded(this.exitPanic, json);
    }
  }

  /** The screen stays on while the program runs (wakelock.ts). */
  wakeLock: WakeLock | undefined;

  /** What a guest thread's worker needs from the page (threads/PLAN.md): the program's name, and
   * its file worker and paused clock, if it has them. Set by main. */
  threadInit: { name: string; ioWorker?: Worker; clock?: Int32Array; split?: worker.SplitInfo; variant?: string } | undefined;
  /** The program's thread workers, running. */
  threads = new Set<Worker>();

  /** The program starts a thread (host's spawn_thread): a worker of its own on the same memory,
   * which runs the closure at `ptr`. Started by the page: the program's worker never returns to
   * its event loop, so it couldn't serve a worker of its own (and Safari has nested workers
   * only since 16.4). */
  spawn_thread(ptr: number, threadName: string, module: WebAssembly.Module, origin: number): void {
    const init = this.threadInit!;
    const spawned = performance.now();
    const w = new Worker(new URL("./worker.js", import.meta.url), { type: "module", name: threadName });
    this.threads.add(w);
    w.onmessage = (e) => {
      if (e.data.func === "thread_exit") {
        w.terminate();
        this.threads.delete(w);
      } else if (e.data.func === "thread_started") {
        // From the request to the worker ready to run it (instantiated): for test harnesses
        // (globalThis.threadStarts), and the first in the telemetry.
        const ms = performance.now() - spawned;
        const starts: number[] = ((globalThis as any).threadStarts ??= []);
        if (starts.length === 0) this.mark("thread-start", ms);
        if (starts.length < 1000) starts.push(Math.round(ms * 10) / 10);
        // ?parkthreads (a measurement): each one's start time on the console too.
        if (threadName.startsWith("parked")) console.log(`${threadName}: started in ${Math.round(ms)} ms`);
      } else this.onMessage(e);
    };
    w.onerror = (e) => {
      console.error(`${threadName}: ${e.message}`);
      this.telemetry?.error(`${threadName}: ${e.message}`, { at: `${e.filename}:${e.lineno}` });
      // A thread that never runs (its worker didn't load) would leave whoever waits for it
      // waiting for good: the run failed.
      this.report("fail", JSON.stringify({ kind: "thread", msg: `${threadName}: ${e.message}` }));
    };
    let io: MessagePort | undefined;
    if (init.ioWorker) {
      // Its own line to the file worker, which answers each port's calls (io.ts).
      const channel = new MessageChannel();
      init.ioWorker.postMessage({ port: channel.port1 }, [channel.port1]);
      io = channel.port2;
    }
    const thread: worker.ThreadStart = { name: init.name, memory: this.wasmMemory, ptr, module, origin, io, clock: init.clock, split: init.split, variant: init.variant };
    w.postMessage({ thread }, io ? [io] : []);
  }

  /** End every thread worker (the program ended). */
  endThreads(): void {
    for (const w of this.threads) w.terminate();
    this.threads.clear();
  }

  /** An error in the worker (worker.ts): a panic's message, the trap that ended the program. */
  worker_error(text: string): void {
    diag("worker error", text.slice(0, 4000));
    if (/program exited with code \d+/.test(text)) this.exitPanic = true;
    // The first few: a program that logs errors in a loop would flood the telemetry.
    if (this.workerErrors++ < 20) this.telemetry?.error(`worker: ${text.slice(0, 4000)}`);
  }
  private workerErrors = 0;
  /** The program's panic was the dos crate's exit (an older build's: newer ones report "exit"). */
  private exitPanic = false;
  /** A hosted build's start screen shows the failure (a THESEUS_FAIL report) of a program that
   * hasn't drawn its first frame yet. */
  onWorkerError: ((text: string) => void) | undefined;

  /** A start-up milestone, from the page or the worker (worker.ts). */
  mark(name: string, ms?: number): void {
    this.telemetry?.mark(name, ms);
    this.onMark?.(name);
  }
  /** The page's own use of the milestones (the start screen's stages, start.ts). */
  onMark: ((name: string) => void) | undefined;

  console_write(text: string): void {
    this.telemetry?.write(text);
    this.consoleOutput += text;
    // Long-running programs log a lot: keep the tail.
    if (this.consoleOutput.length > 65536) this.consoleOutput = this.consoleOutput.slice(-32768);
    // Over a full-screen game (?log), only the last lines fit.
    this.consoleDom.innerText = this.window_
      ? this.consoleOutput.split("\n").slice(-16).join("\n")
      : this.consoleOutput;
  }

  create_surface(width: number, height: number): number {
    // The presenter starts with the first surface (always after the window), so a GL game,
    // which has none, doesn't hold a second WebGL context. (On the GL game's own canvas,
    // getContext would hand it the game's context.)
    const gl = this.window_ === this.glCanvas;
    // Answered before the presenter is made (surfaces.ts: Duke's start-up sound dropout).
    return this.surf.create(width, height, !!this.window_ && !gl && !new URLSearchParams(window.location.search).has("2d"));
  }

  /** The program released surface `id` (wasm.rs Surface's drop; deusex-web issue 1792). */
  free_surface(id: number): void {
    this.surf.free(id);
  }

  /** Full screen and letterboxed, like a GL game's canvas (index.html canvas.game), but its
   * pixels are the screen's (screen.ts): frames are drawn scaled into it, not stretched by the
   * browser. */
  create_window(_title: string, width: number, height: number): number {
    // The page is one screen, which every window's frames are drawn to (see render): a later
    // window keeps the presenter's canvas, and with it the surfaces' textures.
    if (this.presenter && this.window_) {
      setGameSize(this.window_, width, height);
      return 1;
    }
    const c = document.createElement("canvas");
    c.className = "window game";
    setGameSize(c, width, height);
    document.body.appendChild(c);
    // A change of size clears the canvas: draw the last frame again.
    trackDevicePixels(c, () => {
      if (this.window_ !== c) return;
      if (this.presenter) this.presenter.redraw();
      else this.drawShown();
    });
    this.window_ = c;
    this.messageQueue.listen(c);
    return 1;
  }

  resize_window(_id: number, width: number, height: number): void {
    // The game's GL canvas changes size with its frames (webgl.ts).
    if (this.window_ === this.glCanvas) return;
    setGameSize(this.window_!, width, height);
  }

  /** For test harnesses (globalThis.renderStats): frames the program presented (2D: render; GL
   * frames are counted in globalThis.glFrames), the program's own work on them in ms (the worker's
   * time less its waits, host/src/wasm.rs frame_busy_ms; 2D and GL), the display's refreshes
   * (animation frames) meanwhile, and 2D frames drawn (present.ts: at most one per refresh). */
  renderStats = (globalThis as any).renderStats = { frames: 0, workerMs: 0, refreshes: 0, drawn: 0 };

  /** The frame the window shows, at the game's size and through the gamma ramp, whatever draws the
   * canvas (globalThis.shownFrame, for test harnesses that wait for a screen or compare scalers,
   * and ?remote's screenshots). */
  shownFrame = (globalThis as any).shownFrame = (): { w: number; h: number; rgba: Uint8Array | Uint8ClampedArray } | undefined => {
    if (this.glCanvas) {
      // GL or WebGPU frames: the canvas reads blank outside the task that drew it, so its frames
      // are copied as they come once this is asked for (snapShown), the latest returned. (The
      // presenter, which a program may have made for 2D frames before, shows nothing now.)
      this.wantShown = true;
      const c = this.glShown;
      return c && { w: c.width, h: c.height, rgba: c.getContext("2d")!.getImageData(0, 0, c.width, c.height).data };
    }
    // (GL's and WebGPU's canvas has the ramp in it already; here the surface is read before it.)
    if (this.presenter) return shownPixels(this.presenter.readShown());
    const s = this.shown;
    if (!s) return undefined;
    return shownPixels({ w: s.width, h: s.height, rgba: s.getContext("2d")!.getImageData(0, 0, s.width, s.height).data });
  };

  /** shownFrame for GL and WebGPU: asked for, and the last frame at the game's size. */
  private wantShown = false;
  private glShown: HTMLCanvasElement | undefined;
  private snapShown() {
    const src = this.glCanvas!;
    const [w, h] = gameSize(src);
    const c = (this.glShown ??= document.createElement("canvas"));
    if (c.width !== w || c.height !== h) [c.width, c.height] = [w, h];
    // (?gpupad: the frame is the canvas's top rows.)
    const rows = this.webgpu?.frameRows() || src.height;
    c.getContext("2d", { willReadFrequently: true })!.drawImage(src, 0, 0, src.width, rows, 0, 0, w, h);
  }

  /** The surface the window shows, and scratch for scaling it (screen.ts draw2d). */
  private shown: HTMLCanvasElement | undefined;
  private big = document.createElement("canvas");
  /** Scratch for the gamma ramp (gamma.ts shownCanvas). */
  private toned = document.createElement("canvas");

  /** Without a presenter: the shown surface on the window's 2D canvas. */
  private drawShown() {
    if (this.window_ && this.shown) draw2d(this.window_, shownCanvas(this.shown, this.toned), this.big);
  }

  /** The display's gamma ramp (host/src/wasm.rs set_gamma): 768 bytes, what each level of red, of
   * green and of blue shows as, or undefined for levels shown as they are. It takes effect at
   * once, on the frame already shown. */
  set_gamma(table?: Uint8Array): void {
    setGammaTable(table);
    if (this.glCanvas) {
      this.webgpu?.reshow();
      this.webgl?.reshow();
    } else if (this.presenter) this.presenter.queueRedraw();
    else this.drawShown();
  }

  /** `workerMs`: the program's own work on this frame (host/src/wasm.rs frame_busy_ms). */
  render(_window_id: number, surface_id: number, workerMs?: number) {
    // The window's canvas holds the GL context now (gl_run swapped it): no 2D frames on it
    // (gdicanvas.ts, issue 1143).
    if (!draws2d(this.window_, this.glCanvas)) {
      if (!this.dropped2d) this.console_write(DROPPED_2D + "\n");
      this.dropped2d = true;
      return;
    }
    const start = performance.now();
    if (this.presenter) {
      this.presenter.show(surface_id);
    } else {
      const surface = this.surfaces.get(surface_id);
      if (!surface) return unknownSurface("show", surface_id);
      // Input maps to the frame's pixels (a DirectDraw display mode may differ from the
      // window's size).
      setGameSize(this.window_!, surface.width, surface.height);
      this.shown = surface;
      this.drawShown();
    }
    this.renderStats.frames++;
    frameShown();
    this.renderStats.workerMs += workerMs ?? 0;
    if (this.renderStats.frames === 1) {
      console.log(`first frame (2D) at ${Math.round(performance.now())} ms`);
      this.firstFrame?.();
    }
    this.telemetry?.frame(performance.now() - start, workerMs);
    // The input log's tail, once input stops (serializeMessage posts while it comes).
    if (this.inputLog.length && performance.now() - this.inputLogAt > 2000) {
      this.telemetry?.sample({ kind: "input", events: this.inputLog });
      this.inputLog = [];
      this.inputLogAt = performance.now();
    }
  }

  /** A 2D frame was dropped on the GL canvas (render): logged once. */
  private dropped2d = false;

  /** Called at the program's first frame (2D or GL). */
  firstFrame: (() => void) | undefined;

  /** The worker's download of the program's wasm module, in bytes so far (worker.ts). */
  progress(bytes: number): void {
    this.onProgress?.(bytes);
  }
  onProgress: ((bytes: number) => void) | undefined;

  /** RGBA pixels (len bytes at ptr), read before the worker goes on. */
  set_pixels(id: number, ptr: number, len: number): number {
    const pixels = new Uint8Array(this.wasmMemory.buffer, ptr, len);
    if (this.presenter) this.presenter.setRgba(id, pixels);
    else this.putPixels(id, new Uint8ClampedArray(pixels));
    return 1;
  }

  /** 8-bit pixels (len bytes at ptr) and their palette (256 entries of R, G, B and flags at
   * `palette`), read before the answer: the worker waits for it, or (`_posted`, 1: wasm.rs
   * post_indexed) went on with its own copy, which it keeps until then. The presenter looks the
   * colors up as it draws; a 2D canvas needs RGBA. */
  set_indexed(id: number, ptr: number, len: number, palette: number, _posted?: number): number {
    const pixels = new Uint8Array(this.wasmMemory.buffer, ptr, len);
    if (this.presenter) {
      this.presenter.setIndexed(id, pixels, new Uint8Array(this.wasmMemory.buffer, palette, 1024));
      return 1;
    }
    const colors = new Uint32Array(this.wasmMemory.buffer.slice(palette, palette + 1024));
    const rgba = new Uint32Array(len);
    for (let i = 0; i < len; i++) rgba[i] = colors[pixels[i]!]! | 0xff000000; // opaque (little-endian)
    this.putPixels(id, new Uint8ClampedArray(rgba.buffer));
    return 1;
  }

  private putPixels(id: number, rgba: Uint8ClampedArray<ArrayBuffer>) {
    const surface = this.surfaces.get(id);
    if (!surface) return unknownSurface("pixels", id);
    surface.getContext("2d")!.putImageData(new ImageData(rgba, surface.width), 0, 0);
  }

  private serializeMessage(event: Event): number[] {
    // [kind, a, b, c, age]: age, how long ago the event happened (eventage.ts).
    const msg = [...this.serializeEvent(event), eventAge(event.timeStamp, performance.now())];
    if (debugDom) console.log(`input ${event.type} ${(event as PointerEvent).pointerType ?? ""} -> ${msg}`);
    // ?telemetry: every message the program takes, as [ms, frames presented, ...message], posted
    // in "input" samples (a player's session, for replaying it: tools/bots).
    if (this.telemetry) {
      this.inputLog.push([Math.round(performance.now()), this.renderStats.frames, ...msg.slice(0, 4)]);
      if (this.inputLog.length >= 200 || performance.now() - this.inputLogAt > 2000) {
        this.telemetry.sample({ kind: "input", events: this.inputLog });
        this.inputLog = [];
        this.inputLogAt = performance.now();
      }
    }
    return msg;
  }

  /** The fractions of a pixel of pointer-lock motion not sent yet (MessageQueue.lockedMotion). */
  private motionRest: [number, number] = [0, 0];

  private serializeEvent(event: Event): number[] {
    // see wasm.rs:parse_message
    const typeToCode: Record<string, number> = {
      pointerdown: 2,
      pointerup: 3,
      pointermove: 4,
      pointerrel: 7,
      pointerto: 8,
      mousewheel: 9,
      viewscroll: 10,
      activate: 11,
      deactivate: 12,
      mousebutton: 2,
      keydown: 5,
      keyup: 6,
    };
    const code = typeToCode[event.type];
    if (code === undefined) throw new Error();
    switch (event.type) {
      case "pointerrel": {
        const [dx, dy] = (event as CustomEvent).detail;
        if (!LOCKED_MOTION.has(event)) return [7, dx, dy, 0];
        // Whole pixels; the rest goes with the next move.
        const rest = this.motionRest;
        const [x, y] = [dx + rest[0], dy + rest[1]];
        const [ix, iy] = [Math.trunc(x), Math.trunc(y)];
        [rest[0], rest[1]] = [x - ix, y - iy];
        return [7, ix, iy, 0];
      }
      case "pointerto": {
        const [x, y, home] = (event as CustomEvent).detail;
        return [8, x, y, home];
      }
      case "mousewheel":
        return [9, (event as CustomEvent).detail, 0, 0];
      case "viewscroll": {
        const [dx, dy] = (event as CustomEvent).detail;
        return [10, dx, dy, 0];
      }
      case "activate":
        return [11, 0, 0, 0];
      case "deactivate":
        return [12, 0, 0, 0];
      case "mousebutton": {
        // A gamepad's button, where the guest's cursor is.
        const [down, button, buttons] = (event as CustomEvent).detail;
        return [down ? 2 : 3, -1, -1, (1 << button) | (hostButtons(buttons) << 16)];
      }
      case "pointerdown":
      case "pointerup":
      case "pointermove": {
        const e = event as PointerEvent;
        const canvas = this.window_!;
        // Touch presses the left button (button 0; buttons is 1 while touching).
        const button = Math.max(e.button, 0);
        const atCursor = [code, -1, -1, (1 << button) | (hostButtons(e.buttons) << 16)];
        if (document.pointerLockElement === canvas) {
          // No position under pointer lock: motion (7), or a button where the guest's
          // cursor is (-1, see host::AT_CURSOR).
          if (e.type === "pointermove") return [7, e.movementX, e.movementY, 0];
          return atCursor;
        }
        // Motion arrives as pointerto/pointerrel (listen); buttons where the guest's cursor is.
        // (A mouse without the lock, see mouseRelative; touch whether or not the browser has
        // pointer lock, see TOUCH_RELATIVE.)
        if (!ABSOLUTE) return e.type === "pointermove" ? [7, 0, 0, 0] : atCursor;
        const [x, y] = canvasPos(canvas, e.clientX, e.clientY);
        const down = e.type === "pointermove" ? 0 : 1 << button;
        return [code, x, y, down | (hostButtons(e.buttons) << 16)];
      }
      case "keydown":
      case "keyup": {
        const e = event as KeyboardEvent;
        const [scancode, vkey, extended] = KEYS[e.code]!;
        return [code, scancode, vkey, (extended ? 1 : 0) | (e.repeat ? 2 : 0)];
      }
      default:
        throw new Error();
    }
  }

  poll_message(pendingAddr?: number): number[] {
    if (pendingAddr !== undefined && !this.messageQueue.pending) {
      const view = new Int32Array(this.wasmMemory.buffer);
      const index = pendingAddr >> 2;
      Atomics.store(view, index, this.messageQueue.queued());
      this.messageQueue.pending = { view, index };
    }
    const event = this.messageQueue.poll();
    return event ? this.serializeMessage(event) : [-1];
  }

  async wait_message(): Promise<number[]> {
    const event = await this.messageQueue.wait();
    return this.serializeMessage(event);
  }

  audio_open(counters: number, data: number, size: number, rate: number, channels: number): void {
    const log = (text: string) => this.console_write(text + "\n");
    openAudio(this.wasmMemory, counters, data, size, rate, channels, log).catch((e) => log(`audio: ${e}`));
  }

  /** The program closed the stream audio_open started (host/src/wasm.rs AudioStream's drop). */
  audio_close(counters: number): void {
    closeAudio(counters);
  }

  /** The word in wasm memory holding the end of the guest memory the program uses (runtime
   * GUEST_TOP): telemetry reports it, test harnesses read it (globalThis.guestTopMB). */
  guest_top(addr: number): void {
    const word = new Uint32Array(this.wasmMemory.buffer, addr, 1);
    Object.defineProperty(globalThis, "guestTopMB", { get: () => Math.round(Atomics.load(word, 0) / 2 ** 20), configurable: true });
  }

  /** The word in wasm memory counting the program's signs of life besides frames sent
   * (host::heartbeat: a frame presented unchanged under THESEUS_PACE_2D, the main thread's
   * message loop and sleeps): the telemetry's stall check takes a window where it moved as alive. */
  heartbeat_counter(addr: number): void {
    const word = new Uint32Array(this.wasmMemory.buffer, addr, 1);
    this.heartbeat = () => Atomics.load(word, 0);
    (globalThis as any).heartbeat = this.heartbeat; // (for test harnesses)
  }
  heartbeat: (() => number) | undefined;

  /** The guest threads' latest winapi calls (host::last_calls; winapi trace.rs LastCall: 8 words
   * a slot): the telemetry's stall samples report them, so a stall says which thread made which
   * call last, from where (the guest return address), and whether it runs, waits for its turn or
   * waits on something. */
  last_calls(addr: number, slots: number): void {
    const words = new Uint32Array(this.wasmMemory.buffer, addr, slots * 8);
    const STATES = ["running", "turn", "blocked"];
    this.threadCalls = () => {
      const out = [];
      for (let i = 0; i < slots; i++) {
        const w = (k: number) => Atomics.load(words, i * 8 + k);
        const thread = w(0);
        if (!thread) continue;
        const [name, len] = [w(1), w(2)];
        const fn = len && len < 128 ? new TextDecoder().decode(new Uint8Array(this.wasmMemory.buffer, name, len).slice()) : "";
        const at = w(7);
        out.push({ thread, fn, ret: w(3).toString(16), calls: w(4), state: STATES[w(5)] ?? w(5), spins: w(6), ...(at ? { stateAt: at } : {}) });
      }
      return out;
    };
    (globalThis as any).threadCalls = this.threadCalls; // (for test harnesses)
    this.onThreadSlots?.(this.wasmMemory.buffer, addr, slots);
  }
  /** Told where the threads' latest-call slots are (the telemetry's watchdog reads them). */
  onThreadSlots: ((buffer: ArrayBufferLike, addr: number, slots: number) => void) | undefined;
  threadCalls: (() => object[]) | undefined;

  /** The last window messages delivered to the program (host::last_messages; winapi trace.rs
   * LAST_MESSAGES: a count, then `slots` records of message, wParam, time), oldest first. */
  last_messages(addr: number, slots: number): void {
    const words = new Uint32Array(this.wasmMemory.buffer, addr, 1 + 3 * slots);
    this.messageLog = () => {
      const n = Atomics.load(words, 0);
      const out = [];
      for (let k = Math.max(0, n - slots); k < n; k++) {
        const i = k % slots;
        out.push({ msg: Atomics.load(words, 1 + 3 * i).toString(16), w: Atomics.load(words, 2 + 3 * i), at: Atomics.load(words, 3 + 3 * i) });
      }
      return out;
    };
    (globalThis as any).messageLog = this.messageLog; // (for test harnesses)
  }
  messageLog: (() => object[]) | undefined;

  /** A named word in wasm memory for test harnesses (host wasm.rs Host::word): the cursor as the
   * program last saw it (window pixels, signed 16-bit x << 16 | y; 0xffffffff none yet), the frames
   * the program sent. Read as
   * globalThis.guestWords[name](). */
  word(name: string, addr: number): void {
    const word = new Uint32Array(this.wasmMemory.buffer, addr, 1);
    const words = ((globalThis as any).guestWords ??= {});
    words[name] = () => Atomics.load(word, 0);
    // d3d9's device state: the page tells the program of a lost GPU device through it.
    if (name === DEVICE_WORD) gpuLoss().attach(word);
  }

  /** Runtime interrupts (Host::start_ticker in host/src/wasm.rs): store 0 to the word at
   * `request` whenever the time in the word at `due` (the worker's performance.now() in ms, + 1;
   * 0 for none) is `grace` ms past. The worker running the program never yields, so the page
   * does it in their shared memory; `origin` is the worker's time origin. (Not under the virtual
   * clock, THESEUS_VCLOCK: host/src/vclock.rs checks it as that clock moves.) */
  ticker(request: number, due: number, grace: number, origin: number): void {
    setInterval(() => {
      const words = new Int32Array(this.wasmMemory.buffer);
      const d = Atomics.load(words, due >> 2) >>> 0;
      // The worker's clock stands still while paused (lifecycle.ts, pauseclock.ts).
      const page = performance.timeOrigin - origin;
      const t = performance.now() + page;
      const now = Math.floor(this.pause?.enabled ? programTime(this.pause.clock, t, page) : t) >>> 0;
      if (d !== 0 && ((now - (d - 1)) | 0) >= grace) Atomics.store(words, request >> 2, 0);
    }, 4);
  }

  /** The display's refreshes, for a program that waits for them (host/src/wasm.rs refresh_count):
   * the word at `addr` counts animation frames, at most one per REFRESH_MIN_MS (at 120 Hz every
   * other one: a DOS game's frames needn't come faster than its VGA's 70 Hz), and is notified
   * at each. */
  refresh_counter(addr: number): void {
    const word = new Int32Array(this.wasmMemory.buffer, addr, 1);
    Atomics.store(word, 0, 1);
    let last = -Infinity;
    const refresh = (t: number) => {
      if (t - last >= REFRESH_MIN_MS) {
        last = t;
        if (Atomics.add(word, 0, 1) === -1) Atomics.store(word, 0, 1); // (never 0: "not counting")
        Atomics.notify(word, 0);
      }
      requestAnimationFrame(refresh);
    };
    requestAnimationFrame(refresh);
  }

  /** A program with a file tree has a file worker (io.ts) for its file calls. Without one, there
   * are no files to read (2), and what the program writes isn't kept (2: it keeps it itself). */
  read_file(path: string, _ptr: number, len: number, offset?: number): number {
    console.warn(`read_file ${path}: ${len} bytes${offset === undefined ? "" : ` at ${offset}`}: failed (no files)`);
    return 2;
  }

  fetch_file(): number {
    return 2;
  }

  write_file(): number {
    return 2;
  }

  delete_file(): number {
    return 1;
  }

  /** Each GL frame (renderscale.ts watchScale), with the worker's time for it, and its waits
   * inside the program (which that leaves out: host/src/frameclock.rs FrameTimes), if known. */
  onFrame: ((workerMs: number | undefined, guestWaitMs: number | undefined) => void) | undefined;
  /** The program's WebGL (webgl.ts), on the game's canvas, made when its first commands come. */
  webgl: WebGL | undefined;
  /** The program's WebGPU (webgpu.ts: d3d9's WebGPU backend), and the device made for it at
   * startup (`?d3d9=`). A command buffer starting with WEBGPU_MAGIC goes to it. */
  webgpu: WebGPUPlayer | undefined;
  gpuDevice: any;
  glCanvas: HTMLCanvasElement | undefined;
  /** ?fps: when the last frame's buffer went (or goes) back to the worker. */
  private glDue = 0;
  /** GL_STATS: frames, and ms spent running their commands. */
  private glStats = { frames: 0, ms: 0, since: performance.now() };

  /** d3d9's WebGPU device: when it's lost (gpuloss.ts watchWebGpu), a new one, and a new player
   * on the canvas. */
  watchGpu(device: any, features: string[], log: (text: string) => void) {
    watchWebGpu(device, features, requestGpu, log, (fresh) => {
      this.gpuDevice = fresh;
      if (this.glCanvas && this.webgpu) {
        this.webgpu = new WebGPUPlayer(this.wasmMemory, this.glCanvas, fresh, (text: string) => {
          console.error(text);
          this.console_write(text + "\n");
        });
      }
    });
  }

  /** GL commands from the worker (host/src/wasm.rs run_gl): `len` words at `ptr`, run on the
   * game's canvas. Then the word at `busy` is cleared (and notified): the worker records the next
   * frame meanwhile and waits for this buffer only to start the one after. `frame`: the commands
   * end a frame; with ?fps=N, frames' buffers go back at most N times a second, which paces the
   * program (and the page shows each frame as soon as it comes). */
  gl_run(ptr: number, len: number, busy: number, frame: number, workerMs?: number, guestWaitMs?: number): void {
    const flag = new Int32Array(this.wasmMemory.buffer, busy, 1);
    if (gpuLoss().dropping()) {
      // Recorded for a lost GPU device (gpuloss.ts): not run (its objects are the lost device's),
      // nor counted as a frame. The worker goes on at once.
      Atomics.store(flag, 0, 0);
      Atomics.notify(flag, 0);
      return;
    }
    const start = performance.now();
    let pending: Promise<void> | undefined;
    try {
      Atomics.load(flag, 0); // (The worker stored it after the commands.)
      const gpu = this.gpuDevice && new Uint32Array(this.wasmMemory.buffer, ptr, 1)[0] === WEBGPU_MAGIC;
      if (!this.glCanvas) {
        // Startup timing: the first frame, from the page's navigation start, and the game files
        // fetched so far (opfs.ts, through io.ts; the rest came from the OPFS cache).
        const stats = (globalThis as any).fileStats;
        console.log(`first frame at ${Math.round(performance.now())} ms` +
          (stats ? `; game files fetched: ${stats.fetched} bytes in ${stats.requests} requests` : ""));
        const c = document.createElement("canvas");
        c.className = "window game";
        // Replace the window's canvas, which may already hold a 2D context.
        if (this.window_) this.window_.replaceWith(c);
        else document.body.appendChild(c);
        this.window_ = c;
        this.messageQueue.listen(c);
        this.glCanvas = c;
        const log = (text: string) => {
          console.error(text);
          this.console_write(text + "\n");
        };
        if (gpu) this.webgpu = new WebGPUPlayer(this.wasmMemory, c, this.gpuDevice, log, (t) => this.telemetry?.error(t));
        else this.webgl = new WebGL(this.wasmMemory, c, log);
        this.firstFrame?.();
      }
      if (gpu) pending = this.webgpu?.run(ptr, len);
      else this.webgl?.run(ptr, len);
      // Count the GPU's time too, what drawing at a higher resolution (?res) costs: reading a
      // pixel waits for everything drawn before it (finish() didn't wait, in Chrome).
      if (GL_STATS && frame) this.webgl?.gl.readPixels(0, 0, 1, 1, WebGL2RenderingContext.RGBA, WebGL2RenderingContext.UNSIGNED_BYTE, ONE_PIXEL);
      if (frame && this.wantShown && this.glCanvas) this.snapShown();
      if (frame && this.captures.length && this.glCanvas) {
        const shot = shotOf(this.glCanvas);
        for (const ok of this.captures.splice(0)) ok(shot);
      }
    } catch (e) {
      console.error(e);
      this.console_write(`${e}\n`);
    } finally {
      const done = () => {
        // Paused (lifecycle.ts): the program waits for this buffer until it resumes.
        if (this.pause?.hold(done, true)) return;
        Atomics.store(flag, 0, 0);
        Atomics.notify(flag, 0);
      };
      const now = performance.now();
      if (frame && FPS > 0) {
        // Against a schedule, so the rate doesn't drift; after a pause (a level loading), anew.
        // A frame's read-back, or the GPU too many frames behind (webgpu.ts present), first.
        const paced = () => {
          const at = performance.now();
          this.glDue = Math.max(this.glDue + 1000 / FPS, at);
          if (this.glDue > at) setTimeout(done, this.glDue - at);
          else done();
        };
        if (pending) pending.then(paced, paced);
        else paced();
      } else if (pending) {
        // A read-back, or the GPU too many frames behind: the worker waits for it.
        pending.then(done, done);
      } else {
        done();
      }
      if (frame) this.telemetry?.frame(now - start, workerMs);
      // Pipelines compiled during a frame (not found among the ones warmed from earlier runs):
      // each can stall the frame (webgpu.ts).
      if (frame && this.webgpu?.pipeStats.frameMade) {
        const ps = this.webgpu.pipeStats;
        this.telemetry?.sample({ kind: "pipelines", made: ps.frameMade, total: ps.made, warm: ps.warm, warmed: ps.warmed, ms: Math.round(ps.ms), frameMs: Math.round(now - start) });
        ps.frameMade = 0;
      }
      if (frame) this.renderStats.workerMs += workerMs ?? 0;
      if (frame) this.onFrame?.(workerMs, guestWaitMs);
      // For test harnesses: GL frames run (renderStats counts 2D ones).
      if (frame) (globalThis as any).glFrames = ((globalThis as any).glFrames ?? 0) + 1;
      if (frame) frameShown();
      if (GL_STATS) {
        this.glStats.ms += now - start;
        if (frame && ++this.glStats.frames === 100) {
          const w = this.webgl ?? this.webgpu;
          const tex = this.webgl?.texStats;
          const ps = this.webgpu?.pipeStats;
          const per = (w ? `, ${Math.round(w.commands / 100)} commands and ${Math.round(w.draws / 100)} draws per frame` : "") +
            (ps ? `; pipelines: ${ps.made} compiled (${ps.ms.toFixed(0)} ms), ${ps.warm} found warmed (${ps.warmed} warmed)` : "") +
            (tex ? `; texture uploads so far: ${tex.calls}, ${(tex.bytes / 2 ** 20).toFixed(1)} MB in ${tex.ms.toFixed(0)} ms` +
              ` (compressed: ${tex.compressed.calls}, ${(tex.compressed.bytes / 2 ** 20).toFixed(1)} MB in ${tex.compressed.ms.toFixed(1)} ms)` : "");
          if (w) w.commands = w.draws = 0;
          const interval = (now - this.glStats.since) / 100;
          this.console_write(`${this.webgpu ? "WebGPU" : "WebGL"}: page: ${(this.glStats.ms / 100).toFixed(2)} ms per frame running commands${per}; ${interval.toFixed(1)} ms between frames\n`);
          this.glStats = { frames: 0, ms: 0, since: now };
        }
      }
    }
  }
}

/** The start parameters of a program this page has no entry for in PROGRAMS: `program.json`
 * beside its build (exe/<name>/program.json, a `Program` as JSON), which a build made outside
 * this repository ships with its module. None: the program isn't known. */
async function externalProgram(name: string): Promise<Program | undefined> {
  if (!/^[A-Za-z0-9_-]+$/.test(name)) return undefined;
  try {
    const response = await fetch(`./exe/${name}/program.json`, { cache: "no-store" });
    // (A dev server answers a missing file with the page itself.)
    if (!response.ok || !(response.headers.get("Content-Type") ?? "").includes("json")) return undefined;
    return (await response.json()) as Program;
  } catch {
    return undefined;
  }
}

/** A canvas as a JPEG, for the remote control: at the game's size, whose pixels its commands
 * use (a GL game's canvas holds frames drawn at a higher resolution with ?res). */
function shotOf(canvas: HTMLCanvasElement): Shot {
  const [w, h] = gameSize(canvas);
  let c = canvas;
  if (c.width !== w || c.height !== h) {
    c = document.createElement("canvas");
    [c.width, c.height] = [w, h];
    const ctx = c.getContext("2d")!;
    ctx.imageSmoothingQuality = "high"; // (An average, not every k-th pixel.)
    ctx.drawImage(canvas, 0, 0, w, h);
  }
  return { url: c.toDataURL("image/jpeg", 0.85), width: w, height: h };
}

/// Programs to run, chosen with `?exe=`, with their start parameters.
/// `files`: the program's file tree, from URL `base`, listed in JSON at URL `index`
/// ([path, size, hash] for each file, see opfs.ts); `discard`: files the program wrote that are
/// deleted before it starts.
/// `dragPresses`: on touch, a drag holds the left button from the start; `twoFingerScroll`: two
/// fingers scroll by holding the cursor on the screen's edge (see MessageQueue); `holdRight`: a
/// finger held still on the map right-clicks, at once ("now") or where it lifts ("lift"; see
/// MessageQueue.holdRight).
/// `touch`: the on-screen touch controls (touchui.ts), for a program without an entry in its
/// LAYOUTS (a build made outside this repository ships its own in program.json).
/// `memory`: the wasm memory's initial size and maximum, in MB. At least the module's minimum (its
/// static data, mostly the guest memory: build-wasm.sh prints it), with room for the program's
/// first allocations; the maximum, for all the program can ever allocate (DEFAULT_MEMORY if not set).
/// A program built with runtime guest-dynamic has no guest in its minimum: its guest is the initial
/// size less the module's static data, and the host's heap grows from the initial size toward the
/// maximum (so maximum - initial is the host's room).
type Program = {
  /** Its name, for a hosted build's start screen. */
  title?: string;
  env?: [string, string][];
  memory?: [number, number];
  /** `first`: what the first start downloads before the first frame (a hosted build's progress
   * bar): JSON {wasm, files} in bytes, at URL `first`. */
  files?: { index: string; base: string; discard?: string[]; first?: string };
  dragPresses?: boolean;
  /** On touch, a finger held still right-clicks (see MessageQueue.holdRight): "now" (StarCraft)
   * or when it lifts, unless it moved ("lift": WC2R). Not set: it presses the left button. */
  holdRight?: "now" | "lift";
  /** The same as holdRight: "lift", as an older program.json says it (WC2R's). */
  holdOrders?: boolean;
  /** On touch, menus are tap-to-select (see MessageQueue.tapSelect). */
  tapSelect?: boolean;
  twoFingerScroll?: boolean;
  /** Its build may split DLLs' code into modules of their own (build-wasm.sh): look for
   * `<name>.split.json` beside its module (none: one module). */
  split?: boolean;
  /** Two fingers scroll with the arrow keys, at `perFrame` game pixels a frame held
   * (MessageQueue.scrollKeys), instead of by holding the cursor on the screen's edge. */
  scrollKeys?: { perFrame: [number, number] };
  /** Two fingers move the program's view directly (MessageQueue.scrollView; the program needs a
   * hook that takes host::Message::ViewScroll, e.g. winapi starcraft.rs). */
  scrollView?: boolean;
  /** A Direct3D 9 program: it renders with WebGPU where there is a device (`?d3d9=gl|webgpu`). */
  d3d9?: boolean;
  /** The Direct3D 9 backend it starts on without `?d3d9=` (default WebGPU; WebGL 2 stays the
   * fallback either way): d3d9backend.ts. */
  d3d9Backend?: D3d9Backend;
  /** It doesn't run properly without WebGPU: where the browser has no WebGPU device, the page says
   * so before downloading anything, with a link to try anyway (`?gpucheck=0`; `?gpucheck=1` checks for any program). */
  needsWebGPU?: boolean;
  /** The on-screen touch controls, for a program without an entry in touchui.ts LAYOUTS (a build
   * made outside this repository ships its own in program.json). */
  touch?: TouchLayout;
  /** A program that renders only with WebGPU (the OpenGL compatibility front end, winapi gl/):
   * the device is made before it starts, as for `d3d9`; without one it can't draw. */
  webgpu?: boolean;
};
/** A program's file tree: its files under DATA_BASE<tree>/, listed in INDEX_BASE<tree>-index.json
 * (config.ts; the dev server serves both from public/). */
const tree = (name: string, discard?: string[]) => ({
  index: `${INDEX_BASE}${name}-index.json`,
  base: `${DATA_BASE}${name}`,
  first: `${INDEX_BASE}${name}-first.json`,
  ...(discard ? { discard } : {}),
});
const PROGRAMS = new Map<string, Program>([
  // Deus Ex (deusex-web): the game files are served from public/dx, listed in dx-index.json,
  // and read when the game opens them (see Host.read_file). Never in a hosted build.
  ...(HOSTED ? [] : [["dxp_prog", {
    // The game creates Running.ini at start and deletes it when it exits. Closing the tab
    // leaves it, and the next start would open the safe-mode wizard #104 (a real modal dialog
    // since dlgreal; deusex-web issue 1692), as the hosted demo's dxd_prog and UT's discard it.
    files: tree("dx", ["System/Running.ini"]),
    memory: [320, 1024],
    env: [
      ["THESEUS_CMDLINE", '"C:\\System\\DXLaunch.exe" INI=DeusExGL.ini'],
      ["THESEUS_ENV_DXL_LOG_STDERR", "1"],
      // Deus Ex doubles cursor steps over 2 pixels: user32 drives its cursor in steps of 2.
      ["THESEUS_CURSOR_STEP", "2"],
    ],
  }] as [string, Program]]),
  // Red Alert for Windows 95 (deusex-web/ra): the C:\ tree (game in C:\WESTWOOD\REDALERT, the
  // Allied disc's files in C:\CD1, which is drive D:) served from public/ra, listed in
  // ra-index.json.
  ...(SHIP_RA ? [["rap_prog", {
    title: "Command & Conquer: Red Alert",
    files: tree("ra"),
    // A 128 MB guest (build-wasm.sh): the module's minimum is about 132 MB.
    memory: [160, 512],
    // Dragging draws the selection box; moving the cursor alone does nothing in Red Alert.
    dragPresses: true,
    // Two fingers scroll the map (the cursor on the screen's edge) instead of sending Escape.
    twoFingerScroll: true,
    env: [
      ["THESEUS_CMDLINE", "C:\\WESTWOOD\\REDALERT\\RA95.EXE"],
      ["THESEUS_CDROM", "D,CD1,CD1"],
    ],
  }] as [string, Program]] : []),
  // Unreal Tournament (deusex-web/ut99, GOTY CD version 432): the C:\ tree served from
  // public/ut99, listed in ut99-index.json. The game's log is mirrored to the page's log.
  ...(SHIP_UT ? [["utp_prog", {
    title: "Unreal Tournament",
    // The game creates Running.ini at start and deletes it when it exits. Closing the tab
    // leaves it, and the next start would open the safe-mode wizard (a modal dialog).
    files: tree("ut99", ["System/Running.ini"]),
    memory: [320, 1024],
    env: [
      ["THESEUS_CMDLINE", "C:\\System\\UnrealTournament.exe"],
      ["THESEUS_ECHO_FILE", "UnrealTournament.log"],
    ],
  }] as [string, Program]] : []),
  // Duke Nukem 3D shareware 1.3D (deusex-web/duke3d): DOS/4GW, translated whole; C:\ is
  // public/duke (the 17 files of 3dduke13.zip's DN3DSW13.SHR and a DUKE3D.CFG), listed in
  // duke-index.json. The guest is 64 MB (build-wasm.sh).
  ...(SHIP_DUKE ? [["duk_prog", {
    title: "Duke Nukem 3D (shareware)",
    files: tree("duke"),
    memory: [96, 256],
    env: [["THESEUS_CWD", "DUKE3D"]],
  }] as [string, Program]] : []),
  // The Curse of Monkey Island demo (deusex-web comidemo): C:\Curse_demo is public/comidemo (the
  // demo's files less DIRECTX), listed in comidemo-index.json. Never in a hosted build yet.
  ...(HOSTED ? [] : [["comi_prog", {
    title: "The Curse of Monkey Island (demo)",
    files: tree("comidemo"),
    // A 128 MB guest (build-wasm.sh; its guest top is 65 MB): the module's minimum is about 133 MB.
    memory: [160, 512],
    env: [
      ["THESEUS_CMDLINE", "C:\\Curse_demo\\COMI.EXE"],
      ["THESEUS_CWD", "C:\\Curse_demo"],
    ],
  }] as [string, Program]]),
  // Oddworld: Abe's Oddysee demo (deusex-web abedemo): C:\abeodd is public/abedemo's abeodd\ (the
  // demo's files as unpacked), listed in abedemo-index.json. Never in a hosted build yet (its licence
  // decision is pending). THESEUS_CLASS_WINDOWS: the engine subclasses its window (the catalog's run
  // env for the alive engine, deusex-web issue 1605); without it the game exits at VGA_DisplaySet.
  ...(HOSTED ? [] : [["abe_prog", {
    title: "Oddworld: Abe's Oddysee (demo)",
    files: tree("abedemo"),
    // A 128 MB guest (build-wasm.sh; its guest top is 50 MB into the first level).
    memory: [160, 512],
    env: [
      ["THESEUS_CMDLINE", "C:\\abeodd\\AbeDemo.exe"],
      ["THESEUS_CWD", "C:\\abeodd"],
      ["THESEUS_CLASS_WINDOWS", "1"],
    ],
  }] as [string, Program]]),
  // Oddworld: Abe's Exoddus demo (deusex-web exoddusdemo), the same engine: C:\exoddus is
  // public/exoddusdemo's exoddus\ (the cab's files plus the CD-resident movies vision.ddv,
  // v1a4s01.ddv and prophecy.ddv, as exoddusdemo/exo_iter.sh lays out its native runs), listed in
  // exoddusdemo-index.json. The install key's Movie Path (the only value the exe reads) comes from
  // registry.txt there. Never in a hosted build yet (its licence decision is pending).
  ...(HOSTED ? [] : [["exo_prog", {
    title: "Oddworld: Abe's Exoddus (demo)",
    files: tree("exoddusdemo"),
    memory: [160, 512],
    env: [
      ["THESEUS_CMDLINE", "C:\\exoddus\\Exoddus.exe"],
      ["THESEUS_CWD", "C:\\exoddus"],
      ["THESEUS_REGISTRY", "C:\\exoddus\\registry.txt"],
      ["THESEUS_CLASS_WINDOWS", "1"],
    ],
  }] as [string, Program]]),
  // The translated DOS demos (deusex-web demosweb/: demos.sh, stage.sh): each one's C:\ is
  // public/<game> (the demo's files as its native run tree has them), listed in <game>-index.json.
  // A 64 MB guest each (build-wasm.sh), as Duke. Dev server only: their licences aren't checked
  // for hosting.
  ...(HOSTED ? [] : ([
    // Sam draws its cursor from the motion counters (int 33h 000Bh): a finger landing stages
    // them (dos/src/flat/hw.rs counter_cursor). Off for every other program: Duke and Shadow
    // Warrior turn by 000Bh, so a click must not move them.
    ["sam_prog", "samdemo", "Sam & Max Hit the Road (demo)", [["THESEUS_DOS_COUNTER_CURSOR", "1"]]],
    ["ihnm_prog", "ihnmdemo", "I Have No Mouth, and I Must Scream (demo)", [["THESEUS_CWD", "SCREAM"]]],
    ["sw_prog", "swdemo", "Shadow Warrior (shareware)", []],
    // The command tail its native runs use (deusex-web foademo).
    ["foa_prog", "foademo", "Indiana Jones and the Fate of Atlantis (demo)", [["THESEUS_CMDLINE", " s"], ["THESEUS_DOS_COUNTER_CURSOR", "1"]]],
    // -f skips the refresh-rate test (deusex-web issue 1542).
    ["ewj_prog", "ewjdemo", "Earthworm Jim (demo)", [["THESEUS_CWD", "EWJ"], ["THESEUS_CMDLINE", "-f"]]],
    ["xcm_prog", "xcomdemo", "X-COM: UFO Defense (demo)", [["THESEUS_CWD", "XCOMDEMO"], ["THESEUS_CMDLINE", '"1"']]],
    ["gk1_prog", "gk1demo", "Gabriel Knight: Sins of the Fathers (demo)", []],
    ["ssk_prog", "sshockdemo", "System Shock (demo)", [["THESEUS_CWD", "SHOKTEMP"]]],
  ] as [string, string, string, [string, string][]][]).map(([prog, dir, title, env]) =>
    // X-COM's right button turns a soldier: on touch, a finger held still right-clicks where it
    // lifts; two fingers scroll the battlescape (the cursor on its edge).
    [prog, { title, files: tree(dir), memory: [96, 256], env, ...(prog === "xcm_prog" ? { holdRight: "lift", twoFingerScroll: true } : {}) }] as [string, Program])),
  // Hitman: Blood Money (deusex-web/hitmanbm): the C:\ tree (game in C:\HitmanBloodMoney, with
  // the effect store theseus-fx\ and registry.txt beside it) served from public/hbm, listed in
  // hbm-index.json. Private: the user's own copy, never in a hosted build.
  ...(HOSTED ? [] : [["hbm_prog", {
    files: tree("hbm"),
    // The mission scripts' DLLs (51 MB of the 93 MB of code) are modules of their own, each
    // loaded with its mission (web/wasm_split.py).
    split: true,
    d3d9: true,
    // A 768 MB guest (build-wasm.sh): the highest guest top seen is 643 MB (M00 on the web). The
    // whole memory peaked at 933 MB (M00, M01: the guest, ~20 MB of static data and the host's
    // heap, of which the 32 MB file block cache). The maximum is what JavaScriptCore reserves
    // (no fast memory): 1 GB, not 2, leaves room for other tabs in iOS's 16 GB cage.
    memory: [832, 1024],
    env: [
      ["THESEUS_CMDLINE", "C:\\HitmanBloodMoney\\HitmanBloodMoney.exe"],
      ["THESEUS_CWD", "C:\\HitmanBloodMoney"],
      ["THESEUS_REGISTRY", "C:\\HitmanBloodMoney\\registry.txt"],
    ],
  }] as [string, Program]]),
  // Halo: Combat Evolved Trial (deusex-web/halo): C:\ is public/halo, the trial's files
  // unmodified in C:\HaloTrial plus config (registry.txt: the installer's EXE Path and FIRSTRUN,
  // which skips the trial's EULA dialog), listed in halo-index.json. Private for now: a hosted
  // build would take tree("halo") as it is, behind a SHIP_HALO flag (config.ts) in place of
  // HOSTED here, and would have to show the trial's EULA (Eula.rtf) itself.
  ...(HOSTED ? [] : [["halo_prog", {
    title: "Halo: Combat Evolved Trial",
    files: tree("halo"),
    d3d9: true,
    // A 512 MB guest with the address fold (build-wasm.sh): the game state's fixed 0x4BAD0000-
    // 0x4D610000 folds into it. The maximum is what JavaScriptCore reserves. (HALO_GUEST=1280m
    // builds a 1280 MB guest instead: then [1344, 1536].)
    memory: [576, 1024],
    // Its menus are tapped (touchui.ts): the cursor it draws from DirectInput's motion is warped
    // under the finger, through its acceleration (THESEUS_DINPUT_ACCEL, user32 cursor_to).
    tapSelect: true,
    env: [
      ["THESEUS_DINPUT_ACCEL", "0.05"],
      ["THESEUS_CMDLINE", "C:\\HaloTrial\\halo.exe -window -novideo"],
      ["THESEUS_CWD", "C:\\HaloTrial"],
      ["THESEUS_REGISTRY", "C:\\HaloTrial\\registry.txt"],
    ],
  }] as [string, Program]]),
  // The Crysis single-player demo (deusex-web/crysis; CryEngine 2 on Direct3D 9): C:\ is
  // public/crysis (crysis/web_tree.sh: the demo's files in C:\Crysis, the shader store
  // theseus-fx and the player's profile and shader cache under C:\Users\Player), listed in
  // crysis-index.json. Private: the user's own copy; in a hosted build only behind SHIP_CRYSIS (a
  // local/LAN preview build, publish/build.py; never the live site).
  ...(SHIP_CRYSIS ? [["cry_prog", {
    title: "Crysis (SP demo)",
    files: tree("crysis"),
    d3d9: true,
    // A 1280 MB guest (build-wasm.sh): the module's minimum is 1327 MB. In the island level the
    // wasm memory reached 1451 MB after 600 s (deusex-web traces/crystc-NOTES.md, web2); its
    // growth over a long play isn't known yet, so the maximum leaves room past Halo's 1536.
    memory: [1344, 2048],
    env: [
      ["THESEUS_CMDLINE", "C:\\Crysis\\Bin32\\Crysis.exe -dx9 -DEVMODE +map island"],
      ["THESEUS_CWD", "C:\\Crysis\\Bin32"],
      // The environment of the native runs (deusex-web traces/crystc-NOTES.md, run 7 and on).
      ["THESEUS_THREADS", "parallel"],
      ["THESEUS_NET", "null"],
      // HLSL compiled offline (tools/shadercap): no compiler runs in the page.
      ["THESEUS_FX_STORE", "C:\\Crysis\\theseus-fx"],
    ],
  }] as [string, Program]] : []),
  // The Prey PC demo (deusex-web/prey; id Tech 4): the C:\ tree (the demo in C:\Prey: prey.exe
  // and base\demo00.pk4, as prey/extract.sh leaves them) served from public/prey, listed in
  // prey-index.json. OpenGL through the compatibility front end on WebGPU. Private: the user's own
  // copy (the demo's licence forbids redistribution), never in a hosted build.
  ...(HOSTED ? [] : [["prey_prog", {
    title: "Prey (demo)",
    files: tree("prey"),
    webgpu: true,
    // Its GL front end runs on the WebGPU layer: without a device nothing is drawn.
    needsWebGPU: true,
    memory: [832, 1024],
    env: [
      ["THESEUS_CMDLINE", "C:\\Prey\\prey.exe +set fs_basepath C:\\Prey"],
      ["THESEUS_CWD", "C:\\Prey"],
      ["THESEUS_WNDCLASS", "ex"],
    ],
  }] as [string, Program]]),
  // The StarCraft shareware demo (deusex-web/starcraft): the C:\ tree (the demo installed in
  // C:\StarCraft by starcraft/install.sh: the installer's files unchanged, plus patch_rt.mpq with
  // what its installer adds to StardatED.mpq, and registry.txt) served from public/sc, listed in
  // sc-index.json. A hosted build has it with SHIP_SC (config.ts): the shareware's licence allows
  // non-commercial distribution of the demo.
  ...(SHIP_SC ? [["sc_prog", {
    title: "StarCraft (demo)",
    files: tree("sc"),
    // A 128 MB guest (build-wasm.sh): its guest top is 82 MB in the first mission (native).
    memory: [160, 512],
    // As Red Alert: a drag draws the selection box, and two fingers scroll the map. A tap
    // left-clicks (selects), a finger held still right-clicks (the unit's command there).
    dragPresses: true,
    holdRight: "now",
    twoFingerScroll: true,
    // Its arrow keys scroll the map by a step each frame it presents: about 4.4 game pixels
    // across and 2.5 down on average (measured natively and in Chrome at 100-118 fps; in
    // milliseconds it depends on the frame rate).
    scrollKeys: { perFrame: [4.4, 2.5] },
    // Better: two fingers move its view directly (winapi starcraft.rs), smoothly; the arrow keys
    // above are the fallback for a build without that hook.
    scrollView: true,
    env: [
      ["THESEUS_CMDLINE", "C:\\StarCraft\\Starcraft.exe"],
      ["THESEUS_CWD", "C:\\StarCraft"],
      ["THESEUS_REGISTRY", "C:\\StarCraft\\registry.txt"],
      // Storm compiles its blitters into heap memory at run time: the interpreter runs them.
      ["THESEUS_INTERP_HEAP", "1"],
      // StarCraft hides the system cursor and centers it once, but draws its own at each
      // WM_MOUSEMOVE's position (user32 would take it for relative motion).
      ["THESEUS_CURSOR_ABSOLUTE", "1"],
      // Safari's worker stack overflowed at 151 nested translated calls (Smacker's menu movie
      // playback), below the web default of 200: unwind to the trampoline sooner.
      ["THESEUS_MAX_DEPTH", "96"],
      // It presents a frame every pass of its loop (~117 a second): one per display refresh.
      ["THESEUS_PACE_2D", "1"],
    ],
  }] as [string, Program]] : []),
  // Test programs, for the dev server.
  ...(HOSTED ? [] : [
    ...["mine", "basicdd", "winapi", "bench", "benchfn", "benchfnt", "pathsf", "threadsf"].map((n): [string, Program] => [n, {}]),
    // OpenArena 0.8.8 on ioquake3's official Windows x86-64 build (deusex-web x64/oa, rung 4):
    // C:\ is public/oa (game-oa/web: the exe, the renderer DLL, baseoa's pk3s), listed in
    // oa-index.json. Silent, no network, QVMs interpreted, the opengl1 renderer.
    ["oa_prog", {
      files: { index: "/oa-index.json", base: "/oa" },
      env: [
        ["THESEUS_CMDLINE", '"C:\\ioquake3.x86_64.exe" +set fs_basepath C:\\ +set fs_homepath C:\\home ' +
          "+set com_basegame baseoa +set s_initsound 0 +set cl_renderer opengl1 +set r_fullscreen 0 " +
          "+set r_mode -1 +set r_customwidth 800 +set r_customheight 600 +set vm_game 1 +set vm_cgame 1 " +
          "+set vm_ui 1 +set net_enabled 0"],
      ],
    }] as [string, Program],
    // OpenGL 4.6 core-profile test (win32/tests/gl4test).
    // Out-of-tree builtin modules' test (win32/tests/exthello; built only where they're configured).
    // 64-bit (x86-64) test programs, deusex-web x64/tests.
    // 32-bit SSE3/CMOV test (sse64.c for i686), translated with tc --sse.
    ...["gl4_prog", "exthello_prog", "hello64", "bench64", "paths64", "sse64", "sse32"].map((n): [string, Program] => [n, {}]),
  ]),
]);

/** The WebGL 2 extensions that matter to the programs (compressed texture formats, float
 * targets), from a throwaway context, and the GPU's name; undefined without WebGL 2. */
function probeWebGL(): { renderer: string; extensions: string[]; compressed: Record<string, boolean> } | undefined {
  try {
    const gl = document.createElement("canvas").getContext("webgl2");
    if (!gl) return undefined;
    const all = gl.getSupportedExtensions() ?? [];
    const extensions = all.filter((e) => /compressed_texture|color_buffer_float|float_blend|texture_float_linear/.test(e));
    const has = (e: string) => all.includes(e);
    const debug = gl.getExtension("WEBGL_debug_renderer_info");
    const renderer = String(debug ? gl.getParameter(debug.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER));
    const compressed = {
      s3tc: has("WEBGL_compressed_texture_s3tc"), s3tc_srgb: has("WEBGL_compressed_texture_s3tc_srgb"),
      astc: has("WEBGL_compressed_texture_astc"), etc: has("WEBGL_compressed_texture_etc"),
      etc1: has("WEBGL_compressed_texture_etc1"), bptc: has("EXT_texture_compression_bptc"),
      rgtc: has("EXT_texture_compression_rgtc"), pvrtc: has("WEBGL_compressed_texture_pvrtc"),
    };
    gl.getExtension("WEBGL_lose_context")?.loseContext();
    return { renderer, extensions, compressed };
  } catch (e) {
    console.log(`WebGL probe: ${e}`);
    return undefined;
  }
}

/** A hosted build's start screen for `program`: waits for the tap that starts it, then shows the
 * download (the total from its `first` file, if there is one). */
/** The page for a program that needs WebGPU, in a browser that has none (`Program.needsWebGPU`). */
function showNeedsWebGPU(title: string, params: URLSearchParams) {
  document.title = title;
  const anyway = new URLSearchParams(params);
  anyway.set("gpucheck", "0");
  const has = "gpu" in navigator;
  const box = document.createElement("div");
  box.style.cssText = "font:18px/1.5 system-ui,sans-serif;color:#ddd;background:#111;min-height:100vh;padding:2em;box-sizing:border-box";
  const h = document.createElement("h1");
  h.style.cssText = "font-size:1.4em;margin:0 0 .8em";
  h.textContent = `${title} needs WebGPU`;
  const p = document.createElement("p");
  p.textContent = has
    ? "This browser has WebGPU, but it couldn't get a GPU device (it may be turned off, or the GPU isn't supported)."
    : "This browser doesn't offer WebGPU. It works in current Chrome and Edge (desktop and Android), Safari on iPad, iPhone and Mac (version 26 and later), and Firefox on Windows.";
  const p2 = document.createElement("p");
  const a = document.createElement("a");
  a.href = `?${anyway.toString()}`;
  a.style.color = "#8cf";
  a.textContent = "Try anyway";
  p2.append(a, " (it may not render correctly, or may be too slow to play).");
  box.append(h, p, p2);
  document.body.replaceChildren(box);
}

async function startScreen(program: Program): Promise<StartScreen> {
  const title = program.title ?? "";
  document.title = title;
  const screen = new StartScreen(title);
  let total: number | undefined;
  let wasm: number | undefined;
  try {
    const first = await (await fetch(program.files!.first!, { cache: "no-cache" })).json();
    total = first.wasm + first.files;
    wasm = first.wasm;
  } catch {
    // Unknown: the bar shows the bytes alone.
  }
  const mb = total ? `about ${Math.round(total / 2 ** 20)} MB` : "the game's files";
  await screen.tap(`The first start downloads ${mb}; the browser keeps them for the next time.`,
    "The rest of the game downloads in the background while you play.");
  diag("tap", { total });
  screen.downloading(total, wasm);
  return screen;
}

/** A program's wasm memory unless it says (Program.memory): the default 1 GB guest memory
 * (runtime/src/memory.rs) and the module's static data, and all of wasm32 as the maximum. */
const DEFAULT_MEMORY: [number, number] = [1088, 4096];

async function main() {
  installDiag("page");
  // Offline play and cross-origin isolation (offline.ts); false: the page reloads to get them.
  if (!(await registerServiceWorker())) return;
  // Full screen from the first tap (fullscreen.ts): set up before anything waits for one.
  setupFullscreen();
  // Not isolated after the service worker's one reload (offline.ts): say why, not loop.
  const problem = isolationProblem();
  if (!window.SharedArrayBuffer || (HOSTED && problem)) {
    document.body.innerText = problem ?? "SharedArrayBuffer is not supported; possibly try reloading";
    diag("not isolated", { problem });
    return;
  }

  const params = new URLSearchParams(window.location.search);
  // Before anything can fail, so the failure is reported.
  // The dev server's ?telemetry; a hosted build's with a telemetry server (config.ts TELEMETRY_URL),
  // unless the visitor opted out: held until the start screen's tap, whose notice can turn it off.
  // A random fraction of hosted sessions also send frame statistics and the log (or ?telemetry, in
  // a browser whose visitor allowed it with the notice's control: telemetrySampled).
  const telemetry = !HOSTED && params.has("telemetry")
    ? new Telemetry("./__telemetry")
    : HOSTED && TELEMETRY_URL && telemetryAllowed(params)
      ? new Telemetry(TELEMETRY_URL, { hosted: true, sampled: telemetrySampled(params, TELEMETRY_FRAMES), start: { build: BUILD } })
      : undefined;

  if (!HOSTED && !params.has("exe")) {
    // No program named (a bookmark or home-screen icon of the bare page): a list of the games
    // instead of the old default, Minesweeper, which the dev server's exe/ may not have.
    // (A hosted build goes back to its landing page instead, below.)
    const games: [string, string][] = [["rap_prog", "Red Alert"], ["utp_prog", "Unreal Tournament"], ["dxp_prog", "Deus Ex"], ["duk_prog", "Duke Nukem 3D (shareware)"], ["hbm_prog", "Hitman: Blood Money"], ["halo_prog", "Halo: Combat Evolved Trial"], ["cry_prog", "Crysis (SP demo)"], ["sc_prog", "StarCraft (demo)"]];
    const keep = params.toString();
    document.body.innerHTML =
      `<div style="font:20px system-ui;padding:2em;color:#ddd;background:#111;min-height:100vh">` +
      games.map(([exe, title]) => `<p><a style="color:#8cf" href="?exe=${exe}${keep ? `&${keep}` : ""}">${title}</a></p>`).join("") +
      `</div>`;
    return;
  }
  const name = params.get("exe") ?? "";
  setMouseProgram(name);
  // Not in a hosted build: only its own programs.
  const program = PROGRAMS.get(name) ?? (HOSTED ? undefined : await externalProgram(name));
  // A hosted build starts with a tap (start.ts), then shows the download until the first frame.
  if (HOSTED && (!program || !GAMES.includes(name))) {
    window.location.replace("./");
    return;
  }
  // The event beacon (beacon.ts; a build with EVENTS_URL): page_view now, then how far the visit
  // gets, with the telemetry's opt-out. Whether the game's files are here already, for its play.
  const beacon = HOSTED && EVENTS_URL ? hostedBeacon(EVENTS_URL, "play", name, params) : undefined;
  const returning = beacon ? hasGameFiles(name) : undefined;
  // Why there is no WebGPU device, to the console and telemetry.
  const gpuLog = (t: string) => {
    console.warn(t);
    telemetry?.sample({ kind: "webgpu", text: t });
  };
  // Unhandled promise rejections as telemetry, by signature (gpuloss.ts).
  watchRejections((sample) => telemetry?.sample(sample as any));
  setGpuTelemetry((sample) => telemetry?.sample(sample as any));
  // Before the start screen and any download: a program that needs WebGPU, in a browser without it.
  let gpu: Awaited<ReturnType<typeof requestGpu>> | undefined;
  let gpuAsked = false;
  // `?gpucheck=1` checks for any program (a test of this page); `?gpucheck=0` skips it.
  if (program && params.get("gpucheck") !== "0" && (program.needsWebGPU || params.get("gpucheck") === "1")) {
    gpu = await requestGpu(gpuLog);
    gpuAsked = true;
    if (!gpu) {
      telemetry?.sample({ kind: "gpucheck", result: "no-webgpu" });
      diag("no webgpu", {});
      showNeedsWebGPU(program.title ?? name, params);
      return;
    }
  }
  // The start screen's line about telemetry, with its opt-out link.
  let notice: HTMLElement | undefined;
  if (HOSTED && (TELEMETRY_URL || EVENTS_URL)) startScreenHooks.push((screen) => (notice = telemetryNotice(screen, telemetry, TELEMETRY_FRAMES, COVERAGE_GAMES.includes(name) ? COVERAGE_PERCENT : 0, EVENTS_URL ? (beacon?.sending ? "on" : "off") : "", !!TELEMETRY_URL)));
  const start = HOSTED && program ? await startScreen(program) : undefined;
  notice?.remove();
  if (beacon && start) {
    beacon.bytes = () => start.received;
    start.onDone = () => beacon.ready();
    start.onFailed = () => beacon.failed();
    beacon.play(await returning!);
  }
  // The coverage variant of the program, for some of the visitors who send telemetry (coverage.ts).
  if (telemetry?.enabled && COVERAGE_GAMES.includes(name) && pickCoverage(params, COVERAGE_PERCENT, linkAllowed(params))) setVariant("cov");
  telemetry?.release(exeVariant() ? { variant: exeVariant(), covBuild: COVERAGE_BUILD } : {});
  load.started();
  // In wasm pages of 64 KB. JavaScriptCore counts a memory's size (initial, then as it grows)
  // against a limit per process, and reserves address space for the maximum when it can't use a
  // 4 GB "fast memory" (at most 3 per process on iOS): NOTES.md "Memory footprint".
  const [initialMB, maximumMB] = program?.memory ?? DEFAULT_MEMORY;
  const memorySize = { initial: initialMB * 16, maximum: maximumMB * 16 };
  let memory: WebAssembly.Memory;
  try {
    memory = new WebAssembly.Memory({ ...memorySize, shared: true });
  } catch (e) {
    // Seen on an iPad with two games open, reloading one: each held over a gigabyte (1 GB of guest
    // memory each until December 2026), and the page being replaced still held its own.
    telemetry?.error(`memory: ${e}`, memorySize);
    diag("memory failed", { error: String(e), ...memorySize });
    document.body.innerText = `Not enough memory for the game (${e}). Close other tabs running games, then reload.`;
    return;
  }
  telemetry?.memory(memory);
  // Test harnesses read its size: it only grows, so that's the peak so far.
  (globalThis as any).wasmMemory = memory;

  const host = new Host(memory);
  if (start) {
    host.onProgress = (bytes) => start.wasmBytes(bytes);
    // The worker's module compiled and instantiated (worker.ts): "Starting game…".
    host.onMark = (name) => {
      if (name === "wasm-ready") start.instantiated();
    };
    host.firstFrame = () => {
      diag("first frame");
      start.frame();
      beacon?.firstFrame();
    };
    host.onWorkerError = (json) => start.workerFailed(json);
  }
  host.pause = new Pause((text) => host.console_write(text + "\n"));
  host.pause.onChange = (paused) => host.messageQueue.nudge(paused);
  // For test harnesses: the worker's last call to the page.
  (globalThis as any).hostLastCall = () => ({ ...host.lastCall, agoMs: Math.round(performance.now() - host.lastCall.at) });
  const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
  worker.onmessage = (e) => host.onMessage(e);
  // The game stopped by an error (a trap, a panic): the worker's own console isn't the page's.
  diag("memory", { mb: memory.buffer.byteLength >> 20 });
  worker.onerror = (e) => {
    diag("worker.onerror", { msg: e.message, at: `${e.filename}:${e.lineno}` });
    host.endThreads();
    showEnded(false, `worker: ${e.message}`);
    console.error(`worker: ${e.message}`);
    telemetry?.error(`worker: ${e.message}`, { at: `${e.filename}:${e.lineno}` });
  };

  // ?log: the program's log over a full-screen game (index.html).
  if (params.has("log")) document.body.classList.add("log");
  host.telemetry = telemetry;
  if (telemetry) {
    telemetry.heartbeat = () => host.heartbeat?.() ?? 0;
    host.onThreadSlots = (buffer, addr, slots) => telemetry.threads(buffer, addr, slots);
    telemetry.stall = () => {
      const { func, at, waiting } = host.lastCall;
      // (Paused by the page's menu: not a stall of the game's own.)
      const threads = host.threadCalls?.();
      // The file worker's counts (a read waiting on a fetch shows as inflight).
      const fs = (globalThis as any).fileStats;
      const files = fs ? { inflight: fs.inflight, reads: fs.reads, fetched: fs.fetched } : undefined;
      const messages = host.messageLog?.();
      return { lastCall: func, lastCallAgoMs: Math.round(performance.now() - at), waiting, ...(threads ? { threads } : {}), ...(messages ? { messages } : {}), ...(files ? { files } : {}), ...(host.pause?.paused ? { paused: true } : {}) };
    };
  }
  // ?remote: commands from the dev server (remote.ts), for testing on a device like an iPad.
  // Never in a hosted build: HOSTED is a build-time constant, and the hosted bundle doesn't carry
  // remote.ts at all (it can drive the program and read its memory; hosted_gate_test.mjs).
  if (!HOSTED && params.has("remote")) new Remote(host, "./__remote");
  // Safari ignores user-scalable=no: a pinch or double tap can still zoom the page and leave
  // part of the game off screen. Its own gesture events can be cancelled.
  for (const type of ["gesturestart", "gesturechange", "dblclick"]) {
    document.addEventListener(type, (e) => e.preventDefault(), { passive: false });
  }
  host.testRun = new TestRun(memory, name, telemetry);
  // The coverage variant posts the blocks it ran (coverage.ts), and right after a failure.
  if (exeVariant() === "cov" && telemetry) {
    const upload = new CoverageUpload(new URL("coverage", new URL(TELEMETRY_URL, location.href)).href, telemetry.session, COVERAGE_BUILD, name, () => host.testRun?.coverage());
    telemetry.onFail = () => void upload.upload();
  }
  if (!program) {
    document.body.innerText = `no such program ${name}`;
    return;
  }
  host.wakeLock = new WakeLock((text, sample) => {
    console.info(text);
    if (sample) telemetry?.sample(sample);
  });
  new Gamepads(layoutFor(name), host.messageQueue);
  host.messageQueue.dragPresses = program.dragPresses ?? false;
  host.messageQueue.tapSelect = program.tapSelect ?? false;
  host.messageQueue.twoFingerScroll = program.twoFingerScroll ?? false;
  host.messageQueue.scrollKeys = program.scrollKeys;
  host.messageQueue.scrollView = program.scrollView ?? false;
  host.messageQueue.framesPresented = () => host.renderStats.frames;
  const holdRight = program.holdRight === "now" || program.holdRight === "lift" ? program.holdRight : program.holdOrders ? "lift" : undefined;
  // The player may choose the other (⋯ menu: Hold to right-click), at once, for this program.
  if (holdRight) {
    const choose = () => (host.messageQueue.holdRight = holdRightChoice(name, holdRight));
    choose();
    onTouchSettings(choose);
  }
  const touchLayout = touchLayoutFor(name) ?? (Array.isArray(program.touch?.buttons) ? program.touch : undefined);
  host.messageQueue.touchHud = touchLayout?.hud;
  const touchControls = touchLayout && new TouchControls(touchLayout, host.messageQueue);
  // Pausing (the ⋯ menu, a hidden page) lets go of what the controls hold, so nothing stays down.
  host.pause.onChange = (paused) => {
    host.messageQueue.nudge(paused);
    if (paused) touchControls?.release();
  };

  // The program's variables, then the page's, in one spelling (envname.ts: UTSUSHI_X as THESEUS_X).
  const env = (program.env ?? []).map(([k, v]): [string, string] => [envKey(k), v]);
  // Direct3D 9 programs render with WebGPU where the browser has it (?d3d9=gl: WebGL 2). The device
  // is made now: the worker records commands without asking the page. With it, the WebGL probe below
  // is skipped (no throwaway context; in headless Chrome a failed WebGL context restarted the GPU
  // process, which lost the device).
  // A device made at the check above, before the start tap, may have been lost meanwhile (a GPU
  // process restart, the tab in the background): asked for again (d3d9 falls back to WebGL 2
  // without one).
  if (gpu?.lost) {
    gpuLog("WebGPU: the device made at the start was lost: asking again");
    gpu = await requestGpu(gpuLog);
  }
  if (program.webgpu) {
    if (!gpuAsked) gpu = await requestGpu((t) => console.warn(t));
    gpuAsked = true;
    // A device that doesn't draw, or none where the browser has WebGPU (3D blocked for the site
    // after GPU crashes): a message, not a white canvas (gpuloss.ts).
    const checked = gpu ? await verifyWebGpu(gpu.device) : { ok: !(navigator as any).gpu, why: "no WebGPU adapter" };
    if (!checked.ok) return showGpuBlocked(checked.why);
    if (gpu) {
      host.gpuDevice = gpu.device;
      env.push(["THESEUS_WEBGPU_FEATURES", gpu.features.join(",")]);
      // Lost: a reload (no Direct3D 9 device to rebuild in place), which checks again.
      host.watchGpu(gpu.device, gpu.features, gpuLog);
    }
    console.log(`OpenGL on WebGPU: ${gpu ? `${gpu.adapter}; features: ${gpu.features.join(", ") || "none"}` : "no WebGPU device: nothing will be drawn"}`);
    telemetry?.sample({ kind: "gl", backend: gpu ? "webgpu" : "none", adapter: gpu?.adapter, features: gpu?.features });
  }
  if (program.d3d9) {
    const want = d3d9Backend(params, name, program, D3D9_BACKENDS);
    if (want !== "webgpu") gpu = undefined;
    else if (!gpuAsked) gpu = await requestGpu(gpuLog);
    // Each backend checked before it's declared ready (gpuloss.ts: Chrome may have turned 3D off
    // for the site after GPU crashes); with neither, a message, not a white canvas.
    const checked = gpu && (await verifyWebGpu(gpu.device));
    if (gpu && checked && !checked.ok) {
      gpuLog(`WebGPU: the device doesn't draw (${checked.why}): WebGL 2 instead`);
      gpu = undefined;
    }
    if (gpu) {
      host.gpuDevice = gpu.device;
      env.push(["THESEUS_D3D9_BACKEND", "webgpu"], ["THESEUS_WEBGPU_FEATURES", gpu.features.join(",")]);
      host.watchGpu(gpu.device, gpu.features, gpuLog);
    } else {
      const gl = verifyWebGL();
      if (!gl.ok) return showGpuBlocked(gl.why, (sample) => telemetry?.sample(sample as any));
      env.push(["THESEUS_D3D9_BACKEND", "gl"]);
    }
    console.log(`d3d9: ${gpu ? `WebGPU (${gpu.adapter}; features: ${gpu.features.join(", ") || "none"})` : "WebGL 2"}`);
    telemetry?.sample({ kind: "d3d9", backend: gpu ? "webgpu" : "gl", adapter: gpu?.adapter, features: gpu?.features });
  }
  // The wasm memory's initial size in bytes: a program built with runtime guest-dynamic sizes its
  // guest from it (runtime memory.rs init_guest_size); others ignore it.
  env.push(["THESEUS_WASM_INITIAL", String(memorySize.initial * 65536)]);
  // What this browser's WebGL offers (the worker records GL without asking the page, so it's told
  // up front: THESEUS_WEBGL_EXT; d3d9 uploads DXT textures as they are with S3TC). Logged and
  // sent to telemetry, so a run on a device says which compressed formats it has.
  const webglInfo = host.gpuDevice ? undefined : probeWebGL();
  if (webglInfo) {
    env.push(["THESEUS_WEBGL_EXT", webglInfo.extensions.join(",")]);
    console.log(`WebGL: ${webglInfo.renderer}; compressed textures: ${Object.entries(webglInfo.compressed).map(([k, v]) => `${k} ${v ? "yes" : "no"}`).join(", ")}`);
    telemetry?.sample({ kind: "webgl", renderer: webglInfo.renderer, ...webglInfo.compressed });
  }
  // ?res=k|native|auto: draw OpenGL at k times the program's resolution, sharper on a high-DPI
  // screen (renderscale.ts: the default is automatic on iPads, 1× elsewhere). The game's canvas
  // fills the page (index.html).
  const scale = renderScale(name, params);
  if (scale.env) env.push(["THESEUS_GL_SCALE", scale.env]);
  // Each thread's last winapi call, for the stall reports (winapi trace.rs): the telemetry's and
  // the test harnesses' (threadCalls, read with or without ?telemetry). Not on a hosted page,
  // which has neither; off, a call costs a load and a branch.
  if (!HOSTED) env.push(["THESEUS_LAST_CALLS", "1"]);
  console.log(`render scale: ${scale.env ?? "1"} (${scale.from}, dpr ${devicePixelRatio})`);
  telemetry?.sample({ kind: "renderScale", ...scale, dpr: devicePixelRatio });
  if (scale.auto) host.onFrame = watchScale(name, FPS, () => host.glCanvas, (text) => {
    console.log(text);
    host.console_write(text + "\n");
    telemetry?.sample({ kind: "renderScale", stepDown: text });
  });
  // ?args=...: arguments for the program's command line (GetCommandLine: THESEUS_CMDLINE), put
  // right after the program's path and before its own arguments, where Unreal games take a map
  // (UE1 starts the first token that isn't an option), e.g. ?exe=utp_prog&args=DM-Deck16][
  // (Deus Ex ignores a map there: it always starts DX.dx). Only for programs that set a
  // command line (the others' path is the runtime's default).
  const args = params.get("args");
  const cmdIndex = env.findIndex(([k]) => k === "THESEUS_CMDLINE");
  if (args && cmdIndex >= 0) {
    const cmdline = env[cmdIndex][1].trim();
    // The path: quoted, or up to the first space.
    const path = cmdline.match(/^("[^"]*"|\S*)/)![1];
    const rest = cmdline.slice(path.length).trim();
    env[cmdIndex] = ["THESEUS_CMDLINE", [path, args, rest].filter(Boolean).join(" ")];
  }
  // Strict mode (winapi faked.rs): ?strict makes a dev page fail at the first feature winapi
  // only fakes, as native runs do (?env.THESEUS_STRICT_ALLOW=<list> lets known ones through:
  // a game's strict.accepted, comma-separated). Off otherwise until the pages carry the games'
  // baselines; every page reports what was faked (the "faked" reports, testrun.ts).
  if (!HOSTED && params.has("strict")) env.push(["THESEUS_STRICT", "1"]);
  // Browser automation has nobody to tap a dialog: THESEUS_UNATTENDED (envname.ts runEnv), before
  // ?env. so a run can still override it.
  env.push(...runEnv(typeof navigator === "undefined" ? undefined : navigator));
  // ?env.NAME=value sets a variable (host::env_var), after the program's defaults; NAME may use
  // the new prefix, ?env.UTSUSHI_X (envname.ts).
  for (const [key, value] of envParams(params)) env.push([key, value]);
  // ?env.THESEUS_INPUT_URL=<url>: the scripted input from a file next to the page (envname.ts
  // inputFromUrl), for routes too long for a URL; an inline THESEUS_INPUT wins.
  env.push(...(await inputFromUrl(env, location.href, (url, init) => fetch(url, init))));
  // Code split out of the program's module (worker.ts SplitCode): each DLL's module is one of the
  // program's files (/theseus-split/<dll>.wasm, read when the program loads the DLL), so it's
  // kept in OPFS and downloaded for offline play with the game's files.
  const split = program.split && program.files ? await splitInfo(name) : undefined;
  const splitFiles: [string, number, string, string][] = [];
  if (split) {
    env.push(...splitEnv(split));
    splitFiles.push(...splitFileList(split, (file) => exeUrl(name, file)));
    console.log(`${name}: ${split.modules.length} code modules loaded with their DLLs (${split.modules.map((m) => m.name).join(", ")})`);
  }
  // THESEUS_SCREEN=auto (from program.json or ?env.THESEUS_SCREEN=auto): resolve to the page's
  // viewport so a program that fills the display (a game, via winapi user32::screen) runs at the
  // device's size and aspect instead of a fixed resolution. CSS pixels — the GL render scale
  // (THESEUS_GL_SCALE above) keeps it sharp on a high-DPI screen. Every "auto" entry is resolved,
  // so neither the default nor a URL override is left as the literal string; read once at launch,
  // so rotating the device does not change it until reload.
  {
    let dims = "";
    for (const e of env) {
      if (e[0] === "THESEUS_SCREEN" && e[1] === "auto") {
        if (!dims) {
          const w = Math.max(320, Math.round(window.innerWidth));
          // Floor the aspect at 4:3: a portrait or narrow viewport still gets a usable landscape
          // screen (letterboxed, as before) rather than an unplayably tall one; a wide one fills.
          const h = Math.max(240, Math.min(Math.round(window.innerHeight), Math.round((w * 3) / 4)));
          dims = `${w}x${h}`;
          console.log(`screen: ${dims} (auto, viewport ${window.innerWidth}x${window.innerHeight})`);
        }
        e[1] = dims;
      }
    }
  }
  // The program's files: its file worker (io.ts) lists them, then reads and writes them for it.
  // ?reset deletes the program's saved files and downloads.
  let files: [string, number][] | undefined;
  let io: MessagePort | undefined;
  let ioClient: IoClient | undefined;
  let ioWorker: Worker | undefined;
  let prefetchShown = 0;
  if (program.files) {
    const { index, base, discard = [] } = program.files;
    ioWorker = new Worker(new URL("./io.js", import.meta.url), { type: "module" });
    ioClient = new IoClient(ioWorker);
    // For tools (recording a working set): the file worker's requests (io.ts IoRequest).
    (globalThis as any).__ioRequest = (op: string, args: object = {}) => ioClient!.request({ op, ...args } as any);
    // The first frame: the working set's first set ends, the background download starts (io.ts).
    const shown = host.firstFrame;
    host.firstFrame = () => {
      shown?.();
      load.firstFrame();
      ioWorker!.postMessage({ firstFrame: true });
    };
    files = await new Promise<[string, number][]>((ready, fail) => {
      ioWorker.onmessage = (e) => {
        const m = e.data;
        if (m.ready) ready(m.ready);
        else if (m.error) fail(new Error(m.error));
        else if (m.log) host.console_write(m.log);
        else if (m.ephemeral !== undefined) showNoStorageNote(document);
        else if (m.stats) {
          (globalThis as any).fileStats = m.stats;
          load.fileStats(m.stats);
          // The start screen counts what the game waits for, not the background download.
          start?.fileBytes(m.stats.fetched - m.stats.fillFetched, m.stats.fgInflight);
          start?.fileReads(m.stats.reads);
        }
        else if (m.prefetch) {
          // The working set downloading before the program starts (io.ts).
          const { have, total } = m.prefetch;
          const now = performance.now();
          if (have === total || now - prefetchShown > 2000) {
            prefetchShown = now;
            host.console_write(`Downloading the game's working set: ${(have / 2 ** 20).toFixed(0)} of ${(total / 2 ** 20).toFixed(0)} MB\n`);
          }
        }
        else if (m.loading !== undefined) load.loading(m.loading);
        else if (m.reply !== undefined || m.offline) ioClient!.answer(m);
        // Ask the browser not to clear the saves when it needs space (Safari may decline).
        else if (m.wrote) navigator.storage.persist?.().then((granted) => console.log(`persistent storage: ${granted}`));
      };
      ioWorker.onerror = (e) => fail(new Error(`file worker: ${e.message}`));
      const init: IoInit = { name, index, base, reset: params.has("reset"), discard, memory, extra: splitFiles, fill: !params.has("nofill") };
      ioWorker.postMessage({ init });
    });
    host.mark("files-listed");
    const channel = new MessageChannel();
    ioWorker.postMessage({ port: channel.port1 }, [channel.port1]);
    io = channel.port2;
  }
  // The menu (menu.ts): offline download, saves export and import, the home screen prompt.
  // (Settings: the mouse speed under pointer lock (mousespeed.ts), then the touch controls'.)
  const settings = document.createElement("div");
  settings.append(mouseSlider(), ...[touchSettings(touchLayout, holdRight, name)].filter((e) => e !== undefined));
  setupMenu(name, ioClient, program.files?.index, (text) => host.console_write(text + "\n"), host.pause, settings);
  host.threadInit = { name, ioWorker, clock: host.pause.enabled ? host.pause.clock : undefined, ...(split ? { split } : {}), ...(exeVariant() ? { variant: exeVariant() } : {}) };
  const park = Number(params.get("parkthreads") ?? 0);
  const message: worker.StartMessage = { env, name, memory, files, ...(park ? { park } : {}), ...(split ? { split } : {}), ...(host.pause.enabled ? { clock: host.pause.clock } : {}), ...(io ? { io } : {}), ...(exeVariant() ? { variant: exeVariant() } : {}) };
  diag("worker start", { files: files?.length });
  worker.postMessage(message, io ? [io] : []);
}
/** A file of the program's module directory (where worker.ts finds its wasm), as a URL. */
function exeUrl(name: string, file: string): string {
  const WASM_BASE = wasmBase();
  return WASM_BASE ? new URL(`${WASM_BASE}${file}`, location.href).href : new URL(`./exe/${name}/${file}`, import.meta.url).href;
}

/** The program's `<name>.split.json` (web/wasm_split.py), if its build split its code. */
async function splitInfo(name: string): Promise<worker.SplitInfo | undefined> {
  try {
    const response = await fetch(exeUrl(name, `${name}.split.json`), { cache: "no-cache" });
    if (!response.ok) return undefined;
    const info = await response.json();
    return Array.isArray(info?.modules) ? info : undefined;
  } catch {
    return undefined; // not split (a server may answer a missing file with a page)
  }
}

main().catch((e) => {
  diag("main failed", { error: String(e), stack: e?.stack });
  // On an iPad there's no console to read: say so on the page.
  console.error(e);
  document.body.innerText = `Couldn't start: ${e}`;
});
