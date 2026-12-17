//! IDirect3DMaterial::GetHandle per device (Wine's ddraw1.c test_multiple_devices line 16650 and
//! ddraw2.c line 16883, todo_wine in Wine: Windows gives a material a different handle on each
//! device, the same one again on the same device, and every one stays usable).

// provenance: clean (expected values from Wine's tests' Windows results: ddraw1.c:16645-16650)
use super::material::{self, IDirect3DMaterial, IDirect3DMaterial2};
use crate::test_util::{context, in_own_process};

const OUT: u32 = 0x2010;
const OUT2: u32 = 0x2014;

#[test]
fn material_handle_per_device() {
    in_own_process(
        concat!(module_path!(), "::material_handle_per_device"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe {
                IDirect3DMaterial::VTABLE = crate::test_util::RET;
                IDirect3DMaterial2::VTABLE = crate::test_util::RET;
                material::IDirect3DMaterial3::VTABLE = crate::test_util::RET;
            }
            let c = &mut ctx;
            let m2 = material::create(c, 2).expect("material");
            let (dev1, dev2) = (0x5000, 0x6000);
            assert_eq!(IDirect3DMaterial2::GetHandle(c, m2, dev1, OUT), 0);
            assert_eq!(IDirect3DMaterial2::GetHandle(c, m2, dev1, OUT2), 0);
            let h1 = c.memory.read::<u32>(OUT);
            assert_ne!(h1, 0);
            assert_eq!(h1, c.memory.read::<u32>(OUT2), "same device, same handle");
            assert_eq!(IDirect3DMaterial2::GetHandle(c, m2, dev2, OUT2), 0);
            let h2 = c.memory.read::<u32>(OUT2);
            assert_ne!(h2, 0);
            assert_ne!(h1, h2, "another device, another handle");
            // Both name the material.
            assert_eq!(material::id_by_handle(h1), material::id_by_handle(h2));
            assert!(material::id_by_handle(h1).is_some());
        },
    );
}
