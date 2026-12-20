// On-screen controls for touch-only devices (an iPad or iPhone without keyboard, trackpad or
// gamepad): a thumb stick and buttons over the game, mapped onto its keyboard and mouse input as one
// layout per program (LAYOUTS). Touches outside the controls reach the game's canvas (host.ts), so a
// program without a layout (an RTS, say, where taps are clicks) shows nothing. A program built
// outside this repository ships its layout in its program.json (`touch`, host.ts).
//
// A layout without `look` (a strategy game: StarCraft, WC2R) has no stick and touch is a mouse
// throughout; its buttons add what a finger lacks: a `mode` button held makes taps on the game
// right clicks (orders), `oneShot` buttons are modifiers for the next tap or strip key (Ctrl, then
// a group's digit), `toggle` ones stay down until tapped again (Shift: queue orders). A finger held
// still right-clicks where the program says so (host.ts Program.holdRight: at once, or where it
// lifts, with a ring while it is armed); the ⋯ menu can turn that off. The game's own HUD
// (`hud`) takes a held finger as a press, not an order.
//
// Two modes, switched by the Mode chip (top right):
// - Play: the controls show; a drag on the game turns the view (mouse-look, `look` counts per
//   page pixel times the player's Look speed, ⋯ menu, through an acceleration curve: LookCurve),
//   a tap clicks (Deus Ex: fires in play, picks in menus).
// - Mouse: the controls hide and touch is a mouse: the game's cursor goes under the finger, a tap
//   clicks there, a finger held still then moved drags (menus, conversations, the inventory).
// The page can't tell when the game shows a menu, so a button that opens one (`opens`: the
// inventory, the main menu) switches to Mouse; Back (closes it) and the Mode chip switch back.
//
// The stick is for the left thumb and moves (twin-stick: it strafes, a drag on the game turns;
// "Stick: turn" in the ⋯ menu puts turning on it instead where the program has turn keys). It
// floats ("Floating stick", ⋯ menu, on by default): a touch anywhere in the lower left of the
// screen, outside the buttons, puts its centre there, and the centre trails the thumb past the
// rim. A touch there that lifts without moving is a tap on the game. Each axis is a pair of keys:
// a partial lean pulses the key (PWM: held for a share of each period proportional to the lean,
// every press and gap long enough for the game to see), a full lean holds it.
//
// The look stick ("Look stick", ⋯ menu; on by default on phones) is a second floating stick for the
// right thumb: it appears where the thumb lands in the lower right (the look zone, LOOK_ZONE), and
// its lean sets how fast the view turns (rate, not position: LOOK_STICK_RATE through a power curve,
// so a small lean aims finely and the rim turns fast), sent as mouse motion every animation frame.
// Its vertical lean aims up and down only where the program's mouse does (Deus Ex, UT); in Duke the
// mouse's Y walks, so the stick only turns (`lookY` 0). Fire sits just left of the zone, a short
// reach for the right thumb (or a second finger while the thumb steers); a tap in the zone without
// leaning is a tap on the game (Duke and Deus Ex: fire). The right-hand buttons move up out of the
// zone (`atLook`), in a row clear of the top-right keys (Enter, Scores) and Deus Ex's belt even at
// a landscape iPhone's height under Safari's bars (~340 px). Dragging on the rest of the game still
// turns.
//
// The controls fit whatever viewport they are in, and fit again when it changes (the device turns,
// Safari's bars come and go, an iPad's split view, a window resized): a button's size (a thumb)
// follows the viewport's short side, and a layout without a stick is packed (TouchControls.pack)
// where its own places don't fit, a phone in landscape, or would cover the game, any screen in
// portrait. Nothing here asks what device it is. A desktop (a mouse, no touch) shows no controls
// until a first touch or ?touchui=1.
//
// A Keyboard chip brings up the soft keyboard (a hidden text field) and types what it sends as
// the program's keys: names (Deus Ex's save names), codes on keypads, the console.

import { FRAMES, framesAwaited, framesShown, pressHeld } from "./frames.js";
import { HOSTED, SHIP_DUKE, SHIP_SC, SHIP_UT } from "./config.js";
import type { PadAction, PadSink } from "./gamepad.js";

/** Where the controls' input goes: the program's keys and mouse buttons, as for a gamepad. While
 * the controls show, a second finger on the game doesn't send Escape (host.ts): a thumb that
 * misses the stick would open the menu, and Menu and Back do that. `touchLook` (host.ts
 * MessageQueue): counts per page pixel a finger on the game turns the view by, or undefined for
 * touch as a mouse; `look` turns the view by page pixels at that scale. */
export interface TouchSink extends PadSink {
  secondFingerEscape: boolean;
  touchLook: number | undefined;
  /** Play mode's taps move the game's cursor first (host.ts MessageQueue.lookTapsMove). */
  lookTapsMove: boolean;
  look(dx: number, dy: number): void;
  /** Shapes a looking finger's motion (dx, dy page px at event time t, ms) before `look`: the
   * acceleration curve and the layout's `lookY`. */
  lookShape: ((dx: number, dy: number, t: number) => [number, number]) | undefined;
  /** What a finger on the game does (host.ts MessageQueue.touchMode): set while a `mode` button is
   * held. */
  touchMode: "select" | "order" | "hover";
  /** A long-press on the game armed an order at this page point, or (undefined) no longer. */
  onTouchArmed: ((at: [number, number] | undefined) => void) | undefined;
  /** A touch on the game sent its click or drag. */
  onTouchClick: (() => void) | undefined;
}

/** A button: its label, what it does, where it sits. */
export interface TouchButton {
  label: string;
  /** While held (key, mouse button), or once per press (wheel). (None: a `mode` button.) */
  action?: PadAction;
  /** While held, touches on the game act in this mode instead (host.ts MessageQueue.touchMode):
   * "order", a tap is a right click (a strategy game's orders); "hover", a finger moves the cursor
   * without pressing and clicks where it lifts. */
  mode?: "order" | "hover";
  /** Its center, in thumbs (THUMB px) from the given corner of the safe area. Where the layout
   * packs (TouchLayout.pack) this is its place on a screen with room for it (an iPad). */
  at: ["bl" | "br" | "tl" | "tr", number, number];
  /** A press toggles the key (crouch). */
  toggle?: boolean;
  /** A modifier for one use: a short tap (under ONE_SHOT_MS) keeps the key down until the next tap
   * or drag on the game or strip key has gone out (Ctrl, then a group's digit), or until it is
   * tapped again; a longer press holds it only while down. */
  oneShot?: boolean;
  /** Pressing it opens a menu: Mouse mode until Back or the Mode chip. */
  opens?: boolean;
  /** Bigger: the main actions under the right thumb. */
  big?: boolean;
  /** A finger on it that moves also turns the view (Fire: aim while firing). */
  aim?: boolean;
  /** Where it sits instead while the look stick is on (clear of the look zone). */
  atLook?: TouchButton["at"];
  /** Where it sits on a phone (PHONE), whatever the look stick: a phone's landscape height has
   * no room for the tablet's rows. */
  atPhone?: TouchButton["at"];
  /** On a phone, behind the layout's More button: shown while it's toggled on. */
  more?: boolean;
  /** On a phone, shown only in Mouse mode (menus, dialogs: Enter). */
  phoneMouseOnly?: boolean;
}

export interface TouchLayout {
  /** The left thumb's stick: forward, back, strafe left, strafe right, and the keys for each
   * axis. `turn`: turn left and right, for its x axis instead ("Stick: turn", ⋯ menu). `pulse`:
   * a partial lean pulses the key (PWM), `period` ms per pulse at half lean, every press and gap
   * at least `min` ms (a game tick or frame and then some); without it a lean past a threshold
   * holds the key, and within `walk` of the center the `walkKey` too (a slower gait). `runKey`:
   * held as well while the stick is pushed to its rim. */
  stick?: {
    keys: [string, string, string, string];
    turn?: [string, string];
    pulse?: { period: number; min: number };
    walkKey?: string;
    walk?: number;
    runKey?: string;
  };
  buttons: TouchButton[];
  /** On a phone, where the More button sits that shows and hides the buttons marked `more`. */
  morePhone?: TouchButton["at"];
  /** A row of small keys along the top, below the page's ⋯ button (Deus Ex's belt slots: the game
   * draws its belt along the bottom). */
  strip?: { label: string; key: string }[];
  /** The strip somewhere else: this corner of it, in thumbs from that corner of the safe area
   * (["br", 2.3, 0.15]: along the bottom, ending left of a button column on the right edge). Where
   * the screen is too narrow for it there (it would reach the left edge, or a `hud` along it) its
   * keys close up, then wrap into two rows. */
  stripAt?: TouchButton["at"];
  /** The game's own HUD (a strategy game's sidebar), where a long-press doesn't order
   * (Program.holdRight, host.ts): [x0, y0, x1, y1] as fractions of the frame's width and height,
   * or all of its height (`per`: a HUD that scales with the frame's height, whatever its width). */
  hud?: { rect: [number, number, number, number]; per?: "frame" | "height" };
  /** Back, shown in Mouse mode after a button opened a menu: the key that closes it. */
  back?: string;
  /** Play mode's mouse-look: the program's mouse counts per page pixel a finger moves, at Look
   * speed 1. Without it, a drag on the game moves the cursor in both modes. */
  look?: number;
  /** A factor on the vertical part of a look drag (1 if not set): 0 where the program's mouse moves
   * the player on that axis (Duke), so a drag only turns. */
  lookY?: number;
  /** Packs the buttons where they don't fit as given (see TouchControls.pack): on a screen where
   * `at` makes them overlap each other or the chips, or leave the screen (a phone in landscape),
   * and on any screen in portrait, where the game is a band across the middle and they go below
   * it. On unless set to false, for a layout without a stick (a stick's buttons are placed around
   * the thumbs, for phones too: `atLook`). */
  pack?: boolean;
  /** A Keyboard chip (the soft keyboard), for programs that take typed text. */
  keyboard?: boolean;
  /** The look stick (right thumb, rate-based turning; "Look stick", ⋯ menu): for a program that
   * looks (`look`). */
  lookStick?: boolean;
  /** The look stick is on by default on a tablet too, not only on a phone (Blood Money: its camera
   * wants controls of its own; a drag in Play mode still turns it). */
  lookStickTablet?: boolean;
  /** The mode at start: Mouse for a program that starts in its menus (Deus Ex), else Play. */
  start?: "play" | "mouse";
  /** The least time a button or the Back chip holds its key or mouse button down, ms (at least
   * MIN_PRESS_MS): Blood Money's menus miss shorter presses. */
  press?: number;
  /** In Play mode a tap clicks where the game's cursor is, without moving it there first: the
   * program's camera turns by the motion that would move it (Blood Money). */
  playTapsStay?: boolean;
}

// The Oddworld A.L.I.V.E. games' default keys (abe_prog, exo_prog: their layouts below).
const ODDWORLD_KEYS: TouchLayout = {
  stick: { keys: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"], runKey: "ShiftLeft" },
  press: 100,
  buttons: [
    { label: "Jump", action: { key: "Space" }, at: ["br", 1.1, 1.3], big: true },
    { label: "Action", action: { key: "ControlLeft" }, at: ["br", 2.5, 0.75] },
    { label: "Throw", action: { key: "KeyZ" }, at: ["br", 0.75, 2.75] },
    { label: "Sneak", action: { key: "AltLeft" }, at: ["br", 2.35, 2.2] },
    { label: "Run", action: { key: "ShiftLeft" }, at: ["br", 3.6, 1.6] },
    { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
    { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
  ],
  // GameSpeak: 1-8, and 0 (chant).
  strip: [..."123456780"].map((d) => ({ label: d, key: `Digit${d}` })),
};

export const LAYOUTS: Record<string, TouchLayout> = {
  // Deus Ex, its default bindings (User.ini). The stick walks and strafes (W/S/A/D), pulsed for a
  // partial lean (DodgeClickTime is 0, so pulses don't dodge; the pulses replace the Shift walk
  // gait). The right thumb looks by dragging on the game and fires with Fire (or a tap on the
  // game); menus are tapped directly, in either mode.
  ...(HOSTED ? {} : { dxp_prog: {
    stick: { keys: ["KeyW", "KeyS", "KeyA", "KeyD"], pulse: { period: 100, min: 50 } },
    back: "Escape",
    look: 1.6,
    keyboard: true,
    start: "mouse",
    lookStick: true,
    buttons: [
      { label: "Fire", action: { mouse: 0 }, at: ["br", 1.1, 1.3], atLook: ["br", 4.95, 2.75], big: true, aim: true }, // ParseLeftClick|Fire
      { label: "Use", action: { mouse: 2 }, at: ["br", 2.55, 0.8], atLook: ["br", 4.95, 1.05], big: true }, // ParseRightClick
      { label: "Jump", action: { key: "Space" }, at: ["br", 0.75, 2.75], atLook: ["br", 0.75, 4.15] },
      { label: "Crouch", action: { key: "KeyX" }, at: ["br", 2.15, 2.25], atLook: ["br", 1.95, 4.15], toggle: true }, // Duck
      { label: "Reload", action: { key: "Semicolon" }, at: ["br", 1.95, 3.45], atLook: ["br", 3.15, 4.15] },
      { label: "‹ Item", action: { wheel: 1 }, at: ["bl", 0.75, 3.35] }, // PrevBeltItem
      { label: "Item ›", action: { wheel: -1 }, at: ["bl", 1.95, 3.35] }, // NextBeltItem
      { label: "Inventory", action: { key: "F1" }, at: ["tr", 0.75, 1.75], atLook: ["tl", 1.95, 0.75], opens: true },
      { label: "Goals", action: { key: "F2" }, at: ["tr", 0.75, 2.95], atLook: ["tl", 0.75, 1.95], opens: true },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75], opens: true },
    ],
    // ActivateBelt 1-9, 0.
    strip: [..."1234567890"].map((d) => ({ label: d, key: `Digit${d}` })),
  } }),
  // Unreal Tournament, its default bindings (User.ini, [Engine.Input]): the arrows move and
  // strafe (Left=StrafeLeft, Right=StrafeRight; no key turns), Shift walks. The stick isn't
  // pulsed: UT dodges on a direction key pressed twice within DodgeClickTime (0.25 s), so a
  // partial lean walks (Shift) instead. Dragging on the game looks (same engine and mouse
  // sensitivity as Deus Ex, so the same `look`); Fire is a button, held to keep firing (UT's
  // weapons fire while it is down), and a drag on it aims. It starts in Mouse mode, as Deus Ex
  // does: it starts in its menus, which take drags (sliders); the Mode chip switches to Play.
  ...(SHIP_UT ? { utp_prog: {
    stick: { keys: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"], walkKey: "ShiftLeft", walk: 0.6 },
    back: "Escape",
    look: 1.6,
    start: "mouse",
    lookStick: true,
    buttons: [
      { label: "Fire", action: { mouse: 0 }, at: ["br", 1.1, 1.3], atLook: ["br", 4.95, 2.75], big: true, aim: true },
      { label: "Alt", action: { mouse: 2 }, at: ["br", 2.5, 0.75], atLook: ["br", 4.95, 1.05] }, // AltFire
      { label: "Jump", action: { key: "Space" }, at: ["br", 0.75, 2.75], atLook: ["br", 1.95, 4.15] },
      { label: "Crouch", action: { key: "KeyC" }, at: ["br", 2.35, 2.2], atLook: ["br", 3.15, 4.15], toggle: true }, // Duck
      { label: "‹ Weapon", action: { wheel: 1 }, at: ["bl", 0.75, 3.35] }, // PrevWeapon
      { label: "Weapon ›", action: { wheel: -1 }, at: ["bl", 1.95, 3.35] }, // NextWeapon
      { label: "Scores", action: { key: "F1" }, at: ["tr", 0.75, 1.75] },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75], opens: true },
    ],
  } } : {}),
  // Hitman: Blood Money, its default bindings (the exe's HMControl table; nothing overrides them in
  // the run tree's ini or registry): W/A/S/D walk, Shift held runs, Ctrl held sneaks, the left button
  // fires, E acts (held: the action menu), Space picks up (held: the pickup menu), a tap of the right
  // button holsters (held: the inventory menu), R reloads, I cycles the inventory, M the map, the
  // wheel moves through menus, Escape is the in-game menu and Return confirms. The stick walks (a
  // lean past a third holds the key; no pulses, which would stop and start 47's walk) and runs at
  // the rim. Run and Sneak toggle. It starts in Mouse mode: the front end is menus, tapped like a
  // mouse (user32 puts the cursor, which the game draws from DirectInput's motion, under the
  // finger). The camera takes the same motion, so in Play mode a tap clicks where the cursor is
  // without moving it (`playTapsStay`); mission dialogs page by taps in Mouse mode.
  ...(HOSTED ? {} : { hbm_prog: {
    stick: { keys: ["KeyW", "KeyS", "KeyA", "KeyD"], runKey: "ShiftLeft" },
    back: "Escape",
    look: 0.5,
    keyboard: true, // the profile name
    start: "mouse",
    press: 150,
    playTapsStay: true,
    lookStick: true,
    lookStickTablet: true,
    morePhone: ["tl", 1.95, 0.75],
    buttons: [
      { label: "Fire", action: { mouse: 0 }, at: ["br", 1.1, 1.3], atLook: ["br", 4.95, 2.75], big: true, aim: true }, // FireWeapon
      { label: "Use", action: { key: "KeyE" }, at: ["br", 2.55, 0.8], atLook: ["br", 4.95, 1.05], big: true }, // UseAction / ActionMenu
      // On a phone: Fire, Use, Run and Sneak around the look stick; the rest behind More, in a
      // row under the top-left buttons; Enter only in Mouse mode.
      { label: "Pick up", action: { key: "Space" }, at: ["br", 0.75, 2.75], atLook: ["br", 0.75, 4.15], atPhone: ["tl", 0.75, 1.95], more: true }, // PickupItem / PickupMenu
      { label: "Sneak", action: { key: "ControlLeft" }, at: ["br", 2.15, 2.25], atLook: ["br", 1.95, 4.15], atPhone: ["br", 3.75, 4.15], toggle: true }, // CrouchSneak
      { label: "Run", action: { key: "ShiftLeft" }, at: ["br", 3.6, 1.6], atLook: ["br", 3.15, 4.15], atPhone: ["br", 4.95, 4.15], toggle: true }, // Run
      { label: "Holster", action: { mouse: 2 }, at: ["br", 1.95, 3.45], atLook: ["br", 4.35, 4.15], atPhone: ["tl", 3.15, 1.95], more: true }, // Holster / InventoryMenu
      { label: "Reload", action: { key: "KeyR" }, at: ["br", 3.3, 2.95], atLook: ["br", 5.55, 4.15], atPhone: ["tl", 1.95, 1.95], more: true }, // ReloadWeapon
      { label: "‹", action: { wheel: 1 }, at: ["bl", 0.75, 3.35] }, // MenuUp
      { label: "›", action: { wheel: -1 }, at: ["bl", 1.95, 3.35] }, // MenuDown
      { label: "Item", action: { key: "KeyI" }, at: ["tl", 1.95, 0.75], atPhone: ["tl", 4.35, 1.95], more: true }, // CycleInventory
      { label: "Map", action: { key: "KeyM" }, at: ["tr", 0.75, 2.95], atLook: ["tl", 3.15, 0.75], atPhone: ["tl", 5.55, 1.95], more: true },
      { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75], phoneMouseOnly: true },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75], opens: true }, // IngameMenu
    ],
  } }),
  // Halo: Combat Evolved Trial. FIRST/THIRD-PERSON ACTION (INTERFACES.md). Bindings: the trial's
  // defaults, as its own Controls Setup screen (Settings, Keyboard/Mouse) lists them for a new
  // profile (halo/NOTES.md): W/S/A/D move, the mouse looks; the left button fires, the right button
  // throws a grenade, G switches grenades, Tab switches weapons, R reloads, F melees, X exchanges
  // weapons; Space jumps, Left Control crouches (held), Q the flashlight, Z (or the middle button)
  // zooms, E acts; Enter accepts and Escape backs out of menus; F1 shows the scores.
  // Cursor: it draws its menu cursor itself from DirectInput's relative motion, accelerated
  // (trunc(v + 0.05·v·|v|) per read, clamped to 640x480), so menus are tap-to-select
  // (Program.tapSelect, THESEUS_DINPUT_ACCEL): a tap warps the cursor under the finger and clicks;
  // drags don't steer it; between taps it is parked off the screen. It starts in its menus (Mouse
  // mode). A new profile's name is typed (Keyboard). Input: it reads the mouse and keys 30 times a
  // second (its 30 fps frame), so a press lasts at least `press` ms. The stick isn't pulsed (Halo
  // has no walk key; a lean past the threshold holds the key). Look: its camera takes the same
  // motion as its cursor, so Play mode's taps click where the cursor is (`playTapsStay`); the look
  // stick is on on tablets too (its aiming wants a steady rate).
  ...(HOSTED ? {} : { halo_prog: {
    stick: { keys: ["KeyW", "KeyS", "KeyA", "KeyD"] },
    back: "Escape",
    look: 1.0,
    keyboard: true, // a new profile's name
    start: "mouse",
    press: 80,
    playTapsStay: true,
    lookStick: true,
    lookStickTablet: true,
    morePhone: ["tl", 1.95, 0.75],
    buttons: [
      { label: "Fire", action: { mouse: 0 }, at: ["br", 1.1, 1.3], atLook: ["br", 4.95, 2.75], big: true, aim: true }, // fire
      { label: "Jump", action: { key: "Space" }, at: ["br", 2.55, 0.8], atLook: ["br", 4.95, 1.05], big: true }, // jump
      // On a phone: Fire, Jump, Crouch, Grenade and Action around the look stick; the rest behind
      // More, in a row under the top-left buttons; Enter only in Mouse mode.
      { label: "Crouch", action: { key: "ControlLeft" }, at: ["br", 0.75, 2.75], atLook: ["br", 0.75, 4.15], atPhone: ["br", 3.75, 4.15], toggle: true }, // crouch
      { label: "Grenade", action: { mouse: 2 }, at: ["br", 2.15, 2.25], atLook: ["br", 1.95, 4.15], atPhone: ["br", 4.95, 4.15] }, // throw_grenade
      { label: "Action", action: { key: "KeyE" }, at: ["br", 3.6, 1.6], atLook: ["br", 3.15, 4.15], atPhone: ["br", 6.15, 4.15] }, // action
      { label: "Melee", action: { key: "KeyF" }, at: ["br", 1.95, 3.45], atLook: ["br", 4.35, 4.15], atPhone: ["tl", 0.75, 1.95], more: true }, // melee
      { label: "Reload", action: { key: "KeyR" }, at: ["br", 3.3, 2.95], atLook: ["br", 5.55, 4.15], atPhone: ["tl", 1.95, 1.95], more: true }, // reload
      { label: "Weapon", action: { key: "Tab" }, at: ["bl", 0.75, 3.35], atPhone: ["tl", 3.15, 1.95], more: true }, // switch_weapon
      { label: "Zoom", action: { key: "KeyZ" }, at: ["bl", 1.95, 3.35], atPhone: ["tl", 4.35, 1.95], more: true }, // zoom
      // (On a tablet, under the HUD's top-left counters, not over them.)
      { label: "Light", action: { key: "KeyQ" }, at: ["tl", 0.75, 1.95], atPhone: ["tl", 5.55, 1.95], more: true }, // flashlight
      { label: "Nade ⇄", action: { key: "KeyG" }, at: ["tr", 0.75, 2.95], atLook: ["tl", 1.95, 1.95], atPhone: ["tl", 6.75, 1.95], more: true }, // switch_grenade
      { label: "Swap", action: { key: "KeyX" }, at: ["tr", 0.75, 4.15], atLook: ["tl", 3.15, 1.95], atPhone: ["tl", 0.75, 3.15], more: true }, // exchange_weapon
      { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75], phoneMouseOnly: true },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75], opens: true }, // back / the pause menu
    ],
  } }),
  // The StarCraft demo: touch is its mouse (host.ts Program: a tap left-clicks, a drag draws the
  // selection box, a finger held still right-clicks at once (holdRight "now"), two fingers scroll
  // the map). The buttons are its command hotkeys, which then take a tap on the target (Move,
  // Attack, Patrol), and Shift (toggled: queue orders, add to the selection). They sit in two
  // columns on the left edge, above the minimap, where they fit (else packed: below the game in
  // portrait); the Controls chip hides them. F10 is the game menu, Escape cancels a command, Enter
  // opens the chat line (the soft keyboard types into it).
  ...(SHIP_SC ? { sc_prog: {
    keyboard: true, // the player's name (the ID), chat
    press: 80,
    buttons: [
      { label: "Menu", action: { key: "F10" }, at: ["tl", 0.75, 0.75] },
      { label: "Cancel", action: { key: "Escape" }, at: ["tl", 1.95, 0.75] },
      { label: "Move", action: { key: "KeyM" }, at: ["tl", 0.75, 1.95] },
      { label: "Hold", action: { key: "KeyH" }, at: ["tl", 1.95, 1.95] },
      { label: "Attack", action: { key: "KeyA" }, at: ["tl", 0.75, 3.15] },
      { label: "Patrol", action: { key: "KeyP" }, at: ["tl", 1.95, 3.15] },
      { label: "Stop", action: { key: "KeyS" }, at: ["tl", 0.75, 4.35] },
      { label: "Shift", action: { key: "ShiftLeft" }, at: ["tl", 1.95, 4.35], toggle: true },
    ],
  } } : {}),
  // The Curse of Monkey Island demo (deusex-web comidemo): point and click, so touch stays a mouse
  // (no stick, no look). A tap clicks (walk, use); a finger held still presses the left button, which
  // opens the verb coin, and the drag to a verb and the lift pick it. The buttons add what a finger
  // lacks: the right button (the inventory chest, again to close it) and Escape (skips the intro and
  // a cutscene).
  ...(HOSTED ? {} : { comi_prog: {
    buttons: [
      { label: "Skip", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
      { label: "Inventory", action: { mouse: 2 }, at: ["br", 1.1, 1.1], big: true },
    ],
  } }),
  // The Oddworld: Abe's Oddysee demo (deusex-web abedemo), its default keys (the exe's key table at
  // 0x4c1db8, names at 0x4c30c8): the arrows move Abe (Up hoists, Down crouches), Shift runs, Alt
  // sneaks, Space jumps, Ctrl is Action (levers), Z throws, Escape pauses, and 1-8 and 0 are its
  // GameSpeak words (each a Speak button with an action one; 0 chants). The menus are keyboard only
  // (the arrows and Enter), so the controls stay up in them. The stick isn't pulsed: a lean holds the
  // arrow (Abe walks) and the rim adds Shift (he runs). A tap holds its key for 100 ms, three of
  // the game's frames: the game reads the keyboard once a frame (GetKeyboardState), so a shorter
  // press can fall between two reads.
  ...(HOSTED ? {} : { abe_prog: ODDWORLD_KEYS }),
  // The Oddworld: Abe's Exoddus demo (deusex-web exoddusdemo), the same engine and the same default
  // keys (the exe's key table at 0x550ea0: the arrows, Shift 0x10, Ctrl 0x20, Alt 0x40, Z 0x80, Space
  // 0x100, X and Enter select, Escape, Tab, 1-8 and 0 its GameSpeak words; names at 0x5513f0).
  ...(HOSTED ? {} : { exo_prog: ODDWORLD_KEYS }),
  // The translated DOS demos (deusex-web demosweb/; dev page only, as their PROGRAMS entries). A tap
  // puts the int 33h pointer under the finger and clicks there (dos Mouse::place, deusex-web issue
  // 1657), so the point-and-click ones are played by tapping; their buttons add the right button
  // and the keys a finger lacks. Presses are held 100 ms: these games poll the keyboard and the
  // mouse once a frame, some at 3-15 frames a second (GK1, FoA).
  ...(HOSTED ? {} : {
    // Sam & Max Hit the Road (SCUMM 6): the right button cycles the cursor (walk, look, use, talk,
    // pick up), the inventory is the box at the bottom left (a tap). Enter answers the start's
    // "Sound drivers failed to initialize. Press Enter"; Escape skips cutscenes.
    sam_prog: {
      press: 100,
      buttons: [
        { label: "Skip", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
        { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
        { label: "Cursor", action: { mouse: 2 }, at: ["br", 1.1, 1.1], big: true },
      ],
    },
    // I Have No Mouth, and I Must Scream (SAGA): the verbs and the inventory are on the screen (taps);
    // Right is its right button. Any tap or key leaves the rolling demo for
    // the book; Escape skips a scene.
    ihnm_prog: {
      press: 100,
      buttons: [
        { label: "Skip", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
        { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
        { label: "Right", action: { mouse: 2 }, at: ["br", 1.1, 1.1], big: true },
      ],
    },
    // Indiana Jones and the Fate of Atlantis (SCUMM 5): the verbs, inventory and dialogue choices
    // are on the screen (taps); Escape skips a cutscene, Enter picks (its keyboard menus).
    foa_prog: {
      press: 100,
      buttons: [
        { label: "Skip", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
        { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
      ],
    },
    // Gabriel Knight: Sins of the Fathers (SCI 1.1): the right button cycles the cursor (look, hand,
    // talk, walk; deusex-web gk1demo notes); the icon bar drops down at the top of the screen.
    gk1_prog: {
      press: 100,
      buttons: [
        { label: "Esc", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
        { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
        { label: "Cursor", action: { mouse: 2 }, at: ["br", 1.1, 1.1], big: true },
      ],
    },
    // X-COM: UFO Defense (the battlescape demo): touch is its mouse (a tap selects or moves, a
    // finger held still right-clicks where it lifts: turn, Program.holdRight; two fingers scroll the
    // map, the cursor on its edge). Enter and Escape for its dialogs.
    xcm_prog: {
      press: 100,
      buttons: [
        { label: "Esc", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
        { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
      ],
    },
    // Shadow Warrior (shareware), its default keys (SETMAIN's key table: deusex-web swdemo/SW.CFG),
    // the Build engine's as Duke's: the stick walks (Up/Down) and strafes (",", "."), runs at the
    // rim; "Stick: turn" puts Left/Right on it. A drag turns (its mouse; Y walks, so it is dropped).
    // Enter uses the selected inventory item and picks in menus.
    sw_prog: {
      stick: {
        keys: ["ArrowUp", "ArrowDown", "Comma", "Period"],
        turn: ["ArrowLeft", "ArrowRight"],
        pulse: { period: 133, min: 50 },
        runKey: "ShiftLeft",
      },
      look: 0.5,
      lookY: 0,
      lookStick: true,
      // A tap fires where the view points (the dos driver would turn the view to put the
      // counters under a landing finger: issue 1667).
      playTapsStay: true,
      buttons: [
        { label: "Fire", action: { key: "ControlLeft" }, at: ["br", 1.1, 1.3], atLook: ["br", 4.95, 2.75], big: true, aim: true },
        { label: "Open", action: { key: "Space" }, at: ["br", 2.5, 0.75], atLook: ["br", 4.95, 1.05] },
        { label: "Jump", action: { key: "KeyA" }, at: ["br", 0.75, 2.75], atLook: ["br", 1.95, 4.15] },
        { label: "Crouch", action: { key: "KeyZ" }, at: ["br", 2.35, 2.2], atLook: ["br", 3.15, 4.15] },
        { label: "Weapon ›", action: { key: "Quote" }, at: ["br", 3.6, 1.6], atLook: ["br", 4.35, 4.15] }, // Next_Weapon
        { label: "Map", action: { key: "Tab" }, at: ["tr", 0.75, 2.95] },
        { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
        { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
      ],
      // Weapon_1-9, 0.
      strip: [..."1234567890"].map((d) => ({ label: d, key: `Digit${d}` })),
    },
    // Earthworm Jim (its README): the arrows move (Down ducks, Up aims up), Ctrl jumps, Alt fires,
    // Shift whips, P pauses, Escape is the title; Enter picks in its menus. No mouse.
    ewj_prog: {
      stick: { keys: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"] },
      press: 100,
      buttons: [
        { label: "Jump", action: { key: "ControlLeft" }, at: ["br", 1.1, 1.3], big: true },
        { label: "Fire", action: { key: "AltLeft" }, at: ["br", 2.5, 0.75], big: true },
        { label: "Whip", action: { key: "ShiftLeft" }, at: ["br", 0.75, 2.75] },
        { label: "Pause", action: { key: "KeyP" }, at: ["tl", 1.95, 0.75] },
        { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
        { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
      ],
    },
    // System Shock (its SSHELP.TXT): S walks, X backs, A/D turn (on the stick, Shift at its rim
    // runs and turns fast), Z/C sidestep, Enter fires, Space jumps, T/G stand and crouch, R/F/V look
    // up, centre and down, Tab changes weapon, Escape is the options panel. The mouse is a cursor
    // (taps: use, pick up, the MFD buttons), not a look. The start screen takes a typed name.
    ssk_prog: {
      stick: { keys: ["KeyS", "KeyX", "KeyA", "KeyD"], runKey: "ShiftLeft" },
      press: 100,
      keyboard: true,
      buttons: [
        { label: "Fire", action: { key: "Enter" }, at: ["br", 1.1, 1.3], big: true },
        { label: "Jump", action: { key: "Space" }, at: ["br", 2.5, 0.75] },
        { label: "Crouch", action: { key: "KeyG" }, at: ["br", 0.75, 2.75] },
        { label: "Stand", action: { key: "KeyT" }, at: ["br", 2.35, 2.2] },
        { label: "Weapon", action: { key: "Tab" }, at: ["br", 3.6, 1.6] },
        { label: "‹ Step", action: { key: "KeyZ" }, at: ["bl", 0.75, 3.35] },
        { label: "Step ›", action: { key: "KeyC" }, at: ["bl", 1.95, 3.35] },
        { label: "Look ↑", action: { key: "KeyR" }, at: ["tr", 0.75, 2.95] },
        { label: "Centre", action: { key: "KeyF" }, at: ["tr", 0.75, 4.15] },
        { label: "Look ↓", action: { key: "KeyV" }, at: ["tr", 0.75, 5.35] },
        { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
      ],
    },
  }),
  // Duke Nukem 3D (DOS), its default keys (DUKE3D.CFG): the stick walks (Up/Down) and strafes
  // (Strafe_Left ",", Strafe_Right "."), pulsed for a partial lean (input is sampled every
  // 30 Hz tic: 133 ms is four tics), and runs (LShift) pushed to the rim; "Stick: turn" puts the
  // turn keys (Left/Right) on its x axis. Dragging on the game turns (the mouse; its vertical
  // motion is dropped, since Duke's mouse Y walks: MouseAnalogAxes1 = analog_moving). Its menus
  // are keyboard only, so the controls stay up in them: the stick's y axis moves through a menu,
  // Enter picks, Menu (Escape) backs out. Menu sliders and toggles take Left/Right, which the stick
  // only sends with "Stick: turn" (the page can't see whether a menu is up).
  ...(SHIP_DUKE ? { duk_prog: {
    stick: {
      keys: ["ArrowUp", "ArrowDown", "Comma", "Period"],
      turn: ["ArrowLeft", "ArrowRight"],
      pulse: { period: 133, min: 50 },
      runKey: "ShiftLeft",
    },
    look: 0.5,
    lookY: 0,
    lookStick: true,
    // A tap fires where the view points: homing the dos driver's counters under a landing finger
    // (issue 1667) would turn the view.
    playTapsStay: true,
    buttons: [
      // Fire also aims, as in Deus Ex and UT: a drag that starts on it turns.
      { label: "Fire", action: { key: "ControlLeft" }, at: ["br", 1.1, 1.3], atLook: ["br", 4.95, 2.75], big: true, aim: true },
      { label: "Open", action: { key: "Space" }, at: ["br", 2.5, 0.75], atLook: ["br", 4.95, 1.05] },
      { label: "Jump", action: { key: "KeyA" }, at: ["br", 0.75, 2.75], atLook: ["br", 1.95, 4.15] },
      { label: "Crouch", action: { key: "KeyZ" }, at: ["br", 2.35, 2.2], atLook: ["br", 3.15, 4.15] },
      { label: "Kick", action: { key: "Backquote" }, at: ["br", 3.6, 1.6], atLook: ["br", 4.35, 4.15] },
      { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
    ],
  } } : {}),
};

/** A touch screen: the browser reports touch points. */
export function hasTouch(): boolean {
  return (globalThis.navigator?.maxTouchPoints ?? 0) > 0;
}

/** Look speed (a factor on the layout's `look`): ?looksens=, else the player's choice (⋯ menu),
 * else 1. */
const LOOK_KEY = "theseus-look-speed";
export function lookSpeed(): number {
  const param = Number(new URLSearchParams(location.search).get("looksens"));
  if (param > 0) return param;
  try {
    const v = Number(localStorage.getItem(LOOK_KEY));
    if (v > 0) return v;
  } catch {}
  return 1;
}
/** The stick's x axis turns ("turn") or strafes ("strafe", the default), for a layout with
 * `turn` keys: the ⋯ menu's choice. */
const STICK_TURN_KEY = "theseus-stick-turn";
export function stickTurns(): boolean {
  try {
    return localStorage.getItem(STICK_TURN_KEY) === "turn";
  } catch {
    return false;
  }
}
/** Floating stick: the ⋯ menu's choice, on unless turned off. */
const STICK_FLOAT_KEY = "theseus-stick-float";
export function stickFloats(): boolean {
  try {
    return localStorage.getItem(STICK_FLOAT_KEY) !== "0";
  } catch {
    return true;
  }
}
/** The look stick: the ⋯ menu's choice, else on for a phone (a touch screen under 500 CSS px on its
 * short side) and off for a tablet (an iPad has room to drag-turn and keeps its layout), unless the
 * layout wants it there too (`lookStickTablet`). */
const LOOK_STICK_KEY = "theseus-look-stick";
export function lookStickOn(layout?: TouchLayout): boolean {
  try {
    const v = localStorage.getItem(LOOK_STICK_KEY);
    if (v === "1" || v === "0") return v === "1";
  } catch {}
  return window.matchMedia("(pointer: coarse)").matches && (!!layout?.lookStickTablet || Math.min(screen.width, screen.height) < 500);
}
/** Long-press orders (host.ts Program.holdRight): the ⋯ menu's choice, on unless turned off. */
const HOLD_ORDERS_KEY = "theseus-hold-orders";
export function holdOrdersOn(): boolean {
  try {
    return localStorage.getItem(HOLD_ORDERS_KEY) !== "0";
  } catch {
    return true;
  }
}
/** When a held finger right-clicks (host.ts Program.holdRight): the ⋯ menu's choice for this
 * program ("Hold to right-click: at once / on lift"), else the program's own (`fallback`). */
const holdRightKey = (program: string) => `theseus-hold-right-${program}`;
export function holdRightChoice(program: string, fallback: "now" | "lift"): "now" | "lift" {
  try {
    const v = localStorage.getItem(holdRightKey(program));
    if (v === "now" || v === "lift") return v;
  } catch {}
  return fallback;
}
/** Sent on window when a touch setting changes in the ⋯ menu. */
const SETTINGS_EVENT = "theseus-touch-settings";
/** Calls `f` whenever a touch setting changes in the ⋯ menu. */
export function onTouchSettings(f: () => void) {
  window.addEventListener(SETTINGS_EVENT, f);
}

/** The acceleration curve on look drags: a slow finger turns less per pixel (fine aim), a fast
 * swipe more (quick turns). The gain is sqrt(v / LOOK_CURVE_V) of the finger's speed v (page px
 * per ms, smoothed over events), held within [LOOK_CURVE_MIN, LOOK_CURVE_MAX]: 1 at 500 px/s,
 * 0.6 at 180 px/s and below, 1.8 at 1600 px/s and above. Look speed applies on top (touchLook).
 * ?lookcurve=0 turns it off. */
const LOOK_CURVE = new URLSearchParams(location.search).get("lookcurve") !== "0";
const LOOK_CURVE_V = 0.5;
const LOOK_CURVE_MIN = 0.6;
const LOOK_CURVE_MAX = 1.8;
export class LookCurve {
  /** The finger's smoothed speed (page px/ms) and the last event's time (ms). */
  private v = NaN;
  private t = -Infinity;
  constructor(private yFactor = 1) {}
  shape(dx: number, dy: number, t: number): [number, number] {
    let g = 1;
    if (LOOK_CURVE) {
      const d = Math.hypot(dx, dy);
      const dt = t - this.t;
      // A new drag (or one that stopped a while) has no speed yet: its first step (which carries
      // the tap slop, host.ts) at the lowest gain; the next sets the speed, later ones smooth it.
      const inst = d / Math.max(dt, 4);
      this.v = dt > 100 || dt <= 0 ? NaN : Number.isNaN(this.v) ? inst : this.v + 0.5 * (inst - this.v);
      g = Number.isNaN(this.v) ? LOOK_CURVE_MIN : Math.min(LOOK_CURVE_MAX, Math.max(LOOK_CURVE_MIN, Math.sqrt(this.v / LOOK_CURVE_V)));
    }
    this.t = t;
    return [dx * g, dy * g * this.yFactor];
  }
}

/** A stick axis' key, pulsed (PWM): down for `duty` of the time, in presses and gaps each at least
 * `min` ms, about `period` ms per pulse at half duty (the short side stays at `min`, the long one
 * stretches); held at duty 1. Keys go through `hold` (counted). */
class Pulse {
  private key: string | undefined;
  private duty = 0;
  private down = false;
  private since = 0;
  /** The press under way is a stroke's first (from rest): it lasts at least a period, so a quick
   * flick through a partial lean to full is one press (one step in a menu), not two. */
  private first = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  constructor(
    private hold: (code: string, down: boolean) => void,
    private cfg: { period: number; min: number },
  ) {}

  /** The key (undefined: none) and its duty, 0-1. */
  set(key: string | undefined, duty: number) {
    // No key: the current one at duty 0 (let go once its press has lasted `min`).
    if (key === undefined) [key, duty] = [this.key, 0];
    if (key !== this.key) {
      // Another key (the stick crossed over, or the mode changed): let go of the old one now.
      this.cancel();
      if (this.down) this.hold(this.key!, false);
      this.down = false;
      this.since = 0;
      this.key = key;
    }
    this.duty = key ? Math.min(Math.max(duty, 0), 1) : 0;
    if (!this.key) return;
    // The press or gap under way ends when the new duty says, but never sooner than `min` after
    // it began (`since`), so the game sees each press and each gap.
    const elapsed = performance.now() - this.since;
    if (this.down) {
      if (this.duty >= 1) return this.cancel(); // Held, steadily.
      this.later(Math.max(this.duty > 0 ? this.onMs() : 0, this.min()) - elapsed);
    } else if (this.duty > 0) {
      if (this.timer === undefined) this.first = true; // From rest.
      this.later(Math.max(this.timer !== undefined ? this.offMs() : 0, this.min()) - elapsed);
    } else {
      this.cancel();
    }
  }

  /** Forget everything without sending a key (releaseAll sent the key-ups). */
  reset() {
    this.cancel();
    [this.key, this.duty, this.down] = [undefined, 0, false];
  }

  /** The end of a press (let go, unless at full duty) or of a gap (press). */
  private step() {
    this.timer = undefined;
    if (!this.key) return;
    if (this.down) {
      if (this.duty >= 1) return;
      this.first = false;
      this.down = false;
      this.since = performance.now();
      this.hold(this.key, false);
      if (this.duty > 0) this.later(this.offMs());
    } else if (this.duty > 0) {
      this.down = true;
      this.since = performance.now();
      this.hold(this.key, true);
      if (this.duty < 1) this.later(this.onMs());
    }
  }
  private later(ms: number) {
    this.cancel();
    this.timer = setTimeout(() => this.step(), Math.max(0, ms));
  }
  private cancel() {
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
  }
  private min() {
    return Math.max(this.cfg.min, MIN_PRESS_MS);
  }
  /** A press and the gap after it, for the current duty. */
  private times(): [number, number] {
    const [d, p, min] = [this.duty, this.cfg.period, this.min()];
    let [on, off] = [d * p, (1 - d) * p];
    if (on < min) [on, off] = [min, (min * (1 - d)) / d];
    if (off < min) [on, off] = [(min * d) / (1 - d), min];
    return [on, off];
  }
  private onMs() {
    return Math.max(this.times()[0], this.first ? this.cfg.period : 0);
  }
  private offMs() {
    return this.times()[1];
  }
}

/** The stick's dead zone and full lean, per axis (after the circle is stretched to a square, so a
 * diagonal pushed to the rim is full on both axes). */
const STICK_DEAD = 0.25;
const STICK_FULL = 0.85;
/** Without `pulse`: the lean past which a key is held. */
const STICK_LEAN = 0.35;
/** `runKey`: held from this lean (of the stick's radius). */
const STICK_RUN = 0.97;
/** A touch in the floating stick's zone that lifts within this many ms without leaving the dead
 * zone is a tap on the game. */
const STICK_TAP_MS = 300;

/** Look speed steps on the menu's slider. */
const LOOK_STEPS = [0.25, 0.35, 0.5, 0.7, 0.85, 1, 1.2, 1.4, 1.7, 2, 2.5, 3, 4];

/** The look zone: where the right thumb's touch puts the look stick, in thumbs from the safe area's
 * bottom right corner (width, height). The buttons' `atLook` places are outside it. */
const LOOK_ZONE: [number, number] = [4.2, 3.6];
/** The look stick's turn rate at full lean, in page px a second of the equivalent drag (times the
 * layout's `look` and Look speed, as a drag): Duke turns ~225° a second at the rim. The lean past
 * the dead zone, l (0-1), turns at l^LOOK_STICK_POW of it: a quarter lean ~6%, half ~25% (aiming),
 * the rim all of it. The vertical lean aims at LOOK_STICK_Y of that (where the layout looks up). */
const LOOK_STICK_RATE = 2000;
const LOOK_STICK_POW = 2;
const LOOK_STICK_DEAD = 0.12;
const LOOK_STICK_Y = 0.6;

/** The look stick's turn rate (page px/s, x and y) for a knob at (x, y), in stick radii. */
export function lookStickRate(x: number, y: number, yFactor: number): [number, number] {
  const m = Math.min(1, Math.hypot(x, y));
  if (m <= LOOK_STICK_DEAD) return [0, 0];
  const l = (m - LOOK_STICK_DEAD) / (1 - LOOK_STICK_DEAD);
  const r = LOOK_STICK_RATE * l ** LOOK_STICK_POW;
  return [(x / m) * r, (y / m) * r * LOOK_STICK_Y * yFactor];
}

/** ?touchui=1 (tests: the controls forced on) logs each fit's boxes to the console. */
const FIT_LOG = new URLSearchParams(location.search).get("touchui") === "1";

/** Shortest press the program is sure to see (ms): a press and release in the same frame can be
 * lost under ?fps (host.ts TOUCH_STEP_MS spaces taps the same way). */
const MIN_PRESS_MS = 50;
/** A `oneShot` button let go within this long latches its key (ms). */
const ONE_SHOT_MS = 250;

/** A phone: a touch screen under 500 CSS px on its short side (as lookStickOn decides). */
const PHONE = window.matchMedia("(pointer: coarse)").matches && Math.min(screen.width, screen.height) < 500;

/** Button size, CSS pixels (a thumb), from the viewport's short side: an eighth of it, at most 64
 * (an iPad) and at least 44 (the least a finger hits surely; a phone in landscape under Safari's
 * bars is about 340 px high). Every position is in thumbs, so a layout scales with it; it follows
 * the viewport (TouchControls.fit: the device turned, a window resized) as the style sheet's
 * --thumb. ?thumb= sets it (tests). */
function thumbFor(width: number, height: number): number {
  const param = Number(new URLSearchParams(location.search).get("thumb"));
  return param > 0 ? param : Math.round(Math.min(64, Math.max(44, Math.min(width, height) / 8)));
}
let THUMB = thumbFor(window.innerWidth, window.innerHeight);
/** The strip's keys: their width and height (with their borders) and the gap between them, CSS px; the least gap they
 * close up to before the strip wraps; and their size in a wrapped strip, which has the room (as
 * wide as fits, to STRIP_KEY_WIDE). */
const STRIP_KEY = 42;
const STRIP_KEY_H = 36;
const STRIP_GAP = 6;
const STRIP_GAP_MIN = 2;
const STRIP_KEY_WIDE = 56;
const STRIP_KEY_TALL = 44;
/** Packed buttons (TouchControls.pack), in thumbs: the distance between neighbours' centres, a
 * button's centre from the screen's edge, and a big button's size. */
const PACK_PITCH = 1.1;
const PACK_EDGE = 0.75;
const PACK_BIG = 1.3;
/** The stick's radius, CSS px: an iPad's on a phone too (it floats, so it needn't fit the corner),
 * for travel enough to lean partly. */
const STICK_R = 70;

const STYLE = `
.touchui { position: fixed; inset: 0; z-index: 3; pointer-events: none; font: 600 11px/1.1 system-ui, -apple-system, sans-serif; letter-spacing: 0.06em; text-transform: uppercase; color: rgba(255,255,255,0.85); -webkit-user-select: none; user-select: none; -webkit-touch-callout: none; }
.touchui > * { pointer-events: auto; touch-action: none; position: absolute; box-sizing: border-box; }
.touchui .btn { width: var(--thumb); height: var(--thumb); margin: calc(var(--thumb) * -0.5); border-radius: 50%; display: flex; align-items: center; justify-content: center; text-align: center; background: rgba(10,14,20,0.32); border: 1.5px solid rgba(255,255,255,0.38); -webkit-backdrop-filter: blur(3px); backdrop-filter: blur(3px); transition: background 80ms, transform 80ms; }
.touchui .btn.long { font-size: 9px; letter-spacing: 0.02em; }
.touchui .btn.big { width: calc(var(--thumb) * 1.3); height: calc(var(--thumb) * 1.3); margin: calc(var(--thumb) * -0.65); font-size: 13px; }
.touchui .btn.down, .touchui .btn.on { background: rgba(255,255,255,0.32); transform: scale(0.94); }
.touchui .btn.on { border-color: rgba(140,200,255,0.9); }
.touchui .stick { width: ${STICK_R * 2}px; height: ${STICK_R * 2}px; margin: -${STICK_R}px; border-radius: 50%; background: rgba(10,14,20,0.22); border: 1.5px solid rgba(255,255,255,0.28); }
.touchui .zone { left: 0; bottom: 0; width: 40%; height: 60%; }
.touchui .zone.look { left: auto; right: 0; width: calc(env(safe-area-inset-right) + calc(var(--thumb) * ${LOOK_ZONE[0]})); height: calc(env(safe-area-inset-bottom) + calc(var(--thumb) * ${LOOK_ZONE[1]})); }
.touchui .zone.off { display: none; }
/* The look stick shows only while a thumb holds it. */
.touchui .stick.look { display: none; pointer-events: none; transition: none; }
.touchui .stick.look.active { display: block; }
.touchui .stick { transition: transform 250ms ease-out, opacity 250ms; opacity: 0.8; }
.touchui .stick.active { opacity: 1; }
.touchui .stick::before { content: ""; position: absolute; inset: calc(var(--thumb) * -0.5); border-radius: 50%; }
.touchui .knob { position: absolute; left: 50%; top: 50%; width: calc(var(--thumb) * 0.9); height: calc(var(--thumb) * 0.9); margin: calc(var(--thumb) * -0.45); border-radius: 50%; background: rgba(255,255,255,0.28); border: 1.5px solid rgba(255,255,255,0.5); pointer-events: none; }
.touchui .chip { height: 32px; padding: 0 12px; border-radius: 16px; display: flex; align-items: center; background: rgba(10,14,20,0.45); border: 1px solid rgba(255,255,255,0.35); font-size: 10px; }
.touchui .chip.on { background: rgba(255,255,255,0.32); border-color: rgba(140,200,255,0.9); }
.touchui .strip { left: 50%; transform: translateX(-50%); top: calc(env(safe-area-inset-top) + 36px); display: flex; gap: ${STRIP_GAP}px; }
/* A phone (landscape): the strip goes below the chips, which it would overlap at that width. */
@media (max-height: 500px) { .touchui .strip { top: calc(env(safe-area-inset-top) + 52px); } }
.touchui .strip .key { position: static; box-sizing: border-box; flex: none; width: var(--key-w, ${STRIP_KEY}px); height: var(--key-h, ${STRIP_KEY_H}px); border-radius: 8px; display: flex; align-items: center; justify-content: center; font-size: 14px; background: rgba(10,14,20,0.32); border: 1px solid rgba(255,255,255,0.3); }
.touchui .strip .key.down { background: rgba(255,255,255,0.32); }
/* The strip where the layout puts it (stripAt), not centred under the top. */
.touchui .strip.placed { left: auto; top: auto; transform: none; flex-wrap: wrap; justify-content: flex-end; }
/* The safe area, for fit to measure. */
.touchui .probe { left: env(safe-area-inset-left); top: env(safe-area-inset-top); right: env(safe-area-inset-right); bottom: env(safe-area-inset-bottom); pointer-events: none; visibility: hidden; }
/* A long-press that will order when it lifts: a ring at the finger. */
.touchui .ring { display: none; pointer-events: none; width: calc(var(--thumb) * 1.4); height: calc(var(--thumb) * 1.4); margin: calc(var(--thumb) * -0.7); border-radius: 50%; border: 3px solid rgba(140,200,255,0.9); background: rgba(140,200,255,0.12); box-shadow: 0 0 8px rgba(0,0,0,0.5); }
.touchui .ring.on { display: block; }
.touchui.hidden > :not(.keep) { display: none; }
/* A phone: the buttons behind More show while it's on; Enter only in Mouse mode. */
.touchui:not(.more-open) > .btn.more { display: none; }
.touchui:not(.hidden) > .mouseonly { display: none; }
.touchui:not(.hidden) > .back { display: none; }
/* Mouse mode (a menu up): Back, Mode and Keyboard sit bottom left, clear of the game's menus
   (a game's tab bars and Exit along the top of the screen). Not for a layout without look
   (.fixed: the chip only shows and hides the controls, so it stays put). */
.touchui.hidden:not(.fixed) > .mode { top: auto !important; right: auto !important; left: calc(env(safe-area-inset-left) + calc(var(--thumb) * 0.25)) !important; bottom: calc(env(safe-area-inset-bottom) + var(--thumb)) !important; }
.touchui.hidden:not(.fixed) > .kbd { top: auto !important; right: auto !important; left: calc(env(safe-area-inset-left) + calc(var(--thumb) * 0.25)) !important; bottom: calc(env(safe-area-inset-bottom) + calc(var(--thumb) * 1.7)) !important; }
/* The soft keyboard's text field: focusable, not seen. 16px, or iOS zooms the page to it. */
.touchui-input { position: fixed; top: 0; left: 0; width: 1px; height: 1px; opacity: 0; font-size: 16px; border: 0; padding: 0; z-index: -1; }
`;

/** Where a control sits: `at` from its corner of the safe area. */
function place(el: HTMLElement, [corner, x, y]: TouchButton["at"]) {
  for (const side of ["left", "right", "top", "bottom"] as const) el.style[side] = "";
  const h = corner[1] === "l" ? "left" : "right";
  const v = corner[0] === "t" ? "top" : "bottom";
  el.style[h] = `calc(env(safe-area-inset-${h}) + var(--thumb) * ${x})`;
  el.style[v] = `calc(env(safe-area-inset-${v}) + var(--thumb) * ${y})`;
}

/** The game's frame on the page: its canvas' pixels, fitted into the canvas' box (index.html
 * canvas.game: object-fit contain, centred); the viewport if there is none yet. */
function frameRect(view: DOMRect): DOMRect {
  const canvas = document.querySelector<HTMLCanvasElement>("canvas.game");
  const box = canvas?.getBoundingClientRect();
  if (!canvas || !box || !box.width || !canvas.width || !canvas.height) return view;
  const k = Math.min(box.width / canvas.width, box.height / canvas.height);
  const [w, h] = [canvas.width * k, canvas.height * k];
  return new DOMRect(box.left + (box.width - w) / 2, box.top + (box.height - h) / 2, w, h);
}

/** The on-screen controls for a program, shown on the first touch on a touch device. */
export class TouchControls {
  private root = document.createElement("div");
  /** Keys held, counted (the stick and a button may hold the same key). */
  private held = new Map<string, number>();
  /** When each held action was pressed (performance.now()), for MIN_PRESS_MS. */
  private pressedAt = new Map<string, number>();
  /** framesShown() at each held action's press. */
  private pressedFrame = new Map<string, number>();
  private modeChip: HTMLElement | undefined;
  /** Mouse buttons the controls hold down. */
  private mouseHeld = new Set<0 | 1 | 2>();

  constructor(
    private layout: TouchLayout,
    private sink: TouchSink,
  ) {
    const param = new URLSearchParams(window.location.search).get("touchui");
    if (param === "0") return;
    const show = () => this.show();
    // At once on a touch screen; elsewhere at its first touch. Not on a coarse pointer alone: a desktop
    // whose browser reports one (a tablet or pen driver) but no touch points would show the controls
    // over a mouse (issue 307).
    if (param === "1" || (window.matchMedia("(pointer: coarse)").matches && hasTouch())) show();
    else window.addEventListener("touchstart", show, { once: true, capture: true });
  }

  /** Play mode (controls, mouse-look) or Mouse mode (touch as a mouse). */
  get playing(): boolean {
    return this.root.isConnected && !this.root.classList.contains("hidden");
  }
  setPlaying(on: boolean) {
    if (!on) this.releaseAll();
    this.root.classList.toggle("hidden", !on);
    this.sink.touchLook = on && this.layout.look ? this.layout.look * lookSpeed() : undefined;
    const curve = new LookCurve(this.layout.lookY ?? 1);
    this.sink.lookShape = on && this.layout.look ? (dx, dy, t) => curve.shape(dx, dy, t) : undefined;
    // (Without `look`, touch is a mouse in both modes: the chip only shows and hides the controls.)
    const labels = this.layout.look ? ["Mode: Play", "Mode: Mouse"] : ["Controls: on", "Controls: off"];
    if (this.modeChip) this.modeChip.textContent = labels[on ? 0 : 1]!;
    // (After the label, whose width places the Keyboard chip; and the viewport may have changed
    // while the controls were hidden.)
    this.fit();
  }

  /** The buttons at their places: for the look stick where it is on, else as given. */
  private placeButtons() {
    const look = !!this.layout.lookStick && lookStickOn(this.layout);
    for (const [el, b] of this.buttonEls) place(el, (PHONE && b.atPhone) || (look && b.atLook) || b.at);
  }

  /** Fits the controls to the viewport, whatever it is (a phone either way up, an iPad, a window
   * of any size) and whenever it changes: the thumb's size, the chips clear of each other and of
   * the page's ⋯ button, the buttons packed where they don't fit as the layout places them
   * (TouchLayout.pack), and the strip within the width it has. Measured from the elements as laid
   * out, so (but for the chips) only while the controls show. */
  private fit() {
    if (!this.root.isConnected) return;
    const view = this.root.getBoundingClientRect();
    THUMB = thumbFor(view.width, view.height);
    this.root.style.setProperty("--thumb", `${THUMB}px`);
    const safe = this.probe.getBoundingClientRect();
    // The Keyboard chip sits left of the mode chip: their places are in thumbs but their widths
    // aren't, so on a small thumb the usual place would be under the mode chip; and on a narrow
    // screen (a phone in portrait) that would reach the ⋯ button, so it goes below the mode chip.
    // (Both show with the controls hidden too; Mouse mode's places for them are the style sheet's.)
    if (this.kbdChip && this.modeChip) {
      const [mode, kbd] = [this.modeChip.getBoundingClientRect(), this.kbdChip.getBoundingClientRect()];
      const x = Math.max(2.4, 0.25 + (mode.width + 8) / THUMB);
      const menu = document.querySelector(".tmenu-button")?.getBoundingClientRect();
      const reaches = menu && menu.width > 0 && safe.right - x * THUMB - kbd.width < menu.right + 8;
      place(this.kbdChip, reaches ? ["tr", 0.25, 0.3 + (mode.height + 6) / THUMB] : ["tr", x, 0.3]);
    }
    if (!this.playing) return;
    this.packed = false;
    this.placeButtons();
    if (this.stripRow && this.layout.stripAt) place(this.stripRow, this.layout.stripAt);
    this.fitStrip(view, safe);
    if ((this.layout.pack ?? !this.layout.stick) && (view.height > view.width || this.collisions().length)) {
      this.packed = true;
      this.pack(view, safe);
    }
    if (FIT_LOG) {
      const box = (r: DOMRect) => [r.left, r.top, r.right, r.bottom].map(Math.round);
      console.log(`touchui fit ${JSON.stringify({ view: [view.width, view.height], thumb: THUMB, packed: this.packed, bad: this.collisions(), frame: box(frameRect(view)), rects: this.rects().map(([name, r]) => [name, ...box(r)]) })}`);
    }
  }
  private packed = false;

  /** Packs the buttons into the screen's margin, in thumbs from its bottom right corner, for any
   * viewport. The big buttons (the main actions) go along the bottom from the corner. In landscape
   * the others go up the right edge above them, in as many columns as the height between the
   * bottom and the chips takes (one on a tall screen, two on a phone); in portrait they go on
   * leftwards along the bottom, in more rows above if the width runs out, which is below the game
   * (a band across the middle). A placed strip (`stripAt`) keeps clear of them: left of the big
   * buttons in landscape, above the buttons in portrait. */
  private pack(view: DOMRect, safe: DOMRect) {
    const T = THUMB;
    const [bigs, smalls] = [this.buttonEls.filter(([, b]) => b.big), this.buttonEls.filter(([, b]) => !b.big)];
    // The big buttons' row: how far it reaches from the right edge, and its top.
    const gap = PACK_PITCH - 1;
    bigs.forEach(([el], i) => place(el, ["br", 0.45 + PACK_BIG / 2 + i * (PACK_BIG + gap), 0.65 + PACK_BIG / 2]));
    const bigLeft = bigs.length ? 0.45 + bigs.length * (PACK_BIG + gap) - gap : 0;
    const bigTop = bigs.length ? 0.65 + PACK_BIG + 0.15 : 0.25;
    const strip = this.stripRow && this.layout.stripAt ? this.stripRow : undefined;
    const n = smalls.length;
    if (view.height <= view.width) {
      // Landscape. The height there is, up to the chips in the top right corner.
      let top = safe.top;
      for (const chip of [this.modeChip, this.kbdChip]) {
        const r = chip?.getBoundingClientRect();
        if (r && r.width > 0 && r.bottom < view.top + view.height / 2) top = Math.max(top, r.bottom + 4);
      }
      const rows = Math.max(1, Math.floor(((safe.bottom - top) / T - bigTop + gap) / PACK_PITCH));
      const perCol = Math.ceil(n / Math.ceil(n / rows));
      smalls.forEach(([el], i) => place(el, ["br", PACK_EDGE + Math.floor(i / perCol) * PACK_PITCH, bigTop + 0.5 + (i % perCol) * PACK_PITCH]));
      if (strip) {
        // Where the layout has it, clear of the big buttons; closer to them (half a thumb) on a
        // screen so narrow that it would wrap there; and if it wraps even so, back where it was
        // and clear of the columns above, which two rows may reach.
        const at = this.layout.stripAt!;
        const usual = Math.max(at[1], bigLeft + 0.75);
        place(strip, ["br", usual, at[2]]);
        this.fitStrip(view, safe);
        if (strip.style.maxWidth) {
          place(strip, ["br", bigLeft + 0.5, at[2]]);
          this.fitStrip(view, safe);
          const columns = PACK_EDGE + 0.5 + (Math.ceil(n / perCol) - 1) * PACK_PITCH;
          if (strip.style.maxWidth) place(strip, ["br", Math.max(usual, columns + gap), at[2]]);
        }
      }
    } else {
      // Portrait. The first row is what is left of the big buttons', the rest the whole width.
      const first = bigs.length ? bigLeft + gap + 0.5 : PACK_EDGE;
      const y0 = bigs.length ? 0.65 + PACK_BIG / 2 : PACK_EDGE;
      const fits = (from: number) => Math.max(1, Math.floor((safe.width / T - 0.25 - 0.5 - from) / PACK_PITCH) + 1);
      const [cap0, cap] = [fits(first), fits(PACK_EDGE)];
      // The rows above the first: above the big buttons, or (none: StarCraft's layout) a pitch
      // above the first row.
      const y1 = bigs.length ? bigTop + 0.5 : y0 + PACK_PITCH;
      let topRow = bigs.length ? bigTop - 0.15 : 0;
      smalls.forEach(([el], i) => {
        const row = i < cap0 ? 0 : 1 + Math.floor((i - cap0) / cap);
        const col = i < cap0 ? i : (i - cap0) % cap;
        const y = row === 0 ? y0 : y1 + (row - 1) * PACK_PITCH;
        place(el, ["br", (row === 0 ? first : PACK_EDGE) + col * PACK_PITCH, y]);
        topRow = Math.max(topRow, y + 0.5);
      });
      if (strip) place(strip, ["br", 0.25, topRow + 0.15]);
    }
    this.fitStrip(view, safe);
  }

  /** A placed strip within the width it has, from its right edge to the safe area's left edge or
   * the game's HUD beside it: its keys close up, and if that isn't enough it wraps into two rows
   * (or more) of bigger keys. */
  private fitStrip(view: DOMRect, safe: DOMRect) {
    const strip = this.stripRow;
    if (!strip?.classList.contains("placed")) return;
    const n = strip.childElementCount;
    for (const prop of ["gap", "max-width", "--key-w", "--key-h"]) strip.style.removeProperty(prop);
    const at = strip.getBoundingClientRect();
    // The HUD, if it is on the frame's left edge and beside the strip.
    let left = safe.left;
    const hud = this.layout.hud;
    if (hud && hud.rect[0] <= 0) {
      const frame = frameRect(view);
      const right = frame.left + hud.rect[2] * (hud.per === "height" ? frame.height : frame.width);
      const [y0, y1] = [frame.top + hud.rect[1] * frame.height, frame.top + hud.rect[3] * frame.height];
      if (at.top < y1 && at.bottom > y0) left = Math.max(left, right);
    }
    const room = at.right - left - STRIP_GAP;
    const gap = Math.floor((room - n * STRIP_KEY) / Math.max(1, n - 1));
    if (gap >= STRIP_GAP) return;
    if (gap >= STRIP_GAP_MIN) {
      strip.style.gap = `${gap}px`;
      return;
    }
    const rows = Math.max(2, Math.ceil((n * (STRIP_KEY + STRIP_GAP) - STRIP_GAP) / Math.max(room, STRIP_KEY)));
    const per = Math.ceil(n / rows);
    const width = Math.min(STRIP_KEY_WIDE, Math.max(STRIP_KEY, Math.floor((room - (per - 1) * STRIP_GAP) / per)));
    strip.style.setProperty("--key-w", `${width}px`);
    strip.style.setProperty("--key-h", `${STRIP_KEY_TALL}px`);
    strip.style.maxWidth = `${per * (width + STRIP_GAP) - STRIP_GAP}px`;
  }

  /** The controls that show (buttons, the strip, the chips) and the page's ⋯ button, with their
   * boxes on the page. */
  private rects(): [string, DOMRect][] {
    const els = [...this.root.querySelectorAll<HTMLElement>(":scope > .btn, :scope > .strip, :scope > .chip"), document.querySelector<HTMLElement>(".tmenu-button")];
    const out: [string, DOMRect][] = [];
    for (const el of els) {
      const r = el?.getBoundingClientRect();
      if (r && r.width > 0 && r.height > 0) out.push([el!.classList.contains("strip") ? "strip" : el!.textContent ?? "", r]);
    }
    return out;
  }

  /** What doesn't fit as placed: pairs of controls whose boxes overlap, and controls that reach
   * out of the safe area. */
  private collisions(): string[] {
    const safe = this.probe.getBoundingClientRect();
    const rects = this.rects();
    const bad: string[] = [];
    const slack = 1; // (Sub-pixel edges.)
    rects.forEach(([name, r], i) => {
      if (r.left < safe.left - slack || r.top < safe.top - slack || r.right > safe.right + slack || r.bottom > safe.bottom + slack) bad.push(`${name}: off screen`);
      for (const [other, o] of rects.slice(i + 1)) {
        if (r.left < o.right - slack && o.left < r.right - slack && r.top < o.bottom - slack && o.top < r.bottom - slack) bad.push(`${name} / ${other}`);
      }
    });
    return bad;
  }
  private probe = document.createElement("div");
  private kbdChip: HTMLElement | undefined;
  private stripRow: HTMLElement | undefined;

  private show() {
    if (this.root.isConnected) return;
    const style = document.createElement("style");
    style.textContent = STYLE;
    document.head.appendChild(style);
    this.root.className = this.layout.look ? "touchui" : "touchui fixed";
    if (this.layout.stick) this.addStick(this.layout.stick);
    if (this.layout.lookStick && this.layout.look) this.addLookStick();
    for (const b of this.layout.buttons) this.addButton(b);
    if (PHONE && this.layout.morePhone && this.layout.buttons.some((b) => b.more)) {
      const more = document.createElement("div");
      more.className = "btn";
      more.textContent = "More";
      place(more, this.layout.morePhone);
      this.root.appendChild(more);
      this.press(more, () => more.classList.toggle("on", this.root.classList.toggle("more-open")));
    }
    this.probe.className = "probe keep";
    this.root.appendChild(this.probe);
    // The look stick's setting moves the buttons that have a place for it.
    this.placeButtons();
    window.addEventListener(SETTINGS_EVENT, () => this.fit());
    if (this.layout.strip) this.addStrip(this.layout.strip, this.layout.stripAt);
    this.addRing();
    if (this.layout.back) {
      const back = this.chip("‹ Back", ["bl", 0.25, 0.3]);
      back.classList.add("keep", "back");
      this.press(back, () => {
        this.tap(this.layout.back!);
        this.setPlaying(true);
      });
    }
    this.modeChip = this.chip("", ["tr", 0.25, 0.3]);
    this.modeChip.classList.add("keep", "mode");
    this.press(this.modeChip, () => this.setPlaying(!this.playing));
    if (this.layout.keyboard) this.addKeyboard();
    document.body.appendChild(this.root);
    this.sink.secondFingerEscape = false;
    this.sink.lookTapsMove = !this.layout.playTapsStay;
    this.setPlaying(this.layout.start !== "mouse");
    // The viewport changes (the device turns, Safari's bars come and go, a window is resized, an
    // iPad's split view), or the game's frame does (its canvas' size: the strip and a HUD): fit
    // again, once per frame.
    let pending = false;
    const refit = () => {
      if (pending) return;
      pending = true;
      requestAnimationFrame(() => {
        pending = false;
        this.fit();
      });
    };
    window.addEventListener("resize", refit);
    window.addEventListener("orientationchange", refit);
    window.visualViewport?.addEventListener("resize", refit);
    const frames = new MutationObserver(() => {
      const canvas = document.querySelector("canvas.game");
      if (canvas) frames.observe(canvas, { attributes: true, attributeFilter: ["width", "height"] });
      refit();
    });
    frames.observe(document.body, { childList: true });
    const canvas = document.querySelector("canvas.game");
    if (canvas) frames.observe(canvas, { attributes: true, attributeFilter: ["width", "height"] });
    // Whatever the controls hold is let go when the page can't see the fingers any more (and when
    // the program pauses: host.ts calls release).
    window.addEventListener("blur", () => this.releaseAll());
    document.addEventListener("visibilitychange", () => document.hidden && this.releaseAll());
    window.addEventListener("pagehide", () => this.releaseAll());
    document.addEventListener("freeze", () => this.releaseAll());
    // Look speed changed in the ⋯ menu.
    window.addEventListener("theseus-look-speed", () => this.playing && this.setPlaying(true));
    (globalThis as any).touchControls = this; // for tests
  }

  private chip(label: string, at: TouchButton["at"]): HTMLElement {
    const el = document.createElement("div");
    el.className = "chip";
    el.textContent = label;
    place(el, at);
    this.root.appendChild(el);
    return el;
  }

  /** `fn` on each press of `el` (a finger landing on it). */
  private press(el: HTMLElement, fn: () => void) {
    el.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      e.stopPropagation();
      fn();
    });
  }

  /** The buttons, to place again when the look stick's setting changes. */
  private buttonEls: [HTMLElement, TouchButton][] = [];

  private addButton(b: TouchButton) {
    const el = document.createElement("div");
    el.className = `btn${b.big ? " big" : ""}${b.label.length > 7 ? " long" : ""}${PHONE && b.more ? " more" : ""}${PHONE && b.phoneMouseOnly ? " keep mouseonly" : ""}`;
    el.textContent = b.label;
    place(el, b.at);
    this.buttonEls.push([el, b]);
    this.root.appendChild(el);
    let finger: number | undefined;
    let at: [number, number] = [0, 0];
    let downAt = 0;
    // The fingers holding the button down (issue 1791): a second finger landing on a button already
    // down presses nothing more, and only the last one's lift lets go.
    const fingers = new Set<number>();
    el.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      capture(el, e.pointerId);
      if (el.classList.contains("down") && (b.mode || (b.action && !b.toggle && !b.opens && !(b.oneShot && this.latched.has(el))))) {
        fingers.add(e.pointerId);
        return;
      }
      fingers.clear();
      if (b.mode) {
        fingers.add(e.pointerId);
        el.classList.add("down");
        this.sink.touchMode = b.mode;
      } else if (!b.action) {
        return;
      } else if (b.toggle) {
        const on = !el.classList.contains("on");
        el.classList.toggle("on", on);
        this.act(b.action, on);
      } else if (b.opens) {
        // A menu opens: Mouse mode, so taps reach it (first: switching lets go of what is held).
        this.setPlaying(false);
        this.act(b.action, true);
        this.act(b.action, false);
      } else if (b.oneShot && this.latched.has(el)) {
        // Latched, and tapped again: let go.
        this.unlatch(el);
      } else {
        el.classList.add("down");
        fingers.add(e.pointerId);
        this.act(b.action, true);
        [finger, at, downAt] = [e.pointerId, [e.clientX, e.clientY], performance.now()];
      }
    });
    if (b.aim && b.action) {
      const curve = new LookCurve(this.layout.lookY ?? 1);
      el.addEventListener("pointermove", (e) => {
        if (e.pointerId !== finger || this.sink.touchLook === undefined) return;
        this.sink.look(...curve.shape(e.clientX - at[0], e.clientY - at[1], e.timeStamp));
        at = [e.clientX, e.clientY];
      });
    }
    const up = (e: PointerEvent) => {
      fingers.delete(e.pointerId);
      if (e.pointerId === finger) finger = undefined;
      if (fingers.size || !el.classList.contains("down")) return;
      el.classList.remove("down");
      if (b.mode) this.sink.touchMode = "select";
      else if (b.oneShot && b.action && performance.now() - downAt < ONE_SHOT_MS) {
        // A short tap: the key stays down for the next tap on the game or strip key.
        el.classList.add("on");
        this.latched.set(el, b.action);
      } else if (b.action) this.act(b.action, false);
    };
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
    el.addEventListener("lostpointercapture", up);
  }

  /** `oneShot` buttons latched (their keys down), by element. */
  private latched = new Map<HTMLElement, PadAction>();
  private unlatch(el: HTMLElement) {
    const action = this.latched.get(el);
    if (!action) return;
    this.latched.delete(el);
    el.classList.remove("on");
    this.act(action, false);
  }
  /** The latched modifiers' use has gone to the game: let them go. */
  private unlatchAll() {
    for (const el of [...this.latched.keys()]) this.unlatch(el);
  }

  /** The ring at a long-press that has armed an order (host.ts MessageQueue.holdRight "lift"). It shows
   * in either mode (`keep`): long-presses order whether or not the controls show. */
  private addRing() {
    const ring = document.createElement("div");
    ring.className = "ring keep";
    this.root.appendChild(ring);
    this.sink.onTouchArmed = (at) => {
      ring.classList.toggle("on", at !== undefined);
      if (at) [ring.style.left, ring.style.top] = [`${at[0]}px`, `${at[1]}px`];
    };
    if (this.layout.buttons.some((b) => b.oneShot)) this.sink.onTouchClick = () => this.unlatchAll();
  }

  private addStrip(keys: NonNullable<TouchLayout["strip"]>, at?: TouchButton["at"]) {
    const row = document.createElement("div");
    row.className = "strip";
    if (at) {
      row.classList.add("placed");
      place(row, at);
    }
    for (const k of keys) {
      const el = document.createElement("div");
      el.className = "key";
      el.textContent = k.label;
      el.addEventListener("pointerdown", (e) => {
        e.preventDefault();
        el.classList.add("down");
        this.act({ key: k.key }, true);
        this.act({ key: k.key }, false);
        // (After the key's own release, which waits out its least press: see act.)
        if (this.latched.size) setTimeout(() => this.unlatchAll(), Math.max(MIN_PRESS_MS, this.layout.press ?? 0) + 40);
        setTimeout(() => el.classList.remove("down"), 120);
      });
      row.appendChild(el);
    }
    this.root.appendChild(row);
    this.stripRow = row;
  }

  /** The stick. Its base sits at a fixed spot; with Floating stick on, a touch in `zone` (the
   * lower left, under the buttons) moves it to where the thumb landed, the knob follows the thumb
   * from there, and past the rim the centre trails the thumb; on release it glides back. */
  private addStick(stick: NonNullable<TouchLayout["stick"]>) {
    // The zone first: the base and the buttons, added after it, sit above it.
    const zone = document.createElement("div");
    zone.className = "zone";
    this.root.appendChild(zone);
    const base = document.createElement("div");
    base.className = "stick";
    const knob = document.createElement("div");
    knob.className = "knob";
    base.appendChild(knob);
    place(base, ["bl", 1.6, 1.6]);
    this.root.appendChild(base);
    const radius = STICK_R;
    const hold = (code: string, down: boolean) => this.hold(code, down);
    // One per axis (x: strafe or turn, y: forward or back), and the gait keys.
    const cfg = stick.pulse ?? { period: 0, min: 0 };
    const axes = [new Pulse(hold, cfg), new Pulse(hold, cfg)];
    let extra = new Set<string>();
    const setExtra = (keys: Set<string>) => {
      for (const k of extra) if (!keys.has(k)) this.hold(k, false);
      for (const k of keys) if (!extra.has(k)) this.hold(k, true);
      extra = keys;
    };
    let finger: number | undefined;
    /** The stick's centre (page px), where the finger landed, when, and whether it has leaned. */
    let origin: [number, number] = [0, 0];
    let home: [number, number] = [0, 0];
    let tap: { at: [number, number]; t: number; id: number } | undefined;
    const floats = () => stickFloats();
    const showBase = () => {
      base.style.transform = `translate(${origin[0] - home[0]}px, ${origin[1] - home[1]}px)`;
    };
    const move = (cx: number, cy: number) => {
      let [x, y] = [(cx - origin[0]) / radius, (cy - origin[1]) / radius];
      let m = Math.hypot(x, y);
      if (m > 1) {
        // Past the rim: a floating stick's centre trails the thumb, so it never needs re-grabbing.
        if (floats()) {
          origin = [cx - (x / m) * radius, cy - (y / m) * radius];
          showBase();
        }
        [x, y, m] = [x / m, y / m, 1];
      }
      knob.style.transform = `translate(${x * radius}px, ${y * radius}px)`;
      const [fwd, back, strafeLeft, strafeRight] = stick.keys;
      const [left, right] = stick.turn && stickTurns() ? stick.turn : [strafeLeft, strafeRight];
      const gait = new Set<string>();
      let duty: [number, number];
      if (stick.pulse) {
        // The circle stretched to a square (a diagonal at the rim is full on both axes), then each
        // axis' lean from the dead zone to full as the duty.
        const sq = Math.max(Math.abs(x), Math.abs(y));
        const k = sq > 0 ? m / sq : 0;
        const d = (v: number) => Math.min(1, Math.max(0, (Math.abs(v) * k - STICK_DEAD) / (STICK_FULL - STICK_DEAD)));
        duty = [d(x), d(y)];
      } else {
        duty = [Math.abs(x) > STICK_LEAN ? 1 : 0, Math.abs(y) > STICK_LEAN ? 1 : 0];
        if ((duty[0] || duty[1]) && stick.walkKey && m < (stick.walk ?? 0)) gait.add(stick.walkKey);
      }
      if (stick.runKey && m >= STICK_RUN) gait.add(stick.runKey);
      if (tap && (duty[0] || duty[1])) tap = undefined; // It moves: not a tap.
      axes[0]!.set(duty[0] ? (x < 0 ? left : right) : undefined, duty[0]);
      axes[1]!.set(duty[1] ? (y < 0 ? fwd : back) : undefined, duty[1]);
      setExtra(gait);
    };
    const down = (e: PointerEvent) => {
      e.preventDefault();
      if (finger !== undefined) return;
      const el = e.currentTarget as HTMLElement;
      if (el === zone && !floats()) return;
      finger = e.pointerId;
      capture(el, e.pointerId);
      base.style.transition = "none";
      base.style.transform = "";
      const r = base.getBoundingClientRect();
      home = [r.left + r.width / 2, r.top + r.height / 2];
      origin = floats() ? [e.clientX, e.clientY] : home;
      base.classList.add("active");
      showBase();
      tap = floats() ? { at: [e.clientX, e.clientY], t: performance.now(), id: e.pointerId } : undefined;
      move(e.clientX, e.clientY);
    };
    const moved = (e: PointerEvent) => {
      if (e.pointerId === finger) move(e.clientX, e.clientY);
    };
    const up = (e: PointerEvent) => {
      if (e.pointerId !== finger) return;
      finger = undefined;
      settle();
      for (const a of axes) a.set(undefined, 0);
      setExtra(new Set());
      // A floating stick's touch that lifted at once without leaning: a tap on the game (a
      // conversation choice, say), as if the zone weren't there.
      const t = tap;
      tap = undefined;
      if (t && e.type === "pointerup" && performance.now() - t.t < STICK_TAP_MS) tapGame(t.at, t.id);
    };
    /** The knob back to the centre, the base back to its spot. */
    const settle = () => {
      knob.style.transform = "";
      base.style.transition = "";
      base.style.transform = "";
      base.classList.remove("active");
    };
    for (const el of [zone, base]) {
      el.addEventListener("pointerdown", down);
      el.addEventListener("pointermove", moved);
      el.addEventListener("pointerup", up);
      el.addEventListener("pointercancel", up);
      el.addEventListener("lostpointercapture", up);
    }
    const applySettings = () => zone.classList.toggle("off", !floats());
    applySettings();
    window.addEventListener(SETTINGS_EVENT, applySettings);
    this.releaseStick = () => {
      finger = undefined;
      tap = undefined;
      settle();
      for (const a of axes) a.reset();
      extra = new Set();
    };
  }
  private releaseStick = () => {};

  /** The look stick (see the header): floats where the right thumb lands in the look zone; the
   * knob's lean sets a turn rate, sent through `look` every animation frame while held. */
  private addLookStick() {
    const zone = document.createElement("div");
    zone.className = "zone look";
    this.root.appendChild(zone);
    const base = document.createElement("div");
    base.className = "stick look";
    const knob = document.createElement("div");
    knob.className = "knob";
    base.appendChild(knob);
    // Placed by its centre at the thumb: from the zone's corner, moved by transform.
    place(base, ["br", 0, 0]);
    this.root.appendChild(base);
    const radius = STICK_R;
    const yFactor = this.layout.lookY ?? 1;
    let finger: number | undefined;
    let origin: [number, number] = [0, 0];
    let home: [number, number] = [0, 0];
    let knobAt: [number, number] = [0, 0];
    let tap: { at: [number, number]; t: number; id: number } | undefined;
    let raf: number | undefined;
    let last = 0;
    /** Look events sent (dx, dy page px per frame), for tests. */
    const stats = ((globalThis as any).lookStickStats = { frames: 0, sent: [] as [number, number, number][] });
    const frame = (t: number) => {
      raf = requestAnimationFrame(frame);
      // A frame's share of the rate, by the time since the last: the turn rate holds however
      // seldom the page gets an animation frame (an iPad busy with a slow game); a gap over
      // 250 ms (the page was hidden or paused) counts as that much.
      const dt = Math.min(Math.max(t - last, 0), 250) / 1000;
      last = t;
      if (finger === undefined || this.sink.touchLook === undefined) return;
      const [rx, ry] = lookStickRate(knobAt[0], knobAt[1], yFactor);
      if (!rx && !ry) return;
      this.sink.look(rx * dt, ry * dt);
      stats.frames++;
      if (stats.sent.length < 2000) stats.sent.push([Math.round(t), rx * dt, ry * dt]);
    };
    const showBase = () => {
      base.style.transform = `translate(${origin[0] - home[0]}px, ${origin[1] - home[1]}px)`;
    };
    const move = (cx: number, cy: number) => {
      let [x, y] = [(cx - origin[0]) / radius, (cy - origin[1]) / radius];
      const m = Math.hypot(x, y);
      if (m > 1) {
        // Past the rim the centre trails the thumb, as the left stick's does.
        origin = [cx - (x / m) * radius, cy - (y / m) * radius];
        showBase();
        [x, y] = [x / m, y / m];
      }
      knobAt = [x, y];
      knob.style.transform = `translate(${x * radius}px, ${y * radius}px)`;
      if (tap && m > LOOK_STICK_DEAD) tap = undefined; // It leans: not a tap.
    };
    const stop = () => {
      finger = undefined;
      tap = undefined;
      knobAt = [0, 0];
      knob.style.transform = "";
      base.classList.remove("active");
      if (raf !== undefined) cancelAnimationFrame(raf);
      raf = undefined;
    };
    zone.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      if (finger !== undefined) return;
      finger = e.pointerId;
      capture(zone, e.pointerId);
      base.style.transform = "";
      base.classList.add("active");
      const r = base.getBoundingClientRect();
      home = [r.left + r.width / 2, r.top + r.height / 2];
      origin = [e.clientX, e.clientY];
      showBase();
      tap = { at: [e.clientX, e.clientY], t: performance.now(), id: e.pointerId };
      move(e.clientX, e.clientY);
      last = performance.now();
      if (raf === undefined) raf = requestAnimationFrame(frame);
    });
    zone.addEventListener("pointermove", (e) => {
      if (e.pointerId === finger) move(e.clientX, e.clientY);
    });
    const up = (e: PointerEvent) => {
      if (e.pointerId !== finger) return;
      const t = tap;
      stop();
      // Lifted at once without leaning: a tap on the game (Duke, Deus Ex: fire).
      if (t && e.type === "pointerup" && performance.now() - t.t < STICK_TAP_MS) tapGame(t.at, t.id);
    };
    zone.addEventListener("pointerup", up);
    zone.addEventListener("pointercancel", up);
    zone.addEventListener("lostpointercapture", up);
    const applySettings = () => {
      const on = lookStickOn(this.layout);
      zone.classList.toggle("off", !on);
      if (!on) stop();
    };
    applySettings();
    window.addEventListener(SETTINGS_EVENT, applySettings);
    const releaseLeft = this.releaseStick;
    this.releaseStick = () => {
      releaseLeft();
      stop();
    };
  }

  /** The soft keyboard: a chip that focuses a hidden text field (iOS shows its keyboard only for
   * a field focused from a tap: `click`, not pointerdown), whose input becomes the program's
   * keys. Soft keyboards' keydown events may carry no `code`, so text is taken from beforeinput
   * (characters, deletions, line breaks); the field's own key events don't reach the page's
   * keyboard handler (host.ts listenKeys), which would send them twice. */
  private addKeyboard() {
    const chip = this.chip("Keyboard", ["tr", 2.4, 0.3]);
    chip.classList.add("keep", "kbd");
    this.kbdChip = chip;
    const input = document.createElement("input");
    Object.assign(input, { type: "text", className: "touchui-input", autocomplete: "off", spellcheck: false, enterKeyHint: "done" });
    input.setAttribute("autocorrect", "off");
    input.setAttribute("autocapitalize", "off");
    input.setAttribute("aria-label", "Keyboard input for the game");
    // A character always in the field, so Backspace has something to delete (and fires).
    const SENTINEL = " ";
    const reset = () => {
      input.value = SENTINEL;
      input.setSelectionRange(1, 1);
    };
    chip.addEventListener("pointerdown", (e) => {
      e.preventDefault(); // (Keeps the field's focus: pointerdown elsewhere would blur it.)
      e.stopPropagation();
    });
    chip.addEventListener("click", () => {
      if (document.activeElement === input) return input.blur();
      reset();
      input.focus();
    });
    input.addEventListener("focus", () => chip.classList.add("on"));
    input.addEventListener("blur", () => chip.classList.remove("on"));
    for (const type of ["keydown", "keyup"]) {
      input.addEventListener(type, (ev) => {
        const e = ev as KeyboardEvent;
        e.stopPropagation();
        // Keys that make no text go straight through (a hardware keyboard, or the soft keyboard's
        // Return); text comes from beforeinput.
        const special = SPECIAL_KEYS[e.key];
        if (!special) return;
        e.preventDefault();
        if (e.type === "keydown") this.typeKey(special, false);
        // Return or Escape ends the entry (a name, a code): the soft keyboard goes away.
        if (e.key === "Escape" || e.key === "Enter") input.blur();
      });
    }
    input.addEventListener("beforeinput", (e) => {
      e.preventDefault();
      if (e.inputType === "deleteContentBackward") this.typeKey("Backspace", false);
      else if (e.inputType === "insertLineBreak" || e.inputType === "insertParagraph") {
        this.typeKey("Enter", false);
        input.blur();
      }
      else if (e.data) for (const ch of e.data) this.typeChar(ch);
      reset();
    });
    // (Should a browser ignore preventDefault on beforeinput (composition), text arrives here.)
    input.addEventListener("input", () => {
      const text = input.value.slice(SENTINEL.length);
      if (text) for (const ch of text) this.typeChar(ch);
      reset();
    });
    document.body.appendChild(input);
    (globalThis as any).touchKeyboard = input; // for tests
  }

  /** Typed keys, in order, each step after the last (shift, key down, key up). */
  private typing: Promise<void> = Promise.resolve();
  private typeKey(code: string, shift: boolean) {
    // (A step that throws is logged, and the next still comes: issue 966.)
    const run = (fn: () => void) => {
      try {
        fn();
      } catch (e) {
        console.error(`soft keyboard: ${e}`);
      }
    };
    const step = (fn: () => void, ms: number) =>
      (this.typing = this.typing.then(() => new Promise((ok) => setTimeout(() => (run(fn), ok()), ms))));
    if (shift) step(() => this.sink.key("ShiftLeft", true), 0);
    step(() => this.sink.key(code, true), 10);
    step(() => this.sink.key(code, false), 20);
    if (shift) step(() => this.sink.key("ShiftLeft", false), 10);
  }
  private typeChar(ch: string) {
    const k = charKey(ch);
    if (k) this.typeKey(k[0], k[1]);
  }

  /** Per action, a release still waiting (MIN_PRESS_MS, frames): what comes for that action
   * meanwhile waits for it, in order. A re-press during the wait was let go of by the first
   * release, up to 2 s early. */
  private pendingAct = new Map<string, Promise<void>>();
  /** Bumped when everything is let go (releaseAll): a press still queued then is dropped. */
  private actGen = 0;

  private act(action: PadAction, down: boolean) {
    const id = "key" in action ? action.key : "mouse" in action ? `mouse${action.mouse}` : "";
    const before = id ? this.pendingAct.get(id) : undefined;
    const gen = this.actGen;
    // (A step queued from before everything was let go (releaseAll) is dropped: a press would
    // hold what was let go, a release would let go of a hold made since, issue 968.)
    if (before) return this.chainAct(id, before.then(() => (gen !== this.actGen ? undefined : this.step(action, down, id))));
    const later = this.step(action, down, id);
    if (later) this.chainAct(id, later);
  }

  private chainAct(id: string, p: Promise<void>) {
    this.pendingAct.set(id, p);
    void p.then(() => {
      if (this.pendingAct.get(id) === p) this.pendingAct.delete(id);
    });
  }

  /** Press or release now, or (a release too soon) a promise of the release. */
  private step(action: PadAction, down: boolean, id: string): Promise<void> | undefined {
    if (!down && id) {
      // At least MIN_PRESS_MS down, and two frames shown since the press, so the program sees
      // the press however slowly it draws (frames.ts).
      const at = this.pressedAt.get(id) ?? 0;
      const held = performance.now() - at;
      const least = Math.max(MIN_PRESS_MS, this.layout.press ?? 0);
      const frame = this.pressedFrame.get(id) ?? 0;
      if (held < least || (framesShown() - frame < FRAMES && framesAwaited() && held < 2000)) {
        // (Not once everything was let go meanwhile (releaseAll): this press was let go of
        // then, and the button may be held again since, issue 968.)
        const gen = this.actGen;
        return pressHeld(frame, at, least).then(() => {
          if (gen === this.actGen) this.apply(action, false, id);
        });
      }
    }
    this.apply(action, down, id);
    return undefined;
  }

  private apply(action: PadAction, down: boolean, id: string) {
    if (down && id) {
      this.pressedAt.set(id, performance.now());
      this.pressedFrame.set(id, framesShown());
    }
    if ("key" in action) this.hold(action.key, down);
    else if ("mouse" in action) {
      if (down) this.mouseHeld.add(action.mouse);
      else this.mouseHeld.delete(action.mouse);
      this.sink.mouse(action.mouse, down);
    } else if ("wheel" in action) {
      if (down) this.sink.wheel(action.wheel);
    }
  }

  /** A key held by the controls; only the first press and last release reach the program. */
  private hold(code: string, down: boolean) {
    const n = (this.held.get(code) ?? 0) + (down ? 1 : -1);
    if (n > 0) this.held.set(code, n);
    else this.held.delete(code);
    if (n === (down ? 1 : 0)) this.sink.key(code, down);
  }

  /** A key pressed and released. */
  private tap(code: string) {
    this.sink.key(code, true);
    void pressHeld(framesShown(), performance.now(), Math.max(40, this.layout.press ?? 0)).then(() => this.sink.key(code, false));
  }

  /** Let go of everything the controls hold (the program paused). */
  release() {
    if (this.root.isConnected) this.releaseAll();
  }

  private releaseAll() {
    this.actGen++;
    this.pendingAct.clear();
    for (const code of this.held.keys()) this.sink.key(code, false);
    this.held.clear();
    this.releaseStick();
    for (const button of this.mouseHeld) this.sink.mouse(button, false);
    this.mouseHeld.clear();
    // (Latched keys were among the held ones.)
    this.latched.clear();
    this.sink.touchMode = "select";
    for (const el of this.root.querySelectorAll(".btn.down, .btn.on")) el.classList.remove("down", "on");
  }
}

/** Keys (KeyboardEvent.key) the soft keyboard's field passes on as they are. */
const SPECIAL_KEYS: Record<string, string> = {
  Enter: "Enter", Escape: "Escape", Tab: "Tab", ArrowUp: "ArrowUp", ArrowDown: "ArrowDown",
  ArrowLeft: "ArrowLeft", ArrowRight: "ArrowRight", Home: "Home", End: "End", Delete: "Delete",
};

/** A character as a key on a US keyboard (KeyboardEvent.code) and whether Shift is held: the
 * program makes characters from keys and the Shift state (user32 char_for_key). */
const UNSHIFTED = "`1234567890-=[]\\;',./";
const SHIFTED = "~!@#$%^&*()_+{}|:\"<>?";
const CODES = ["Backquote", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9", "Digit0",
  "Minus", "Equal", "BracketLeft", "BracketRight", "Backslash", "Semicolon", "Quote", "Comma", "Period", "Slash"];
export function charKey(ch: string): [string, boolean] | undefined {
  if (/^[a-z]$/.test(ch)) return [`Key${ch.toUpperCase()}`, false];
  if (/^[A-Z]$/.test(ch)) return [`Key${ch}`, true];
  if (ch === " ") return ["Space", false];
  if (ch === "\n") return ["Enter", false];
  // (Typographic quotes and dashes iOS substitutes, as their plain forms.)
  const plain = ({ "‘": "'", "’": "'", "“": '"', "”": '"', "–": "-", "—": "-" } as Record<string, string>)[ch] ?? ch;
  let i = UNSHIFTED.indexOf(plain);
  if (i >= 0) return [CODES[i]!, false];
  i = SHIFTED.indexOf(plain);
  if (i >= 0) return [CODES[i]!, true];
  return undefined;
}

/** Pointer capture, where the pointer is a real one (a test's made-up events have none to
 * capture, and setPointerCapture throws for them). */
function capture(el: Element, pointerId: number) {
  try {
    el.setPointerCapture(pointerId);
  } catch {}
}

/** A tap on the game's canvas at page point `at`, as the finger's own would have been (host.ts:
 * the cursor goes there and clicks). */
function tapGame(at: [number, number], pointerId: number) {
  const canvas = document.querySelector("canvas.game");
  if (!canvas) return;
  const init = { pointerId, pointerType: "touch", isPrimary: true, clientX: at[0], clientY: at[1], button: 0, bubbles: true };
  canvas.dispatchEvent(new PointerEvent("pointerdown", { ...init, buttons: 1 }));
  canvas.dispatchEvent(new PointerEvent("pointerup", { ...init, buttons: 0 }));
}

/** The touch controls' settings for the page's menu (menu.ts), for a program's layout (if it has
 * one): Look speed (a layout that looks), Stick: strafe / turn (a stick with turn keys), Floating
 * stick; and for a program whose held finger right-clicks (host.ts Program.holdRight, its own
 * "now" or "lift"), Long-press orders and Hold to right-click: at once / on lift (kept per
 * program, `program`). None of these: undefined. */
export function touchSettings(layout: TouchLayout | undefined, holdRight?: "now" | "lift", program = ""): HTMLElement | undefined {
  layout ??= { buttons: [] };
  const wrap = document.createElement("div");
  // (Touch look speed only where there is touch: on a desktop it changes nothing, as a mouse never goes
  // through it; the mouse has its own speed, mousespeed.ts.)
  if (layout.look && hasTouch()) wrap.append(lookSlider());
  const changed = () => window.dispatchEvent(new Event(SETTINGS_EVENT));
  if (holdRight) {
    // Long-press orders' "On" says what a held finger does: it follows Hold to right-click (the
    // player's choice for this program, else the program's own), also as that one changes.
    const on = (w: string) => (w === "lift" ? "On (hold a finger still, lift: right click)" : "On (hold a finger still: right click)");
    const orders = choice("Long-press orders", HOLD_ORDERS_KEY, [["1", on(holdRightChoice(program, holdRight))], ["0", "Off (it presses the left button)"]], holdOrdersOn() ? "1" : "0", changed);
    const when: [string, string][] = [["now", "At once (moving on only moves the cursor)"], ["lift", "On lift (a ring shows; moving on drags)"]];
    const hold = choice("Hold to right-click", holdRightKey(program), when, holdRightChoice(program, holdRight), changed);
    const holdSelect = hold.querySelector("select")!;
    holdSelect.addEventListener("change", () => {
      const onOption = orders.querySelector<HTMLOptionElement>('option[value="1"]');
      if (onOption) onOption.textContent = on(holdSelect.value);
    });
    wrap.append(orders, hold);
  }
  if (layout.stick?.turn) {
    wrap.append(choice("Stick: strafe / turn", STICK_TURN_KEY, [["strafe", "Strafe (a drag on the game turns)"], ["turn", "Turn"]], stickTurns() ? "turn" : "strafe", changed));
  }
  if (layout.lookStick && layout.look) {
    wrap.append(choice("Look stick", LOOK_STICK_KEY, [["1", "On (right thumb: lean to turn)"], ["0", "Off (drag on the game to turn)"]], lookStickOn(layout) ? "1" : "0", changed));
  }
  if (layout.stick) {
    wrap.append(choice("Floating stick", STICK_FLOAT_KEY, [["1", "On (where the left thumb lands)"], ["0", "Off (fixed)"]], stickFloats() ? "1" : "0", changed));
  }
  return wrap.childElementCount ? wrap : undefined;
}

/** A setting chosen from a list, kept in localStorage under `key`. */
function choice(label: string, key: string, options: [string, string][], value: string, changed: () => void): HTMLElement {
  const wrap = document.createElement("label");
  wrap.className = "setting";
  const name = document.createElement("span");
  name.textContent = label;
  const select = document.createElement("select");
  for (const [v, text] of options) select.append(Object.assign(document.createElement("option"), { value: v, textContent: text }));
  select.value = value;
  select.addEventListener("change", () => {
    try {
      localStorage.setItem(key, select.value);
    } catch {}
    changed();
  });
  wrap.append(name, select);
  return wrap;
}

/** The Look speed slider. */
function lookSlider(): HTMLElement {
  const wrap = document.createElement("label");
  wrap.className = "setting";
  const name = document.createElement("span");
  const slider = document.createElement("input");
  Object.assign(slider, { type: "range", min: "0", max: String(LOOK_STEPS.length - 1), step: "1" });
  const nearest = (v: number) => LOOK_STEPS.reduce((b, s, i) => (Math.abs(s - v) < Math.abs(LOOK_STEPS[b]! - v) ? i : b), 0);
  slider.value = String(nearest(lookSpeed()));
  const label = () => (name.textContent = `Touch look speed: ${LOOK_STEPS[Number(slider.value)]}×`);
  label();
  slider.addEventListener("input", () => {
    label();
    try {
      localStorage.setItem(LOOK_KEY, String(LOOK_STEPS[Number(slider.value)]));
    } catch {}
    window.dispatchEvent(new Event("theseus-look-speed"));
  });
  wrap.append(name, slider);
  return wrap;
}

/** The layout for a program (?exe=), if it has one. */
export function touchLayoutFor(program: string): TouchLayout | undefined {
  return LAYOUTS[program];
}
