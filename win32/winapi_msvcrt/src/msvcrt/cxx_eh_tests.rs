// provenance: clean (expected values are Wine 12 runs of deusex-web tools/wineprobe/msvcrt_cxx1.cpp and msvcrt_seh1.c)
//! msvcrt's C++ exception handling and RTTI (cxx_eh.rs, rtti.rs). Expected values are lines
//! deusex-web's tools/wineprobe/msvcrt_cxx1.cpp and msvcrt_seh1.c printed under Wine 12
//! (probes/*.wine.txt). The whole programs, whose catches, unwinds and __except blocks need
//! guest code, run under pe-interp in its tests (win32/pe-interp/tests/msvcrt_probes.rs, the
//! same .wine.txt files); these check the builtins one at a time.

use super::tests::{ctx, put, wine_in};
use super::*;
use crate::test_util::in_own_process;

const CXX1: &str = include_str!("probes/msvcrt_cxx1.wine.txt");
const SEH1: &str = include_str!("probes/msvcrt_seh1.wine.txt");

/// The narrow string at `at`.
fn get(ctx: &Context, at: u32) -> String {
    super::tests::get(ctx, at)
}

/// Call a raw __thiscall builtin as translated code does: the marker return address, the
/// arguments above it, `this` in ecx. Its eax; the stack is back where it was.
fn thiscall(
    ctx: &mut Context,
    f: fn(&mut Context) -> runtime::Cont,
    this: u32,
    args: &[u32],
) -> u32 {
    let esp = ctx.cpu.regs.esp;
    for &a in args.iter().rev() {
        ctx.push32(a);
    }
    ctx.push32(crate::test_util::RET);
    ctx.cpu.regs.ecx = this;
    f(ctx);
    assert_eq!(ctx.cpu.regs.esp, esp, "the callee pops its arguments");
    ctx.cpu.regs.eax
}

/// Call a raw cdecl builtin; its eax.
fn cdecl(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[u32]) -> u32 {
    let esp = ctx.cpu.regs.esp;
    for &a in args.iter().rev() {
        ctx.push32(a);
    }
    ctx.push32(crate::test_util::RET);
    f(ctx);
    ctx.cpu.regs.esp = esp;
    ctx.cpu.regs.eax
}

/// _EH_prolog links a frame { prev, handler (eax), trylevel -1 } below the return address's
/// slot, which then holds the caller's ebp, and leaves ebp there and esp at the frame.
#[test]
fn eh_prolog_frame() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::eh_prolog_frame"),
        eh_prolog_frame_body,
    );
}

fn eh_prolog_frame_body() {
    let mut ctx = ctx();
    let (fs, head) = (0x6000u32, 0x6100u32);
    ctx.cpu.regs.fs_base = fs;
    ctx.memory.write::<u32>(fs, head);
    let caller_ebp = 0x7f00;
    ctx.cpu.regs.ebp = caller_ebp;
    ctx.cpu.regs.eax = 0x1234;
    ctx.push32(crate::test_util::RET);
    _EH_prolog_stdcall(&mut ctx);
    let ebp = ctx.cpu.regs.ebp;
    let fs0 = ctx.memory.read::<u32>(fs);
    wine_in(
        SEH1,
        &format!(
            "_EH_prolog: trylevel={} handler={:#x} fs0-ebp={} esp-ebp={} saved-ebp-is-callers={}",
            ctx.memory.read::<i32>(ebp - 4),
            ctx.memory.read::<u32>(ebp - 8),
            fs0.wrapping_sub(ebp) as i32,
            ctx.cpu.regs.esp.wrapping_sub(ebp) as i32,
            (ctx.memory.read::<u32>(ebp) == caller_ebp) as i32
        ),
    );
    assert_eq!(
        ctx.memory.read::<u32>(fs0),
        head,
        "the frame links the previous head"
    );
}

#[test]
fn uncaught_exception_outside_a_throw() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::uncaught_exception_outside_a_throw"),
        uncaught_exception_outside_a_throw_body,
    );
}

fn uncaught_exception_outside_a_throw_body() {
    let mut ctx = ctx();
    wine_in(
        CXX1,
        &format!("uncaught outside: {}", __uncaught_exception(&mut ctx)),
    );
}

/// exception's constructors copy the name (the copy owns another buffer), the default one has
/// none (what() says "Unknown exception"), operator= copies, and the object's RTTI says
/// exception.
#[test]
fn exception_members() {
    in_own_process(concat!(module_path!(), "::exception_members"), || {
        let mut ctx = ctx();
        let (e, f, g) = (0x3000u32, 0x3010u32, 0x3020u32);
        let msg = put(&mut ctx, 0x2000, b"probe message");
        ctx.memory.write::<u32>(0x2100, msg);
        thiscall(&mut ctx, __0exception__QAE_ABQBD_Z_stdcall, e, &[0x2100]);
        thiscall(&mut ctx, __0exception__QAE_ABV0__Z_stdcall, f, &[e]);
        thiscall(&mut ctx, __0exception__QAE_XZ_stdcall, g, &[]);
        let we = thiscall(&mut ctx, _what_exception__UBEPBDXZ_stdcall, e, &[]);
        let wf = thiscall(&mut ctx, _what_exception__UBEPBDXZ_stdcall, f, &[]);
        let wg = thiscall(&mut ctx, _what_exception__UBEPBDXZ_stdcall, g, &[]);
        wine_in(
            CXX1,
            &format!(
                "exception what=\"{}\" copy=\"{}\" same buffer {} default=\"{}\"",
                get(&ctx, we),
                get(&ctx, wf),
                (we == wf) as i32,
                get(&ctx, wg)
            ),
        );
        let r = thiscall(&mut ctx, __4exception__QAEAAV0_ABV0__Z_stdcall, g, &[e]);
        assert_eq!(r, g, "operator= returns this");
        let wg = thiscall(&mut ctx, _what_exception__UBEPBDXZ_stdcall, g, &[]);
        let ti = cdecl(&mut ctx, __RTtypeid_stdcall, &[g]);
        let raw = thiscall(&mut ctx, _raw_name_type_info__QBEPBDXZ_stdcall, ti, &[]);
        wine_in(
            CXX1,
            &format!(
                "exception assigned what=\"{}\" typeid={}",
                get(&ctx, wg),
                get(&ctx, raw)
            ),
        );
        for o in [e, f, g] {
            thiscall(&mut ctx, __1exception__UAE_XZ_stdcall, o, &[]);
        }
    });
}

/// type_info::name undecorates the mangled name (past its '.') and keeps it.
#[test]
fn type_info_names() {
    in_own_process(concat!(module_path!(), "::type_info_names"), || {
        let mut ctx = ctx();
        let (int_ti, str_ti) = (0x3000u32, 0x3100u32);
        put(&mut ctx, int_ti + 8, b".H");
        put(&mut ctx, str_ti + 8, b".PBD");
        let n = thiscall(&mut ctx, _name_type_info__QBEPBDXZ_stdcall, int_ti, &[]);
        let raw = thiscall(&mut ctx, _raw_name_type_info__QBEPBDXZ_stdcall, int_ti, &[]);
        wine_in(
            CXX1,
            &format!(
                "typeid(int) name=\"{}\" raw={}",
                get(&ctx, n),
                get(&ctx, raw)
            ),
        );
        assert_eq!(
            ctx.memory.read::<u32>(int_ti + 4),
            n,
            "the name is kept in the type_info"
        );
        let again = thiscall(&mut ctx, _name_type_info__QBEPBDXZ_stdcall, int_ti, &[]);
        assert_eq!(again, n);
        let n = thiscall(&mut ctx, _name_type_info__QBEPBDXZ_stdcall, str_ti, &[]);
        wine_in(
            CXX1,
            &format!("typeid(const char*) name=\"{}\"", get(&ctx, n)),
        );
        let eq = thiscall(
            &mut ctx,
            __8type_info__QBEHABV0__Z_stdcall,
            int_ti,
            &[str_ti],
        );
        let ne = thiscall(
            &mut ctx,
            __9type_info__QBEHABV0__Z_stdcall,
            int_ti,
            &[str_ti],
        );
        // "H" < "PBD".
        let before = thiscall(
            &mut ctx,
            _before_type_info__QBEHABV1__Z_stdcall,
            int_ti,
            &[str_ti],
        );
        assert_eq!((eq, ne, before), (0, 1, 1));
    });
}

/// typeid of NULL throws bad_typeid ("Attempted a typeid of NULL pointer!") through the SEH
/// chain: the first frame's handler gets a C++ exception record whose object is a bad_typeid.
#[test]
fn typeid_of_null_throws_bad_typeid() {
    in_own_process(
        concat!(module_path!(), "::typeid_of_null_throws_bad_typeid"),
        || {
            let mut ctx = ctx();
            let (fs, frame) = (0x6000u32, 0x6100u32);
            ctx.cpu.regs.fs_base = fs;
            ctx.memory.write::<u32>(fs, frame);
            ctx.memory.write::<u32>(frame, 0xffff_ffff);
            ctx.memory
                .write::<u32>(frame + 4, crate::test_util::CALLBACK_C);
            ctx.push32(0); // the argument
            ctx.push32(crate::test_util::RET);
            ctx.cpu.regs.eip_context = 0x40_1000;
            let got = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let g = got.clone();
            crate::test_util::ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
                    assert_eq!(addr, crate::test_util::CALLBACK_C);
                    let rec = a[0];
                    assert_eq!(ctx.memory.read::<u32>(rec), 0xe06d_7363);
                    g.set(ctx.memory.read::<u32>(rec + 24));
                    ctx.redirect = 0x1234;
                }))
            });
            __RTtypeid_stdcall(&mut ctx);
            crate::test_util::ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            assert_eq!(ctx.redirect, 0x1234, "final handler transfer redirected");
            let object = got.get();
            assert_ne!(object, 0, "handler saw exception object");
            ctx.redirect = 0;
            let what = thiscall(&mut ctx, _what_exception__UBEPBDXZ_stdcall, object, &[]);
            let ti = cdecl(&mut ctx, __RTtypeid_stdcall, &[object]);
            let raw = thiscall(&mut ctx, _raw_name_type_info__QBEPBDXZ_stdcall, ti, &[]);
            wine_in(
                CXX1,
                &format!(
                    "typeid(*null): bad_typeid what=\"{}\" raw={}",
                    get(&ctx, what),
                    get(&ctx, raw)
                ),
            );
        },
    );
}

/// dynamic_cast<void*> of NULL is NULL (no RTTI read).
#[test]
fn cast_to_void_of_null() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::cast_to_void_of_null"),
        cast_to_void_of_null_body,
    );
}

fn cast_to_void_of_null_body() {
    let mut ctx = ctx();
    let p = cdecl(&mut ctx, __RTCastToVoid_stdcall, &[0]);
    wine_in(CXX1, &format!("dynamic_cast void* from null: {p:08X}"));
    let p = cdecl(&mut ctx, __RTDynamicCast_stdcall, &[0, 0, 0, 0, 1]);
    wine_in(CXX1, &format!("dynamic_cast D* from null: {p:08X}"));
}
