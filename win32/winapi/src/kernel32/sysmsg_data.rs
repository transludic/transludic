// SPDX-License-Identifier: Apache-2.0
// provenance-file: clean (message text copied from Microsoft's public documentation; each
// entry names its source page and fetch date below)

//! The system message table's entries: (message id, text without the trailing "\r\n", source),
//! sorted by id. Data only; sysmsg.rs looks them up. Text comes only from Microsoft's
//! "System Error Codes" pages and MS-ERREF (user decision 2026-12-12), never from Wine.

/// Where an entry's text was copied from, and when.
#[allow(dead_code)] // provenance record: read by the tests and by audits, not at run time
pub(super) struct Source {
    pub url: &'static str,
    pub fetched: &'static str,
}

const SYSTEM_ERROR_CODES_0_499: Source = Source {
    url: "https://learn.microsoft.com/en-us/windows/win32/debug/system-error-codes--0-499-",
    fetched: "2026-12-12",
};

/// MS-ERREF 2.1.1 HRESULT Values.
const MS_ERREF_HRESULT: Source = Source {
    url: "https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-erref/705fb797-2175-4a90-b5a3-3918024b10b8",
    fetched: "2026-12-12",
};

pub(super) static SYSTEM_MESSAGES: &[(u32, &str, &Source)] = &[
    (
        0,
        "The operation completed successfully.",
        &SYSTEM_ERROR_CODES_0_499,
    ),
    (5, "Access is denied.", &SYSTEM_ERROR_CODES_0_499),
    (
        7,
        "The storage control blocks were destroyed.",
        &SYSTEM_ERROR_CODES_0_499,
    ),
    (
        193,
        "%1 is not a valid Win32 application.",
        &SYSTEM_ERROR_CODES_0_499,
    ),
    (0x8000_4001, "Not implemented.", &MS_ERREF_HRESULT),
    (0x8000_4005, "Unspecified error.", &MS_ERREF_HRESULT),
    (
        0x8009_2009,
        "Cannot find the requested object.",
        &MS_ERREF_HRESULT,
    ),
    (
        0x800b_0100,
        "No signature was present in the subject.",
        &MS_ERREF_HRESULT,
    ),
];
