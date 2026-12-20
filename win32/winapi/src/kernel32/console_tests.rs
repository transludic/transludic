//! The console's tests: the sequence of deusex-web's tools/wineprobe/kernel32_console.c, each
//! result checked against the line Wine 12 recorded for it (console_wine_probe.txt, run with a
//! display so that conhost has a screen buffer). Lines are `<name> ret=<r> err=<e>` or
//! `<name> ret=1 size=w,h cursor=x,y attr=a window=l,t,r,b max=w,h`.

use super::*;

// provenance: clean tools/wineprobe/kernel32_console.c (Wine 12 run outputs)
const PROBE: &str = include_str!("console_wine_probe.txt");

fn probe(name: &str) -> &'static str {
    PROBE
        .lines()
        .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(' ')))
        .unwrap_or_else(|| panic!("no probe line {name}"))
}

const OUT: u32 = 0x2000; // a DWORD written, a structure
const TEXT: u32 = 0x3000;

/// A call's result as the probe prints it: ret, and the last error when it failed.
fn call(ctx: &mut Context, name: &str, f: impl FnOnce(&mut Context) -> bool) {
    super::super::set_last_error(0xdead_beef);
    let r = f(ctx);
    let err = if r {
        0
    } else {
        super::super::GetLastError(ctx)
    };
    assert_eq!(format!("ret={} err={err}", r as i32), probe(name), "{name}");
}

/// The probe's `say("%s ret=1 size=...")` of GetConsoleScreenBufferInfo, or ret=0 err=.
fn info(ctx: &mut Context, name: &str, h: u32) {
    super::super::set_last_error(0xdead_beef);
    if !GetConsoleScreenBufferInfo(ctx, h, OUT) {
        let err = super::super::GetLastError(ctx);
        assert_eq!(format!("ret=0 err={err}"), probe(name), "{name}");
        return;
    }
    let v: Vec<i32> = (0..11)
        .map(|i| i32::from(ctx.memory.read::<i16>(OUT + i * 2)))
        .collect();
    let got = format!(
        "ret=1 size={},{} cursor={},{} attr={} window={},{},{},{} max={},{}",
        v[0], v[1], v[2], v[3], v[4] as u16, v[5], v[6], v[7], v[8], v[9], v[10]
    );
    assert_eq!(got, probe(name), "{name}");
}

fn at(x: i16, y: i16) -> u32 {
    u32::from_le_bytes([
        x.to_le_bytes()[0],
        x.to_le_bytes()[1],
        y.to_le_bytes()[0],
        y.to_le_bytes()[1],
    ])
}

fn written(ctx: &Context, name: &str) {
    assert_eq!(
        format!("n={}", ctx.memory.read::<u32>(OUT)),
        probe(name),
        "{name}"
    );
}

fn cursor_info(ctx: &mut Context, size: u32, visible: u32) -> u32 {
    ctx.memory.write::<[u32; 2]>(OUT + 0x100, [size, visible]);
    OUT + 0x100
}

fn title(ctx: &mut Context, s: &[u8]) -> u32 {
    assert!(crate::guest::write_cstr(&mut ctx.memory, TEXT, s));
    TEXT
}

#[test]
fn console_as_wine() {
    crate::test_util::in_own_process(concat!(module_path!(), "::console_as_wine"), || {
        let mut ctx = crate::test_util::context();
        // The console's input event lives in kernel32's handle table, as in a running program.
        crate::kernel32::init_state(0, 0..0);
        let ctx = &mut ctx;
        let stdin = super::super::GetStdHandle(ctx, -10i32 as u32);
        let out = super::super::GetStdHandle(ctx, -11i32 as u32);
        let err = super::super::GetStdHandle(ctx, -12i32 as u32);

        // Without a console.
        call(ctx, "free1", FreeConsole);
        call(ctx, "free2", FreeConsole);
        info(ctx, "info_noconsole", out);
        let t = title(ctx, b"x");
        call(ctx, "title_noconsole", |c| SetConsoleTitleA(c, t));
        call(ctx, "textattr_noconsole", |c| {
            SetConsoleTextAttribute(c, out, 7)
        });
        call(ctx, "cursorpos_noconsole", |c| {
            SetConsoleCursorPosition(c, out, at(1, 1))
        });
        let ci = cursor_info(ctx, 25, 1);
        call(ctx, "cursorinfo_noconsole", |c| {
            SetConsoleCursorInfo(c, out, ci)
        });
        ctx.memory.write::<u32>(OUT, 0xdead);
        call(ctx, "fill_noconsole", |c| {
            FillConsoleOutputCharacterA(c, out, b'x'.into(), 5, at(0, 0), OUT)
        });
        written(ctx, "fill_noconsole_written");
        call(ctx, "flush_noconsole", |c| {
            FlushConsoleInputBuffer(c, stdin)
        });
        info(ctx, "info_null", 0);

        // AllocConsole.
        call(ctx, "alloc1", AllocConsole);
        call(ctx, "alloc2", AllocConsole);
        info(ctx, "info_new", out);
        info(ctx, "info_new", err);
        info(ctx, "info_input", stdin);

        call(ctx, "textattr", |c| SetConsoleTextAttribute(c, out, 0x1e));
        call(ctx, "textattr_big", |c| {
            SetConsoleTextAttribute(c, out, 0xffff)
        });
        info(ctx, "info_attr", out);
        call(ctx, "textattr_back", |c| {
            SetConsoleTextAttribute(c, out, 0x1e)
        });
        call(ctx, "cursorpos", |c| {
            SetConsoleCursorPosition(c, out, at(10, 5))
        });
        info(ctx, "info_cursor", out);
        call(ctx, "cursorpos_x80", |c| {
            SetConsoleCursorPosition(c, out, at(80, 5))
        });
        call(ctx, "cursorpos_ybig", |c| {
            SetConsoleCursorPosition(c, out, at(0, 9999))
        });
        call(ctx, "cursorpos_neg", |c| {
            SetConsoleCursorPosition(c, out, at(-1, 0))
        });
        info(ctx, "info_cursor2", out);
        call(ctx, "cursorpos_corner", |c| {
            SetConsoleCursorPosition(c, out, at(79, 24))
        });
        info(ctx, "info_cursor3", out);
        // The window follows the cursor.
        for (name, x, y) in [
            ("scroll_down", 3, 100),
            ("scroll_end", 3, 149),
            ("scroll_up", 3, 40),
            ("scroll_top", 0, 0),
        ] {
            call(ctx, &format!("cursorpos_{name}"), |c| {
                SetConsoleCursorPosition(c, out, at(x, y))
            });
            info(ctx, &format!("info_{name}"), out);
        }
        let ci = cursor_info(ctx, 25, 0);
        call(ctx, "cursorinfo", |c| SetConsoleCursorInfo(c, out, ci));
        {
            let con = console();
            let con = con.as_ref().unwrap();
            assert_eq!(
                format!(
                    "size={} visible={}",
                    con.cursor_size, con.cursor_visible as i32
                ),
                probe("getcursorinfo_val")
            );
        }
        let ci = cursor_info(ctx, 0, 1);
        call(ctx, "cursorinfo_0", |c| SetConsoleCursorInfo(c, out, ci));
        let ci = cursor_info(ctx, 101, 1);
        call(ctx, "cursorinfo_101", |c| SetConsoleCursorInfo(c, out, ci));
        let ci = cursor_info(ctx, 100, 1);
        call(ctx, "cursorinfo_100", |c| SetConsoleCursorInfo(c, out, ci));
        // The size goes to conhost as a short: 0x10019 is 25, 0x10000 is 0 (refused).
        let ci = cursor_info(ctx, 0x10019, 1);
        call(ctx, "cursorinfo_wrap25", |c| {
            SetConsoleCursorInfo(c, out, ci)
        });
        {
            let con = console();
            let con = con.as_ref().unwrap();
            assert_eq!(
                format!(
                    "size={} visible={}",
                    con.cursor_size, con.cursor_visible as i32
                ),
                probe("getcursorinfo_wrap")
            );
        }
        let ci = cursor_info(ctx, 0x10000, 1);
        call(ctx, "cursorinfo_wrap0", |c| {
            SetConsoleCursorInfo(c, out, ci)
        });
        let ci = cursor_info(ctx, 100, 1);
        assert!(SetConsoleCursorInfo(ctx, out, ci));
        {
            let con = console();
            let con = con.as_ref().unwrap();
            assert_eq!(
                format!(
                    "size={} visible={}",
                    con.cursor_size, con.cursor_visible as i32
                ),
                probe("getcursorinfo_val2")
            );
        }
        call(ctx, "cursorinfo_input", |c| {
            SetConsoleCursorInfo(c, stdin, ci)
        });

        // Fills.
        ctx.memory.write::<u32>(OUT, 0xdead);
        call(ctx, "fill", |c| {
            FillConsoleOutputCharacterA(c, out, b'A'.into(), 10, at(0, 0), OUT)
        });
        written(ctx, "fill_written");
        call(ctx, "fill_wrap", |c| {
            FillConsoleOutputCharacterA(c, out, b'B'.into(), 10, at(75, 2), OUT)
        });
        written(ctx, "fill_wrap_written");
        {
            let con = console();
            let start = (2 * WIDTH + 75) as usize;
            let text = &con.as_ref().unwrap().chars[start..start + 10];
            assert_eq!(
                format!("n=10 text={}", String::from_utf8_lossy(text)),
                probe("fill_wrap_read")
            );
        }
        call(ctx, "fill_huge", |c| {
            FillConsoleOutputCharacterA(c, out, b' '.into(), 0xffff_ffff, at(0, 0), OUT)
        });
        written(ctx, "fill_huge_written");
        // fill_past: Wine's count there is whatever its reply buffer held; the result only.
        call(ctx, "fill_past", |c| {
            FillConsoleOutputCharacterA(c, out, b'C'.into(), 3, at(5, 9999), OUT)
        });
        ctx.memory.write::<u32>(OUT, 0xdead);
        call(ctx, "fill_neg", |c| {
            FillConsoleOutputCharacterA(c, out, b'C'.into(), 3, at(-1, 0), OUT)
        });
        written(ctx, "fill_neg_written");
        // x -1 on row 1: the start wraps to row 0's last cell.
        ctx.memory.write::<u32>(OUT, 0xdead);
        call(ctx, "fill_wrapstart", |c| {
            FillConsoleOutputCharacterA(c, out, b'E'.into(), 3, at(-1, 1), OUT)
        });
        written(ctx, "fill_wrapstart_written");
        {
            let con = console();
            let cells = &con.as_ref().unwrap().chars[78..82];
            assert_eq!(
                format!("n=4 text={}", String::from_utf8_lossy(cells)),
                probe("fill_wrapstart_read")
            );
        }
        call(ctx, "fill_nullwritten", |c| {
            FillConsoleOutputCharacterA(c, out, b'D'.into(), 3, at(0, 0), 0)
        });
        ctx.memory.write::<u32>(OUT, 0xdead);
        call(ctx, "fill_zero", |c| {
            FillConsoleOutputCharacterA(c, out, b'D'.into(), 0, at(0, 0), OUT)
        });
        written(ctx, "fill_zero_written");
        info(ctx, "info_after_fill", out);
        ctx.memory.write::<u32>(OUT, 0xdead);
        call(ctx, "fill_input", |c| {
            FillConsoleOutputCharacterA(c, stdin, b'D'.into(), 3, at(0, 0), OUT)
        });
        written(ctx, "fill_input_written");

        call(ctx, "flush", |c| FlushConsoleInputBuffer(c, stdin));
        call(ctx, "flush_output", |c| FlushConsoleInputBuffer(c, out));
        call(ctx, "flush_bad", |c| FlushConsoleInputBuffer(c, 0xdead0));

        let t = title(ctx, b"Jedi Knight");
        call(ctx, "title", |c| SetConsoleTitleA(c, t));
        {
            let con = console();
            let tt = &con.as_ref().unwrap().title;
            assert_eq!(
                format!("n={} text={}", tt.len(), String::from_utf8_lossy(tt)),
                probe("gettitle")
            );
        }
        let t = title(ctx, b"");
        call(ctx, "title_empty", |c| SetConsoleTitleA(c, t));
        assert!(
            console().as_ref().unwrap().title.is_empty(),
            "gettitle_empty n=0"
        );

        call(ctx, "textattr_bad", |c| {
            SetConsoleTextAttribute(c, 0xdead0, 7)
        });
        call(ctx, "cursorpos_bad", |c| {
            SetConsoleCursorPosition(c, 0xdead0, at(0, 0))
        });
        info(ctx, "info_bad", 0xdead0);

        call(ctx, "free3", FreeConsole);
        info(ctx, "info_freed", out);
        call(ctx, "textattr_freed", |c| {
            SetConsoleTextAttribute(c, out, 7)
        });
        let t = title(ctx, b"y");
        call(ctx, "title_freed", |c| SetConsoleTitleA(c, t));
        call(ctx, "alloc3", AllocConsole);
        call(ctx, "free4", FreeConsole);
        super::super::set_last_error(0xdead_beef);
        let r = AllocConsole(ctx);
        assert_eq!(
            format!("ret={} err={}", r as i32, super::super::GetLastError(ctx)),
            probe("alloc_lasterror")
        );
        FreeConsole(ctx);
    });
}
