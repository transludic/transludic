//! Which devices light as DirectDraw before 7 (d3d9::State::legacy_lighting; Wine:
//! dlls/ddraw/main.c DDRAW_Create sets WINED3D_LEGACY_FFP_LIGHTING unless the object is made as
//! IDirectDraw7): a device of a DirectDrawCreate object does, one of a DirectDrawCreateEx
//! object doesn't, and each device creation sets it (review of ddwl-fixes: it was set once per
//! process and never cleared).

use super::*;

fn legacy() -> bool {
    crate::d3d9::lock().legacy_lighting
}

#[test]
fn legacy_lighting_follows_the_creating_object() {
    in_own_process(
        concat!(
            module_path!(),
            "::legacy_lighting_follows_the_creating_object"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // DirectDrawCreateEx(IID_IDirectDraw7), used through its IDirectDraw.
            let iid7 = set_iid(ctx, "IID_IDirectDraw7");
            assert_eq!(
                crate::ddraw::ddraw::DirectDrawCreateEx(ctx, 0, OUT, iid7, 0) as u32,
                0
            );
            let dd7 = r32(ctx, OUT);
            let iid = set_iid(ctx, "IID_IDirectDraw");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd7, iid, OUT) as u32, 0);
            let dd = r32(ctx, OUT);
            IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
            crate::d3d9::lock().legacy_lighting = true;
            bridge_device(ctx, dd, None);
            assert!(
                !legacy(),
                "an IDirectDraw7 object's device: d3d9's lighting"
            );
            // DirectDrawCreate: legacy.
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = r32(ctx, OUT);
            IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
            bridge_device(ctx, dd, None);
            assert!(
                legacy(),
                "a DirectDrawCreate object's device: legacy lighting"
            );
        },
    );
}

/// CoCreateInstance(CLSID_DirectDraw, riid): Wine's CF_CreateDirectDraw passes riid to
/// DDRAW_Create, so only IID_IDirectDraw7 makes an object without legacy lighting (review of
/// ddwl-fixes round 2: the class factory always made it as IDirectDraw7).
#[test]
fn class_factory_object_follows_its_riid() {
    in_own_process(
        concat!(module_path!(), "::class_factory_object_follows_its_riid"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let iid = set_iid(ctx, "IID_IDirectDraw2");
            assert_eq!(crate::ddraw::class_create_ddraw(ctx, 0, iid, OUT), 0);
            assert!(
                !crate::ddraw::ddraw::current_created_as_v7(),
                "IID_IDirectDraw2"
            );
            let iid = set_iid(ctx, "IID_IDirectDraw7");
            assert_eq!(crate::ddraw::class_create_ddraw(ctx, 0, iid, OUT), 0);
            assert!(
                crate::ddraw::ddraw::current_created_as_v7(),
                "IID_IDirectDraw7"
            );
        },
    );
}
