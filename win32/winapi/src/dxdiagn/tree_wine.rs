// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/dxdiagn/provider.c build_systeminfo_tree, fill_display_information_d3d (LGPL-2.1-or-later)
//! DxDiag_SystemInfo's and a DxDiag_DisplayDevices child's properties, ported from Wine
//! (dlls/dxdiagn/provider.c, Copyright the Wine project authors, LGPL-2.1-or-later): which
//! properties, in Wine's order, of which VARIANT type, and how Wine formats each from what
//! the other APIs report. Contained here so it can be replaced as a unit; dxdiagn.rs gathers
//! the inputs (from kernel32 and d3d9) and only calls these.

use super::Value::{self, Bool, Bstr, I4, Ui4};

/// What build_systeminfo_tree reads from other APIs.
pub(super) struct SystemInputs {
    /// GetVersionExW: major, minor, build, platform, szCSDVersion.
    pub os: (u32, u32, u32, u32, String),
    /// The OS product name for the szOS* strings (Wine: always "Windows XP Professional").
    pub os_name: String,
    /// GlobalMemoryStatusEx: ullTotalPhys, ullTotalPageFile, ullAvailPageFile.
    pub mem: (u64, u64, u64),
    pub windows_dir: String,
    pub computer_name: String,
    /// fill_processor_information's "%s(%d CPUs), ~%dMHz" inputs.
    pub cpu_name: String,
    pub cpu_count: u32,
    pub cpu_mhz: u32,
    /// GetLocaleInfoW LOCALE_SENGLANGUAGE of the system and user locales.
    pub language: String,
    /// GetLocalTime: year, month, day of week, day, hour, minute, second.
    pub time: [u16; 7],
}

// provenance: wine-port dlls/dxdiagn/provider.c build_systeminfo_tree, fill_language_information, fill_datetime_information, fill_os_string_information, fill_processor_information
pub(super) fn system_info(i: &SystemInputs) -> Vec<(&'static str, Value)> {
    let (total_phys, total_page, avail_page) = i.mem;
    let used_page = total_page.saturating_sub(avail_page);
    // Bytes to MB, truncated (Wine divides by 1024 * 1024).
    let (used_mb, avail_mb) = (used_page >> 20, avail_page >> 20);
    let lang = format!("{0} (Regional Setting: {0})", i.language);
    let [year, month, dow, day, hour, minute, second] = i.time;
    let clock = format!("{hour:02}:{minute:02}:{second:02}");
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let day_name = DAYS.get(dow as usize).copied().unwrap_or("");
    let month_name = MONTHS
        .get((month as usize).wrapping_sub(1))
        .copied()
        .unwrap_or("");
    let (major, minor, build, platform, csd) = &i.os;
    let mut v = vec![
        ("dwDirectXVersionMajor", Ui4(9)),
        ("dwDirectXVersionMinor", Ui4(0)),
        ("szDirectXVersionLetter", Bstr("c".into())),
        ("szDirectXVersionEnglish", Bstr("4.09.0000.0904".into())),
        (
            "szDirectXVersionLongEnglish",
            Bstr("= \"DirectX 9.0c (4.09.0000.0904)".into()),
        ),
        ("bDebug", Bool(false)),
        ("bIsD3DDebugRuntime", Bool(false)),
        ("bNECPC98", Bool(false)),
        // add_ull_as_bstr_property: VT_UI8 changed to VT_BSTR (decimal).
        ("ullPhysicalMemory", Bstr(total_phys.to_string())),
        ("ullUsedPageFile", Bstr(used_page.to_string())),
        ("ullAvailPageFile", Bstr(avail_page.to_string())),
        ("bNetMeetingRunning", Bool(false)),
        ("dwOSMajorVersion", Ui4(*major)),
        ("dwOSMinorVersion", Ui4(*minor)),
        ("dwOSBuildNumber", Ui4(*build)),
        ("dwOSPlatformID", Ui4(*platform)),
        ("szCSDVersion", Bstr(csd.clone())),
        // Wine's FIXME: truncated, not rounded.
        (
            "szPhysicalMemoryEnglish",
            Bstr(format!("{}MB RAM", total_phys >> 20)),
        ),
        // IDS_PAGE_FILE_FORMAT (dxdiagn.rc, English): "%1!u!MB used, %2!u!MB available".
        (
            "szPageFileLocalized",
            Bstr(format!("{used_mb}MB used, {avail_mb}MB available")),
        ),
        (
            "szPageFileEnglish",
            Bstr(format!("{used_mb}MB used, {avail_mb}MB available")),
        ),
        ("szWindowsDir", Bstr(i.windows_dir.clone())),
        ("szMachineNameLocalized", Bstr(i.computer_name.clone())),
        ("szMachineNameEnglish", Bstr(i.computer_name.clone())),
        ("szSystemManufacturerEnglish", Bstr(String::new())),
        ("szSystemModelEnglish", Bstr(String::new())),
        ("szBIOSEnglish", Bstr(String::new())),
        (
            "szProcessorEnglish",
            Bstr(format!(
                "{}({} CPUs), ~{}MHz",
                i.cpu_name, i.cpu_count, i.cpu_mhz
            )),
        ),
        ("szSetupParamEnglish", Bstr("Not present".into())),
        ("szDxDiagVersion", Bstr(String::new())),
        ("szLanguagesLocalized", Bstr(lang.clone())),
        ("szLanguagesEnglish", Bstr(lang)),
        // DATE_LONGDATE (en-US "dddd, MMMM d, yyyy") and "M'/'d'/'yyyy", then HH:mm:ss.
        (
            "szTimeLocalized",
            Bstr(format!("{day_name}, {month_name} {day}, {year}, {clock}")),
        ),
        (
            "szTimeEnglish",
            Bstr(format!("{month}/{day}/{year}, {clock}")),
        ),
    ];
    for name in [
        "szOSLocalized",
        "szOSExLocalized",
        "szOSExLongLocalized",
        "szOSEnglish",
        "szOSExEnglish",
        "szOSExLongEnglish",
    ] {
        v.push((name, Bstr(i.os_name.clone())));
    }
    v
}

/// What fill_display_information_d3d reads for an adapter.
pub(super) struct DisplayInputs {
    pub index: u32,
    /// D3DADAPTER_IDENTIFIER9.
    pub driver: String,
    pub description: String,
    pub device_name: String,
    /// DriverVersion: LowPart, HighPart.
    pub driver_version: (u32, u32),
    pub vendor_id: u32,
    pub device_id: u32,
    pub subsys_id: u32,
    pub revision: u32,
    /// DeviceIdentifier as StringFromGUID2 writes it.
    pub device_identifier: String,
    /// GetAdapterDisplayMode: width, height, refresh rate, bits per pixel.
    pub mode: (u32, u32, u32, u32),
    /// The available video memory in bytes.
    pub available_mem: u32,
    /// GetDeviceCaps(D3DDEVTYPE_HAL) succeeded.
    pub hardware_accel: bool,
}

// provenance: wine-port dlls/dxdiagn/provider.c fill_display_information_d3d, vendor_id_to_manufacturer_string
pub(super) fn display_device(i: &DisplayInputs) -> Vec<(&'static str, Value)> {
    let hi = |v: u32| v >> 16;
    let lo = |v: u32| v & 0xffff;
    let (low, high) = i.driver_version;
    let manufacturer = match i.vendor_id {
        0x1002 => "ATI Technologies Inc.",
        0x10de => "NVIDIA",
        0x15ad => "VMware",
        0x1af4 => "Red Hat",
        0x8086 => "Intel Corporation",
        _ => "Unknown",
    };
    let (w, h, hz, bpp) = i.mode;
    let mode = format!("{w} x {h} ({bpp} bit) ({hz}Hz)");
    let memory = format!("{:.1} MB", i.available_mem as f32 / 1_000_000.0f32);
    let accel = i.hardware_accel;
    let s = |v: &str| Bstr(v.to_string());
    vec![
        ("szDriverName", s(&i.driver)),
        ("szDescription", s(&i.description)),
        ("szDeviceName", s(&i.device_name)),
        (
            "szDriverVersion",
            Bstr(format!(
                "{}.{}.{:04}.{:04}",
                hi(high),
                lo(high),
                hi(low),
                lo(low)
            )),
        ),
        ("szVendorId", Bstr(format!("0x{:04x}", i.vendor_id))),
        ("szDeviceId", Bstr(format!("0x{:04x}", i.device_id))),
        ("szSubSysId", Bstr(format!("0x{:08x}", i.subsys_id))),
        ("szRevisionId", Bstr(format!("0x{:04x}", i.revision))),
        ("szDeviceIdentifier", s(&i.device_identifier)),
        ("szManufacturer", s(manufacturer)),
        ("dwWidth", Ui4(w)),
        ("dwHeight", Ui4(h)),
        ("dwRefreshRate", Ui4(hz)),
        ("dwBpp", Ui4(bpp)),
        ("szDisplayModeLocalized", Bstr(mode.clone())),
        ("szDisplayModeEnglish", Bstr(mode)),
        ("szKeyDeviceKey", s("")),
        ("szKeyDeviceID", s("")),
        ("szChipType", s("")),
        ("szDACType", s("")),
        ("szRevision", s("")),
        ("szDisplayMemoryLocalized", Bstr(memory.clone())),
        ("szDisplayMemoryEnglish", Bstr(memory)),
        ("b3DAccelerationEnabled", Bool(accel)),
        ("b3DAccelerationExists", Bool(accel)),
        ("bAGPEnabled", Bool(accel)),
        ("bAGPExistenceValid", Bool(accel)),
        ("bAGPExists", Bool(accel)),
        ("bDDAccelerationEnabled", Bool(accel)),
        ("bNoHardware", Bool(false)),
        ("bCanRenderWindow", Bool(true)),
        ("szMonitorName", s("Generic PnP Monitor")),
        ("szMonitorMaxRes", s("Failed to get parameter")),
        ("szDriverAttributes", s("Final Retail")),
        ("szDriverLanguageEnglish", s("English")),
        ("szDriverLanguageLocalized", s("English")),
        ("szDriverDateEnglish", s("1/1/2016 10:00:00")),
        ("szDriverDateLocalized", s("1/1/2016 10:00:00 AM")),
        ("lDriverSize", I4(10 * 1024 * 1024)),
        ("szMiniVdd", s("n/a")),
        ("szMiniVddDateLocalized", s("n/a")),
        ("szMiniVddDateEnglish", s("n/a")),
        ("lMiniVddSize", I4(0)),
        ("szVdd", s("n/a")),
        ("bDriverBeta", Bool(false)),
        ("bDriverDebug", Bool(false)),
        ("bDriverSigned", Bool(true)),
        ("bDriverSignedValid", Bool(true)),
        ("szDriverSignDate", s("n/a")),
        ("dwDDIVersion", Ui4(11)),
        ("szDDIVersionEnglish", s("11")),
        ("szDDIVersionLocalized", s("11")),
        ("iAdapter", Ui4(i.index)),
        ("dwWHQLLevel", Ui4(0)),
    ]
}
