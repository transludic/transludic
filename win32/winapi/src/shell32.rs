use runtime::Context;

use crate::user32::{HICON, HWND};

#[win32_derive::dllexport]
pub fn ShellAboutW(
    _ctx: &mut Context,
    _hWnd: HWND,
    _szApp: u32,        /* WSTR */
    _szOtherStuff: u32, /* WSTR */
    _hIcon: HICON,
) -> i32 {
    todo!()
}

/// CommandLineToArgvW: split a command line the way the Microsoft C runtime does (quotes
/// group, backslashes escape quotes) into one LocalFree-able block: the argument pointers
/// (pointer-sized), then the strings.
#[win32_derive::dllexport]
pub fn CommandLineToArgvW(ctx: &mut Context, lpCmdLine: u32, pNumArgs: u32) -> u32 {
    let line = ctx.memory.read_wstr(lpCmdLine);
    let line: Vec<u16> = line.as_slice().to_vec();
    let mut args: Vec<Vec<u16>> = vec![];
    let (mut i, q, bs) = (0, b'"' as u16, b'\\' as u16);
    let space = |c: u16| c == b' ' as u16 || c == b'\t' as u16;
    while i < line.len() {
        while i < line.len() && space(line[i]) {
            i += 1;
        }
        if i == line.len() {
            break;
        }
        let (mut arg, mut quoted) = (vec![], false);
        while i < line.len() && (quoted || !space(line[i])) {
            let mut n = 0;
            while i < line.len() && line[i] == bs {
                n += 1;
                i += 1;
            }
            if i < line.len() && line[i] == q {
                arg.extend(std::iter::repeat_n(bs, n / 2));
                if n % 2 == 1 {
                    arg.push(q);
                } else {
                    quoted = !quoted;
                }
                i += 1;
            } else if n > 0 {
                // Backslashes not before a quote are literal; the next character is looked at
                // again (it may end the argument).
                arg.extend(std::iter::repeat_n(bs, n));
            } else {
                arg.push(line[i]);
                i += 1;
            }
        }
        args.push(arg);
    }
    let ptr = if ctx.cpu.long_mode() { 8 } else { 4 };
    let table = (args.len() as u32 + 1) * ptr;
    let chars: u32 = args.iter().map(|a| a.len() as u32 + 1).sum();
    let block = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, table + 2 * chars);
    ctx.memory[block..][..table as usize].fill(0);
    let mut s = block + table;
    for (k, arg) in args.iter().enumerate() {
        ctx.memory.write::<u32>(block + k as u32 * ptr, s);
        for &c in arg.iter().chain(&[0]) {
            ctx.memory.write::<u16>(s, c);
            s += 2;
        }
    }
    if pNumArgs != 0 {
        ctx.memory.write::<i32>(pNumArgs, args.len() as i32);
    }
    block
}

/// Opening documents and URLs (a web page from a menu, say) in other programs: there are none.
/// Values up to 32 are errors; 2 is SE_ERR_FNF.
#[win32_derive::dllexport]
pub fn ShellExecuteA(
    ctx: &mut Context,
    _hwnd: HWND,
    _lpOperation: u32,
    lpFile: u32,
    _lpParameters: u32,
    _lpDirectory: u32,
    _nShowCmd: i32,
) -> u32 {
    let file = if lpFile == 0 {
        String::new()
    } else {
        ctx.memory.read_str(lpFile)
    };
    log::warn!("ShellExecute({file:?}): no other programs");
    2
}

#[win32_derive::dllexport]
pub fn ShellExecuteW(
    ctx: &mut Context,
    _hwnd: HWND,
    _lpOperation: u32,
    lpFile: u32,
    _lpParameters: u32,
    _lpDirectory: u32,
    _nShowCmd: i32,
) -> u32 {
    let file = if lpFile == 0 {
        String::new()
    } else {
        ctx.memory.read_wstr(lpFile).to_string_lossy()
    };
    log::warn!("ShellExecute({file:?}): no other programs");
    2
}

/// There is no taskbar notification area.
#[win32_derive::dllexport]
pub fn Shell_NotifyIconA(_ctx: &mut Context, _dwMessage: u32, _lpData: u32) -> bool {
    false
}

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn DragAcceptFiles(_ctx: &mut Context, _a0: u32, _a1: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn DragFinish(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn DragQueryFileW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("shell32!DragQueryFileW", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ExtractIconExW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("shell32!ExtractIconExW", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn FindExecutableA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("shell32!FindExecutableA", 0x2u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn SHGetKnownFolderPath(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!(
        "shell32!SHGetKnownFolderPath",
        0x80004005u32,
        a0,
        a1,
        a2,
        a3
    )
}
