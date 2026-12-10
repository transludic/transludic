//! Classes CoCreateInstance refuses, as the programs that ask for them meet it: REGDB_E_CLASSNOTREG,
//! a NULL object, and the refusal counted as a faked class (faked.rs), never silent.

use super::*;

/// CLSID_FilterGraph (DirectShow): Thief's movie player (THIEF.EXE 0x55ff69) asks for it with
/// IID_IGraphBuilder and on failure releases nothing and skips the movie, so the NULL in *ppv
/// matters. Windows and Wine (quartz) make the graph; winapi has no DirectShow.
#[test]
fn filter_graph_refused_as_faked() {
    // CoCreateInstance reaches kernel32's state (the process heap): its own process, with
    // that state made here, not borrowed from whichever test ran first.
    crate::test_util::in_own_process(
        concat!(module_path!(), "::filter_graph_refused_as_faked"),
        || {
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let mut ctx = crate::test_util::context();
            let (clsid, riid, ppv) = (0x2000, 0x2010, 0x2020);
            let guid = |g: u128| -> [u8; 16] {
                let mut b = [0u8; 16];
                b[..4].copy_from_slice(&((g >> 96) as u32).to_le_bytes());
                b[4..6].copy_from_slice(&((g >> 80) as u16).to_le_bytes());
                b[6..8].copy_from_slice(&((g >> 64) as u16).to_le_bytes());
                b[8..].copy_from_slice(&(g as u64).to_be_bytes());
                b
            };
            let filter_graph = guid(0xe436ebb3_524f_11ce_9f53_0020af0ba770);
            ctx.memory.write(clsid, filter_graph);
            ctx.memory
                .write(riid, guid(0x56a868a9_0ad4_11ce_b03a_0020af0ba770)); // IID_IGraphBuilder
            ctx.memory.write::<u32>(ppv, 0xdead_beef);
            assert_eq!(
                CoCreateInstance(&mut ctx, clsid, 0, 1, riid, ppv),
                crate::com::REGDB_E_CLASSNOTREG
            );
            assert_eq!(ctx.memory.read::<u32>(ppv), 0);
            let what = crate::faked::guid_text(&filter_graph);
            assert!(
                crate::faked::snapshot().iter().any(|(kind, area, w, n)| {
                    *kind == "class" && *area == "ole32" && w.contains(&what) && *n >= 1
                }),
                "the refusal is a faked class site"
            );
        },
    );
}
