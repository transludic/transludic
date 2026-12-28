//! What the program says about high-density displays, and the DPI it is told.
//!
//! The first of these counts: the exe's manifest, SetProcessDPIAware, SetProcessDpiAwareness
//! (shcore), SetProcessDpiAwarenessContext. In a program that uses Vulkan (vulkan.rs) a declared
//! one then has its windows, mouse positions and display modes in the display's own pixels and
//! hears the display's scale; any other is left to the system to enlarge, at 96 DPI. In a program
//! that doesn't, sizes and DPI are the same either way, as they were before (deusex-web
//! plans/VULKAN.md 4.4).
// provenance-default: clean (Microsoft: "Setting the default DPI awareness for a process",
// "Application manifests", and each function's page)

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use runtime::Context;

use crate::{
    kernel32::set_last_error,
    user32::{HWND, lock},
};

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// What a program can declare (0 in DECLARED: nothing yet).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Awareness {
    Unaware = 1,
    System = 2,
    PerMonitor = 3,
    PerMonitorV2 = 4,
    UnawareGdiScaled = 5,
}

impl Awareness {
    fn from_raw(n: u32) -> Option<Awareness> {
        use Awareness::*;
        [Unaware, System, PerMonitor, PerMonitorV2, UnawareGdiScaled]
            .into_iter()
            .find(|&a| a as u32 == n)
    }

    /// Whether the program works in the display's own pixels.
    fn is_aware(self) -> bool {
        !matches!(self, Awareness::Unaware | Awareness::UnawareGdiScaled)
    }
}

static DECLARED: AtomicU32 = AtomicU32::new(0);

/// What was declared first (the manifest counts as the start of the program), if anything.
pub fn declared_dpi_awareness(ctx: &Context) -> Option<Awareness> {
    static MANIFEST: OnceLock<()> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        // RT_MANIFEST 24, CREATEPROCESS_MANIFEST_RESOURCE_ID 1.
        let id = exe::ResourceName::Id;
        let found = crate::kernel32::lock()
            .find_resource(ctx, id(24), id(1))
            .and_then(|m| manifest(&text(m)));
        if let Some(a) = found {
            log::info!("the manifest declares DPI awareness: {a:?}");
            DECLARED.store(a as u32, Relaxed);
        }
    });
    Awareness::from_raw(DECLARED.load(Relaxed))
}

/// The program declares `a`; false: something was declared before.
pub fn declare_dpi_awareness(ctx: &Context, a: Awareness) -> bool {
    if declared_dpi_awareness(ctx).is_some()
        || DECLARED
            .compare_exchange(0, a as u32, Relaxed, Relaxed)
            .is_err()
    {
        return false;
    }
    apply_dpi_units();
    if a.is_aware() && !super::uses_vulkan() {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "DPI awareness declared: sizes stay unscaled and the DPI 96 (only a program that uses Vulkan works in the display's own pixels)"
        );
    }
    true
}

#[cfg(not(target_family = "wasm"))]
fn aware() -> bool {
    Awareness::from_raw(DECLARED.load(Relaxed)).is_some_and(Awareness::is_aware)
}

/// The units of the windows made from now on follow what is declared.
pub(super) fn apply_dpi_units() {
    #[cfg(not(target_family = "wasm"))]
    host::set_pixel_units(aware());
}

/// The DPI the program is told.
pub fn reported_dpi() -> u32 {
    #[cfg(not(target_family = "wasm"))]
    if super::uses_vulkan()
        && aware()
        && let Some(d) = host::display()
    {
        return (96. * d.scale).round() as u32;
    }
    96
}

/// A manifest's text: UTF-8, or UTF-16 with its mark.
fn text(bytes: &[u8]) -> String {
    match bytes {
        [0xff, 0xfe, rest @ ..] => {
            let (units, _) = rest.as_chunks::<2>();
            char::decode_utf16(units.iter().map(|u| u16::from_le_bytes(*u)))
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// What a manifest declares: `dpiAwareness` (the first value known in its list) before `dpiAware`.
/// Anything else in `dpiAware` is "unaware"; a `dpiAwareness` with nothing known in it declares
/// nothing, and `dpiAware` still doesn't count (Microsoft, "Application manifests").
fn manifest(xml: &str) -> Option<Awareness> {
    use Awareness::*;
    if let Some(list) = element(xml, "dpiAwareness") {
        let known = |v: &str| match v.trim().to_ascii_lowercase().as_str() {
            "unaware" => Some(Unaware),
            "system" => Some(System),
            "permonitor" => Some(PerMonitor),
            "permonitorv2" => Some(PerMonitorV2),
            _ => None,
        };
        return list.split(',').find_map(known);
    }
    let value = element(xml, "dpiAware")?.trim().to_ascii_lowercase();
    match value.as_str() {
        "" => None,
        "true" => Some(System),
        "true/pm" | "per monitor" => Some(PerMonitor),
        _ => Some(Unaware),
    }
}

/// The text of the first element of that name, whatever its namespace prefix, not in a comment.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = xml;
    while let Some((_, after)) = rest.split_once('<') {
        if let Some(comment) = after.strip_prefix("!--") {
            rest = comment.split_once("-->")?.1;
            continue;
        }
        let (tag, content) = after.split_once('>')?;
        let tag_name = tag.split([' ', '\t', '\r', '\n', '/']).next()?;
        let local = tag_name.rsplit(':').next()?;
        if local == name {
            return match tag.ends_with('/') {
                true => Some(""),
                false => Some(content.split_once('<')?.0),
            };
        }
        rest = content;
    }
    None
}

/// Microsoft, SetProcessDPIAware: system DPI aware from now on. (Recorded: a second declaration
/// changes nothing, but is TRUE with ERROR_ACCESS_DENIED.)
// Wine: none of its code; Wine 12's answers in deusex-web tools/wineprobe/
// user32_dpi_declared.wine.txt, as Microsoft's page doesn't say what a second declaration returns.
#[win32_derive::dllexport(nolock)]
pub fn SetProcessDPIAware(ctx: &mut Context) -> bool {
    if !declare_dpi_awareness(ctx, Awareness::System) {
        set_last_error(ERROR_ACCESS_DENIED);
    }
    true
}

/// Microsoft, IsProcessDPIAware.
// Wine: none, it agrees with Microsoft's page.
#[win32_derive::dllexport(nolock)]
pub fn IsProcessDPIAware(ctx: &mut Context) -> bool {
    declared_dpi_awareness(ctx).is_some_and(Awareness::is_aware)
}

/// Microsoft, SetProcessDpiAwarenessContext: a value that isn't one of DPI_AWARENESS_CONTEXT's is
/// ERROR_INVALID_PARAMETER, one after something was declared ERROR_ACCESS_DENIED.
// Wine: none, it agrees with Microsoft's page.
#[win32_derive::dllexport(nolock)]
pub fn SetProcessDpiAwarenessContext(ctx: &mut Context, value: i32) -> bool {
    let a = match value {
        -1 => Awareness::Unaware,
        -2 => Awareness::System,
        -3 => Awareness::PerMonitor,
        -4 => Awareness::PerMonitorV2,
        -5 => Awareness::UnawareGdiScaled,
        _ => {
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
    };
    let first = declare_dpi_awareness(ctx, a);
    if !first {
        set_last_error(ERROR_ACCESS_DENIED);
    }
    first
}

/// Microsoft, GetDpiForSystem: 96 for an unaware program, else the system's.
// Wine: none, it agrees with Microsoft's page.
#[win32_derive::dllexport(nolock)]
pub fn GetDpiForSystem(ctx: &mut Context) -> u32 {
    declared_dpi_awareness(ctx);
    reported_dpi()
}

/// Microsoft, GetDpiForWindow: 96 for an unaware window, else its display's; 0 for no window.
// Wine: none of its code. Microsoft's page doesn't give the last error for no window: recorded from
// Wine 12 (deusex-web tools/wineprobe/user32_dpi_declared.wine.txt).
#[win32_derive::dllexport(nolock)]
pub fn GetDpiForWindow(ctx: &mut Context, hWnd: HWND) -> u32 {
    let known = super::wnd::is_window(hWnd.to_raw())
        || lock().window.as_ref().is_some_and(|w| w.hwnd == hWnd);
    if !known {
        set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return 0;
    }
    declared_dpi_awareness(ctx);
    reported_dpi()
}

#[cfg(test)]
mod tests {
    use super::{Awareness::*, *};

    /// Microsoft, "Application manifests": dpiAware, dpiAwareness.
    #[test]
    fn manifests() {
        let m = |inner: &str| {
            manifest(&format!(
                "<?xml version=\"1.0\"?>\n<assembly xmlns=\"urn:schemas-microsoft-com:asm.v1\">\
                 <!-- <dpiAware>false</dpiAware> --><asmv3:application><asmv3:windowsSettings \
                 xmlns=\"x\">{inner}</asmv3:windowsSettings></asmv3:application></assembly>"
            ))
        };
        assert_eq!(m(""), None);
        assert_eq!(m("<dpiAware>true</dpiAware>"), Some(System));
        assert_eq!(m("<dpiAware>True/PM</dpiAware>"), Some(PerMonitor));
        assert_eq!(
            m("<ws:dpiAware a=\"b\"> Per Monitor\n</ws:dpiAware>"),
            Some(PerMonitor)
        );
        assert_eq!(m("<dpiAware>false</dpiAware>"), Some(Unaware));
        assert_eq!(m("<dpiAware>yes</dpiAware>"), Some(Unaware));
        assert_eq!(
            m("<dpiAware>true</dpiAware><dpiAwareness>later, PerMonitorV2, system</dpiAwareness>"),
            Some(PerMonitorV2),
            "dpiAwareness first, and in it the first value known"
        );
        assert_eq!(
            m("<dpiAwareness>unaware</dpiAwareness><dpiAware>true</dpiAware>"),
            Some(Unaware)
        );
        assert_eq!(m("<dpiAware/>"), None);
        assert_eq!(manifest("<dpiAware>true"), None, "cut off");
        assert_eq!(manifest("<!-- <dpiAware>true</dpiAware>"), None, "cut off");
    }

    #[test]
    fn utf16_manifest() {
        let mut b = vec![0xff, 0xfe];
        b.extend(
            "<dpiAware>true</dpiAware>"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        assert_eq!(manifest(&text(&b)), Some(System));
    }
}

#[cfg(test)]
#[path = "tests_dpi_review.rs"]
mod tests_review;
