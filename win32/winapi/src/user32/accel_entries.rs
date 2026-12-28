// provenance: clean (ours)
//! The accelerator tables as other DLLs see them.

use runtime::Context;

/// The entries of an accelerator table: (the FVIRTKEY/FSHIFT/... flags, the key, the command).
pub(crate) fn accelerator_entries(ctx: &Context, table: u32) -> Vec<(u16, u16, u16)> {
    super::message::accelerators(ctx, table)
}
