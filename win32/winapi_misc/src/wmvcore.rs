//! wmvcore.dll (the Windows Media Format runtime): WMCreateSyncReader, which FMOD Ex (Crysis's
//! fmodex.dll) looks up for its WMA codec. winapi has no Windows Media decoder, so the reader is
//! refused and FMOD goes on without WMA (Crysis's sounds aren't WMA). IWMSyncReader, and the
//! IWMHeaderInfo and IWMProfile interfaces reached through it, are never handed out.
// provenance-default: wine-informed

use runtime::Context;

/// E_NOTIMPL.
const E_NOTIMPL: u32 = 0x8000_4001;

/// WMCreateSyncReader: refused, E_NOTIMPL with *ppSyncReader NULL. Wine makes a reader
/// (winegstreamer's); Windows XP with Windows Media Player 9 or later does too.
// Wine: dlls/wmvcore/wmvcore_main.c WMCreateSyncReader -> winegstreamer
// winegstreamer_create_wm_sync_reader (S_OK with a reader; E_OUTOFMEMORY on failure)
#[win32_derive::dllexport]
pub fn WMCreateSyncReader(
    ctx: &mut Context,
    pUnkCert: u32,
    dwRights: u32,
    ppSyncReader: u32,
) -> u32 {
    let _ = (pUnkCert, dwRights);
    crate::faked::faked!(
        "wmvcore",
        "WMCreateSyncReader: E_NOTIMPL, no reader (no Windows Media decoder: no IWMSyncReader, IWMHeaderInfo or IWMProfile)"
    );
    if ppSyncReader != 0 && !crate::guest::write_bytes(&mut ctx.memory, ppSyncReader, &[0; 4]) {
        crate::guest::bad_pointer("WMCreateSyncReader", ppSyncReader);
    }
    E_NOTIMPL
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The refusal: a failure HRESULT, a NULL reader, counted as faked.
    #[test]
    fn wm_create_sync_reader_refused() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<u32>(0x2000, 0xdead_beef);
        assert_eq!(WMCreateSyncReader(&mut ctx, 0, 0, 0x2000), E_NOTIMPL);
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
        assert_eq!(WMCreateSyncReader(&mut ctx, 0, 0, 0), E_NOTIMPL);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, w, n)| *area == "wmvcore"
                    && w.starts_with("WMCreateSyncReader")
                    && *n >= 2)
        );
    }
}
