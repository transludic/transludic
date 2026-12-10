//! The Windows version a program is told it runs on: one source for GetVersion, GetVersionExA
//! and GetVersionExW, the way Wine derives all three from ntdll's `current_version`
//! (Wine: dlls/ntdll/version.c version_init; dlls/kernelbase/version.c init_current_version,
//! GetVersion, GetVersionExA, GetVersionExW).
//!
//! **The default** is NT 6.0, build 0, no service pack, workstation: what GetVersionEx has
//! always reported here, kept so that no port changes behaviour. It is a deliberate difference
//! from Wine, whose default (win10) a program without a manifest sees as Windows 8 (6.2.9200),
//! and it is reported through faked.rs ("differs").
//!
//! **A per-title override**, Wine's per-application Windows version: a Wine version name
//! (win95, win98, winxp, win7, win10, ..., Wine's `version_names`) from
//! - THESEUS_WINVER (the game's env in its layout, or the native launcher's), or else
//! - the registry file's HKCU\Software\Wine `Version` (THESEUS_REGISTRY), where Wine's
//!   winecfg keeps the default version.
//!
//! The override's numbers are Wine's (ntdll VersionData), and a set override is reported
//! through faked.rs ("differs") with its name. An unknown name is ignored, as in Wine
//! (parse_win_version: FIXME "unknown version"), and reported (faked "faked").
//!
//! Not done: the PEB's OSMajorVersion/OSMinorVersion/OSBuildNumber (the PEB here ends at
//! ProcessHeap, process.rs), and manifest compatibility GUIDs (none are read, so a version of
//! 6.3 or later is reported as Windows 8 unless the PE header asks for more, as in Wine for a
//! program without them).

use std::sync::Mutex;

/// One reported version: RTL_OSVERSIONINFOEXW's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsVersion {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub platform: u32,
    pub csd: &'static str,
    pub sp_major: u16,
    pub sp_minor: u16,
    pub suite: u16,
    pub product: u8,
}

const VER_PLATFORM_WIN32S: u32 = 0;
const VER_PLATFORM_WIN32_WINDOWS: u32 = 1;
const VER_PLATFORM_WIN32_NT: u32 = 2;
const VER_NT_WORKSTATION: u8 = 1;
const VER_NT_SERVER: u8 = 3;
const VER_SUITE_SINGLEUSERTS: u16 = 0x100;

const fn v(
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd: &'static str,
    sp_major: u16,
    suite: u16,
    product: u8,
) -> OsVersion {
    OsVersion {
        major,
        minor,
        build,
        platform,
        csd,
        sp_major,
        sp_minor: 0,
        suite,
        product,
    }
}

/// What this tree reports without an override (see the module comment).
pub const DEFAULT: OsVersion = v(6, 0, 0, VER_PLATFORM_WIN32_NT, "", 0, 0, VER_NT_WORKSTATION);

const WIN32S: OsVersion = v(3, 0, 0, VER_PLATFORM_WIN32S, "Win32s 1.3", 0, 0, 0);
const NT2K: OsVersion = v(5, 0, 2195, 2, "Service Pack 4", 4, 0, VER_NT_WORKSTATION);
const WINXP: OsVersion = v(
    5,
    1,
    2600,
    2,
    "Service Pack 3",
    3,
    0x100,
    VER_NT_WORKSTATION,
);
const WIN2K3: OsVersion = v(5, 2, 3790, 2, "Service Pack 2", 2, 0x100, VER_NT_SERVER);
const VISTA: OsVersion = v(
    6,
    0,
    6002,
    2,
    "Service Pack 2",
    2,
    0x100,
    VER_NT_WORKSTATION,
);
const WIN2K8: OsVersion = v(6, 0, 6002, 2, "Service Pack 2", 2, 0x100, VER_NT_SERVER);
// Wine's VersionData lists the 6.1 workstation entry (commented WIN7) at WIN2K8R2's index and
// the server one (commented WIN2K8R2) at WIN7's, so under Wine "win7" reports VER_NT_SERVER
// and "win2k8r2" VER_NT_WORKSTATION. Kept as Wine has it.
const AT_WIN2K8R2: OsVersion = v(
    6,
    1,
    7601,
    2,
    "Service Pack 1",
    1,
    0x100,
    VER_NT_WORKSTATION,
);
const AT_WIN7: OsVersion = v(6, 1, 7601, 2, "Service Pack 1", 1, 0x100, VER_NT_SERVER);
const WIN10: OsVersion = v(
    10,
    0,
    19045,
    2,
    "",
    0,
    VER_SUITE_SINGLEUSERTS,
    VER_NT_WORKSTATION,
);

/// Wine: dlls/ntdll/version.c version_names and VersionData.
pub const NAMES: &[(&str, OsVersion)] = &[
    (
        "win20",
        v(2, 0, 0, VER_PLATFORM_WIN32S, "Win32s 1.3", 0, 0, 0),
    ),
    ("win30", WIN32S),
    (
        "win31",
        v(3, 10, 0, VER_PLATFORM_WIN32S, "Win32s 1.3", 0, 0, 0),
    ),
    (
        "win95",
        v(4, 0, 0x0400_03b6, VER_PLATFORM_WIN32_WINDOWS, "", 0, 0, 0),
    ),
    (
        "win98",
        v(
            4,
            10,
            0x040a_08ae,
            VER_PLATFORM_WIN32_WINDOWS,
            " A ",
            0,
            0,
            0,
        ),
    ),
    (
        "winme",
        v(4, 90, 0x045a_0bb8, VER_PLATFORM_WIN32_WINDOWS, " ", 0, 0, 0),
    ),
    (
        "nt351",
        v(3, 51, 1057, 2, "Service Pack 5", 5, 0, VER_NT_WORKSTATION),
    ),
    (
        "nt40",
        v(4, 0, 1381, 2, "Service Pack 6a", 6, 0, VER_NT_WORKSTATION),
    ),
    ("win2000", NT2K),
    ("win2k", NT2K),
    ("nt2k", NT2K),
    ("nt2000", NT2K),
    ("winxp", WINXP),
    (
        "winxp64",
        v(
            5,
            2,
            3790,
            2,
            "Service Pack 2",
            2,
            0x100,
            VER_NT_WORKSTATION,
        ),
    ),
    ("win2003", WIN2K3),
    ("win2k3", WIN2K3),
    ("vista", VISTA),
    ("winvista", VISTA),
    ("win2008", WIN2K8),
    ("win2k8", WIN2K8),
    ("win2008r2", AT_WIN2K8R2),
    ("win2k8r2", AT_WIN2K8R2),
    ("win7", AT_WIN7),
    ("win8", v(6, 2, 9200, 2, "", 0, 0x100, VER_NT_WORKSTATION)),
    ("win81", v(6, 3, 9600, 2, "", 0, 0x100, VER_NT_WORKSTATION)),
    ("win10", WIN10),
    (
        "win11",
        v(10, 0, 22000, 2, "", 0, 0x100, VER_NT_WORKSTATION),
    ),
];

/// The version ntdll holds (RtlGetVersion's), once decided; tests set it directly.
static CURRENT: Mutex<Option<OsVersion>> = Mutex::new(None);

/// A Wine version name's entry (case-insensitive, as Wine's wcsicmp).
pub fn by_name(name: &str) -> Option<OsVersion> {
    NAMES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name.trim()))
        .map(|&(_, v)| v)
}

/// Wine: dlls/ntdll/version.c version_init (its AppDefaults key is the title's own config
/// here: THESEUS_WINVER, else the registry file's HKCU\Software\Wine Version).
fn decide() -> OsVersion {
    let name = host::env_var("THESEUS_WINVER")
        .filter(|s| !s.is_empty())
        .map(|s| ("THESEUS_WINVER", s))
        .or_else(|| {
            crate::advapi32::registry_string(0x8000_0001, "Software\\Wine", "Version")
                .map(|s| ("HKCU\\Software\\Wine Version", s))
        });
    let Some((from, name)) = name else {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "Windows version: NT 6.0 build 0 (Wine's default, win10, reads as 6.2.9200)"
        );
        return DEFAULT;
    };
    match by_name(&name) {
        Some(v) => {
            log::info!("Windows version {name} ({from})");
            crate::faked::hit_dyn(
                "differs",
                "kernel32",
                &format!("Windows version: per-title override {name} ({from})"),
            );
            v
        }
        None => {
            log::warn!("Windows version {name:?} ({from}) is not one of Wine's names: ignored");
            crate::faked::hit_dyn(
                "faked",
                "kernel32",
                &format!("Windows version: unknown name {name:?} ({from}) ignored"),
            );
            DEFAULT
        }
    }
}

/// RtlGetVersion's answer.
pub fn rtl_version() -> OsVersion {
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    *cur.get_or_insert_with(decide)
}

/// Set the reported version (unit tests: the override path without the environment).
#[cfg(test)]
pub fn set_for_test(v: Option<OsVersion>) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = v;
}

/// What GetVersionEx reports. Wine: dlls/kernelbase/version.c init_current_version: a version
/// of 6.3 or later reads as Windows 8 (6.2.9200) unless the manifest's compatibility GUIDs
/// (not read here) or the PE header's OS version (6.3 or later: 8.1, 10 or later: itself)
/// confirm the program knows it. Only major/minor/build change.
pub fn reported(pe_os_version: Option<(u16, u16)>) -> OsVersion {
    let mut cur = rtl_version();
    let at_least = |maj: u32, min: u32| cur.major > maj || (cur.major == maj && cur.minor >= min);
    if !at_least(6, 3) {
        return cur;
    }
    let mut ver = Some((6, 2, 9200));
    if cur.major >= 10
        && let Some((maj, min)) = pe_os_version
        && (maj > 6 || (maj == 6 && min >= 3))
    {
        ver = if maj >= 10 { None } else { Some((6, 3, 9600)) };
    }
    if let Some((major, minor, build)) = ver {
        cur.major = major;
        cur.minor = minor;
        cur.build = build;
    }
    cur
}

/// GetVersion's number. Wine: dlls/kernelbase/version.c GetVersion:
/// MAKELONG(MAKEWORD(major, minor), (platform ^ 2) << 14), with LOWORD(build) in the high word
/// on NT.
pub fn get_version_number(v: &OsVersion) -> u32 {
    let low = (v.major & 0xff) | ((v.minor & 0xff) << 8);
    let high = ((v.platform ^ 2) << 14) & 0xffff;
    let mut r = low | (high << 16);
    if v.platform == VER_PLATFORM_WIN32_NT {
        r |= (v.build & 0xffff) << 16;
    }
    r
}

/// The program's PE header OS version (IMAGE_OPTIONAL_HEADER Major/MinorOperatingSystemVersion).
pub fn pe_os_version(ctx: &runtime::Context) -> Option<(u16, u16)> {
    use crate::Ptr;
    let base = super::state::image_base()?;
    let nt = Ptr::<u32>::new(base.wrapping_add(0x3c)).read(&ctx.memory)?;
    let opt = base.wrapping_add(nt).wrapping_add(0x18);
    let major = Ptr::<u16>::new(opt.wrapping_add(0x28)).read(&ctx.memory)?;
    let minor = Ptr::<u16>::new(opt.wrapping_add(0x2a)).read(&ctx.memory)?;
    Some((major, minor))
}

/// The OSVERSIONINFO(EX) fields after dwOSVersionInfoSize, as GetVersionExA (`wide` false) or
/// GetVersionExW stores them: the four numbers, szCSDVersion (128 chars), and for the EX size
/// service pack, suite mask and product type (wReserved is left alone).
pub fn info_bytes(v: &OsVersion, wide: bool, ex: bool) -> Vec<u8> {
    let mut out: Vec<u8> = [v.major, v.minor, v.build, v.platform]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    let mut csd = [0u8; 256];
    for (i, c) in v.csd.bytes().take(127).enumerate() {
        if wide {
            if let Some(b) = csd.get_mut(i.wrapping_mul(2)) {
                *b = c;
            }
        } else if let Some(b) = csd.get_mut(i) {
            *b = c;
        }
    }
    out.extend(csd.get(..if wide { 256 } else { 128 }).unwrap_or(&[]));
    if ex {
        out.extend(v.sp_major.to_le_bytes());
        out.extend(v.sp_minor.to_le_bytes());
        out.extend(v.suite.to_le_bytes());
        out.push(v.product);
    }
    out
}
