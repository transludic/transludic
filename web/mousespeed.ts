// Mouse speed: the factor on a mouse's motion under pointer lock (host.ts MessageQueue.lockedMotion), per
// program, chosen in the ⋯ menu. Separate from the touch controls' look speed (touchui.ts), which only
// touch reaches.
//
// The default is below 1. The page hands a program the browser's movementX/Y, the pointer's motion in CSS
// pixels, as Windows hands a program the cursor's motion. These games were tuned for the 400-800 DPI mice of
// their day. Deus Ex at its default MouseSensitivity 3 turns about 0.13 degrees per count, linearly (native
// dxd_prog, THESEUS_INPUT: look:2,0 shifts the view 2 px at 640x480, look:40,0 37 px; DefaultFOV 75; the page
// under pointer lock at speed 1: 19 px for 20 px of motion, in 1 or 10 px steps alike). That is about 50
// degrees per inch on a 400 DPI mouse, but 210 on today's 1600 DPI ones, and a player on the live demo spun
// around. At 0.5 the game cursor
// also moves about as fast on screen as the desktop pointer does on a page that shows the game's 640x480 at
// twice its size. That is also how fast it moves without the lock, where it goes under the pointer.

/** The factors offered (the ⋯ menu's slider). */
export const MOUSE_STEPS = [0.1, 0.15, 0.2, 0.25, 0.35, 0.5, 0.7, 0.85, 1, 1.25, 1.5, 2, 3];
/** The default: see above. */
export const MOUSE_SPEED_DEFAULT = 0.5;

const key = (program: string) => `theseus-mouse-speed-${program}`;
let program = "";
let cached: number | undefined;

/** The program whose setting applies (host.ts main). */
export function setMouseProgram(name: string) {
  program = name;
  cached = undefined;
}

/** The factor: ?mousespeed=, else the player's choice for this program, else the default. */
export function mouseSpeed(): number {
  if (cached !== undefined) return cached;
  const param = Number(new URLSearchParams(location.search).get("mousespeed"));
  let v = param > 0 ? param : NaN;
  if (!(v > 0)) {
    try {
      v = Number(localStorage.getItem(key(program)));
    } catch {}
  }
  return (cached = v > 0 ? v : MOUSE_SPEED_DEFAULT);
}

/** Keep the player's choice for this program. */
export function setMouseSpeed(v: number) {
  try {
    localStorage.setItem(key(program), String(v));
  } catch {}
  cached = v;
}

/** The ⋯ menu's "Mouse speed" slider for this program. */
export function mouseSlider(): HTMLElement {
  const wrap = document.createElement("label");
  wrap.className = "setting";
  const name = document.createElement("span");
  const slider = document.createElement("input");
  Object.assign(slider, { type: "range", min: "0", max: String(MOUSE_STEPS.length - 1), step: "1" });
  const nearest = (v: number) => MOUSE_STEPS.reduce((b, s, i) => (Math.abs(s - v) < Math.abs(MOUSE_STEPS[b]! - v) ? i : b), 0);
  slider.value = String(nearest(mouseSpeed()));
  const label = () => (name.textContent = `Mouse speed: ${MOUSE_STEPS[Number(slider.value)]}×`);
  label();
  slider.addEventListener("input", () => {
    label();
    setMouseSpeed(MOUSE_STEPS[Number(slider.value)]!);
  });
  wrap.append(name, slider);
  return wrap;
}
