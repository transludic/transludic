//! Builtins that need more from their caller than a return address, called where a translated
//! function would be refused: at the depth bound (`Context::depth`) and with an interrupt
//! requested (bound 0). The builtin runs in its place there (runtime machine.rs
//! `run_builtin_at_bound`), and the program must go on as from any other call. Such a
//! builtin transfers control itself (`ctx.redirect`: exceptions, longjmp), reads its caller's
//! address (`eip_context`: _setjmp), or is raw, its Cont ignored (msvcrt's frame handlers, RTTI,
//! _EH_prolog).
//!
//! The programs are 32-bit code the runtime's interpreter runs, whose calls go through dispatch as
//! those of tc's IR mode do. Each runs with the call made at once, at the bound, and with the
//! interrupt; the tests only look at where execution goes on.

use crate::test_util::{STACK, context_with, in_own_process};
use runtime::{Cont, ContFn, Context};
use std::cell::{Cell, RefCell};

/// How the program meets the call under test.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Met {
    AtOnce,
    AtTheBound,
    InterruptPending,
}
const BOUND: u32 = 100;

const CODE: u32 = 0x3000;
/// A second piece of code: a callback or a frame's handler.
const CODE2: u32 = 0x3100;
/// Where HOST_HANDLER goes on, as an __except block does: returns from the program.
const LANDING: u32 = 0x3200;
const FILTER: u32 = 0x3300;
const BLOCK: u32 = 0x3400;
const DATA: u32 = 0x4000;
const FS: u32 = 0x5000;
const FRAME: u32 = 0x9100;
const FRAME2: u32 = 0x9200;
/// The program's entry esp (call32_x86 pushed the return address).
const ENTRY_ESP: u32 = STACK - 4;

const REQUEST: u32 = 0xfafb_0000;
const HOST_HANDLER: u32 = 0xfafb_0010;
/// The builtin under test, and a second one.
const F: u32 = 0xfafb_0020;
const G: u32 = 0xfafb_0030;

/// What HOST_HANDLER does.
#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    /// ExceptionContinueExecution.
    Continue,
    /// ExceptionContinueSearch (all an unwind asks for).
    Search,
    /// Go on at LANDING, the frame's esp restored.
    Land,
}

thread_local! {
    static MET: Cell<Met> = const { Cell::new(Met::AtOnce) };
    static VERDICT: Cell<Verdict> = const { Cell::new(Verdict::Land) };
    /// The (code, address) of the record each HOST_HANDLER call got.
    static SEEN: RefCell<Vec<(u32, u32)>> = const { RefCell::new(Vec::new()) };
}

/// Called just before the call under test: with Met::InterruptPending, that call is the next to
/// compare its depth with the bound.
fn request(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    if MET.get() == Met::InterruptPending {
        runtime::interrupt::request();
    }
    ctx.indirect32(ret)
}

fn host_handler(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    let rec = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    let seen = (
        ctx.memory.read::<u32>(rec),
        ctx.memory.read::<u32>(rec + 12),
    );
    SEEN.with(|s| s.borrow_mut().push(seen));
    match VERDICT.get() {
        Verdict::Continue => ctx.cpu.regs.eax = 0,
        Verdict::Search => ctx.cpu.regs.eax = 1,
        Verdict::Land => {
            ctx.cpu.regs.esp = ENTRY_ESP;
            return ctx.indirect32(LANDING);
        }
    }
    ctx.indirect32(ret)
}

/// 32-bit code at an address.
struct Asm(u32, Vec<u8>);

impl Asm {
    fn raw(mut self, bytes: &[u8]) -> Asm {
        self.1.extend(bytes);
        self
    }
    fn here(&self) -> u32 {
        self.0 + self.1.len() as u32
    }
    fn imm(self, op: u8, v: u32) -> Asm {
        self.raw(&[op]).raw(&v.to_le_bytes())
    }
    fn push(self, v: u32) -> Asm {
        self.imm(0x68, v)
    }
    fn mov_eax(self, v: u32) -> Asm {
        self.imm(0xb8, v)
    }
    fn call(self, target: u32) -> Asm {
        let next = self.here() + 5;
        self.imm(0xe8, target.wrapping_sub(next))
    }
    fn jmp(self, target: u32) -> Asm {
        let next = self.here() + 5;
        self.imm(0xe9, target.wrapping_sub(next))
    }
    fn ret(self) -> Asm {
        self.raw(&[0xc3])
    }
    /// After a call that doesn't return.
    fn ud2(self) -> Asm {
        self.raw(&[0x0f, 0x0b])
    }
}

fn at(addr: u32) -> Asm {
    Asm(addr, vec![])
}

struct Ran {
    ctx: Context,
    seen: Vec<(u32, u32)>,
}

impl Ran {
    fn eax(&self) -> u32 {
        self.ctx.cpu.regs.eax
    }
    fn data<const N: usize>(&self, addr: u32) -> [u32; N] {
        std::array::from_fn(|i| self.ctx.memory.read::<u32>(addr + 4 * i as u32))
    }
}

/// Run the program at CODE to its return, with `builtins` at F and G, `data` written at its
/// addresses, and HOST_HANDLER the only frame's handler unless `data` says otherwise.
fn run(
    met: Met,
    verdict: Verdict,
    builtins: [ContFn; 2],
    code: &[Asm],
    data: &[(u32, &[u32])],
) -> Ran {
    MET.set(met);
    VERDICT.set(verdict);
    runtime::interp_api::set_heap_code(true);
    runtime::interrupt::set_max_depth(BOUND);
    let mut ctx = context_with(0x20000);
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0x6000);
    let blocks = crate::reserved::with_reserved(vec![
        (REQUEST, request as ContFn),
        (HOST_HANDLER, host_handler),
        (F, builtins[0]),
        (G, builtins[1]),
    ]);
    ctx.blocks = Box::leak(blocks.into_boxed_slice());
    ctx.cpu.regs.fs_base = FS;
    ctx.memory.write::<u32>(FS, FRAME);
    ctx.memory.write::<u32>(FRAME, 0xffff_ffff);
    ctx.memory.write::<u32>(FRAME + 4, HOST_HANDLER);
    for (addr, words) in data {
        for (i, w) in words.iter().enumerate() {
            ctx.memory.write::<u32>(addr + 4 * i as u32, *w);
        }
    }
    for a in code.iter().chain([&at(LANDING).mov_eax(0x99).ret()]) {
        for (i, b) in a.1.iter().enumerate() {
            ctx.memory.write::<u8>(a.0 + i as u32, *b);
        }
    }
    ctx.cpu.regs.ebx = 0x5555;
    ctx.cpu.regs.ebp = 0x7777;
    if met == Met::AtTheBound {
        ctx.depth = BOUND;
    }
    let depth = ctx.depth;
    ctx.call32_x86(Cont(Context::enter_func, CODE), vec![]);
    assert_eq!(ctx.cpu.regs.esp, STACK, "{met:?}");
    assert_eq!(ctx.redirect, 0, "{met:?}: no transfer left over");
    assert_eq!(ctx.depth, depth, "{met:?}");
    assert_eq!(
        runtime::max_depth(),
        BOUND,
        "{met:?}: the interrupt was served"
    );
    Ran {
        ctx,
        seen: SEEN.take(),
    }
}

/// Three tests, one for each way to meet the call, each in a process of its own (the bound, the
/// interrupt and the interpreter's settings are global).
macro_rules! refused {
    ($(#[$doc:meta])* $name:ident, $body:expr) => {
        $(#[$doc])*
        mod $name {
            use super::*;

            fn test(name: &str, met: Met) {
                let body: fn(Met) = $body;
                in_own_process(&format!("{}::{name}", module_path!()), || body(met));
            }
            #[test]
            fn at_once() {
                test("at_once", Met::AtOnce);
            }
            #[test]
            fn at_the_bound() {
                test("at_the_bound", Met::AtTheBound);
            }
            #[test]
            fn interrupt_pending() {
                test("interrupt_pending", Met::InterruptPending);
            }
        }
    };
}

refused!(
    /// A stdcall builtin that just returns: MulDiv(6, 7, 2), its arguments popped.
    plain_stdcall_builtin,
    |met| {
        let code = at(CODE).call(REQUEST).push(2).push(7).push(6).call(F).ret();
        let r = run(met, Verdict::Land, [crate::kernel32::MulDiv_stdcall, request], &[code], &[]);
        assert_eq!(r.eax(), 21, "{met:?}");
    }
);

refused!(
    /// RaiseException through a function pointer, continued by the frame's handler: back after
    /// the call, its four arguments popped.
    // Wine: dlls/ntdll/signal_i386.c call_seh_handlers (ExceptionContinueExecution)
    raise_exception_through_a_pointer,
    |met| {
        // mov eax, F; call eax
        let code = at(CODE)
            .call(REQUEST)
            .push(0)
            .push(0)
            .push(0)
            .push(0x406d_1388)
            .mov_eax(F)
            .raw(&[0xff, 0xd0]);
        let after = code.here();
        let code = code.mov_eax(7).ret();
        let r = run(met, Verdict::Continue, [crate::kernel32::RaiseException_stdcall, request], &[code], &[]);
        assert_eq!(r.eax(), 7, "{met:?}");
        // (Wine's address lies in RaiseException, which has no guest code here.)
        assert_eq!(r.seen, [(0x406d_1388, after)], "{met:?}");
    }
);

refused!(
    /// EnterCriticalSection raising STATUS_INVALID_HANDLE for a section whose LockSemaphore is
    /// junk: control goes to the frame's handler.
    // Wine: dlls/ntdll/sync.c RtlEnterCriticalSection, RtlpWaitForCriticalSection
    enter_critical_section_raises,
    |met| {
        let code = at(CODE).call(REQUEST).push(DATA).call(F).mov_eax(1).ret();
        let cs = [0, 0, 0, 0x777, 0x1234, 0];
        let r = run(met, Verdict::Land, [crate::kernel32::EnterCriticalSection_stdcall, request], &[code], &[(DATA, &cs)]);
        assert_eq!(r.eax(), 0x99, "{met:?}: the handler's landing, not after the call");
        assert_eq!(r.seen.len(), 1, "{met:?}");
        assert_eq!(r.seen[0].0, 0xc000_0008, "{met:?}");
    }
);

refused!(
    /// A C++ throw reaches the frame's handler as exception 0xe06d7363.
    // Wine: dlls/msvcrt/cpp.c _CxxThrowException
    cxx_throw,
    |met| {
        let code = at(CODE).call(REQUEST).push(DATA).push(DATA + 0x40).call(F).ud2();
        let r = run(met, Verdict::Land, [crate::msvcrt::_CxxThrowException_stdcall, request], &[code], &[]);
        assert_eq!(r.eax(), 0x99, "{met:?}");
        assert_eq!(r.seen.len(), 1, "{met:?}");
        assert_eq!(r.seen[0].0, 0xe06d_7363, "{met:?}");
    }
);

refused!(
    /// typeid of NULL throws bad_typeid from the builtin itself.
    // Wine: dlls/msvcrt/cpp.c __RTtypeid
    typeid_of_null,
    |met| {
        let code = at(CODE).call(REQUEST).push(0).call(F).ud2();
        let r = run(met, Verdict::Land, [crate::msvcrt::__RTtypeid_stdcall, request], &[code], &[]);
        assert_eq!(r.eax(), 0x99, "{met:?}");
        assert_eq!(r.seen.len(), 1, "{met:?}");
        assert_eq!(r.seen[0].0, 0xe06d_7363, "{met:?}");
    }
);

refused!(
    /// A raw cdecl builtin that returns: dynamic_cast of NULL is NULL.
    // Wine: dlls/msvcrt/cpp.c __RTDynamicCast
    dynamic_cast_of_null,
    |met| {
        let code = at(CODE)
            .call(REQUEST)
            .push(1)
            .push(0)
            .push(0)
            .push(0)
            .push(0)
            .mov_eax(0x55)
            .call(F)
            .raw(&[0x83, 0xc4, 0x14]) // add esp, 20
            .ret();
        let r = run(met, Verdict::Land, [crate::msvcrt::__RTDynamicCast_stdcall, request], &[code], &[]);
        assert_eq!(r.eax(), 0, "{met:?}");
    }
);

refused!(
    /// A raw __thiscall builtin: type_info::operator==, one argument popped.
    // Wine: dlls/msvcrt/cpp.c type_info_opequals_equals
    type_info_equals,
    |met| {
        let code = at(CODE)
            .call(REQUEST)
            .push(DATA + 0x20)
            .imm(0xb9, DATA) // mov ecx, DATA
            .call(F)
            .ret();
        let name = u32::from_le_bytes(*b".H\0\0");
        let data: [(u32, &[u32]); 2] = [(DATA, &[0, 0, name]), (DATA + 0x20, &[0, 0, name])];
        let r = run(met, Verdict::Land, [crate::msvcrt::__8type_info__QBEHABV0__Z_stdcall, request], &[code], &data);
        assert_eq!(r.eax(), 1, "{met:?}");
    }
);

refused!(
    /// _EH_prolog rewrites its caller's frame: the handler from eax linked below the saved ebp.
    // Wine: dlls/msvcrt/except_i386.c _EH_prolog
    eh_prolog,
    |met| {
        let code = at(CODE)
            .call(REQUEST)
            .mov_eax(0x1234)
            .call(F)
            .raw(&[0x64, 0xa1, 0, 0, 0, 0]) // mov eax, fs:[0]
            .raw(&[0x8b, 0x40, 0x04]) // mov eax, [eax+4]
            .raw(&[0x8b, 0x4d, 0xf4]) // mov ecx, [ebp-12]
            .raw(&[0x64, 0x89, 0x0d, 0, 0, 0, 0]) // mov fs:[0], ecx
            .raw(&[0x8b, 0xe5, 0x5d]) // mov esp, ebp; pop ebp
            .ret();
        let r = run(met, Verdict::Land, [crate::msvcrt::_EH_prolog_stdcall, request], &[code], &[]);
        assert_eq!(r.eax(), 0x1234, "{met:?}");
        assert_eq!(r.ctx.cpu.regs.ebp, 0x7777, "{met:?}");
        assert_eq!(r.data(FS), [FRAME], "{met:?}");
    }
);

refused!(
    /// _setjmp3 saves the address after its own call.
    // Wine: dlls/msvcrt/except_i386.c _setjmp3, struct MSVCRT___JUMP_BUFFER (Eip is the sixth)
    setjmp,
    |met| {
        let code = at(CODE).call(REQUEST).push(0).push(DATA).call(F);
        let after = code.here();
        let code = code.raw(&[0x83, 0xc4, 0x08]).ret(); // add esp, 8
        let r = run(met, Verdict::Land, [crate::msvcrt::_setjmp3_stdcall, request], &[code], &[]);
        assert_eq!(r.eax(), 0, "{met:?}");
        assert_eq!(r.data(DATA + 20), [after], "{met:?}: the saved Eip");
    }
);

refused!(
    /// `if (setjmp(buf)) return eax; ebx = 0x1234; longjmp(buf, 7);`, the request before longjmp.
    // Wine: dlls/msvcrt/except_i386.c longjmp
    longjmp,
    |met| {
        let code = at(CODE)
            .push(0)
            .push(DATA)
            .call(F)
            .raw(&[0x83, 0xc4, 0x08]) // add esp, 8
            .raw(&[0x85, 0xc0, 0x74, 0x01]) // test eax, eax; jz +1
            .ret()
            .imm(0xbb, 0x1234) // mov ebx, 0x1234 (longjmp restores it)
            .call(REQUEST)
            .push(7)
            .push(DATA)
            .call(G)
            .ud2();
        let r = run(
            met,
            Verdict::Land,
            [crate::msvcrt::_setjmp3_stdcall, crate::msvcrt::longjmp_stdcall],
            &[code],
            &[],
        );
        assert_eq!(r.eax(), 7, "{met:?}: setjmp returned longjmp's value");
        assert_eq!(r.ctx.cpu.regs.ebx, 0x5555, "{met:?}");
    }
);

refused!(
    /// _except_handler3, reached by a jump from the frame's handler, goes on in the __except
    /// block its filter chose.
    // Wine: dlls/msvcrt/except_i386.c _except_handler3
    except_handler3,
    |met| {
        let code = [
            at(CODE).push(0).push(0).push(0).push(0xe000_0001).call(G).ud2(),
            at(CODE2).call(REQUEST).jmp(F),
            at(FILTER).mov_eax(1).ret(),
            at(BLOCK).imm(0xbc, ENTRY_ESP).mov_eax(0x99).ret(), // mov esp, ENTRY_ESP
        ];
        let data: [(u32, &[u32]); 2] = [
            (FRAME, &[0xffff_ffff, CODE2, DATA, 0]),
            (DATA, &[0xffff_ffff, FILTER, BLOCK]),
        ];
        let r = run(
            met,
            Verdict::Land,
            [crate::msvcrt::_except_handler3_stdcall, crate::kernel32::RaiseException_stdcall],
            &code,
            &data,
        );
        assert_eq!(r.eax(), 0x99, "{met:?}");
        assert_eq!(r.data(FRAME + 12), [0xffff_ffff], "{met:?}: left the __try block");
        assert_eq!(r.data(FS), [FRAME], "{met:?}");
    }
);

refused!(
    /// __CxxFrameHandler, reached by a jump from the function's thunk, runs the catch (...) block
    /// and goes on where that says.
    // Wine: dlls/msvcrt/except_i386.c cxx_frame_handler, call_catch_block
    cxx_frame_handler_catches,
    |met| {
        let code = [
            at(CODE).push(DATA + 0x80).push(DATA + 0xc0).call(G).ud2(),
            at(CODE2).call(REQUEST).mov_eax(DATA).jmp(F),
            at(BLOCK).mov_eax(LANDING).ret(),
        ];
        let data: [(u32, &[u32]); 7] = [
            // The frame: esp to restore, { prev, handler, trylevel }.
            (FRAME - 4, &[ENTRY_ESP, 0xffff_ffff, CODE2, 0]),
            // cxx_function_descr: magic, 2 states, one try block.
            (DATA, &[0x1993_0520, 2, DATA + 0x20, 1, DATA + 0x40, 0, 0]),
            (DATA + 0x20, &[0xffff_ffff, 0, 0xffff_ffff, 0]),
            // tryblock_info: states 0 to 0, catch level 1, one catch block.
            (DATA + 0x40, &[0, 0, 1, 1, DATA + 0x60]),
            // catchblock_info: catch (...).
            (DATA + 0x60, &[0x40, 0, 0, BLOCK]),
            // cxx_exception_type, and its table of one (zeroed) type.
            (DATA + 0x80, &[0, 0, 0, DATA + 0xa0]),
            (DATA + 0xa0, &[1, DATA + 0x100]),
        ];
        let r = run(
            met,
            Verdict::Land,
            [crate::msvcrt::__CxxFrameHandler_stdcall, crate::msvcrt::_CxxThrowException_stdcall],
            &code,
            &data,
        );
        assert_eq!(r.eax(), 0x99, "{met:?}");
        assert_eq!(r.data(FRAME + 8), [1], "{met:?}: the catch's level");
        assert_eq!(r.data(FS), [FRAME], "{met:?}");
    }
);

refused!(
    /// RtlUnwind returns to its caller, that address in the record it made for the handlers.
    // Wine: dlls/ntdll/signal_i386.c __regs_RtlUnwind
    rtl_unwind,
    |met| {
        let code = at(CODE).call(REQUEST).push(0).push(0).push(0).push(FRAME2).call(F);
        let after = code.here();
        let code = code.mov_eax(7).ret();
        let data: [(u32, &[u32]); 2] = [
            (FRAME, &[FRAME2, HOST_HANDLER]),
            (FRAME2, &[0xffff_ffff, HOST_HANDLER]),
        ];
        let r = run(met, Verdict::Search, [crate::kernel32::RtlUnwind_stdcall, request], &[code], &data);
        assert_eq!(r.eax(), 7, "{met:?}");
        assert_eq!(r.seen, [(0xc000_0027, after)], "{met:?}: STATUS_UNWIND, once");
        assert_eq!(r.data(FS), [FRAME2], "{met:?}");
    }
);

/// qsort's callback: `[esp+4]` and `[esp+8]` point at the elements.
fn compare(a: Asm) -> Asm {
    a.raw(&[0x8b, 0x44, 0x24, 0x04, 0x8b, 0x00]) // mov eax, [esp+4]; mov eax, [eax]
        .raw(&[0x8b, 0x4c, 0x24, 0x08, 0x2b, 0x01]) // mov ecx, [esp+8]; sub eax, [ecx]
        .ret()
}

refused!(
    /// A builtin that calls back, called at the bound, sorts; its callback runs under it.
    // ISO C89 7.10.5.2: ascending order by the comparison function
    qsort_calls_back,
    |met| {
        let code = at(CODE)
            .call(REQUEST)
            .push(CODE2)
            .push(4)
            .push(4)
            .push(DATA)
            .call(F)
            .raw(&[0x83, 0xc4, 0x10]) // add esp, 16
            .mov_eax(7)
            .ret();
        let r = run(met, Verdict::Land, [crate::msvcrt::qsort_stdcall, request], &[code, compare(at(CODE2))], &[(DATA, &[4, 2, 3, 1])]);
        assert_eq!(r.eax(), 7, "{met:?}");
        assert_eq!(r.data(DATA), [1, 2, 3, 4], "{met:?}");
    }
);

refused!(
    /// A builtin called at the bound inside such a callback runs in its place too: here an
    /// exception raised and continued in each comparison. qsort and its caller go on unharmed.
    // ISO C89 7.10.5.2; Wine: dlls/ntdll/signal_i386.c call_seh_handlers (ExceptionContinueExecution)
    exception_in_a_callback,
    |met| {
        let code = at(CODE)
            .push(CODE2)
            .push(4)
            .push(2)
            .push(DATA)
            .call(F)
            .raw(&[0x83, 0xc4, 0x10]) // add esp, 16
            .mov_eax(7)
            .ret();
        let callback = at(CODE2).call(REQUEST).push(0).push(0).push(0).push(0x406d_1388).call(G);
        let r = run(
            met,
            Verdict::Continue,
            [crate::msvcrt::qsort_stdcall, crate::kernel32::RaiseException_stdcall],
            &[code, compare(callback)],
            &[(DATA, &[2, 1])],
        );
        assert_eq!(r.eax(), 7, "{met:?}");
        assert_eq!(r.data(DATA), [1, 2], "{met:?}");
        assert!(!r.seen.is_empty(), "{met:?}");
    }
);
