//! Guest-reachable panics found by the implicit-panic audit's tier A (panicburn): each class of
//! site fed the bad input that used to panic, answered as Wine answers it (or, where Wine
//! faults on a bad pointer, failing with ERROR_NOACCESS: guest::bad_pointer).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use crate::Ptr;
use crate::test_util::{context, in_own_process};

/// Past the test memory (0x10000 bytes): no guest memory there.
const PAST: u32 = 0x2_0000;
/// The last bytes of the test memory: a struct starting here runs past its end.
const TAIL: u32 = 0x1_0000 - 2;
const ERROR_NOACCESS: u32 = 998;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn last_error(ctx: &mut runtime::Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

/// Ptr::read/write: None in the null page, past the memory and across its end (they indexed the
/// memory and panicked there); `valid` agrees.
#[test]
fn ptr_outside_guest_memory_is_none() {
    let mut ctx = context();
    for addr in [0, 0x10, PAST, TAIL, u32::MAX - 1] {
        let p = Ptr::<u32>::new(addr);
        assert_eq!(p.read(&ctx.memory), None, "{addr:#x}");
        assert_eq!(p.write(&mut ctx.memory, 7), None, "{addr:#x}");
        assert!(!p.valid(&ctx.memory), "{addr:#x}");
    }
    let p = Ptr::<u32>::new(0x2000);
    assert_eq!(p.write(&mut ctx.memory, 7), Some(()));
    assert_eq!(p.read(&ctx.memory), Some(7));
    assert!(p.valid(&ctx.memory));
}

/// Out-parameters stored after the work (QueryPerformanceCounter's, WriteFile's count,
/// GetVersionExA's structure): a bad pointer fails the call with ERROR_NOACCESS.
#[test]
fn bad_out_pointer_fails_with_noaccess() {
    let mut ctx = context();
    for addr in [PAST, TAIL] {
        crate::kernel32::set_last_error(0);
        assert!(!crate::kernel32::QueryPerformanceCounter(
            &mut ctx,
            Ptr::new(addr)
        ));
        assert_eq!(last_error(&mut ctx), ERROR_NOACCESS, "{addr:#x}");
        crate::kernel32::set_last_error(0);
        assert!(!crate::kernel32::QueryPerformanceFrequency(
            &mut ctx,
            Ptr::new(addr)
        ));
        assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
        crate::kernel32::set_last_error(0);
        assert!(!crate::kernel32::GetVersionExA(&mut ctx, Ptr::new(addr)));
        assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
        // WriteFile to stdout: a buffer past the memory, then a bad count pointer. (A buffer in
        // the null page is guest memory to guest::bytes: Ptr alone refuses that page.)
        let stdout = 0xF11E_0002;
        assert_eq!(
            crate::kernel32::WriteFile(
                &mut ctx,
                stdout,
                Ptr::new(addr),
                16,
                Ptr::new(0),
                Ptr::new(0)
            ),
            0
        );
        assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
        assert_eq!(
            crate::kernel32::WriteFile(
                &mut ctx,
                stdout,
                Ptr::new(0x2000),
                0,
                Ptr::new(addr),
                Ptr::new(0)
            ),
            0
        );
        assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
    }
    // A good one still works.
    assert!(crate::kernel32::QueryPerformanceFrequency(
        &mut ctx,
        Ptr::new(0x2000)
    ));
    assert_eq!(ctx.memory.read::<u64>(0x2000), 1_193_182);
}

/// user32's rectangle and point helpers: NULL is FALSE (Wine: rect.c), a bad pointer fails
/// with ERROR_NOACCESS; MapWindowPoints with an array running off the memory changes nothing.
#[test]
fn rect_and_points_bad_pointers() {
    let mut ctx = context();
    assert!(!crate::user32::SetRect(&mut ctx, Ptr::new(0), 1, 2, 3, 4));
    assert!(!crate::user32::PtInRect(
        &mut ctx,
        Ptr::new(0),
        crate::point_arg(1, 2)
    ));
    crate::kernel32::set_last_error(0);
    assert!(!crate::user32::SetRect(
        &mut ctx,
        Ptr::new(PAST),
        1,
        2,
        3,
        4
    ));
    assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
    assert!(!crate::user32::PtInRect(
        &mut ctx,
        Ptr::new(TAIL),
        crate::point_arg(1, 2)
    ));
    assert!(crate::user32::SetRect(
        &mut ctx,
        Ptr::new(0x2000),
        0,
        0,
        10,
        10
    ));
    assert!(crate::user32::PtInRect(
        &mut ctx,
        Ptr::new(0x2000),
        crate::point_arg(5, 5)
    ));
}

/// MultiByteToWideChar / WideCharToMultiByte: Wine's parameter checks (ERROR_INVALID_PARAMETER)
/// and a source or destination past the memory (ERROR_NOACCESS), instead of a slice panic.
#[test]
fn code_page_conversion_bad_arguments() {
    let mut ctx = context();
    use crate::kernel32::{MultiByteToWideChar, WideCharToMultiByte};
    ctx.memory.write::<[u8; 3]>(0x2000, *b"ab\0");
    // NULL source, zero length, a size without a destination, a negative size.
    for (src, len, dst, dlen) in [
        (0, 3, 0x3000, 8),
        (0x2000, 0, 0x3000, 8),
        (0x2000, 3, 0, 8),
        (0x2000, 3, 0x3000, -1),
    ] {
        crate::kernel32::set_last_error(0);
        assert_eq!(
            MultiByteToWideChar(&mut ctx, 0, 0, Ptr::new(src), len, Ptr::new(dst), dlen),
            0
        );
        assert_eq!(
            last_error(&mut ctx),
            ERROR_INVALID_PARAMETER,
            "{src:#x} {len} {dst:#x} {dlen}"
        );
        crate::kernel32::set_last_error(0);
        assert_eq!(
            WideCharToMultiByte(
                &mut ctx,
                0,
                0,
                Ptr::new(src),
                len,
                Ptr::new(dst),
                dlen,
                Ptr::new(0),
                Ptr::new(0)
            ),
            0
        );
        assert_eq!(last_error(&mut ctx), ERROR_INVALID_PARAMETER);
    }
    crate::kernel32::set_last_error(0);
    assert_eq!(
        MultiByteToWideChar(&mut ctx, 0, 0, Ptr::new(TAIL), 100, Ptr::new(0x3000), 200),
        0
    );
    assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
    ctx.memory
        .write::<[u16; 3]>(0x2000, [b'a' as u16, b'b' as u16, 0]);
    crate::kernel32::set_last_error(0);
    assert_eq!(
        WideCharToMultiByte(
            &mut ctx,
            0,
            0,
            Ptr::new(0x2000),
            3,
            Ptr::new(TAIL),
            3,
            Ptr::new(0),
            Ptr::new(0)
        ),
        0
    );
    assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
    // The good case: the sizes asked for, then the text.
    assert_eq!(
        MultiByteToWideChar(&mut ctx, 0, 0, Ptr::new(0x2000), 1, Ptr::new(0x3000), 4),
        1
    );
    assert_eq!(
        WideCharToMultiByte(
            &mut ctx,
            0,
            0,
            Ptr::new(0x2000),
            3,
            Ptr::new(0x3000),
            3,
            Ptr::new(0),
            Ptr::new(0)
        ),
        3
    );
    assert_eq!(ctx.memory.read::<[u8; 3]>(0x3000), *b"ab\0");
}

/// The message loop: a bad MSG pointer is -1 from GetMessage (as Windows documents) and FALSE
/// from PeekMessage, before any message is taken; DispatchMessage of one is 0.
#[test]
fn message_loop_bad_msg_pointer() {
    in_own_process(
        concat!(module_path!(), "::message_loop_bad_msg_pointer"),
        || {
            let mut ctx = context();
            use crate::user32::{DispatchMessageW, GetMessageW, HWND, PeekMessageA};
            for addr in [0, PAST, TAIL] {
                crate::kernel32::set_last_error(0);
                assert_eq!(
                    GetMessageW(&mut ctx, Ptr::new(addr), HWND::null(), 0, 0),
                    -1
                );
                assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
                assert!(!PeekMessageA(
                    &mut ctx,
                    Ptr::new(addr),
                    HWND::null(),
                    0,
                    0,
                    1
                ));
                assert_eq!(DispatchMessageW(&mut ctx, Ptr::new(addr)), 0);
            }
        },
    );
}

/// DirectSound's CreateSoundBuffer and SetFormat: a NULL or bad descriptor or format is
/// DSERR_INVALIDPARAM (Wine: dsound.c DirectSoundDevice_CreateSoundBuffer).
#[test]
fn dsound_bad_descriptors() {
    in_own_process(concat!(module_path!(), "::dsound_bad_descriptors"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        use crate::dsound::IDirectSound;
        const DSERR_INVALIDPARAM: u32 = 0x80070057;
        for desc in [0, PAST, TAIL] {
            assert_eq!(
                IDirectSound::CreateSoundBuffer(&mut ctx, 0, desc, 0x2100, 0),
                DSERR_INVALIDPARAM
            );
        }
        // A descriptor whose format pointer runs off the memory.
        let mut d = [0u32; 5];
        (d[0], d[2], d[4]) = (20, 0x1000, PAST);
        ctx.memory.write(0x2000, d);
        assert_eq!(
            IDirectSound::CreateSoundBuffer(&mut ctx, 0, 0x2000, 0x2100, 0),
            DSERR_INVALIDPARAM
        );
        assert_eq!(
            crate::dsound::IDirectSoundBuffer::SetFormat(&mut ctx, 0, 0),
            DSERR_INVALIDPARAM
        );
        assert_eq!(
            crate::dsound::IDirectSoundBuffer::SetFormat(&mut ctx, 0, PAST),
            DSERR_INVALIDPARAM
        );
    });
}

/// DirectInput's CreateDevice: a NULL or bad GUID pointer is E_POINTER (Wine: dinput.c).
#[test]
fn dinput_create_device_bad_guid() {
    let mut ctx = context();
    for guid in [0, PAST, TAIL] {
        assert_eq!(
            crate::dinput::IDirectInput::CreateDevice(&mut ctx, 0, guid, 0x2000, 0),
            0x80004003
        );
        assert_eq!(
            crate::dinput8::IDirectInput8::CreateDevice(&mut ctx, 0, guid, 0x2000, 0),
            0x80004003
        );
    }
}

/// DirectDraw: methods called on an object that isn't live are DDERR_INVALIDOBJECT; NULL or
/// bad descriptors and palette entries are DDERR_INVALIDPARAMS (Wine: ddraw.c, surface.c,
/// palette.c); CreatePalette with bad entries makes no palette.
#[test]
fn ddraw_bad_objects_and_pointers() {
    in_own_process(
        concat!(module_path!(), "::ddraw_bad_objects_and_pointers"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            use crate::ddraw::{
                DD, IDirectDraw, IDirectDrawPalette, IDirectDrawSurface, IDirectDrawSurface7,
            };
            let dead = 0x7777;
            assert_eq!(
                IDirectDrawSurface::Flip(&mut ctx, dead, 0, 0),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface::Unlock(&mut ctx, dead, 0),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface::GetPixelFormat(&mut ctx, dead, 0x2000),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface::SetPalette(&mut ctx, dead, 0),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface::Lock(&mut ctx, dead, 0, 0x2000, 0, 0),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface::Lock(&mut ctx, dead, 0, 0, 0, 0),
                DD::ERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectDrawSurface::Lock(&mut ctx, dead, 0, PAST, 0, 0),
                DD::ERR_INVALIDPARAMS
            );
            // (A DDSURFACEDESC's dwSize, so it is the dead surface that fails.)
            ctx.memory.write::<u32>(0x2000, 108);
            assert_eq!(
                IDirectDrawSurface::GetSurfaceDesc(&mut ctx, dead, 0x2000),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface7::Flip(&mut ctx, dead, 0, 0),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface7::Unlock(&mut ctx, dead, 0),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface7::GetPixelFormat(&mut ctx, dead, 0x2000),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawSurface7::GetSurfaceDesc(&mut ctx, dead, 0),
                DD::ERR_INVALIDPARAMS
            );
            // GetSurfaceDesc's dwSize must be DDSURFACEDESC2's (it asserted).
            ctx.memory.write::<u32>(0x2000, 4);
            assert_eq!(
                IDirectDrawSurface7::GetSurfaceDesc(&mut ctx, dead, 0x2000),
                DD::ERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectDrawPalette::SetEntries(&mut ctx, dead, 0, 0, 4, 0x2000),
                DD::ERR_INVALIDOBJECT
            );
            assert_eq!(
                IDirectDrawPalette::SetEntries(&mut ctx, dead, 0, 0, 4, 0),
                DD::ERR_INVALIDPARAMS
            );
            let flags = crate::ddraw::types::DDPCAPS::_8BIT.bits();
            // A DirectDraw object with a cooperative level (CreatePalette needs one); its
            // vtable made up: no layout here.
            unsafe { IDirectDraw::VTABLE = 0x8100 };
            assert_eq!(
                crate::ddraw::DirectDrawCreate(&mut ctx, 0, 0x2300, 0),
                DD::OK
            );
            let dd = ctx.memory.read::<u32>(0x2300);
            assert_eq!(IDirectDraw::SetCooperativeLevel(&mut ctx, dd, 0, 8), DD::OK);
            assert_eq!(
                IDirectDraw::CreatePalette(&mut ctx, dd, flags, PAST, 0x2100, 0),
                DD::ERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectDraw::CreatePalette(&mut ctx, dd, flags, TAIL, 0x2100, 0),
                DD::ERR_INVALIDPARAMS
            );
            // A good palette (its vtable made up: no layout here), its entries set with a count
            // past its 256 and a bad pointer.
            unsafe { IDirectDrawPalette::VTABLE = 0x8000 };
            assert_eq!(
                IDirectDraw::CreatePalette(&mut ctx, dd, flags, 0x3000, 0x2100, 0),
                DD::OK
            );
            let pal = ctx.memory.read::<u32>(0x2100);
            assert_eq!(
                IDirectDrawPalette::SetEntries(&mut ctx, pal, 0, 250, 100, 0x3000),
                DD::OK
            );
            assert_eq!(
                IDirectDrawPalette::SetEntries(&mut ctx, pal, 0, 0, 4, PAST),
                DD::ERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectDraw::CreateSurface(&mut ctx, dd, 0, 0x2200, 0),
                DD::ERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectDraw::CreateSurface(&mut ctx, dd, PAST, 0x2200, 0),
                DD::ERR_INVALIDPARAMS
            );
        },
    );
}

/// CreateThread with a bad lpThreadId fails before a thread exists (Wine stores *id).
#[test]
fn create_thread_bad_id_pointer() {
    let mut ctx = context();
    crate::kernel32::set_last_error(0);
    let h = crate::kernel32::CreateThread(
        &mut ctx,
        Ptr::new(0),
        0,
        Ptr::new(0x1100),
        crate::Uptr(0),
        0,
        Ptr::new(PAST),
    );
    assert!(h.is_null());
    assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
}

/// winmm: a bad or unaligned WAVEHDR or format pointer (ref_from_prefix unwrapped an alignment
/// or size error) is MMSYSERR_INVALPARAM; an unaligned good header works; mmioRead into a
/// bad buffer is -1 and reads what is left of the data otherwise.
#[test]
fn winmm_bad_headers_and_buffers() {
    in_own_process(
        concat!(module_path!(), "::winmm_bad_headers_and_buffers"),
        || {
            let mut ctx = context();
            use crate::winmm::{
                mmioOpenA, mmioRead, waveOutOpen, waveOutPrepareHeader, waveOutWrite,
            };
            const MMSYSERR_INVALPARAM: u32 = 11;
            let size = 32; // sizeof(WAVEHDR)
            for pwh in [PAST, TAIL] {
                assert_eq!(
                    waveOutPrepareHeader(&mut ctx, 1, pwh, size),
                    MMSYSERR_INVALPARAM
                );
                // No device open: the handle is checked before the header (Wine: waveOutWrite).
                assert_eq!(waveOutWrite(&mut ctx, 1, pwh, size), 5);
            }
            // provenance: wine-informed dlls/winmm/waveform.c waveOutPrepareHeader
            // An unaligned header is read, not refused as a bad pointer: with no device open it
            // is MMSYSERR_INVALHANDLE, and one already prepared is accepted before the handle
            // is checked (Wine: waveform.c waveOutPrepareHeader).
            ctx.memory.write::<u32>(0x2001 + 16, 1); // dwFlags: WHDR_DONE
            assert_eq!(waveOutPrepareHeader(&mut ctx, 1, 0x2001, size), 5);
            ctx.memory.write::<u32>(0x2001 + 16, 3); // WHDR_DONE | WHDR_PREPARED
            assert_eq!(waveOutPrepareHeader(&mut ctx, 1, 0x2001, size), 0);
            assert_eq!(ctx.memory.read::<u32>(0x2001 + 16), 3);
            // waveOutOpen with a format running off the memory.
            assert_eq!(
                waveOutOpen(&mut ctx, 0x2100, 0, TAIL, 0, 0, 0),
                MMSYSERR_INVALPARAM
            );
            // A memory file of 8 bytes: reads past its end get what is left; a bad buffer is -1.
            ctx.memory.write::<[u8; 8]>(0x3000, *b"RIFFdata");
            let mut info = [0u32; 18];
            (info[1], info[5], info[6]) = (u32::from_le_bytes(*b"MEM "), 8, 0x3000);
            ctx.memory.write(0x2200, info);
            let h = mmioOpenA(&mut ctx, 0, 0x2200, 0);
            assert_ne!(h, 0);
            assert_eq!(mmioRead(&mut ctx, h, PAST, 4), -1);
            assert_eq!(mmioRead(&mut ctx, h, 0x3100, 100), 8);
            assert_eq!(mmioRead(&mut ctx, h, 0x3100, 100), 0);
        },
    );
}

/// lstrcpyW: a source without a terminator before the end of memory, or NULL, is NULL with
/// ERROR_INVALID_PARAMETER (Wine: kernel32/virtual.c, under __TRY); GetLogicalDriveStringsA and
/// ExpandEnvironmentStringsA into a buffer past the memory fail with ERROR_NOACCESS.
#[test]
fn string_copies_bad_pointers() {
    let mut ctx = context();
    ctx.memory.bytes[0xfff0..].fill(b'x'); // no UTF-16 terminator up to the end
    crate::kernel32::set_last_error(0);
    assert_eq!(
        crate::kernel32::lstrcpyW(&mut ctx, Ptr::new(0x2000), Ptr::new(0xfff0)),
        0
    );
    assert_eq!(last_error(&mut ctx), ERROR_INVALID_PARAMETER);
    assert_eq!(
        crate::kernel32::lstrcpyW(&mut ctx, Ptr::new(0), Ptr::new(0x3000)),
        0
    );
    ctx.memory
        .write::<[u16; 3]>(0x3000, [b'h' as u16, b'i' as u16, 0]);
    assert_eq!(
        crate::kernel32::lstrcpyW(&mut ctx, Ptr::new(0x2000), Ptr::new(0x3000)),
        0x2000
    );
    assert_eq!(
        ctx.memory.read::<[u16; 3]>(0x2000),
        [b'h' as u16, b'i' as u16, 0]
    );
    assert_eq!(
        crate::kernel32::lstrcpyW(&mut ctx, Ptr::new(TAIL), Ptr::new(0x3000)),
        0
    );
    crate::kernel32::set_last_error(0);
    assert_eq!(
        crate::kernel32::GetLogicalDriveStringsA(&mut ctx, 100, TAIL),
        0
    );
    assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
    ctx.memory.write::<[u8; 3]>(0x3000, *b"ab\0");
    crate::kernel32::set_last_error(0);
    assert_eq!(
        crate::kernel32::ExpandEnvironmentStringsA(&mut ctx, 0x3000, TAIL, 100),
        0
    );
    assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
}

/// Strings and structures stored into a guest buffer that runs off the memory: each call fails
/// with its failure value (lstrcpyA/lstrcatA: NULL with ERROR_INVALID_PARAMETER, as Wine's
/// __TRY; the others ERROR_NOACCESS), where the span used to panic.
#[test]
fn guest_buffers_past_memory() {
    let mut ctx = context();
    use crate::kernel32 as k;
    let set = |code| k::set_last_error(code);
    set(0);
    assert_eq!(
        k::GetTimeZoneInformation(&mut ctx, Ptr::new(TAIL)),
        0xffff_ffff
    );
    assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
    assert!(!k::FileTimeToSystemTime(
        &mut ctx,
        Ptr::new(0x2000),
        Ptr::new(TAIL)
    ));
    assert_eq!(k::GetCurrentDirectoryA(&mut ctx, 260, Ptr::new(TAIL)), 0);
    assert_eq!(k::GetTempPathA(&mut ctx, 260, TAIL), 0);
    // A NULL buffer gets the size needed, as Wine's copy_filename_WtoA gives.
    assert_eq!(k::GetTempPathA(&mut ctx, 260, 0), 9);
    ctx.memory.write::<u32>(0x2000, 64);
    assert!(!k::GetComputerNameA(
        &mut ctx,
        Ptr::new(TAIL),
        Ptr::new(0x2000)
    ));
    ctx.memory.write::<u32>(0x2000, 64);
    assert!(!crate::advapi32::GetUserNameA(
        &mut ctx,
        Ptr::new(TAIL),
        Ptr::new(0x2000)
    ));
    ctx.memory.write::<[u8; 4]>(0x3000, *b"abc\0");
    set(0);
    assert_eq!(k::lstrcpyA(&mut ctx, Ptr::new(TAIL), Ptr::new(0x3000)), 0);
    assert_eq!(last_error(&mut ctx), ERROR_INVALID_PARAMETER);
    ctx.memory.write::<u8>(TAIL, b'x'); // "x" then the end of memory: no room for "abc"
    assert_eq!(k::lstrcatA(&mut ctx, Ptr::new(TAIL), Ptr::new(0x3000)), 0);
    assert_eq!(
        k::CompareStringA(&mut ctx, 0, 0, Ptr::new(0), 1, Ptr::new(0x3000), 1),
        0
    );
    assert_eq!(
        k::CompareStringA(&mut ctx, 0, 0, Ptr::new(TAIL), 100, Ptr::new(0x3000), 1),
        0
    );
    // The good cases still work.
    assert_eq!(
        k::lstrcpyA(&mut ctx, Ptr::new(0x2100), Ptr::new(0x3000)),
        0x2100
    );
    assert_eq!(
        k::lstrcatA(&mut ctx, Ptr::new(0x2100), Ptr::new(0x3000)),
        0x2100
    );
    assert_eq!(ctx.memory.read::<[u8; 7]>(0x2100), *b"abcabc\0");
    assert_eq!(
        k::CompareStringA(&mut ctx, 0, 0, Ptr::new(0x2100), 3, Ptr::new(0x3000), 3),
        2
    );
}

/// RegSetValueExA with data past the memory: ERROR_NOACCESS returned (Wine: NtSetValueKey's
/// STATUS_ACCESS_VIOLATION); d3d6 SetLightState before the render-state table exists records
/// nothing (it indexed an empty table).
#[test]
fn registry_and_light_state() {
    in_own_process(
        concat!(module_path!(), "::registry_and_light_state"),
        || {
            let mut ctx = context();
            const HKEY_CURRENT_USER: u32 = 0x8000_0001;
            assert_eq!(
                crate::advapi32::RegSetValueExA(&mut ctx, HKEY_CURRENT_USER, 0, 0, 3, TAIL, 100),
                ERROR_NOACCESS
            );
            assert_eq!(
                crate::d3d6::IDirect3DDevice3::SetLightState(&mut ctx, 0, 2, 0x0080_8080),
                0
            );
        },
    );
}

/// The GL fronts' client pointers (issue 0462): Mesa memcpys them, faulting on a bad one; here a
/// range running past the guest memory is guest::bad_pointer (ERROR_NOACCESS) and the call does
/// nothing, before any GL state is touched (they sliced the memory and panicked).
#[test]
fn gl_client_ranges_past_memory() {
    let mut ctx = context();
    for (len, at) in [(100, TAIL), (4, PAST)] {
        crate::kernel32::set_last_error(0);
        crate::gl::exports::glProgramStringARB(&mut ctx, 0x8620, 0x8875, len, at);
        assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
        crate::kernel32::set_last_error(0);
        crate::opengl32_core::glNamedBufferData(&mut ctx, 1, len as i32, at, 0x88e4);
        assert_eq!(last_error(&mut ctx), ERROR_NOACCESS);
    }
}
