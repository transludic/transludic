//! The display's gamma ramp, one for the whole screen as on a display adapter: which program's
//! ramp is in force. The host applies it to the finished frame as it is shown (host/src/gamma.rs;
//! web/gamma.ts), whoever drew it: GDI, DirectDraw, Direct3D or OpenGL.
//!
//! GDI's SetDeviceGammaRamp sets the screen's ramp, for programs in a window as well.
//! Direct3D's and DirectDraw's belong to a device and act in full-screen, exclusive mode only:
//! "Whenever your application changes to normal mode, the ramp levels are set aside, taking effect
//! again when the application reinstates full-screen mode"
//! (https://learn.microsoft.com/en-us/windows/win32/direct3d9/gamma-controls).
//! Whichever was set last is what the adapter has. Focus changes nothing: one program has this
//! screen, and a full-screen one keeps its mode.
// provenance: clean (Microsoft's documentation, cited at each rule)

use crate::faked::faked;
pub use host::Ramp;
use runtime::Memory;
use std::sync::{Mutex, PoisonError};

/// What a full-screen ramp belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// A Direct3D 8 or 9 device (its interface pointer).
    Direct3d(u32),
    /// A DirectDraw object of the ddraw module (its generation).
    Ddraw(u64),
    /// A DirectDraw object of the d3d6 module (d3d6/ddraw.rs object_of's pointer).
    Ddraw6(u32),
}

struct State {
    /// SetDeviceGammaRamp's ramp, None for the identity the display starts with.
    desktop: Option<Ramp>,
    /// The ramps set on devices, kept until the device goes.
    owned: Vec<(Owner, Ramp)>,
    /// The device or object in full-screen, exclusive mode.
    fullscreen: Option<Owner>,
    /// SetDeviceGammaRamp was called since the full-screen ramp took effect: it is the one in
    /// force.
    desktop_last: bool,
    /// What the host has.
    shown: Option<host::Lut>,
}

static STATE: Mutex<State> = Mutex::new(State {
    desktop: None,
    owned: Vec::new(),
    fullscreen: None,
    desktop_last: false,
    shown: None,
});

impl State {
    fn of(&self, owner: Owner) -> Option<&Ramp> {
        self.owned.iter().find(|(o, _)| *o == owner).map(|(_, r)| r)
    }

    fn in_force(&self) -> Option<&Ramp> {
        self.fullscreen
            .filter(|_| !self.desktop_last)
            .and_then(|owner| self.of(owner))
            .or(self.desktop.as_ref())
    }
}

/// Change the state; the host hears of it if that changes what the screen shows.
fn change(f: impl FnOnce(&mut State)) {
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    f(&mut st);
    let lut = st.in_force().and_then(host::Lut::new);
    if lut != st.shown {
        // (With the lock held, so `shown` is what the host was sent last; the host calls nothing
        // of the program's. In the browser each worker posts to the page on its own port, and the
        // page may take two workers' ramps in the other order: which of two threads' ramps set
        // at the same moment stays is open there, as it is on Windows.)
        host::host().set_gamma(lut.clone());
        st.shown = lut;
    }
}

/// `owner` is in full-screen, exclusive mode, or leaves it (nothing if another took it over).
pub fn set_fullscreen(owner: Owner, on: bool) {
    change(|st| {
        if on && st.fullscreen != Some(owner) {
            st.fullscreen = Some(owner);
            st.desktop_last = false;
        } else if !on && st.fullscreen == Some(owner) {
            st.fullscreen = None;
        }
    });
}

/// `owner` is destroyed: its ramp goes, and its full-screen mode.
pub fn forget(owner: Owner) {
    change(|st| {
        st.owned.retain(|(o, _)| *o != owner);
        st.fullscreen = st.fullscreen.filter(|o| *o != owner);
    });
}

/// `owner`'s ramp: in force at once if it is full-screen, else set aside until it is. (Neither
/// calibration flag changes it: with no calibrator installed, "the ramp is passed directly to the
/// driver", IDirect3DDevice9::SetGammaRamp.)
pub fn set(owner: Owner, ramp: Ramp) {
    change(|st| {
        st.owned.retain(|(o, _)| *o != owner);
        st.owned.push((owner, ramp));
        if st.fullscreen == Some(owner) {
            st.desktop_last = false;
        } else {
            faked!(
                kind: "differs",
                "gamma",
                "SetGammaRamp of a Direct3D device or DirectDraw object in a window: kept, and shown only once it is full-screen (Microsoft's gamma controls page; Direct3D 9's own page says the whole screen has it at once)"
            );
        }
    });
}

/// `owner`'s ramp: the last set, "By default, the identity" (the gamma controls page's default
/// ramp: each level is itself).
pub fn get(owner: Owner) -> Ramp {
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    st.of(owner).copied().unwrap_or_else(identity)
}

/// SetDeviceGammaRamp: the screen's ramp from now on, over a full-screen program's too.
pub fn set_desktop(ramp: Ramp) {
    change(|st| {
        st.desktop = Some(ramp);
        st.desktop_last = true;
    });
}

/// The ramp in force: what GetDeviceGammaRamp reads from the adapter.
pub fn current() -> Ramp {
    let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    st.in_force().copied().unwrap_or_else(identity)
}

/// The display mode changed: "The gamma ramp is also reset on most display events
/// (connecting/disconnecting a monitor, resolution changes, etc.)" (SetDeviceGammaRamp's page). A
/// device's own ramp stays its device's.
pub fn mode_changed() {
    change(|st| {
        st.desktop = None;
        st.desktop_last = false;
    });
}

/// Every level as itself (level * 257: all 16 bits, white at 0xffff).
fn identity() -> Ramp {
    std::array::from_fn(|i| {
        let level = i as u8; // (each channel's own 0..=255)
        u16::from_be_bytes([level, level])
    })
}

/// Whether the adapter takes `ramp` from SetDeviceGammaRamp, which "applies heuristics" against a
/// ramp "that would result in an unreadable screen", such as all black or all white. The page
/// gives no numbers; these are Wine's test_gamma cases: no entry may be further than half the
/// range from the identity's.
pub fn readable(ramp: &Ramp) -> bool {
    ramp.chunks(256).all(|channel| {
        channel
            .iter()
            .zip(0..=255u8)
            .all(|(&v, level)| v.abs_diff(u16::from_be_bytes([level, 0])) <= 0x8000)
    })
}

/// The ramp at `addr` (D3DGAMMARAMP, DDGAMMARAMP, SetDeviceGammaRamp's three arrays: 256 WORDs
/// each of red, green and blue); None if the program can't read all of it.
pub fn read(mem: &Memory, addr: u32) -> Option<Ramp> {
    let bytes = crate::guest::user_bytes(mem, addr, 1536)?;
    let mut ramp = [0; 768];
    for (v, b) in ramp.iter_mut().zip(bytes.chunks_exact(2)) {
        *v = u16::from_le_bytes(b.try_into().ok()?);
    }
    Some(ramp)
}

/// `ramp` to `addr`; whether the program can write there.
pub fn write(mem: &mut Memory, addr: u32, ramp: &Ramp) -> bool {
    let bytes: Vec<u8> = ramp.iter().flat_map(|v| v.to_le_bytes()).collect();
    crate::guest::write_user(mem, addr, &bytes)
}
