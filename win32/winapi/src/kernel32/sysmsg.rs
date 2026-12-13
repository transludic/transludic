// SPDX-License-Identifier: Apache-2.0
// provenance-file: clean (written from Microsoft's FormatMessage documentation and the
// expectations of Wine's dlls/kernel32/tests/format_msg.c; the message text is data, see
// sysmsg_data.rs)

//! The system message table FormatMessage's FORMAT_MESSAGE_FROM_SYSTEM reads: a message id's
//! text, with the `\r\n` that ends every message-table entry.
//!
//! Microsoft (FormatMessage docs): FROM_SYSTEM searches the system message-table resources for
//! the message; with FROM_HMODULE as well, the module first. An HRESULT whose facility is
//! FACILITY_WIN32 (0x8007xxxx, HRESULT_FROM_WIN32) answers as its Win32 code: undocumented, but
//! Windows does it (format_msg.c test_message_from_hmodule 1468: "_com_error::ErrorMessage
//! relies on this"). Only English text is carried, whatever language is asked for.

use super::sysmsg_data::SYSTEM_MESSAGES;

const FACILITY_WIN32_ERROR: u32 = 0x8007_0000;

/// The text of system message `id` (ending in "\r\n"), or None when the table hasn't it.
pub(super) fn system_message(id: u32) -> Option<String> {
    let text = find(id).or_else(|| {
        if id & 0xffff_0000 == FACILITY_WIN32_ERROR {
            find(id & 0xffff)
        } else {
            None
        }
    })?;
    Some(format!("{text}\r\n"))
}

fn find(id: u32) -> Option<&'static str> {
    SYSTEM_MESSAGES
        .binary_search_by_key(&id, |&(k, _, _)| k)
        .ok()
        .and_then(|i| SYSTEM_MESSAGES.get(i))
        .map(|&(_, text, _)| text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_and_unique() {
        assert!(SYSTEM_MESSAGES.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn every_entry_names_a_microsoft_source() {
        for (id, _, src) in SYSTEM_MESSAGES {
            assert!(
                src.url.starts_with("https://learn.microsoft.com/"),
                "{id:#x}"
            );
            assert!(!src.fetched.is_empty(), "{id:#x}");
        }
    }

    #[test]
    fn win32_hresults_answer_as_their_code() {
        assert_eq!(system_message(0x8007_0005), system_message(5));
        assert!(system_message(5).is_some_and(|t| t.ends_with("\r\n")));
        // Not FACILITY_WIN32: no fallback to the low word.
        assert_eq!(system_message(0x8008_0005), None);
    }
}
