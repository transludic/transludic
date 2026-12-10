//! The d3d6 methods that do less than Wine say so (issue 1053): each logs its faked! site
//! (CLAUDE.md: never stub silently).

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn stubs_are_logged() {
    in_own_process(concat!(module_path!(), "::stubs_are_logged"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        crate::kernel32::init_state(0, 0..0);
        let hit = |what: &str| {
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, w, n)| *area == "d3d6" && w.starts_with(what) && *n > 0)
        };
        assert_eq!(
            IDirect3DDevice3::BeginIndexed(ctx, 0, 0, 0, 0, 0, 0),
            DDERR_UNSUPPORTED
        );
        assert_eq!(IDirect3DDevice3::Vertex(ctx, 0, 0), DDERR_UNSUPPORTED);
        assert_eq!(IDirect3DDevice3::Index(ctx, 0, 0), DDERR_UNSUPPORTED);
        assert_eq!(IDirect3DDevice3::End(ctx, 0, 0), DDERR_UNSUPPORTED);
        assert_eq!(
            IDirect3DDevice3::ComputeSphereVisibility(ctx, 0, 0, 0, 0, 0, 0),
            DD_OK
        );
        assert_eq!(
            IDirect3DViewport3::TransformVertices(ctx, 0, 0, 0, 0, 0),
            DDERR_UNSUPPORTED
        );
        assert_eq!(
            IDirect3DViewport3::LightElements(ctx, 0, 0, 0),
            DDERR_UNSUPPORTED
        );
        assert_eq!(IDirect3DViewport3::AddLight(ctx, 0, 0), DD_OK);
        assert_eq!(IDirect3DViewport3::DeleteLight(ctx, 0, 0), DD_OK);
        assert_eq!(
            IDirect3DViewport3::NextLight(ctx, 0, 0, 0, 0),
            DDERR_UNSUPPORTED
        );
        assert_eq!(
            IDirectDraw::DuplicateSurface(ctx, 0, 0, 0),
            DDERR_UNSUPPORTED
        );
        assert_eq!(
            IDirectDraw4::DuplicateSurface(ctx, 0, 0, 0),
            DDERR_UNSUPPORTED
        );
        assert_eq!(
            IDirectDrawSurface4::BltBatch(ctx, 0, 0, 0, 0),
            DDERR_UNSUPPORTED
        );
        assert_eq!(IDirectDrawSurface4::SetColorKey(ctx, 0, 2, 0), DD_OK);
        for what in [
            "IDirect3DDevice3::ComputeSphereVisibility",
            "IDirect3DViewport3::AddLight",
            "IDirect3DViewport3::DeleteLight",
            "IDirectDrawSurface4::SetColorKey",
        ] {
            assert!(hit(what), "{what} logged");
        }
        // Never fatal in strict mode: the refusals are logged by their dllexport wrappers as
        // "ignores-fails" (soft), with no inner faked! of a fatal kind; the two that do less
        // and succeed log soft kinds.
        use crate::stub_kind::IGNORES_FAILS;
        for (what, kind) in [
            ("BeginIndexed", IDirect3DDevice3::BeginIndexed_STUB),
            ("Vertex", IDirect3DDevice3::Vertex_STUB),
            ("Index", IDirect3DDevice3::Index_STUB),
            ("End", IDirect3DDevice3::End_STUB),
            (
                "TransformVertices",
                IDirect3DViewport3::TransformVertices_STUB,
            ),
            ("LightElements", IDirect3DViewport3::LightElements_STUB),
            ("NextLight", IDirect3DViewport3::NextLight_STUB),
            ("DuplicateSurface", IDirectDraw::DuplicateSurface_STUB),
            ("DuplicateSurface4", IDirectDraw4::DuplicateSurface_STUB),
            ("BltBatch", IDirectDrawSurface4::BltBatch_STUB),
        ] {
            assert_eq!(kind, IGNORES_FAILS, "{what}: the wrapper logs it soft");
        }
        let fatal: Vec<_> = crate::faked::snapshot()
            .into_iter()
            .filter(|(k, area, _, n)| {
                *area == "d3d6" && *n > 0 && !matches!(*k, "ignores-fails" | "differs")
            })
            .map(|(_, _, w, _)| w)
            .filter(|w| {
                !w.starts_with("IDirect3DViewport3::AddLight")
                    && !w.starts_with("IDirect3DViewport3::DeleteLight")
            })
            .collect();
        assert!(fatal.is_empty(), "fatal d3d6 sites hit: {fatal:?}");
    });
}
