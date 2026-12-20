//! wnaspi32.dll: the Advanced SCSI Programming Interface, with no SCSI host adapters (a browser
//! exposes no drives' command sets). Crysis's disc check imports it.

use runtime::Context;

const SS_INVALID_SRB: u32 = 0xE0;
const SS_NO_ADAPTERS: u32 = 0xE8;

/// GetASPI32SupportInfo: SS_NO_ADAPTERS in the status byte (bits 8-15), no adapters (bits 0-7).
// Wine: dlls/wnaspi32/winaspi32.c GetASPI32SupportInfo (no controllers: SS_NO_ADAPTERS << 8);
// include/wnaspi32.h SS_NO_ADAPTERS
#[win32_derive::dllexport(cdecl)]
pub fn GetASPI32SupportInfo(_ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        "wnaspi32",
        "GetASPI32SupportInfo: no SCSI host adapters (Windows lists the machine's)"
    );
    SS_NO_ADAPTERS << 8
}

/// SendASPI32Command: SS_INVALID_SRB for every request block, which isn't read.
// Wine: dlls/wnaspi32/winaspi32.c SendASPI32Command (SS_INVALID_SRB, "no longer supported")
#[win32_derive::dllexport(cdecl)]
pub fn SendASPI32Command(_ctx: &mut Context, lpSRB: u32) -> u32 {
    crate::faked::faked!(
        "wnaspi32",
        "SendASPI32Command: SS_INVALID_SRB for every request (no SCSI adapters)"
    );
    log::warn!("SendASPI32Command({lpSRB:#x}): SS_INVALID_SRB");
    SS_INVALID_SRB
}

#[cfg(test)]
mod tests {
    use super::*;

    // Wine: dlls/wnaspi32/winaspi32.c (no controllers): GetASPI32SupportInfo 0xE800,
    // SendASPI32Command SS_INVALID_SRB; both in the faked registry.
    #[test]
    fn no_scsi_adapters() {
        let mut ctx = crate::test_util::context();
        assert_eq!(GetASPI32SupportInfo(&mut ctx), 0xE800);
        assert_eq!(SendASPI32Command(&mut ctx, 0x2000), 0xE0);
        let snap = crate::faked::snapshot();
        assert_eq!(
            snap.iter()
                .filter(|(_, area, _, _)| *area == "wnaspi32")
                .count(),
            2,
            "{snap:?}"
        );
    }
}
