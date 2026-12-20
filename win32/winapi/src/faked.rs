//! Nothing winapi fakes is silent: the registry of the Windows features a program asked for
//! that winapi only pretends to provide.
//!
//! Each fake has a site: (kind, area, what), e.g. ("qi", "dsound", "IDirectSoundBuffer::
//! QueryInterface(IID_IDirectSound3DBuffer) refused"), ("flag", "dsound", "CreateSoundBuffer
//! DSBCAPS_CTRL3D ignored"). A site's first hit is logged (warn, target `faked`), every hit is
//! counted, and at its 1st, 2nd, 4th, 8th... hit the count goes to the host as a `faked` report
//! (host::report: natively a `THESEUS_FAKED {json}` line on stderr; on the web a message to the
//! page, which keeps the table and posts it to telemetry, web/testrun.ts). The bots' `faked`
//! command (bot.rs) returns the table; `snapshot_json` is the same JSON.
//!
//! What is counted, by kind:
//! - "qi": a QueryInterface refusing a known interface (iids.rs), or answering one it doesn't
//!   implement with an object that ignores it (a stub object, or itself);
//! - "qi-unknown": a QueryInterface refusing an IID iids.rs doesn't know (logged, never fatal);
//! - "class", "class-unknown": CoCreateInstance refusing a class, known or not (ole32.rs);
//! - "flag": a flag, state or mode the program asked for that winapi accepts and ignores;
//! - "faked": any other faked behaviour (`faked!`);
//! - "differs": a deliberate difference from Windows and Wine that does more (the input tap
//!   latches, user32/input.rs), or less where nothing the program can observe within the run
//!   changes (RegSetValueEx's values aren't saved past the run): reported so it is never
//!   silent, never fatal in strict mode;
//! - "stub": `stub!` (a path of a builtin that logs and returns a value without the work);
//! - "unimplemented": `unimplemented_call!` (fails with ERROR_CALL_NOT_IMPLEMENTED);
//! - "explicit-stub": a `#[dllexport(stub)]` builtin (returns success without the work);
//! - "ignores": a builtin whose body ignores all of its arguments (`this` included) and
//!   returns a success constant (win32-derive's stub kind IGNORES): DirectSound 3D's
//!   SetPosition/SetAllParameters/CommitDeferredSettings returned DS_OK and did nothing, called
//!   10-12k times in Blood Money's first mission. "ignores-fails": the same returning a failure
//!   code (E_NOTIMPL), which the program at least sees.
//!
//! **Strict mode** (`strict`): the first hit of a fatal site is a failure at that moment
//! (soft: "qi-unknown", "class-unknown", "ignores-fails", "differs", "missing-export" (a
//! GetProcAddress probe of a builtin export we lack: NULL, which programs check for), and
//! "ignores" outside COM methods,
//! a heuristic over hundreds of plain functions): a panic whose message starts with
//! "unsupported: ", which crash.rs reports as THESEUS_FAIL kind "unsupported" with `api` naming
//! the interface, flag or function. THESEUS_STRICT=1 turns it on (a dev page with ?strict sets
//! it, web/host.ts), THESEUS_STRICT=0 off; the default is off for now (DEFAULT_STRICT: on
//! natively once each game's launcher passes its baseline, so that a run that works today
//! doesn't stop). THESEUS_STRICT_ALLOW=<substr>,<substr>... lets the sites whose
//! "<kind> <area>: <what>" contains one of them continue (counted, as without strict mode);
//! natively THESEUS_STRICT_ALLOW_FILE=<path> adds a file of them, one per line, `#` comments (a
//! game's baseline of what it hits today: deusex-web <game>/strict.accepted).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

/// One faked feature: where it is and how often the program hit it.
pub struct Site {
    pub kind: &'static str,
    pub area: &'static str,
    pub what: &'static str,
    n: AtomicU64,
}

impl Site {
    pub const fn new(kind: &'static str, area: &'static str, what: &'static str) -> Site {
        Site {
            kind,
            area,
            what,
            n: AtomicU64::new(0),
        }
    }
    pub fn count(&self) -> u64 {
        self.n.load(Ordering::Relaxed)
    }
}

/// The sites hit so far, in the order of their first hit.
static SITES: Mutex<Vec<&'static Site>> = Mutex::new(Vec::new());
/// Sites made at run time (`hit_dyn`), by "kind\0area\0what".
static DYNAMIC: Mutex<Option<HashMap<String, &'static Site>>> = Mutex::new(None);

/// A registry lock: a panic elsewhere while it was held (strict mode's own, from `hit`, never
/// holds one) leaves the table as it was, still usable.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Sites that never fail in strict mode: deliberate differences ("differs"), GetProcAddress
/// probes of builtin exports we lack ("missing-export"), the unknown IIDs and classes, builtins that ignore
/// their arguments and return a failure code, and those that return success but aren't COM
/// methods (hundreds of plain functions, most rightly: a heuristic).
fn soft(site: &Site) -> bool {
    match site.kind {
        "qi-unknown" | "class-unknown" | "ignores-fails" | "differs" | "missing-export" => true,
        "ignores" => !is_com_method(site.what),
        _ => false,
    }
}

/// "winapi::dsound8::IDirectSound3DBuffer::SetPosition": a method of a COM interface module
/// (the path's second-to-last part is I<Upper>...).
fn is_com_method(path: &str) -> bool {
    let mut parts = path.rsplit("::");
    parts.next();
    parts.next().is_some_and(|i| {
        i.len() > 2
            && i.strip_prefix('I')
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_ascii_uppercase())
    })
}

/// Strict mode without THESEUS_STRICT, natively (winapi's own tests and the web: off).
const DEFAULT_STRICT: bool = false;

/// Whether strict mode is on (see the top of the file).
pub fn strict() -> bool {
    static STRICT: OnceLock<bool> = OnceLock::new();
    *STRICT.get_or_init(|| match host::env_var("THESEUS_STRICT").as_deref() {
        Some("0") | Some("") | Some("off") => false,
        Some(_) => true,
        // Off until the games' baselines (deusex-web <game>/strict.accepted) are wired into
        // their launchers; then natively on (DEFAULT_STRICT).
        None => {
            DEFAULT_STRICT
                && !cfg!(target_family = "wasm")
                && !cfg!(any(test, feature = "test-util"))
        }
    })
}

fn allowed(key: &str) -> bool {
    static ALLOW: OnceLock<Vec<String>> = OnceLock::new();
    ALLOW
        .get_or_init(|| {
            let mut text = host::env_var("THESEUS_STRICT_ALLOW").unwrap_or_default();
            // A game's baseline (<game>/strict.accepted in deusex-web, set by its iter script).
            #[cfg(not(target_family = "wasm"))]
            if let Some(path) = host::env_var("THESEUS_STRICT_ALLOW_FILE") {
                match std::fs::read_to_string(&path) {
                    Ok(t) => text.push_str(&format!("\n{t}")),
                    Err(e) => log::warn!(target: "faked", "THESEUS_STRICT_ALLOW_FILE {path}: {e}"),
                }
            }
            parse_allow(&text)
        })
        .iter()
        .any(|a| key.contains(a.as_str()))
}

/// Allow-list entries: separated by newlines or commas, `#` starting a comment; each a
/// substring of "<kind> <area>: <what>" (a whole key, as `faked` logs it, is the usual entry).
fn parse_allow(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .flat_map(|l| l.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A hit of `site`: counted, the first logged and (strict mode, a fatal kind) a failure.
#[cold]
pub fn hit(site: &'static Site) {
    let n = site.n.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if n == 1 {
        lock(&SITES).push(site);
        log::warn!(target: "faked", "{} {}: {}", site.kind, site.area, site.what);
        if crate::bot::on() {
            crate::bot::note_stub(site.what);
        }
    }
    if n.is_power_of_two() {
        host::report("faked", &entry_json(site, n));
    }
    if n == 1
        && strict()
        && let Some(msg) = strict_failure(site)
    {
        panic!("{msg}");
    }
}

/// Strict mode's failure message for the first hit of `site`, unless it is soft or allowed.
fn strict_failure(site: &Site) -> Option<String> {
    if soft(site) {
        return None;
    }
    let key = format!("{} {}: {}", site.kind, site.area, site.what);
    (!allowed(&key)).then(|| {
        format!(
            "unsupported: {key} (strict mode: THESEUS_STRICT=0 continues past what winapi \
             fakes, THESEUS_STRICT_ALLOW=<part of this> past this one)"
        )
    })
}

/// A hit of a site named at run time (a refused IID, an ignored flag's name). Takes a lock:
/// for calls that aren't made every frame.
#[cold]
pub fn hit_dyn(kind: &'static str, area: &'static str, what: &str) {
    let site = {
        let mut map = lock(&DYNAMIC);
        let map = map.get_or_insert_with(HashMap::new);
        let key = format!("{kind}\0{area}\0{what}");
        *map.entry(key).or_insert_with(|| {
            let what: &'static str = Box::leak(what.to_string().into_boxed_str());
            Box::leak(Box::new(Site::new(kind, area, what)))
        })
    };
    hit(site);
}

/// Sites indexed by a small number (a render state, a flag bit), made on their first hit: for
/// fakes on paths called every frame (one atomic load and add per hit after the first).
pub struct Sites<const N: usize>([AtomicPtr<Site>; N]);

impl<const N: usize> Sites<N> {
    pub const fn new() -> Self {
        Sites([const { AtomicPtr::new(std::ptr::null_mut()) }; N])
    }

    /// A hit of site `i` (out of range: nothing), named by `what` on its first hit.
    pub fn hit(
        &self,
        i: usize,
        kind: &'static str,
        area: &'static str,
        what: impl FnOnce() -> String,
    ) {
        let Some(slot) = self.0.get(i) else {
            return;
        };
        let mut p = slot.load(Ordering::Acquire);
        if p.is_null() {
            let what: &'static str = Box::leak(what().into_boxed_str());
            let site: *mut Site = Box::leak(Box::new(Site::new(kind, area, what)));
            p = match slot.compare_exchange(
                std::ptr::null_mut(),
                site,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => site,
                Err(other) => other, // another thread's (this one's leaks: once, tiny)
            };
        }
        // Safety: sites are leaked, never freed.
        hit(unsafe { &*p });
    }
}

impl<const N: usize> Default for Sites<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// A faked feature at a fixed site: `faked!(area, what)` (kind "faked"), or
/// `faked!(kind: "flag", area, what)`. One atomic add per hit after the first. Exported (as
/// `faked::faked`) for the split-out DLL crates (win32/winapi_d3dx9).
#[macro_export]
#[doc(hidden)]
macro_rules! __faked {
    (kind: $kind:expr, $area:expr, $what:expr) => {{
        static SITE: $crate::faked::Site = $crate::faked::Site::new($kind, $area, $what);
        $crate::faked::hit(&SITE);
    }};
    ($area:expr, $what:expr) => {{
        static SITE: $crate::faked::Site = $crate::faked::Site::new("faked", $area, $what);
        $crate::faked::hit(&SITE);
    }};
}
pub use crate::__faked as faked;

/// From `#[dllexport]`'s wrapper of a builtin whose body is a stub (win32-derive's stub kind
/// EXPLICIT or IGNORES): `site` is the wrapper's own.
#[doc(hidden)]
#[inline]
pub fn builtin(site: &'static Site) {
    hit(site);
}

/// The table: `{"strict":..,"faked":[{"kind","area","what","n"},...]}`, in first-hit order.
pub fn snapshot_json() -> String {
    let sites = lock(&SITES);
    let items: Vec<String> = sites.iter().map(|s| entry_json(s, s.count())).collect();
    format!(
        "{{\"strict\":{},\"faked\":[{}]}}",
        strict(),
        items.join(",")
    )
}

/// (kind, area, what, count) of every site hit so far.
pub fn snapshot() -> Vec<(&'static str, &'static str, &'static str, u64)> {
    lock(&SITES)
        .iter()
        .map(|s| (s.kind, s.area, s.what, s.count()))
        .collect()
}

fn entry_json(s: &Site, n: u64) -> String {
    format!(
        "{{\"kind\":{},\"area\":{},\"what\":{},\"n\":{n}}}",
        json_str(s.kind, 40),
        json_str(s.area, 40),
        json_str(s.what, 300)
    )
}

// ---- COM interfaces ----

/// The name of a known interface or class id (iids.rs), e.g. "IID_IDirectSound3DBuffer".
pub fn guid_name(guid: &[u8; 16]) -> Option<&'static str> {
    crate::iids::KNOWN
        .iter()
        .find(|(_, g, _)| g == guid)
        .map(|(n, _, _)| *n)
}

/// A GUID as text: its name if known, else {xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}.
pub fn guid_text(guid: &[u8; 16]) -> String {
    if let Some(n) = guid_name(guid) {
        return n.to_string();
    }
    let d1 = u32::from_le_bytes([guid[0], guid[1], guid[2], guid[3]]);
    let d2 = u16::from_le_bytes([guid[4], guid[5]]);
    let d3 = u16::from_le_bytes([guid[6], guid[7]]);
    let mut s = format!(
        "{{{d1:08x}-{d2:04x}-{d3:04x}-{:02x}{:02x}-",
        guid[8], guid[9]
    );
    for b in &guid[10..] {
        s.push_str(&format!("{b:02x}"));
    }
    s.push('}');
    s
}

fn read_guid(mem: &runtime::Memory, riid: u32) -> Option<[u8; 16]> {
    if riid == 0 {
        return None;
    }
    Some(mem.read::<[u8; 16]>(riid))
}

/// `iface`::QueryInterface refused `riid` (E_NOINTERFACE or E_NOTIMPL): a "qi" fake for a known
/// interface, "qi-unknown" for another.
pub fn qi_refused(mem: &runtime::Memory, area: &'static str, iface: &str, riid: u32) {
    let Some(g) = read_guid(mem, riid) else {
        return;
    };
    let kind = if guid_name(&g).is_some() {
        "qi"
    } else {
        "qi-unknown"
    };
    hit_dyn(
        kind,
        area,
        &format!("{iface}::QueryInterface({}) refused", guid_text(&g)),
    );
}

/// `iface`::QueryInterface answers any `riid` with the object itself: a "qi" fake when `riid`
/// is a known interface other than IUnknown and those in `has` (interface names without IID_).
pub fn qi_any(mem: &runtime::Memory, area: &'static str, iface: &str, riid: u32, has: &[&str]) {
    let Some(g) = read_guid(mem, riid) else {
        return;
    };
    let Some(name) = guid_name(&g) else {
        return;
    };
    let bare = name.strip_prefix("IID_").unwrap_or(name);
    if bare == "IUnknown" || bare == iface || has.contains(&bare) {
        return;
    }
    hit_dyn(
        "qi",
        area,
        &format!("{iface}::QueryInterface({name}) answered with the {iface} itself"),
    );
}

/// `iface`::QueryInterface hands out an object for `riid` whose methods do nothing (a stub
/// object): a "qi" fake.
pub fn qi_stub_object(area: &'static str, iface: &str, iid_name: &str) {
    hit_dyn(
        "qi",
        area,
        &format!("{iface}::QueryInterface({iid_name}) gives a stub object that ignores its calls"),
    );
}

/// Flags of `call` that winapi accepts and ignores: a "flag" fake for each bit of `flags` in
/// `ignored` ((bit, name) pairs).
pub fn flags(area: &'static str, call: &str, flags: u32, ignored: &[(u32, &str)]) {
    for &(bit, name) in ignored {
        if flags & bit != 0 {
            hit_dyn("flag", area, &format!("{call}: {name} ignored"));
        }
    }
}

/// A value (a state, a mode, a format) `call` accepts and ignores: a "flag" fake.
pub fn value(area: &'static str, call: &str, what: std::fmt::Arguments) {
    hit_dyn("flag", area, &format!("{call}: {what} ignored"));
}

/// `s` as a JSON string, at most `max` characters of it.
pub fn json_str(s: &str, max: usize) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len().min(max) + 2);
    out.push('"');
    for c in s.chars().take(max) {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_known_guids() {
        let ds3d = [
            0x86, 0xfa, 0x9a, 0x27, 0x81, 0x49, 0xce, 0x11, 0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b,
            0xe5, 0x60,
        ];
        assert_eq!(guid_name(&ds3d), Some("IID_IDirectSound3DBuffer"));
        let other = [1u8; 16];
        assert_eq!(guid_name(&other), None);
        assert_eq!(guid_text(&other), "{01010101-0101-0101-0101-010101010101}");
        assert!(crate::iids::KNOWN.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn strict_kinds() {
        static QI: Site = Site::new("qi", "dsound", "X::QueryInterface(IID_Y) refused");
        static UNKNOWN: Site = Site::new("qi-unknown", "dsound", "X::QueryInterface({..}) refused");
        static COM: Site = Site::new(
            "ignores",
            "builtin",
            "winapi::dsound8::IDirectSound3DBuffer::SetPosition",
        );
        static PLAIN: Site = Site::new("ignores", "builtin", "winapi::gdi32::extra::SetTextColor");
        static FAILS: Site = Site::new(
            "ignores-fails",
            "builtin",
            "winapi::dsound8::IDirectSound3DBuffer::GetPosition",
        );
        let msg = strict_failure(&QI).unwrap();
        assert!(msg.starts_with("unsupported: qi dsound: X::QueryInterface(IID_Y) refused ("));
        assert!(strict_failure(&COM).is_some());
        assert!(strict_failure(&UNKNOWN).is_none());
        assert!(strict_failure(&PLAIN).is_none());
        assert!(strict_failure(&FAILS).is_none());
    }

    #[test]
    fn allow_lists() {
        let a = parse_allow("qi dsound: X refused  # why\n\n# note\nflag a: b, flag c: d\n");
        assert_eq!(a, ["qi dsound: X refused", "flag a: b", "flag c: d"]);
    }

    #[test]
    fn counts_and_table() {
        static SITE: Site = Site::new("flag", "test", "counts_and_table");
        for _ in 0..5 {
            hit(&SITE);
        }
        assert_eq!(SITE.count(), 5);
        hit_dyn("flag", "test", "dynamic one");
        hit_dyn("flag", "test", "dynamic one");
        static SITES: Sites<4> = Sites::new();
        SITES.hit(2, "flag", "test", || "indexed two".into());
        SITES.hit(2, "flag", "test", || unreachable!());
        SITES.hit(9, "flag", "test", || unreachable!()); // out of range: nothing
        let t = snapshot();
        let n = |what: &str| t.iter().find(|e| e.2 == what).map(|e| e.3);
        assert_eq!(n("counts_and_table"), Some(5));
        assert_eq!(n("dynamic one"), Some(2));
        assert_eq!(n("indexed two"), Some(2));
        assert!(snapshot_json().contains("\"what\":\"dynamic one\",\"n\":2"));
    }
}

#[cfg(test)]
mod json_str_tests {
    /// Quotes, escapes and truncates to `max` characters; crash.rs's old path is the same function.
    #[test]
    fn escapes_and_truncates() {
        assert_eq!(super::json_str("a\"b\nc", 4), "\"a\\\"b\\n\"");
        assert_eq!(crate::crash::json_str("\u{1}", 9), "\"\\u0001\"");
    }
}
