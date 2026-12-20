//! user32 calls handed a guest pointer they can't read fail instead of taking the host down
//! (issue 1022: Memory::read_cstr/read_wstr and guest slicing panicked), and
//! EnumDisplayDevicesW honours cb (issue 1021). On Windows such a pointer is an access
//! violation inside the call; here it fails with ERROR_NOACCESS (crate::guest::bad_pointer).
//! EnumDisplayDevicesW: Wine dlls/win32u/sysparams.c NtUserEnumDisplayDevices (NULL info or a
//! cb of 0 fails; a field is written only when cb covers it).

use runtime::Context;

use super::*;

const BUF: u32 = 0x3000;
const FMT: u32 = 0x3800;
const ERROR_NOACCESS: u32 = 998;

/// The last `n` bytes of guest memory, filled with 'A' (no NUL before the end): its address.
fn unterminated_tail(ctx: &mut Context, n: u32) -> u32 {
    let end = ctx.memory.bytes.len() as u32;
    let at = end - n;
    assert!(crate::guest::fill(&mut ctx.memory, at, n as usize, b'A'));
    at
}

#[test]
fn string_reads_past_memory_fail() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let end = ctx.memory.bytes.len() as u32;
    let tail = unterminated_tail(ctx, 16);
    for p in [tail, end + 0x100, 0xffff_ff00] {
        crate::kernel32::set_last_error(0);
        assert_eq!(RegisterClipboardFormatA(ctx, p), 0, "{p:#x}");
        assert_eq!(crate::kernel32::last_error(), ERROR_NOACCESS);
        assert_eq!(
            MessageBoxA(ctx, HWND::null(), crate::Ptr::new(p), crate::Ptr::new(0), 0),
            0
        );
        assert_eq!(
            MessageBoxW(ctx, HWND::null(), crate::Ptr::new(p), crate::Ptr::new(0), 0),
            0
        );
        assert!(!EnumDisplayDevicesA(ctx, p, 0, BUF, 0));
        assert_eq!(wvsprintfA(ctx, BUF, p, 0), 0);
    }
    // wsprintfA's %s of an unterminated string: empty, the rest printed.
    crate::guest::write_bytes(&mut ctx.memory, FMT, b"[%s]\0");
    ctx.memory.write::<u32>(FMT + 0x100, tail);
    assert_eq!(wvsprintfA(ctx, BUF, FMT, FMT + 0x100), 2);
    assert_eq!(ctx.memory.read_cstr(BUF), b"[]");
    // An output buffer at the very end: nothing written, 0.
    crate::guest::write_bytes(&mut ctx.memory, FMT, b"hello\0");
    assert_eq!(wvsprintfA(ctx, end - 3, FMT, 0), 0);
}

#[test]
fn enum_display_devices_w_honours_cb() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert!(!EnumDisplayDevicesW(ctx, 0, 0, 0, 0), "NULL info");
    assert!(crate::guest::fill(&mut ctx.memory, BUF, 840, 0xee));
    ctx.memory.write::<u32>(BUF, 0);
    assert!(!EnumDisplayDevicesW(ctx, 0, 0, BUF, 0), "cb 0");
    // cb covering DeviceName only: DeviceString and the rest untouched.
    ctx.memory.write::<u32>(BUF, 68);
    assert!(EnumDisplayDevicesW(ctx, 0, 0, BUF, 0));
    let name: Vec<u16> = r"\\.\DISPLAY1".encode_utf16().chain([0]).collect();
    for (i, &u) in name.iter().enumerate() {
        assert_eq!(ctx.memory.read::<u16>(BUF + 4 + 2 * i as u32), u);
    }
    assert_eq!(ctx.memory.read::<u32>(BUF + 68), 0xeeee_eeee);
    assert_eq!(ctx.memory.read::<u32>(BUF + 324), 0xeeee_eeee);
    assert_eq!(ctx.memory.read::<u32>(BUF + 836), 0xeeee_eeee);
    // The whole structure: the flags too.
    ctx.memory.write::<u32>(BUF, 840);
    assert!(EnumDisplayDevicesW(ctx, 0, 0, BUF, 0));
    assert_eq!(ctx.memory.read::<u32>(BUF + 324), 0x5);
    // An unterminated device name at the end of memory: FALSE, no panic.
    let tail = unterminated_tail(ctx, 16);
    assert!(!EnumDisplayDevicesW(ctx, tail, 0, BUF, 0));
}

/// GetWindowPlacement of a real window into NULL or past the guest memory: FALSE (Wine's
/// get_window_placement stores through it; Windows faults). RegisterWindowMessageW of a name past
/// the memory: 0.
#[test]
fn window_calls_with_bad_pointers() {
    use crate::test_util::{CALLBACK_4, ON_CALLBACK, in_own_process};
    in_own_process(
        concat!(module_path!(), "::window_calls_with_bad_pointers"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    ctx.cpu.regs.eax = u32::from(a[1] == 0x81); // WM_NCCREATE: TRUE
                }))
            });
            let class = 0x1_0400;
            crate::guest::write_bytes(&mut ctx.memory, class, b"gp\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, class, 0];
            ctx.memory.write(0x1_0900, wcx);
            assert_ne!(RegisterClassExA(ctx, 0x1_0900), 0);
            let hwnd = CreateWindowExA(
                ctx,
                0,
                crate::Ptr::new(class),
                crate::Ptr::new(0),
                0x8000_0000, // WS_POPUP
                0,
                0,
                crate::FromABIParam::from_abi(64),
                crate::FromABIParam::from_abi(48),
                HWND::null(),
                0,
                0x40_0000,
                crate::Ptr::new(0),
            );
            assert!(!hwnd.is_null());
            let end = ctx.memory.bytes.len() as u32;
            assert!(!GetWindowPlacement(ctx, hwnd, 0));
            assert!(!GetWindowPlacement(ctx, hwnd, end - 8));
            assert!(GetWindowPlacement(ctx, hwnd, 0x1_0a00));
            assert_eq!(ctx.memory.read::<[u32; 3]>(0x1_0a00), [44, 0, 1]);
            assert_eq!(RegisterWindowMessageW(ctx, crate::Ptr::new(end + 0x100)), 0);
        },
    );
}
