//! 8-byte arguments passed by value (POINT, POINTL, LARGE_INTEGER, ULARGE_INTEGER, __int64):
//! two stack slots in a 32-bit program, one register or slot in a 64-bit one (Microsoft's x64
//! calling convention; the signatures are mingw-w64's headers'). Each call here has something
//! after the split argument, a negative coordinate or distance, or a value above 4 GB. The
//! expected values are what the 32-bit functions give for the same values. Setup is 32-bit
//! where it can be; the call under test goes through the Win64 wrapper.

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

use crate::{
    kernel32, msvcrt, ole32,
    ole32_stg::{ILockBytes, IStorage, IStream, StgStream},
    point_arg,
    test_util::{CALLBACK_64, ON_CALLBACK, call_win64, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const STR2: u32 = 0x1_0080;
const OUT: u32 = 0x1_0100;
const BUF: u32 = 0x1_0200;
/// A COM object of the program's and its table.
const OBJECT: u32 = 0x1_0400;
const TABLE: u32 = 0x1_0500;

/// A register or slot the function doesn't have (where the split reading looked for y, a high
/// half or a later argument).
const JUNK: u64 = 0x1234;

const STG_E_INVALIDFUNCTION: u64 = 0x8003_0001;
const WS_POPUP: u64 = 0x8000_0000;
const WS_CHILD: u64 = 0x4000_0000;
const WS_VISIBLE: u64 = 0x1000_0000;
const WS_OVERLAPPEDWINDOW: u64 = 0x00cf_0000;

fn setup() -> Context {
    let mut ctx = context_of(0x40_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    ctx
}

/// Call a Win64 wrapper; the context is a 32-bit program's again afterwards.
fn call(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[u64]) -> u64 {
    let result = call_win64(ctx, f, args);
    ctx.cpu.long_mode = false;
    result
}

fn text(ctx: &mut Context, at: u32, s: &str) -> u64 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at.into()
}

fn temp_dir(tag: &str) {
    let dir = std::env::temp_dir().join(format!("winapi-byval-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
}

fn create(ctx: &mut Context, style: u64, rect: [u64; 4], parent: u64) -> u64 {
    let class = text(ctx, STR, "static");
    let [x, y, w, h] = rect;
    let args = [0, class, 0, style, x, y, w, h, parent, 0, 0x40_0000, 0];
    let hwnd = call(ctx, CreateWindowExA_win64, &args);
    assert_ne!(hwnd, 0);
    hwnd
}

#[test]
fn points_in_rects_and_monitors() {
    in_own_process(
        concat!(module_path!(), "::points_in_rects_and_monitors"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for (i, v) in (0u32..).zip([-10i32, -20, 30, 40]) {
                ctx.memory.write::<i32>(BUF + 4 * i, v);
            }
            let inside = |ctx: &mut Context, x, y| {
                let args = [BUF.into(), point_arg(x, y), JUNK];
                call(ctx, PtInRect_win64, &args) as u32
            };
            assert_eq!(inside(ctx, -5, -6), 1);
            assert_eq!(inside(ctx, -10, -20), 1);
            assert_eq!(inside(ctx, 30, 0), 0);
            assert_eq!(inside(ctx, 0, 40), 0);

            // MONITOR_DEFAULTTONULL 0, DEFAULTTOPRIMARY 1, DEFAULTTONEAREST 2.
            let monitor = |ctx: &mut Context, x, y, flags: u64| {
                call(ctx, MonitorFromPoint_win64, &[point_arg(x, y), flags, JUNK]) as u32
            };
            let primary = monitor(ctx, 0, 0, 1);
            assert_ne!(primary, 0);
            assert_eq!(monitor(ctx, 5, 5, 0), primary);
            assert_eq!(monitor(ctx, 5, -5, 0), 0);
            assert_eq!(monitor(ctx, -5, 5, 0), 0);
            assert_eq!(monitor(ctx, -5, -5, 2), primary);
        },
    );
}

#[test]
fn points_in_windows_and_menus() {
    in_own_process(
        concat!(module_path!(), "::points_in_windows_and_menus"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let parent = create(ctx, WS_POPUP | WS_VISIBLE, [100, 100, 200, 200], 0);
            let hidden = create(ctx, WS_CHILD, [10, 10, 20, 20], parent);
            let shown = create(ctx, WS_CHILD | WS_VISIBLE, [50, 50, 20, 20], parent);

            let at = |ctx: &mut Context, x, y| {
                let args = [parent, point_arg(x, y), JUNK];
                call(ctx, ChildWindowFromPoint_win64, &args)
            };
            assert_eq!(at(ctx, 15, 15), hidden);
            assert_eq!(at(ctx, 100, 100), parent);
            assert_eq!(at(ctx, -1, 15), 0);
            assert_eq!(at(ctx, 15, -1), 0);
            // CWP_SKIPINVISIBLE (1), after the point.
            let skip = |ctx: &mut Context, flags: u64| {
                let args = [parent, point_arg(15, 15), flags, JUNK];
                call(ctx, ChildWindowFromPointEx_win64, &args)
            };
            assert_eq!(skip(ctx, 0), hidden);
            assert_eq!(skip(ctx, 1), parent);
            let real = |ctx: &mut Context, x, y| {
                let args = [parent, point_arg(x, y), JUNK];
                call(ctx, RealChildWindowFromPoint_win64, &args)
            };
            assert_eq!(real(ctx, 15, 15), parent);
            assert_eq!(real(ctx, 55, 55), shown);
            assert_eq!(real(ctx, 55, -1), 0);

            let owner = create(
                ctx,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                [100, 100, 300, 200],
                0,
            );
            let menu = call(ctx, CreateMenu_win64, &[]);
            for (id, name) in [(1, "First"), (2, "Second")] {
                let name = text(ctx, STR2, name);
                assert_eq!(call(ctx, AppendMenuA_win64, &[menu, 0, id, name]) as u32, 1);
            }
            assert_eq!(call(ctx, SetMenu_win64, &[owner, menu]) as u32, 1);
            for item in 0..2u32 {
                let args = [owner, menu, item.into(), BUF.into()];
                assert_eq!(call(ctx, GetMenuItemRect_win64, &args) as u32, 1);
                let x = ctx.memory.read::<i32>(BUF) + 1;
                let y = ctx.memory.read::<i32>(BUF + 4) + 1;
                let args = [owner, menu, point_arg(x, y)];
                assert_eq!(call(ctx, MenuItemFromPoint_win64, &args) as u32, item);
            }
        },
    );
}

/// The position is the file's 10 bytes plus what each call moves it by.
#[test]
fn file_positions_above_4_gb() {
    in_own_process(
        concat!(module_path!(), "::file_positions_above_4_gb"),
        || {
            temp_dir("file");
            std::fs::write("f.bin", b"0123456789").unwrap();
            let mut ctx = setup();
            let ctx = &mut ctx;
            let name = text(ctx, STR, "f.bin");
            let minus = |d: i64| (-d) as u64;

            let args = [name, 0x8000_0000, 1, 0, 3, 0x80, 0];
            let file = call(ctx, kernel32::CreateFileA_win64, &args);
            assert_ne!(file as u32, u32::MAX);
            let seek = |ctx: &mut Context, distance: u64, out: u32, method: u64| {
                ctx.memory.write::<u64>(OUT, 0xcccc_cccc_cccc_cccc);
                let args = [file, distance, out.into(), method];
                let ok = call(ctx, kernel32::SetFilePointerEx_win64, &args) as u32;
                (ok, ctx.memory.read::<u64>(OUT))
            };
            assert_eq!(seek(ctx, 0x1_0000_0005, OUT, 0), (1, 0x1_0000_0005));
            assert_eq!(seek(ctx, minus(2), OUT, 1), (1, 0x1_0000_0003));
            assert_eq!(seek(ctx, minus(3), OUT, 2), (1, 7));
            // Before the start: ERROR_NEGATIVE_SEEK.
            assert_eq!(seek(ctx, minus(11), OUT, 2).0, 0);
            assert_eq!(call(ctx, kernel32::GetLastError_win64, &[]) as u32, 131);
            // No out pointer: the file moves all the same.
            assert_eq!(seek(ctx, 4, 0, 0).0, 1);
            assert_eq!(seek(ctx, 0, OUT, 1), (1, 4));

            // _O_BINARY (0x8000), read only.
            let fd = call(ctx, msvcrt::_open_win64, &[name, 0x8000, 0]);
            assert!(fd as u32 != u32::MAX);
            let seek = |ctx: &mut Context, offset: u64, origin: u64| {
                call(ctx, msvcrt::_lseeki64_win64, &[fd, offset, origin])
            };
            assert_eq!(seek(ctx, 0x1_0000_0000, 0), 0x1_0000_0000);
            assert_eq!(seek(ctx, minus(4), 1), 0xffff_fffc);
            assert_eq!(seek(ctx, minus(4), 2), 6);
        },
    );
}

#[test]
fn streams_and_lock_bytes() {
    in_own_process(concat!(module_path!(), "::streams_and_lock_bytes"), || {
        temp_dir("stg");
        let mut ctx = setup();
        let ctx = &mut ctx;
        // A translated program's tables (the objects are made as a 32-bit program's).
        unsafe {
            *std::ptr::addr_of_mut!(IStream::VTABLE) = 0x5000;
            *std::ptr::addr_of_mut!(ILockBytes::VTABLE) = 0x5100;
            *std::ptr::addr_of_mut!(IStorage::VTABLE) = 0x5200;
            *std::ptr::addr_of_mut!(StgStream::VTABLE) = 0x5300;
        }
        let new_stream = |ctx: &mut Context| {
            assert_eq!(ole32::CreateStreamOnHGlobal(ctx, 0, true, OUT), 0);
            u64::from(ctx.memory.read::<u32>(OUT))
        };
        let (stream, copy) = (new_stream(ctx), new_stream(ctx));
        assert_eq!(call(ctx, IStream::SetSize_win64, &[stream, 20]), 0);
        let seek = |ctx: &mut Context, by: i64, origin: u64| {
            ctx.memory.write::<u64>(OUT, 0xcccc_cccc_cccc_cccc);
            let args = [stream, by as u64, origin, OUT.into()];
            let hr = call(ctx, IStream::Seek_win64, &args);
            (hr, ctx.memory.read::<u64>(OUT))
        };
        assert_eq!(seek(ctx, 10, 0), (0, 10));
        assert_eq!(seek(ctx, -4, 1), (0, 6));
        assert_eq!(seek(ctx, -20, 2), (0, 0));
        // CopyTo: the counts follow the 8-byte cb.
        let copy_to = |ctx: &mut Context, cb: u64| {
            ctx.memory.write::<u64>(BUF, 0xcccc_cccc_cccc_cccc);
            ctx.memory.write::<u64>(BUF + 8, 0xcccc_cccc_cccc_cccc);
            let args = [stream, copy, cb, BUF.into(), u64::from(BUF + 8)];
            let hr = call(ctx, IStream::CopyTo_win64, &args);
            let read = ctx.memory.read::<u64>(BUF);
            (hr, read, ctx.memory.read::<u64>(BUF + 8))
        };
        assert_eq!(copy_to(ctx, 3), (0, 3, 3));
        // Above 4 GB: all that is left.
        assert_eq!(copy_to(ctx, 0x1_0000_0000), (0, 17, 17));

        assert_eq!(ole32::CreateILockBytesOnHGlobal(ctx, 0, true, OUT), 0);
        let bytes = u64::from(ctx.memory.read::<u32>(OUT));
        let data = text(ctx, STR, "abc");
        let args = [bytes, 2, data, 3, OUT.into()];
        assert_eq!(call(ctx, ILockBytes::WriteAt_win64, &args), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT), 3);
        let args = [bytes, 2, BUF.into(), 3, OUT.into()];
        assert_eq!(call(ctx, ILockBytes::ReadAt_win64, &args), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT), 3);
        assert_eq!(crate::guest::bytes(&ctx.memory, BUF, 3).unwrap(), b"abc");
        let size =
            |ctx: &mut Context, n: u64| call(ctx, ILockBytes::SetSize_win64, &[bytes, n, JUNK]);
        assert_eq!(size(ctx, 6), 0);
        assert_eq!(size(ctx, 0x1_0000_0000), STG_E_INVALIDFUNCTION);

        // A docfile's stream has 64-bit positions.
        for (i, c) in (0u32..).zip("byval.stg\0".encode_utf16()) {
            ctx.memory.write::<u16>(STR + 2 * i, c);
        }
        for (i, c) in (0u32..).zip("s\0".encode_utf16()) {
            ctx.memory.write::<u16>(STR2 + 2 * i, c);
        }
        // STGM_CREATE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE.
        assert_eq!(ole32::StgCreateDocfile(ctx, STR, 0x1012, 0, OUT), 0);
        let storage = ctx.memory.read::<u32>(OUT);
        assert_eq!(
            IStorage::CreateStream(ctx, storage, STR2, 0x12, 0, 0, OUT),
            0
        );
        let stm = u64::from(ctx.memory.read::<u32>(OUT));
        let size = |ctx: &mut Context, n: u64| call(ctx, StgStream::SetSize_win64, &[stm, n, JUNK]);
        assert_eq!(size(ctx, 16), 0);
        assert_eq!(size(ctx, 0x1_0000_0000), STG_E_INVALIDFUNCTION);
        let seek = |ctx: &mut Context, by: u64, origin: u64| {
            ctx.memory.write::<u64>(OUT, 0xcccc_cccc_cccc_cccc);
            let args = [stm, by, origin, OUT.into()];
            let hr = call(ctx, StgStream::Seek_win64, &args);
            (hr, ctx.memory.read::<u64>(OUT))
        };
        assert_eq!(seek(ctx, 0x1_0000_0005, 0), (0, 0x1_0000_0005));
        assert_eq!(seek(ctx, -3i64 as u64, 1), (0, 0x1_0000_0002));
    });
}

/// The registers and the fifth argument of each call of a method of the program's object, which
/// answers S_OK after `answer`.
fn program_object(
    ctx: &mut Context,
    mut answer: impl FnMut(&mut Context, &[u64; 5]) + 'static,
) -> Rc<RefCell<Vec<[u64; 5]>>> {
    ctx.memory.write::<u64>(OBJECT, TABLE.into());
    for slot in 0..16 {
        ctx.memory
            .write::<u64>(TABLE + 8 * slot, CALLBACK_64.into());
    }
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
            let r = &ctx.cpu64.regs;
            let fifth = ctx.memory.read::<u64>((r.rsp as u32).wrapping_add(40));
            let args = [r.rcx, r.rdx, r.r8, r.r9, fifth];
            seen.borrow_mut().push(args);
            answer(ctx, &args);
            ctx.cpu64.regs.rax = 0;
        }));
    });
    calls
}

/// ILockBytes::ReadAt's ulOffset is one argument, and x64's STATSTG has cbSize at 16.
#[test]
fn a_programs_lock_bytes_are_read_with_one_offset() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_programs_lock_bytes_are_read_with_one_offset"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut stat = true;
            let calls = program_object(ctx, move |ctx, args| {
                if std::mem::take(&mut stat) {
                    ctx.memory.write::<u64>(args[1] as u32 + 16, 5);
                }
            });
            ctx.cpu.regs.esp = 0;
            let args = [OBJECT.into(), OUT.into()];
            assert_eq!(call(ctx, ole32::GetHGlobalFromILockBytes_win64, &args), 0);
            let calls = calls.borrow();
            assert_eq!(calls.len(), 2);
            let [this, offset, buffer, len, _] = calls[1];
            assert_eq!((this, offset, len), (OBJECT.into(), 0, 5));
            assert_ne!(buffer, 0);
            assert_ne!(ctx.memory.read::<u64>(OUT), 0);
        },
    );
}

/// IDropTarget::DragEnter(pDataObj, grfKeyState, POINTL pt, pdwEffect).
#[test]
fn a_drop_target_gets_the_point_in_one_slot() {
    in_own_process(
        concat!(module_path!(), "::a_drop_target_gets_the_point_in_one_slot"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let calls = program_object(ctx, |_, _| {});
            ctx.cpu.long_mode = true;
            ctx.cpu64.regs.rsp = 0x7000;
            ctx.cpu.regs.esp = 0x7000;
            let args = ole32::pointl_before_last(&[0x2_0000, 1, -7i32 as u32, 5, 0x2_0010]);
            assert_eq!(ole32::guest_method_args(ctx, OBJECT, 3, &args), Some(0));
            let pt = point_arg(-7, 5);
            assert_eq!(
                calls.borrow()[0],
                [OBJECT.into(), 0x2_0000, 1, pt, 0x2_0010]
            );
        },
    );
}
