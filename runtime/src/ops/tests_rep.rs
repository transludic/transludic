//! `rep movs` and `rep stos` in the runtime (`Context::rep_movs32`, `rep_stos32`): whichever
//! way they do it, one bulk copy or fill or the element loop, memory and the registers end as
//! the Intel SDM's loop leaves them (vol. 2B REP, MOVS, STOS): element by element, up or down
//! with DF, so that an overlapping copy smears or moves as the direction and the distance say.

use crate::test_context as context;
use crate::{Context, Flags};

/// Where the ranges are in the 64 KB: far from the null page and from the end, for every count
/// and distance below.
const AT: u32 = 0x8000;
const AREA: usize = 0x1_0000;

fn bytes(ctx: &Context) -> Vec<u8> {
    ctx.memory.bytes[..AREA].to_vec()
}

/// The SDM's loop on `m`: `count` elements of `size` bytes from `si` to `di` (`from`: a fill
/// with its bytes instead), stepping down with `down`.
fn model(m: &mut [u8], size: u32, count: u32, si: u32, di: u32, down: bool, from: Option<u32>) {
    let step = if down { size.wrapping_neg() } else { size };
    for k in 0..count {
        let (s, d) = (
            si.wrapping_add(k.wrapping_mul(step)) as usize,
            di.wrapping_add(k.wrapping_mul(step)) as usize,
        );
        // Each element is read whole before it is written.
        let size = size as usize;
        let v = match from {
            Some(v) => v.to_le_bytes()[..size].to_vec(),
            None => m[s..s + size].to_vec(),
        };
        m[d..d + size].copy_from_slice(&v);
    }
}

fn pattern(ctx: &mut Context) {
    for a in 0..AREA {
        ctx.memory.bytes[a] = (a as u32).wrapping_mul(2654435761).to_le_bytes()[3];
    }
}

/// Every element size, both directions, counts on both sides of what an in-line loop or a
/// short path might take, and destinations from well below the source to well above it, the
/// overlapping ones by less than an element, by one and by several.
#[test]
fn rep_movs_as_the_element_loop() {
    const COUNTS: [u32; 12] = [0, 1, 2, 3, 4, 7, 8, 16, 17, 33, 64, 257];
    const APART: [i32; 17] = [
        -0x2000, -260, -64, -9, -4, -3, -2, -1, 0, 1, 2, 3, 4, 9, 64, 260, 0x2000,
    ];
    let mut ctx = context();
    for size in [1, 2, 4] {
        for down in [false, true] {
            for count in COUNTS {
                for apart in APART {
                    pattern(&mut ctx);
                    ctx.cpu.flags.set(Flags::DF, down);
                    let (si, di) = (AT, AT.wrapping_add_signed(apart));
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.edi, r.ecx) = (si, di, count);
                    let mut want = bytes(&ctx);
                    model(&mut want, size, count, si, di, down, None);
                    ctx.rep_movs32(size, ctx.cpu.regs.ds);
                    let what = format!("size {size} down {down} count {count} apart {apart}");
                    assert!(bytes(&ctx) == want, "{what}: memory");
                    let end = if down {
                        (count * size).wrapping_neg()
                    } else {
                        count * size
                    };
                    let r = &ctx.cpu.regs;
                    assert_eq!(
                        (r.esi, r.edi, r.ecx),
                        (si.wrapping_add(end), di.wrapping_add(end), 0),
                        "{what}"
                    );
                }
            }
        }
    }
    ctx.cpu.flags.remove(Flags::DF);
}

#[test]
fn rep_stos_as_the_element_loop() {
    let mut ctx = context();
    for size in [1, 2, 4] {
        for down in [false, true] {
            for count in [0, 1, 2, 3, 5, 16, 17, 33, 257] {
                pattern(&mut ctx);
                ctx.cpu.flags.set(Flags::DF, down);
                let r = &mut ctx.cpu.regs;
                (r.edi, r.ecx, r.eax, r.esi) = (AT + 1, count, 0xa1b2_c3d4, 0x1234);
                let mut want = bytes(&ctx);
                model(&mut want, size, count, 0, AT + 1, down, Some(0xa1b2_c3d4));
                ctx.rep_stos32(size);
                let what = format!("size {size} down {down} count {count}");
                assert!(bytes(&ctx) == want, "{what}: memory");
                let end = if down {
                    (count * size).wrapping_neg()
                } else {
                    count * size
                };
                let r = &ctx.cpu.regs;
                assert_eq!(
                    (r.esi, r.edi, r.ecx),
                    (0x1234, (AT + 1).wrapping_add(end), 0),
                    "{what}"
                );
            }
        }
    }
    ctx.cpu.flags.remove(Flags::DF);
}

/// Going down from just above the null page, or with the last element at the top of memory,
/// is the element loop's to do (or to refuse): the bulk paths take neither. Ranges that end
/// exactly at the page and at the top are copied whole.
#[test]
fn rep_down_at_the_edges() {
    let mut ctx = context();
    for size in [1u32, 2, 4] {
        pattern(&mut ctx);
        ctx.cpu.flags.insert(Flags::DF);
        // The lowest element at 0x1000 exactly, the highest ending at the top.
        let count = 8;
        let low = 0x1000 + (count - 1) * size;
        let top = AREA as u32 - size;
        let r = &mut ctx.cpu.regs;
        (r.esi, r.edi, r.ecx) = (top, low, count);
        let mut want = bytes(&ctx);
        model(&mut want, size, count, top, low, true, None);
        ctx.rep_movs32(size, ctx.cpu.regs.ds);
        assert!(bytes(&ctx) == want, "size {size}: memory");
        let r = &ctx.cpu.regs;
        assert_eq!(
            (r.esi, r.edi, r.ecx),
            (top - count * size, low - count * size, 0),
            "size {size}"
        );
    }
    ctx.cpu.flags.remove(Flags::DF);
}

/// Multi-page transfers (both aligned and page-straddling, both directions, disjoint and
/// overlapping) match the element-by-element model.
#[test]
fn rep_multipage_and_straddling() {
    let mut ctx = context();
    const START: u32 = 0x4ffe; // straddles 0x5000 page boundary for word/dword
    const COUNT: u32 = 1500; // > 1 page for bytes, > 1.4 pages for dwords
    for paged in [false, true] {
        for size in [1u32, 2, 4] {
            for down in [false, true] {
                for apart in [-0x1800i32, -5, -4, 0, 4, 5, 0x1800] {
                    pattern(&mut ctx);
                    ctx.cpu.flags.set(Flags::DF, down);
                    let si = if down { 0x9002 } else { START };
                    let di = si.wrapping_add_signed(apart);
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.edi, r.ecx) = (si, di, COUNT);
                    let mut want = bytes(&ctx);
                    model(&mut want, size, COUNT, si, di, down, None);
                    if paged {
                        ctx.rep_movs32_base_interp(size, 0);
                    } else {
                        ctx.rep_movs32(size, ctx.cpu.regs.ds);
                    }
                    let what = format!("movs paged={paged} size={size} down={down} apart={apart}");
                    assert!(bytes(&ctx) == want, "{what}: memory");
                    let delta = if down {
                        (COUNT * size).wrapping_neg()
                    } else {
                        COUNT * size
                    };
                    assert_eq!(
                        (ctx.cpu.regs.esi, ctx.cpu.regs.edi, ctx.cpu.regs.ecx),
                        (si.wrapping_add(delta), di.wrapping_add(delta), 0),
                        "{what}: regs"
                    );
                }

                pattern(&mut ctx);
                ctx.cpu.flags.set(Flags::DF, down);
                let di = if down { 0x9002 } else { START };
                let r = &mut ctx.cpu.regs;
                (r.edi, r.ecx, r.eax) = (di, COUNT, 0xdead_beef);
                let mut want = bytes(&ctx);
                model(&mut want, size, COUNT, 0, di, down, Some(0xdead_beef));
                if paged {
                    ctx.rep_stos32_interp(size);
                } else {
                    ctx.rep_stos32(size);
                }
                let what = format!("stos paged={paged} size={size} down={down}");
                assert!(bytes(&ctx) == want, "{what}: memory");
                let delta = if down {
                    (COUNT * size).wrapping_neg()
                } else {
                    COUNT * size
                };
                assert_eq!(
                    (ctx.cpu.regs.edi, ctx.cpu.regs.ecx),
                    (di.wrapping_add(delta), 0),
                    "{what}: regs"
                );
            }
        }
    }
    ctx.cpu.flags.remove(Flags::DF);
}

/// E4.3: mid-transfer page faults in `rep_movs32` and `rep_stos32` leave `esi`/`edi`/`ecx` and
/// already-completed pages at the exact architectural faulting iteration, in both `DF = 0` and
/// `DF = 1` directions and for page-straddling elements.
#[cfg(all(target_os = "linux", not(feature = "guest-fold")))]
#[test]
fn rep_mid_transfer_fault_state() {
    use std::ffi::{c_int, c_void};
    use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

    const CHILD_ENV: &str = "THESEUS_TEST_REP_FAULT_CASE";
    const SIGSEGV: c_int = 11;
    const PROT_NONE: c_int = 0;
    const PROT_READ: c_int = 1;
    const PAGE: usize = 4096;

    unsafe extern "C" {
        fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
        fn signal(sig: c_int, handler: usize) -> usize;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        fn _exit(status: c_int) -> !;
    }

    static CTX_PTR: AtomicPtr<Context> = AtomicPtr::new(std::ptr::null_mut());
    static PAGE_GUEST: AtomicU32 = AtomicU32::new(0);
    static WATCH_ADDR: AtomicU32 = AtomicU32::new(0);
    static WATCH_ADDR2: AtomicU32 = AtomicU32::new(0);

    extern "C" fn on_segv(_: c_int) {
        let ctx = unsafe { &*CTX_PTR.load(Ordering::Relaxed) };
        let r = &ctx.cpu.regs;
        let p = PAGE_GUEST.load(Ordering::Relaxed);
        let esi_off = r.esi.wrapping_sub(p) as i32;
        let edi_off = r.edi.wrapping_sub(p) as i32;
        let w1 = WATCH_ADDR.load(Ordering::Relaxed);
        let w2 = WATCH_ADDR2.load(Ordering::Relaxed);
        let v1 = if w1 != 0 {
            ctx.memory.read::<u32>(w1)
        } else {
            0
        };
        let v2 = if w2 != 0 {
            ctx.memory.read::<u32>(w2)
        } else {
            0
        };
        let msg = format!(
            "\nFAULT esi_off={esi_off} edi_off={edi_off} ecx={} v1={:#x} v2={:#x}\n",
            r.ecx, v1, v2
        );
        unsafe {
            write(1, msg.as_ptr() as *const c_void, msg.len());
            _exit(7);
        }
    }

    let Ok(case) = std::env::var(CHILD_ENV) else {
        let exe = std::env::current_exe().unwrap();
        let cases = [
            // stosd DF=0: EDI=page-4, ECX=8 -> writes [page-4], faults at page (edi_off=0) with ECX=7
            ("stosd_up", "edi_off=0 ", "ecx=7", "v1=0xaabbccdd", "v2=0x0"),
            // stosd DF=1: EDI=page+0x1004, ECX=4 -> writes [page+0x1004],[page+0x1000], faults at page+0xffc (edi_off=4092) with ECX=2
            (
                "stosd_down",
                "edi_off=4092 ",
                "ecx=2",
                "v1=0xaabbccdd",
                "v2=0xaabbccdd",
            ),
            // stosd DF=0 straddling: EDI=page-2, ECX=4 -> faults on element 0 (edi_off=-2) with ECX=4
            (
                "stosd_up_straddle",
                "edi_off=-2 ",
                "ecx=4",
                "v1=0x0",
                "v2=0x0",
            ),
            // stosd DF=1 straddling: EDI=page+0x1002, ECX=4 -> writes [page+0x1002], faults on [page+0xffe] (edi_off=4094) with ECX=3
            (
                "stosd_down_straddle",
                "edi_off=4094 ",
                "ecx=3",
                "v1=0xaabbccdd",
                "v2=0x0",
            ),
            // movsd DF=0 src fault: ESI=page-8, EDI=page+0x2000, ECX=10 -> copies 2 dwords, faults at esi=page (esi_off=0, edi_off=8200) with ECX=8
            (
                "movsd_up_src_fault",
                "esi_off=0 edi_off=8200 ",
                "ecx=8",
                "v1=0x11111111",
                "v2=0x22222222",
            ),
            // movsd DF=1 dst fault: ESI=page+0x3004, EDI=page+0x1004, ECX=4 -> copies 2 dwords, faults at esi=page+0x2ffc (12284), edi=page+0xffc (4092), ECX=2
            (
                "movsd_down_dst_fault",
                "esi_off=12284 edi_off=4092 ",
                "ecx=2",
                "v1=0x33333333",
                "v2=0x44444444",
            ),
        ];
        for (name, want_off, want_ecx, want_v1, want_v2) in cases {
            let out = std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "ops::tests_rep::rep_mid_transfer_fault_state",
                    "--nocapture",
                ])
                .env(CHILD_ENV, name)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let line = stdout
                .lines()
                .find(|l| l.starts_with("FAULT "))
                .unwrap_or_else(|| panic!("{name}: expected FAULT line, got: {stdout}"));
            assert!(
                line.contains(want_off),
                "{name}: expected {want_off} in {line}"
            );
            assert!(
                line.contains(want_ecx),
                "{name}: expected {want_ecx} in {line}"
            );
            assert!(
                line.contains(want_v1),
                "{name}: expected {want_v1} in {line}"
            );
            assert!(
                line.contains(want_v2),
                "{name}: expected {want_v2} in {line}"
            );
        }
        return;
    };

    let mut ctx = context();
    let base = ctx.memory.bytes.as_mut_ptr() as usize;
    let host_page = (base + 0x4000).next_multiple_of(PAGE);
    let page = (host_page - base) as u32;
    PAGE_GUEST.store(page, Ordering::Relaxed);
    ctx.cpu.regs.eax = 0xaabb_ccdd;
    CTX_PTR.store(&mut ctx, Ordering::Relaxed);
    unsafe { signal(SIGSEGV, on_segv as *const () as usize) };

    match case.as_str() {
        "stosd_up" => {
            ctx.cpu.flags.remove(Flags::DF);
            ctx.cpu.regs.edi = page - 4;
            ctx.cpu.regs.ecx = 8;
            WATCH_ADDR.store(page - 4, Ordering::Relaxed);
            assert_eq!(
                unsafe { mprotect(host_page as *mut c_void, PAGE, PROT_READ) },
                0
            );
            ctx.rep_stos32_interp(4);
        }
        "stosd_down" => {
            ctx.cpu.flags.insert(Flags::DF);
            ctx.cpu.regs.edi = page + 0x1004;
            ctx.cpu.regs.ecx = 4;
            WATCH_ADDR.store(page + 0x1004, Ordering::Relaxed);
            WATCH_ADDR2.store(page + 0x1000, Ordering::Relaxed);
            assert_eq!(
                unsafe { mprotect(host_page as *mut c_void, PAGE, PROT_READ) },
                0
            );
            ctx.rep_stos32_interp(4);
        }
        "stosd_up_straddle" => {
            ctx.cpu.flags.remove(Flags::DF);
            ctx.cpu.regs.edi = page - 2;
            ctx.cpu.regs.ecx = 4;
            assert_eq!(
                unsafe { mprotect(host_page as *mut c_void, PAGE, PROT_READ) },
                0
            );
            ctx.rep_stos32_interp(4);
        }
        "stosd_down_straddle" => {
            ctx.cpu.flags.insert(Flags::DF);
            ctx.cpu.regs.edi = page + 0x1002;
            ctx.cpu.regs.ecx = 4;
            WATCH_ADDR.store(page + 0x1002, Ordering::Relaxed);
            assert_eq!(
                unsafe { mprotect(host_page as *mut c_void, PAGE, PROT_READ) },
                0
            );
            ctx.rep_stos32_interp(4);
        }
        "movsd_up_src_fault" => {
            ctx.cpu.flags.remove(Flags::DF);
            let dst = page + 0x2000;
            ctx.memory.write::<u32>(page - 8, 0x1111_1111);
            ctx.memory.write::<u32>(page - 4, 0x2222_2222);
            ctx.cpu.regs.esi = page - 8;
            ctx.cpu.regs.edi = dst;
            ctx.cpu.regs.ecx = 10;
            WATCH_ADDR.store(dst, Ordering::Relaxed);
            WATCH_ADDR2.store(dst + 4, Ordering::Relaxed);
            assert_eq!(
                unsafe { mprotect(host_page as *mut c_void, PAGE, PROT_NONE) },
                0
            );
            ctx.rep_movs32_base_interp(4, 0);
        }
        "movsd_down_dst_fault" => {
            ctx.cpu.flags.insert(Flags::DF);
            let src = page + 0x3000;
            ctx.memory.write::<u32>(src + 4, 0x3333_3333);
            ctx.memory.write::<u32>(src, 0x4444_4444);
            ctx.cpu.regs.esi = src + 4;
            ctx.cpu.regs.edi = page + 0x1004;
            ctx.cpu.regs.ecx = 4;
            WATCH_ADDR.store(page + 0x1004, Ordering::Relaxed);
            WATCH_ADDR2.store(page + 0x1000, Ordering::Relaxed);
            assert_eq!(
                unsafe { mprotect(host_page as *mut c_void, PAGE, PROT_READ) },
                0
            );
            ctx.rep_movs32_base_interp(4, 0);
        }
        other => panic!("unknown case {other}"),
    }
    panic!("expected SIGSEGV for {case}");
}
