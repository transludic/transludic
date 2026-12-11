//! Batch 3: low-level I/O (_open family, _eof, _tell, _lseeki64, _chsize, osf handles,
//! _filbuf/_flsbuf, _stat, _findfirst/_findnext, _chmod, putchar). Expected values are the lines
//! deusex-web's tools/wineprobe/msvcrt_batch3.c printed under Wine (probes/msvcrt_batch3.wine.txt).

use runtime::Context;

use super::tests::{A, B, C, D, E, ctx, errno, get, put, putw, set_errno0, w, wine_in};
use super::*;
use crate::test_util::in_own_process;

const BATCH3: &str = include_str!("probes/msvcrt_batch3.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(BATCH3, line)
}

/// The probe's _O_ and _SH_ flags (fcntl.h, share.h).
const O_WRONLY: i32 = 1;
const O_RDWR: i32 = 2;
const O_APPEND: i32 = 8;
const O_CREAT: i32 = 0x100;
const O_TRUNC: i32 = 0x200;
const O_EXCL: i32 = 0x400;
const O_BINARY: i32 = 0x8000;
const SH_DENYNO: i32 = 0x40;
const BUF: u32 = 0x5000;

fn in_temp_dir(name: &str) {
    let dir = std::env::temp_dir().join(format!("crtcov-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
}

/// C's %#x: "0" for zero, 0x-prefixed otherwise.
fn alt_hex(v: u32) -> String {
    if v == 0 {
        "0".into()
    } else {
        format!("{v:#x}")
    }
}

fn bytes(ctx: &Context, n: i32) -> String {
    (0..n.max(0) as u32)
        .map(|i| ctx.memory.read::<u8>(BUF + i) as char)
        .collect()
}

#[test]
fn putchar_writes_stdout() {
    in_own_process(concat!(module_path!(), "::putchar_writes_stdout"), || {
        let mut ctx = ctx();
        wine(&format!("putchar={}", putchar(&mut ctx, 'x' as i32)));
    });
}

#[test]
fn lowio_descriptors() {
    in_own_process(concat!(module_path!(), "::lowio_descriptors"), || {
        in_temp_dir("lowio");
        let mut ctx = ctx();
        let name = put(&mut ctx, A, b"probe3.txt");
        let fd = _open(
            &mut ctx,
            name,
            O_WRONLY | O_CREAT | O_EXCL | O_BINARY,
            0x180,
        );
        wine(&format!("_open(creat excl)>2={}", (fd > 2) as i32));
        set_errno0(&mut ctx);
        let fd2 = _open(&mut ctx, name, O_WRONLY | O_CREAT | O_EXCL, 0x180);
        wine(&format!(
            "_open(excl again)={fd2} errno={}",
            errno(&mut ctx)
        ));
        let text = put(&mut ctx, B, b"hello world");
        wine(&format!("_write={}", _write(&mut ctx, fd, text, 11)));
        wine(&format!("_tell={}", _tell(&mut ctx, fd)));
        wine(&format!(
            "_lseeki64(0,SET)={}",
            _lseeki64(&mut ctx, fd, 0, 0, 0)
        ));
        let minus4 = (-4i64) as u64;
        let p = _lseeki64(&mut ctx, fd, minus4 as u32, (minus4 >> 32) as u32, 2);
        wine(&format!("_lseeki64(-4,END)={p}"));
        set_errno0(&mut ctx);
        let p = _lseeki64(&mut ctx, fd, 0, 0, 3);
        wine(&format!(
            "_lseeki64(bad origin)={p} errno={}",
            errno(&mut ctx)
        ));
        set_errno0(&mut ctx);
        let p = _lseeki64(&mut ctx, 99, 0, 0, 0);
        wine(&format!("_lseeki64(99)={p} errno={}", errno(&mut ctx)));
        wine(&format!("_chsize(5)={}", _chsize(&mut ctx, fd, 5)));
        wine(&format!("_tell after _chsize={}", _tell(&mut ctx, fd)));
        wine(&format!("_chsize(8)={}", _chsize(&mut ctx, fd, 8)));
        wine(&format!("size={}", _lseeki64(&mut ctx, fd, 0, 0, 2)));
        set_errno0(&mut ctx);
        let r = _chsize(&mut ctx, fd, -1);
        wine(&format!("_chsize(-1)={r} errno={}", errno(&mut ctx)));
        set_errno0(&mut ctx);
        let r = _chsize(&mut ctx, 99, 1);
        // Microsoft's answer (issue 1191), not Wine's 0/errno 0: msvcrt.dll 6.00 and msvcr71 7.10
        // run natively (probes/msvcrt_stdio_ms.native.txt "_chsize(99) errno 0=-1 errno=9").
        assert_eq!((r, errno(&mut ctx)), (-1, 9), "_chsize(99)");
        set_errno0(&mut ctx);
        let r = _tell(&mut ctx, 99);
        wine(&format!("_tell(99)={r} errno={}", errno(&mut ctx)));
        wine(&format!("_isatty(file)={}", _isatty(&mut ctx, fd)));
        wine(&format!("_isatty(99)={}", _isatty(&mut ctx, 99)));
        wine(&format!("_close={}", _close(&mut ctx, fd)));

        set_errno0(&mut ctx);
        let missing = put(&mut ctx, C, b"no_such3.txt");
        let fd = _open(&mut ctx, missing, 0, 0);
        let e = errno(&mut ctx);
        let dos_at = __doserrno(&mut ctx);
        let dos = ctx.memory.read::<u32>(dos_at);
        wine(&format!("_open(missing)={fd} errno={e} doserrno={dos}"));

        let fd = _sopen(&mut ctx, name, O_BINARY, SH_DENYNO, 0);
        wine(&format!("_sopen>2={}", (fd > 2) as i32));
        wine(&format!("_eof(start)={}", _eof(&mut ctx, fd)));
        let r = _read(&mut ctx, fd, BUF, 5);
        wine(&format!("_read={r} [{}]", bytes(&ctx, r)));
        wine(&format!("_eof(5)={}", _eof(&mut ctx, fd)));
        let r = _read(&mut ctx, fd, BUF, 10);
        let b = |i: u32| ctx.memory.read::<i8>(BUF + i);
        wine(&format!("_read(rest)={r} bytes={},{},{}", b(0), b(1), b(2)));
        wine(&format!("_eof(end)={}", _eof(&mut ctx, fd)));
        set_errno0(&mut ctx);
        let r = _eof(&mut ctx, 99);
        wine(&format!("_eof(99)={r} errno={}", errno(&mut ctx)));
        let h = _get_osfhandle(&mut ctx, fd);
        wine(&format!(
            "_get_osfhandle(file)!=-1 {}",
            (h != u32::MAX) as i32
        ));
        set_errno0(&mut ctx);
        let h = _get_osfhandle(&mut ctx, 99) as i32;
        wine(&format!("_get_osfhandle(99)={h} errno={}", errno(&mut ctx)));
        _close(&mut ctx, fd);

        let h = crate::kernel32::CreateFileA(
            &mut ctx,
            crate::Ptr::new(name),
            0x8000_0000,
            3,
            crate::Ptr::new(0),
            Ok(crate::kernel32::CreationDisposition::OPEN_EXISTING),
            0,
            0,
        )
        .to_raw();
        let fd = _open_osfhandle(&mut ctx, h, 0);
        wine(&format!("_open_osfhandle>2={}", (fd > 2) as i32));
        let r = _read(&mut ctx, fd, BUF, 3);
        wine(&format!("_read(osf)={r} [{}]", bytes(&ctx, r)));
        let same = _get_osfhandle(&mut ctx, fd) == h;
        wine(&format!("_get_osfhandle(osf)==h {}", same as i32));
        _close(&mut ctx, fd);
        set_errno0(&mut ctx);
        let fd = _open_osfhandle(&mut ctx, u32::MAX, 0);
        wine(&format!(
            "_open_osfhandle(invalid)={fd} errno={}",
            errno(&mut ctx)
        ));

        let wname = putw(&mut ctx, D, &w("probe3.txt"));
        let fd = _wopen(&mut ctx, wname, O_BINARY, 0);
        let r = _read(&mut ctx, fd, BUF, 2);
        wine(&format!(
            "_wopen>2={} _read={r} [{}]",
            (fd > 2) as i32,
            bytes(&ctx, r)
        ));
        _close(&mut ctx, fd);
        let fd = _wsopen(&mut ctx, wname, O_RDWR | O_APPEND | O_BINARY, SH_DENYNO, 0);
        let z = put(&mut ctx, B, b"Z");
        let r = _write(&mut ctx, fd, z, 1);
        let p = _lseeki64(&mut ctx, fd, 0, 0, 2);
        wine(&format!(
            "_wsopen>2={} append _write={r} size={p}",
            (fd > 2) as i32
        ));
        _close(&mut ctx, fd);
        let fd = _open(&mut ctx, name, O_WRONLY | O_TRUNC | O_BINARY, 0);
        wine(&format!(
            "_open(trunc) size={}",
            _lseeki64(&mut ctx, fd, 0, 0, 2)
        ));
        let t = put(&mut ctx, B, b"abc\ndef");
        _write(&mut ctx, fd, t, 7);
        _close(&mut ctx, fd);
    });
}

#[test]
fn streams_stat_find() {
    in_own_process(concat!(module_path!(), "::streams_stat_find"), || {
        in_temp_dir("streams");
        std::fs::write("probe3.txt", b"abc\ndef").unwrap();
        let mut ctx = ctx();
        let name = put(&mut ctx, A, b"probe3.txt");
        let r_mode = put(&mut ctx, B, b"r");
        let f = _fsopen(&mut ctx, name, r_mode, SH_DENYNO);
        wine(&format!("_fsopen!=NULL {}", (f != 0) as i32));
        wine(&format!("_filbuf={}", _filbuf(&mut ctx, f)));
        wine(&format!("fgetc after _filbuf={}", fgetc(&mut ctx, f)));
        fclose(&mut ctx, f);
        let wname = putw(&mut ctx, D, &w("probe3.txt"));
        let a_mode = putw(&mut ctx, C, &w("a"));
        let f = _wfsopen(&mut ctx, wname, a_mode, SH_DENYNO);
        let r = _flsbuf(&mut ctx, 'Q' as i32, f);
        wine(&format!("_wfsopen!=NULL {} _flsbuf={r}", (f != 0) as i32));
        fclose(&mut ctx, f);
        let rb = put(&mut ctx, B, b"rb");
        let f = fopen(&mut ctx, name, rb);
        let n = fread(&mut ctx, BUF, 1, 63, f) as i32;
        let text = bytes(&ctx, n);
        let mut lines = format!("contents={n} [{text}]");
        // The probe's output line breaks at the file's '\n'.
        let (first, rest) = lines.split_once('\n').unwrap();
        wine(first);
        wine(rest);
        lines.clear();
        fclose(&mut ctx, f);
        let r_mode = put(&mut ctx, B, b"r");
        let f = fopen(&mut ctx, name, r_mode);
        wine(&format!(
            "_flsbuf(read-only)={}",
            _flsbuf(&mut ctx, 'Q' as i32, f)
        ));
        fclose(&mut ctx, f);

        // struct _stat: dev 0, ino 4, mode 6, nlink 8, uid 10, gid 12, rdev 16, size 20.
        let st = 0x5800;
        for i in 0..36 {
            ctx.memory.write::<u8>(st + i, 0xcc);
        }
        let r = _stat(&mut ctx, name, st);
        let m = |ctx: &Context, o: u32| ctx.memory.read::<u16>(st + o);
        let (dev, rdev) = (ctx.memory.read::<u32>(st), ctx.memory.read::<u32>(st + 16));
        assert_eq!(dev, rdev, "st_dev and st_rdev are both the drive number");
        let line = format!(
            "_stat={r} mode={:#x} nlink={} size={} dev=",
            m(&ctx, 6),
            ctx.memory.read::<i16>(st + 8),
            ctx.memory.read::<i32>(st + 20)
        );
        assert!(BATCH3.lines().any(|l| l.starts_with(&line)), "{line}");
        let tail = format!(
            " ino={} uid={} gid={}",
            m(&ctx, 4),
            ctx.memory.read::<i16>(st + 10),
            ctx.memory.read::<i16>(st + 12)
        );
        assert!(
            BATCH3
                .lines()
                .any(|l| l.starts_with(&line) && l.ends_with(&tail)),
            "{tail}"
        );
        std::fs::create_dir_all("probe3_dir").unwrap();
        let dir = put(&mut ctx, C, b"probe3_dir");
        let r = _stat(&mut ctx, dir, st);
        let size = ctx.memory.read::<i32>(st + 20);
        wine(&format!(
            "_stat(dir)={r} mode={:#x} size={size}",
            m(&ctx, 6)
        ));
        set_errno0(&mut ctx);
        let missing = put(&mut ctx, D, b"no_such3.txt");
        let r = _stat(&mut ctx, missing, st);
        wine(&format!("_stat(missing)={r} errno={}", errno(&mut ctx)));

        // struct _finddata_t: attrib 0, times 4..16, size 16, name 20.
        let fdt = 0x5900;
        let pat = put(&mut ctx, C, b"probe3.t*");
        let h = _findfirst(&mut ctx, pat, fdt);
        wine(&format!(
            "_findfirst!=-1 {} attrib={:#x} size={} name={}",
            (h != -1) as i32,
            ctx.memory.read::<u32>(fdt),
            ctx.memory.read::<u32>(fdt + 16),
            get(&ctx, fdt + 20)
        ));
        set_errno0(&mut ctx);
        let r = _findnext(&mut ctx, h as u32, fdt);
        wine(&format!("_findnext={r} errno={}", errno(&mut ctx)));
        wine(&format!("_findclose={}", _findclose(&mut ctx, h as u32)));
        let pat = put(&mut ctx, C, b"probe3_d*");
        let h = _findfirst(&mut ctx, pat, fdt);
        wine(&format!(
            "_findfirst(dir) attrib={:#x} name={}",
            ctx.memory.read::<u32>(fdt),
            get(&ctx, fdt + 20)
        ));
        _findclose(&mut ctx, h as u32);
        set_errno0(&mut ctx);
        let pat = put(&mut ctx, C, b"no_such3*");
        let h = _findfirst(&mut ctx, pat, fdt);
        wine(&format!("_findfirst(none)={h} errno={}", errno(&mut ctx)));

        wine(&format!("_chmod={}", _chmod(&mut ctx, name, 0x100 | 0x80)));
        set_errno0(&mut ctx);
        let r = _chmod(&mut ctx, missing, 0x100 | 0x80);
        wine(&format!("_chmod(missing)={r} errno={}", errno(&mut ctx)));
    });
}

/// A comparator of ints for qsort/bsearch (CALLBACK_C): *a - *b, logging *b as the probe's
/// cmp_logged does.
fn int_comparator(log: std::rc::Rc<std::cell::RefCell<String>>) {
    use crate::test_util::ON_CALLBACK;
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, args| {
            let a = ctx.memory.read::<i32>(args[0]);
            let b = ctx.memory.read::<i32>(args[1]);
            log.borrow_mut().push_str(&format!(" {b}"));
            ctx.cpu.regs.eax = a.wrapping_sub(b) as u32;
        }))
    });
}

#[test]
fn qsort_bsearch() {
    in_own_process(concat!(module_path!(), "::qsort_bsearch"), || {
        use crate::test_util::CALLBACK_C;
        let mut ctx = ctx();
        let log = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        int_comparator(log.clone());
        // qsort: msvcrt_batch2's case.
        let v = [5, -3, 9, 0, 9, 2, -8, 7, 1, 4, 3, 6];
        for (i, x) in v.iter().enumerate() {
            ctx.memory.write::<i32>(A + 4 * i as u32, *x);
        }
        qsort(&mut ctx, A, 12, 4, CALLBACK_C);
        let sorted: String = (0..12)
            .map(|i| format!(" {}", ctx.memory.read::<i32>(A + 4 * i)))
            .collect();
        wine_in(
            include_str!("probes/msvcrt_batch2.wine.txt"),
            &format!("qsort:{sorted}"),
        );

        let arr = [1, 3, 5, 7, 9, 11, 13];
        for (i, x) in arr.iter().enumerate() {
            ctx.memory.write::<i32>(B + 4 * i as u32, *x);
        }
        for key in [7, 1, 13, 4, 0, 14] {
            ctx.memory.write::<i32>(C, key);
            log.borrow_mut().clear();
            let hit = bsearch(&mut ctx, C, B, 7, 4, CALLBACK_C);
            let index = if hit == 0 { -1 } else { ((hit - B) / 4) as i32 };
            wine(&format!("bsearch({key})={index} calls:{}", log.borrow()));
        }
        log.borrow_mut().clear();
        let hit = bsearch(&mut ctx, C, B, 0, 4, CALLBACK_C);
        wine(&format!(
            "bsearch(n=0)={} calls:{}",
            if hit == 0 { -1 } else { 0 },
            log.borrow()
        ));
        set_errno0(&mut ctx);
        let hit = bsearch(&mut ctx, C, B, 7, 0, CALLBACK_C);
        wine(&format!(
            "bsearch(size=0)={hit:08X} errno={}",
            errno(&mut ctx)
        ));
    });
}

#[test]
fn environment_time_version_threads() {
    in_own_process(
        concat!(module_path!(), "::environment_time_version_threads"),
        || {
            let mut ctx = ctx();
            let set = put(&mut ctx, A, b"CRTCOV_W=h\xe9llo");
            _putenv(&mut ctx, set);
            let name = putw(&mut ctx, B, &w("CRTCOV_W"));
            let v = _wgetenv(&mut ctx, name);
            let ch = |ctx: &Context, i: u32| ctx.memory.read::<u16>(v + 2 * i);
            let len = (0..).take_while(|&i| ch(&ctx, i) != 0).count();
            wine(&format!(
                "_wgetenv={:04x} {:04x} {:04x} len={len}",
                ch(&ctx, 0),
                ch(&ctx, 1),
                ch(&ctx, 2)
            ));
            let lower = putw(&mut ctx, B, &w("crtcov_w"));
            wine(&format!(
                "_wgetenv(lower)!=NULL {}",
                (_wgetenv(&mut ctx, lower) != 0) as i32
            ));
            let missing = putw(&mut ctx, B, &w("CRTCOV_NO_SUCH"));
            wine(&format!(
                "_wgetenv(missing)={:08X}",
                _wgetenv(&mut ctx, missing)
            ));

            ctx.memory.write::<i32>(C, 86400 * 365);
            let c_at = ctime(&mut ctx, C);
            let c = get(&ctx, c_at);
            let wc = _wctime(&mut ctx, C);
            let wtext: Vec<u16> = (0..)
                .map(|i| ctx.memory.read::<u16>(wc + 2 * i))
                .take_while(|&u| u != 0)
                .collect();
            let same = wtext.iter().map(|&u| u as u8 as char).collect::<String>() == c;
            wine(&format!(
                "_wctime==ctime {} len={}",
                same as i32,
                wtext.len()
            ));
            ctx.memory.write::<i32>(C, -1);
            set_errno0(&mut ctx);
            let wc = _wctime(&mut ctx, C);
            // msvcrt.dll sets no errno here: _wctime is ctime widened, and Microsoft's 6.00's
            // ctime(-1) leaves errno alone (probes/msvcrt_time.native.txt; issue 0794). Wine's
            // errno 22 (msvcrt_batch3.wine.txt) is not followed.
            assert_eq!(wc, 0);
            super::tests::wine_in(
                include_str!("probes/msvcrt_time.native.txt"),
                &format!("ctime(-1)=NULL errno={}", errno(&mut ctx)),
            );

            let info = D;
            ctx.memory.write::<u32>(info, 148);
            crate::kernel32::GetVersionExA(&mut ctx, crate::Ptr::new(info));
            let (major, minor, build) = (
                ctx.memory.read::<u32>(info + 4),
                ctx.memory.read::<u32>(info + 8),
                ctx.memory.read::<u32>(info + 12),
            );
            let mut var = |n: &str| {
                let at = data_export(&mut ctx, n).unwrap();
                ctx.memory.read::<u32>(at)
            };
            let (maj, min, ver, osver) = (
                var("_winmajor"),
                var("_winminor"),
                var("_winver"),
                var("_osver"),
            );
            wine(&format!(
                "_winmajor==major {} _winminor==minor {} _winver==major<<8|minor {} _osver==build {}",
                (maj == major) as i32,
                (min == minor) as i32,
                (ver == (major << 8 | minor)) as i32,
                (osver == build) as i32
            ));

            set_errno0(&mut ctx);
            let th = _beginthreadex(&mut ctx, 0, 0, 0, 0, 0, E);
            wine(&format!(
                "_beginthreadex(NULL)={th} errno={}",
                errno(&mut ctx)
            ));

            wine(&format!("system(NULL)={}", system(&mut ctx, 0)));

            ctx.cpu.regs.eax = 1234;
            wine(&format!("_chkesp eax={}", _chkesp(&mut ctx)));
        },
    );
}

#[test]
fn lowio_streams_ctype() {
    in_own_process(concat!(module_path!(), "::lowio_streams_ctype"), || {
        in_temp_dir("lowio2");
        std::fs::write("probe3.txt", b"abc\ndefQ").unwrap();
        let mut ctx = ctx();
        let name = put(&mut ctx, A, b"probe3.txt");
        let fd = _open(&mut ctx, name, O_RDWR | O_BINARY, 0);
        let l = _lseek(&mut ctx, fd, 2, 0);
        wine(&format!(
            "_lseek(2,SET)={l} _filelength={}",
            _filelength(&mut ctx, fd)
        ));
        set_errno0(&mut ctx);
        let l = _filelength(&mut ctx, 99);
        wine(&format!("_filelength(99)={l} errno={}", errno(&mut ctx)));
        let rb = put(&mut ctx, B, b"rb");
        let g = _fdopen(&mut ctx, fd, rb);
        let r = fgetc(&mut ctx, g);
        wine(&format!("_fdopen!=NULL {} fgetc={r}", (g != 0) as i32));
        fclose(&mut ctx, g);
        let wname = putw(&mut ctx, C, &w("probe3.txt"));
        let wrb = putw(&mut ctx, D, &w("rb"));
        let g = _wfopen(&mut ctx, wname, wrb);
        let r = fgetc(&mut ctx, g);
        wine(&format!("_wfopen!=NULL {} fgetc={r}", (g != 0) as i32));
        fclose(&mut ctx, g);
        let missing = putw(&mut ctx, C, &w("no_such3.txt"));
        let wr = putw(&mut ctx, D, &w("r"));
        set_errno0(&mut ctx);
        let g = _wfopen(&mut ctx, missing, wr);
        wine(&format!(
            "_wfopen(missing)={g:08X} errno={}",
            errno(&mut ctx)
        ));
        let fmode = __p__fmode(&mut ctx);
        let commode = __p__commode(&mut ctx);
        let (fm, cm) = (
            ctx.memory.read::<u32>(fmode),
            ctx.memory.read::<u32>(commode),
        );
        wine(&format!(
            "*__p__fmode={} *__p__commode={}",
            alt_hex(fm),
            alt_hex(cm)
        ));
        wine(&format!(
            "_controlfp(0,0)={:#x}",
            _controlfp(&mut ctx, 0, 0)
        ));
        type Class = fn(&mut Context, i32) -> i32;
        for (n, f) in [
            ("isspace", isspace as Class),
            ("isdigit", isdigit),
            ("isalnum", isalnum),
        ] {
            let hits: String = (0..256)
                .filter(|&c| f(&mut ctx, c) != 0)
                .map(|c| format!(" {c}"))
                .collect();
            wine(&format!("{n}:{hits}"));
        }
    });
}

/// The review's cases (issue 463's re-recording): std handles through _open_osfhandle, open-flag
/// checks, _stat's path rules and modes, _memicmp's errno.
#[test]
fn handles_flags_stat_paths() {
    in_own_process(
        concat!(module_path!(), "::handles_flags_stat_paths"),
        || {
            in_temp_dir("review");
            let mut ctx = ctx();
            let fd = _open_osfhandle(&mut ctx, 0xF11E_0002, 0x4000);
            wine(&format!("_open_osfhandle(stdout)>2={}", (fd > 2) as i32));
            wine(&format!("_eof(stdout fd)={}", _eof(&mut ctx, fd)));
            set_errno0(&mut ctx);
            let dos_at = __doserrno(&mut ctx);
            ctx.memory.write::<u32>(dos_at, 0);
            let fd2 = _open_osfhandle(&mut ctx, 0x12345, 0);
            let (e, dos) = (errno(&mut ctx), ctx.memory.read::<u32>(dos_at));
            wine(&format!(
                "_open_osfhandle(bogus)={fd2} errno={e} doserrno={dos}"
            ));

            std::fs::write("probe3r.txt", b"abc").unwrap();
            let name = put(&mut ctx, A, b"probe3r.txt");
            set_errno0(&mut ctx);
            let fd = _sopen(&mut ctx, name, 0, 0x99, 0);
            wine(&format!(
                "_sopen(bad shflag)={fd} errno={}",
                errno(&mut ctx)
            ));
            set_errno0(&mut ctx);
            ctx.memory.write::<u32>(dos_at, 0);
            let fd = _open(&mut ctx, name, O_TRUNC, 0);
            let (e, dos) = (errno(&mut ctx), ctx.memory.read::<u32>(dos_at));
            let size = if fd > 2 {
                _filelength(&mut ctx, fd)
            } else {
                -2
            };
            wine(&format!(
                "_open(RDONLY|TRUNC)>2={} errno={e} doserrno={dos} size={size}",
                (fd > 2) as i32
            ));
            set_errno0(&mut ctx);
            let x = put(&mut ctx, B, b"x");
            let r = _write(&mut ctx, fd, x, 1);
            wine(&format!(
                "_write(RDONLY|TRUNC)={r} errno={}",
                errno(&mut ctx)
            ));
            _close(&mut ctx, fd);
            std::fs::write("probe3r.txt", b"abc").unwrap();
            let fd = _open(&mut ctx, name, 3, 0);
            set_errno0(&mut ctx);
            let r = _read(&mut ctx, fd, BUF, 3);
            wine(&format!(
                "_open(mode 3)>2={} _read={r} errno={}",
                (fd > 2) as i32,
                errno(&mut ctx)
            ));
            set_errno0(&mut ctx);
            let r = _write(&mut ctx, fd, x, 1);
            wine(&format!("_write(mode 3)={r} errno={}", errno(&mut ctx)));
            _close(&mut ctx, fd);

            std::fs::create_dir_all("probe3_dir").unwrap();
            let st = 0x5800;
            let mut stat = |ctx: &mut Context, path: &str| {
                let p = put(ctx, C, path.as_bytes());
                set_errno0(ctx);
                let r = _stat(ctx, p, st);
                (r, errno(ctx), ctx.memory.read::<u16>(st + 6))
            };
            let (r, e, _) = stat(&mut ctx, "probe3_dir\\");
            wine(&format!("_stat(dir\\)={r} errno={e}"));
            let (r, e, _) = stat(&mut ctx, "probe3_dir/");
            wine(&format!("_stat(dir/)={r} errno={e}"));
            let (r, _, _) = stat(&mut ctx, "probe3_dir  ");
            wine(&format!("_stat(dir blanks)={r}"));
            std::fs::write("probe3x.exe", b"").unwrap();
            std::fs::write("probe3x.Bat", b"").unwrap();
            let (r, _, m) = stat(&mut ctx, "probe3x.exe");
            wine(&format!("_stat(exe)={r} mode={m:#x}"));
            let (r, _, m) = stat(&mut ctx, "probe3x.Bat");
            wine(&format!("_stat(Bat)={r} mode={m:#x}"));
            let (r, e, _) = stat(&mut ctx, "C:");
            wine(&format!("_stat(C:)={r} errno={e}"));
            let (r, _, m) = stat(&mut ctx, "C:\\");
            wine(&format!("_stat(C:\\)={r} mode={m:#x}"));

            let a = put(&mut ctx, A, b"ab\xe9");
            let b = put(&mut ctx, B, b"AB\xc9");
            set_errno0(&mut ctx);
            let r = _memicmp(&mut ctx, a, b, 3);
            wine(&format!("_memicmp(e9,c9)={r} errno={}", errno(&mut ctx)));
            let a = put(&mut ctx, A, b"abc");
            let b = put(&mut ctx, B, b"ABD");
            set_errno0(&mut ctx);
            let r = _memicmp(&mut ctx, a, b, 3);
            wine(&format!("_memicmp(ascii)={r} errno={}", errno(&mut ctx)));
        },
    );
}
