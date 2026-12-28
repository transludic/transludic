//! The calls of gdip22.c made again, by a 32-bit and by a 64-bit caller, against the recorded
//! output: comctl32/testdata/gdip22.wine.txt and .w64.wine.txt, with the probe's files.h as
//! gdip22.files.h.
//!
//! Not compared as recorded (all in `expected` and `picture_differs`):
//! * `create 5 x 3 format 0` and `12345`: GDI+ has no such formats; we refuse them with 2.
//! * `graphics` of formats 101004 and 61007: Microsoft's Graphics(Image*) page says that 16-bit
//!   grey and ARGB1555 can't be drawn on; we return OutOfMemory.
//! * the 9 x 6 picture of mode 3: each channel within 2.
//! * the 9 x 6 picture of mode 7: we filter bicubically, as documented; only the pixels that
//!   lie on a source pixel, and those outside the picture, are compared.

use runtime::{Cont, ContFn, Context};

use super::*;
use crate::gdi32::{self, HDC};
use crate::test_util::{context_of, in_own_process};

// Code addresses of the stream object's methods and of the two hooks.
const READ32: u32 = 0x68_0000;
const SEEK32: u32 = 0x68_0010;
const READ64: u32 = 0x68_0020;
const SEEK64: u32 = 0x68_0030;
const HOOK: u32 = 0x68_0040;
const UNHOOK: u32 = 0x68_0050;

// The program's variables.
const OUT: u32 = 0x40_0000;
const OUT2: u32 = 0x40_0010;
const TOK: u32 = 0x40_0020;
const NUM: u32 = 0x40_0030;
const BD: u32 = 0x40_0100;
const RECT_AT: u32 = 0x40_0200;
const SI: u32 = 0x40_0300;
const SO: u32 = 0x40_0340;
const PAL: u32 = 0x40_1000;
const BITS: u32 = 0x40_2000;
const IP: u32 = 0x40_4000;
const BI: u32 = 0x40_5000;
const PPV: u32 = 0x40_6000;
const STREAM: u32 = 0x40_7000;
const VTABLE: u32 = 0x40_7100;
const FILE: u32 = 0x40_8000;

const F1555: u32 = 0x6_1007;
const F24: u32 = 0x2_1808;
const F32: u32 = 0x2_2009;
const FA: u32 = 0x26_200a;
const FPA: u32 = 0xe_200b;
const F565: u32 = 0x2_1006;
const F555: u32 = 0x2_1005;

fn word(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn never(_: &mut Context) -> Cont {
    panic!("a stream method's continuation is not run")
}

/// The stream object: vtable, then position, length and the bytes' address.
fn stream_state(ctx: &Context, this: u32) -> u32 {
    this + if ctx.cpu.long_mode() { 8 } else { 4 }
}

fn read(ctx: &mut Context, this: u32, to: u32, count: u32, got_at: u32) {
    let state = stream_state(ctx, this);
    let (pos, len, data) = (word(ctx, state), word(ctx, state + 4), word(ctx, state + 8));
    // Short reads, so that the caller has to ask again.
    let got = count.min(len.saturating_sub(pos)).min(29);
    assert!(crate::guest::copy(
        &mut ctx.memory,
        to,
        data + pos,
        got as usize
    ));
    ctx.memory.write::<u32>(state, pos + got);
    ctx.memory.write::<u32>(got_at, got);
}

fn seek(ctx: &mut Context, this: u32, to: u32, origin: u32) {
    assert_eq!(origin, 0, "STREAM_SEEK_SET");
    let state = stream_state(ctx, this);
    ctx.memory.write::<u32>(state, to);
}

fn read32(ctx: &mut Context) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let [this, to, count, got] = [4, 8, 12, 16].map(|o| word(ctx, esp + o));
    read(ctx, this, to, count, got);
    ctx.cpu.regs.esp = esp + 20;
    ctx.cpu.regs.eax = 0;
    Cont(never, 0)
}

fn seek32(ctx: &mut Context) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let [this, low, high, origin] = [4, 8, 12, 16].map(|o| word(ctx, esp + o));
    assert_eq!(high, 0);
    seek(ctx, this, low, origin);
    ctx.cpu.regs.esp = esp + 24;
    ctx.cpu.regs.eax = 0;
    Cont(never, 0)
}

#[cfg(feature = "x64")]
fn read64(ctx: &mut Context) -> Cont {
    let r = &ctx.cpu64.regs;
    let [this, to, count, got] = [r.rcx, r.rdx, r.r8, r.r9].map(|v| v as u32);
    read(ctx, this, to, count, got);
    ctx.cpu64.regs.rsp += 8;
    ctx.cpu64.regs.rax = 0;
    Cont(never, 0)
}

#[cfg(feature = "x64")]
fn seek64(ctx: &mut Context) -> Cont {
    let r = &ctx.cpu64.regs;
    let (this, to, origin) = (r.rcx as u32, r.rdx as u32, r.r8 as u32);
    seek(ctx, this, to, origin);
    ctx.cpu64.regs.rsp += 8;
    ctx.cpu64.regs.rax = 0;
    Cont(never, 0)
}

/// A call of one of the DLL's functions, through its Win64 wrapper for a 64-bit caller.
macro_rules! api {
    ($p:ident, $narrow:ident, $wide:ident, [$($word:expr),*], ($($arg:expr),*)) => {{
        #[cfg(feature = "x64")]
        if $p.wide {
            let words = [$($word),*];
            return crate::test_util::call_win64(&mut $p.ctx, super::$wide, &words) as _;
        }
        super::$narrow(&mut $p.ctx, $($arg),*)
    }};
}

/// A 32-bit argument of a 64-bit call: its upper half is whatever was in the register.
fn int(v: i32) -> u64 {
    0xdead_beef_0000_0000 | u64::from(v as u32)
}

pub(super) struct Probe {
    pub ctx: Context,
    pub wide: bool,
    out: Vec<String>,
}

impl Probe {
    pub fn new(wide: bool) -> Probe {
        let mut ctx = context_of(8 << 20);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x50_0000, 0x10_0000);
        crate::kernel32::mappings().set_limit(0x30_0000);
        ctx.memory.null_page = false;
        ctx.cpu.regs.esp = 0x70_0000;
        #[cfg(feature = "x64")]
        {
            ctx.cpu.long_mode = wide;
        }
        let methods: &[(u32, ContFn)] = &[
            (READ32, read32 as ContFn),
            (SEEK32, seek32),
            #[cfg(feature = "x64")]
            (READ64, read64),
            #[cfg(feature = "x64")]
            (SEEK64, seek64),
        ];
        ctx.blocks = runtime::CodeMap::join([ctx.blocks, runtime::CodeMap::made(methods)]);
        crate::kernel32::register_export("gdiplus", "GdiplusNotificationHook", HOOK);
        crate::kernel32::register_export("gdiplus", "GdiplusNotificationUnhook", UNHOOK);
        Probe {
            ctx,
            wide,
            out: Vec::new(),
        }
    }

    pub fn ptr_size(&self) -> u32 {
        if self.wide { 8 } else { 4 }
    }

    pub fn r32(&self, at: u32) -> u32 {
        word(&self.ctx, at)
    }

    pub fn w32(&mut self, at: u32, v: u32) {
        self.ctx.memory.write::<u32>(at, v);
    }

    pub fn rptr(&self, at: u32) -> u64 {
        if self.wide {
            self.ctx.memory.read::<u64>(at)
        } else {
            u64::from(self.r32(at))
        }
    }

    pub fn wptr(&mut self, at: u32, v: u64) {
        if self.wide {
            self.ctx.memory.write::<u64>(at, v);
        } else {
            self.w32(at, v as u32);
        }
    }

    pub fn fill(&mut self, at: u32, len: usize, byte: u8) {
        assert!(crate::guest::fill(&mut self.ctx.memory, at, len, byte));
    }

    pub fn put(&mut self, at: u32, bytes: &[u8]) {
        assert!(crate::guest::write_bytes(&mut self.ctx.memory, at, bytes));
    }

    /// An out pointer as the probe's `b = (void *)1`, with a stale upper half.
    pub fn preset(&mut self, at: u32) {
        self.wptr(at, 0xdddd_dddd_0000_0001);
    }

    /// The object at an out pointer.
    pub fn handle(&self, at: u32) -> u64 {
        let h = self.rptr(at);
        assert!(h > 1 && h < 1 << 32, "no object: {h:#x}");
        h
    }

    fn startup(&mut self, token: u32, input: u32, output: u32) -> u32 {
        let [t, i, o] = [token, input, output].map(u64::from);
        api!(
            self,
            GdiplusStartup,
            GdiplusStartup_win64,
            [t, i, o],
            (Uptr(t), Uptr(i), Uptr(o))
        )
    }

    fn shutdown(&mut self, token: u64) {
        #[cfg(feature = "x64")]
        if self.wide {
            crate::test_util::call_win64(&mut self.ctx, super::GdiplusShutdown_win64, &[token]);
            return;
        }
        super::GdiplusShutdown(&mut self.ctx, Uptr(token));
    }

    pub fn alloc(&mut self, size: u64) -> u64 {
        #[cfg(feature = "x64")]
        if self.wide {
            return crate::test_util::call_win64(&mut self.ctx, super::GdipAlloc_win64, &[size]);
        }
        super::GdipAlloc(&mut self.ctx, Uptr(size)).0
    }

    pub fn free(&mut self, p: u64) {
        #[cfg(feature = "x64")]
        if self.wide {
            crate::test_util::call_win64(&mut self.ctx, super::GdipFree_win64, &[p]);
            return;
        }
        super::GdipFree(&mut self.ctx, Uptr(p));
    }

    pub fn create(
        &mut self,
        w: i32,
        h: i32,
        stride: i32,
        format: u32,
        scan0: u32,
        out: u32,
    ) -> u32 {
        let (scan0, out) = (u64::from(scan0), u64::from(out));
        api!(
            self,
            GdipCreateBitmapFromScan0,
            GdipCreateBitmapFromScan0_win64,
            [int(w), int(h), int(stride), int(format as i32), scan0, out],
            (w, h, stride, format, Uptr(scan0), Uptr(out))
        )
    }

    pub fn from_stream(&mut self, stream: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipCreateBitmapFromStream,
            GdipCreateBitmapFromStream_win64,
            [stream, out],
            (Uptr(stream), Uptr(out))
        )
    }

    pub fn from_hbitmap(&mut self, hbm: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipCreateBitmapFromHBITMAP,
            GdipCreateBitmapFromHBITMAP_win64,
            [hbm, 0, out],
            (Uptr(hbm), Uptr(0), Uptr(out))
        )
    }

    pub fn clone_image(&mut self, image: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipCloneImage,
            GdipCloneImage_win64,
            [image, out],
            (Uptr(image), Uptr(out))
        )
    }

    pub fn dispose(&mut self, image: u64) -> u32 {
        api!(
            self,
            GdipDisposeImage,
            GdipDisposeImage_win64,
            [image],
            (Uptr(image))
        )
    }

    pub fn width(&mut self, image: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipGetImageWidth,
            GdipGetImageWidth_win64,
            [image, out],
            (Uptr(image), Uptr(out))
        )
    }

    pub fn height(&mut self, image: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipGetImageHeight,
            GdipGetImageHeight_win64,
            [image, out],
            (Uptr(image), Uptr(out))
        )
    }

    pub fn pixel_format(&mut self, image: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipGetImagePixelFormat,
            GdipGetImagePixelFormat_win64,
            [image, out],
            (Uptr(image), Uptr(out))
        )
    }

    pub fn palette_size(&mut self, image: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipGetImagePaletteSize,
            GdipGetImagePaletteSize_win64,
            [image, out],
            (Uptr(image), Uptr(out))
        )
    }

    pub fn palette(&mut self, image: u64, out: u32, size: i32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipGetImagePalette,
            GdipGetImagePalette_win64,
            [image, out, int(size)],
            (Uptr(image), Uptr(out), size)
        )
    }

    pub fn lock(&mut self, image: u64, rect: u32, flags: u32, format: u32, data: u32) -> u32 {
        let (rect, data) = (u64::from(rect), u64::from(data));
        api!(
            self,
            GdipBitmapLockBits,
            GdipBitmapLockBits_win64,
            [image, rect, int(flags as i32), int(format as i32), data],
            (Uptr(image), Uptr(rect), flags, format, Uptr(data))
        )
    }

    pub fn unlock(&mut self, image: u64, data: u32) -> u32 {
        let data = u64::from(data);
        api!(
            self,
            GdipBitmapUnlockBits,
            GdipBitmapUnlockBits_win64,
            [image, data],
            (Uptr(image), Uptr(data))
        )
    }

    pub fn graphics_of(&mut self, image: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipGetImageGraphicsContext,
            GdipGetImageGraphicsContext_win64,
            [image, out],
            (Uptr(image), Uptr(out))
        )
    }

    pub fn from_hdc(&mut self, hdc: u64, out: u32) -> u32 {
        let out = u64::from(out);
        api!(
            self,
            GdipCreateFromHDC,
            GdipCreateFromHDC_win64,
            [hdc, out],
            (Uptr(hdc), Uptr(out))
        )
    }

    pub fn delete_graphics(&mut self, g: u64) -> u32 {
        api!(
            self,
            GdipDeleteGraphics,
            GdipDeleteGraphics_win64,
            [g],
            (Uptr(g))
        )
    }

    pub fn interpolation(&mut self, g: u64, mode: i32) -> u32 {
        api!(
            self,
            GdipSetInterpolationMode,
            GdipSetInterpolationMode_win64,
            [g, int(mode)],
            (Uptr(g), mode)
        )
    }

    pub fn draw(&mut self, g: u64, image: u64, x: i32, y: i32) -> u32 {
        api!(
            self,
            GdipDrawImageI,
            GdipDrawImageI_win64,
            [g, image, int(x), int(y)],
            (Uptr(g), Uptr(image), x, y)
        )
    }

    pub fn draw_rect(&mut self, g: u64, image: u64, x: i32, y: i32, w: i32, h: i32) -> u32 {
        api!(
            self,
            GdipDrawImageRectI,
            GdipDrawImageRectI_win64,
            [g, image, int(x), int(y), int(w), int(h)],
            (Uptr(g), Uptr(image), x, y, w, h)
        )
    }

    fn say(&mut self, line: String) {
        self.out.push(line);
    }

    /// BitmapData, filled with `byte` first: Width, Height, Stride, PixelFormat, Scan0.
    pub fn poison_data(&mut self, byte: u8) {
        self.fill(BD, 16 + 2 * self.ptr_size() as usize, byte);
    }

    pub fn data(&self) -> (u32, u32, i32, u32, u64) {
        (
            self.r32(BD),
            self.r32(BD + 4),
            self.r32(BD + 8) as i32,
            self.r32(BD + 12),
            self.rptr(BD + 16),
        )
    }

    pub fn rect(&mut self, r: [i32; 4]) {
        for (i, v) in (0u32..).zip(r) {
            self.w32(RECT_AT + 4 * i, v as u32);
        }
    }

    fn dump(&mut self, name: &str, image: u64, format: u32) {
        self.w32(NUM, 0);
        self.w32(NUM + 4, 0);
        self.width(image, NUM);
        self.height(image, NUM + 4);
        let (w, h) = (self.r32(NUM), self.r32(NUM + 4));
        self.rect([0, 0, w as i32, h as i32]);
        self.poison_data(0xcc);
        let s = self.lock(image, RECT_AT, 1, format, BD);
        let (dw, dh, stride, dfmt, scan0) = self.data();
        let (dw, dh, stride, dfmt) = if s == 0 {
            (dw, dh, stride, dfmt)
        } else {
            (0, 0, 0, 0)
        };
        self.say(format!(
            "{name}, read as {format:x}: {s}, {dw} x {dh} stride {stride} format {dfmt:x}"
        ));
        if s != 0 {
            return;
        }
        assert_eq!(self.rptr(BD + 16 + self.ptr_size()), 0, "Reserved");
        let bpp = (format >> 8) & 0xff;
        for y in 0..h {
            let row = (scan0 as i64 + i64::from(y) * i64::from(stride)) as u32;
            let mut line = String::from("   ");
            for x in 0..w {
                let byte = |i: u32| self.ctx.memory.read::<u8>(row + i);
                line += &match bpp {
                    32 => format!(" {:08x}", self.r32(row + 4 * x)),
                    24 => format!(
                        " {:02x}{:02x}{:02x}",
                        byte(3 * x + 2),
                        byte(3 * x + 1),
                        byte(3 * x)
                    ),
                    16 => format!(" {:04x}", self.ctx.memory.read::<u16>(row + 2 * x)),
                    _ => format!(" {:02x}", byte(x)),
                };
            }
            self.say(line);
        }
        let s = self.unlock(image, BD);
        self.say(format!("  unlock {s}"));
    }

    fn info(&mut self, name: &str, image: u64) {
        for i in 0..4 {
            self.w32(NUM + 4 * i, 7);
        }
        let s1 = self.width(image, NUM);
        let s2 = self.height(image, NUM + 4);
        let s3 = self.pixel_format(image, NUM + 8);
        let s4 = self.palette_size(image, NUM + 12);
        let [w, h, f, size] = [0, 4, 8, 12].map(|o| self.r32(NUM + o));
        self.say(format!(
            "{name}: {s1} {s2} {s3} {s4}, {w} x {h} format {f:x} palette size {size}"
        ));
        self.fill(PAL, 1200, 0xcc);
        let s = self.palette(image, PAL, size as i32);
        let mut line = format!("  palette {s}");
        if s == 0 {
            let count = self.r32(PAL + 4);
            line += &format!(", flags {:x} count {count}:", self.r32(PAL));
            for i in 0..count.min(256) {
                line += &format!(" {:08x}", self.r32(PAL + 8 + 4 * i));
            }
        }
        self.say(line);
        if size > 8 {
            let s = self.palette(image, PAL, size as i32 - 4);
            self.say(format!("  palette, 4 bytes too small: {s}"));
        }
    }

    /// A stream of `bytes` whose position is `at`.
    pub fn stream(&mut self, bytes: &[u8], at: u32) -> u64 {
        let ps = self.ptr_size();
        let (read, seek) = if self.wide {
            (READ64, SEEK64)
        } else {
            (READ32, SEEK32)
        };
        self.fill(VTABLE, 14 * ps as usize, 0);
        self.wptr(VTABLE + 3 * ps, u64::from(read));
        self.wptr(VTABLE + 5 * ps, u64::from(seek));
        self.wptr(STREAM, u64::from(VTABLE));
        self.w32(STREAM + ps, at);
        self.w32(STREAM + ps + 4, bytes.len() as u32);
        self.w32(STREAM + ps + 8, FILE);
        self.put(FILE, bytes);
        u64::from(STREAM)
    }

    /// GdiplusStartupInput: the padding of the 64-bit layout is left poisoned.
    fn startup_input(&mut self, version: u32, suppress: u32) {
        let ps = self.ptr_size();
        self.fill(SI, 24, 0xdd);
        self.w32(SI, version);
        self.wptr(SI + ps, 0);
        self.w32(SI + 2 * ps, suppress);
        self.w32(SI + 2 * ps + 4, 0);
    }

    /// The statements of gdip22.c's main up to the first successful GdiplusStartup.
    fn startups(&mut self) -> u64 {
        self.preset(OUT);
        let s = self.create(4, 4, 0, FA, 0, OUT);
        let null = u8::from(self.rptr(OUT) == 0);
        let none = u8::from(self.alloc(10) == 0);
        self.say(format!(
            "before startup: create {s}, NULL {null}; alloc NULL {none}"
        ));
        self.wptr(TOK, 0x55);
        self.startup_input(1, 0);
        let s = self.startup(0, SI, 0);
        self.say(format!("startup NULL token {s}"));
        let s = self.startup(TOK, 0, 0);
        self.say(format!("startup NULL input {s}"));
        for version in [0, 2, 4] {
            self.startup_input(version, 0);
            let s = self.startup(TOK, SI, 0);
            self.say(format!("startup version {version} {s}"));
            if version == 2 && s == 0 {
                let token = self.rptr(TOK);
                self.shutdown(token);
            }
        }
        self.startup_input(1, 1);
        let s = self.startup(TOK, SI, 0);
        self.say(format!("startup without a thread, no output {s}"));
        let ps = self.ptr_size();
        self.fill(SO, 2 * ps as usize, 0xdd);
        let s = self.startup(TOK, SI, SO);
        let hook = u8::from(self.rptr(SO) == u64::from(HOOK));
        let unhook = u8::from(self.rptr(SO + ps) == u64::from(UNHOOK));
        self.say(format!(
            "startup without a thread {s}, hooks {hook} {unhook}"
        ));
        self.startup_input(1, 0);
        self.wptr(TOK, 0);
        let s = self.startup(TOK, SI, 0);
        let token = self.rptr(TOK);
        self.say(format!("startup {s}, token set {}", u8::from(token != 0)));
        token
    }

    fn formats(&mut self) {
        const FORMATS: [u32; 14] = [
            0x3_0101, 0x3_0402, 0x3_0803, F555, F565, F1555, F24, F32, FA, FPA, 0x10_1004,
            0x10_300c, 0, 0x1_2345,
        ];
        for format in FORMATS {
            self.preset(OUT);
            let s = self.create(5, 3, 0, format, 0, OUT);
            let null = u8::from(self.rptr(OUT) == 0);
            self.say(format!("create 5 x 3 format {format:x}: {s}, NULL {null}"));
            if s != 0 {
                continue;
            }
            let b = self.handle(OUT);
            self.info(&format!("  new {format:x}"), b);
            self.dump(&format!("  new {format:x}"), b, FA);
            self.poison_data(0);
            let st = self.lock(b, 0, 1, format, BD);
            let (w, h, stride, _, _) = self.data();
            self.say(format!(
                "  own format, no rectangle: {st}, {w} x {h} stride {stride}"
            ));
            if st == 0 {
                let s = self.lock(b, 0, 1, format, BD);
                self.say(format!("  lock twice: {s}"));
                self.unlock(b, BD);
                let s = self.unlock(b, BD);
                self.say(format!("  unlock twice: {s}"));
            }
            self.preset(OUT2);
            let s = self.graphics_of(b, OUT2);
            let null = u8::from(self.rptr(OUT2) == 0);
            self.say(format!("  graphics: {s}, NULL {null}"));
            if s == 0 {
                let g = self.handle(OUT2);
                self.delete_graphics(g);
            }
            let s = self.dispose(b);
            self.say(format!("  dispose {s}"));
        }
    }

    fn scan0_cases(&mut self) {
        for i in 0..4096u32 {
            self.ctx.memory.write::<u8>(BITS + i, (i * 37 + 11) as u8);
        }
        let cases: [(&str, i32, i32, i32, u32); 7] = [
            ("0 x 3", 0, 3, 0, 0),
            ("-1 x 3", -1, 3, 0, 0),
            ("bits, stride 0", 5, 3, 0, BITS),
            ("bits, stride 18", 5, 3, 18, BITS),
            ("bits, stride 12 (too small)", 5, 3, 12, BITS),
            ("bits, stride -20", 5, 3, -20, BITS + 40),
            ("no bits, stride 18", 5, 3, 18, 0),
        ];
        for (title, w, h, stride, scan0) in cases {
            self.preset(OUT);
            let s = self.create(w, h, stride, FA, scan0, OUT);
            let null = u8::from(self.rptr(OUT) == 0);
            self.say(format!("create {title}: {s}, NULL {null}"));
            if s == 0 {
                let b = self.handle(OUT);
                self.info("  it", b);
                self.dispose(b);
            }
        }
        let s = self.create(5, 3, 0, FA, 0, 0);
        self.say(format!("create NULL result: {s}"));
    }

    fn conversions(&mut self) {
        const SOURCES: [u32; 7] = [F24, F32, FA, FPA, F565, F555, F1555];
        for source in SOURCES {
            assert_eq!(self.create(5, 3, 20, source, BITS, OUT), 0);
            let b = self.handle(OUT);
            for to in SOURCES {
                self.dump(&format!("bits of {source:x}"), b, to);
            }
            self.dispose(b);
        }
    }

    fn locks(&mut self) {
        assert_eq!(self.create(5, 3, 0, FA, 0, OUT), 0);
        let b = self.handle(OUT);
        self.rect([1, 1, 3, 2]);
        self.poison_data(0);
        let s = self.lock(b, RECT_AT, 2, F24, BD);
        let (w, h, stride, _, scan0) = self.data();
        self.say(format!(
            "write a part as 24 bits: {s}, {w} x {h} stride {stride}"
        ));
        if s == 0 {
            for y in 0..2u32 {
                let row = scan0 as u32 + y * stride as u32;
                self.fill(row, 9, (0x20 + y * 0x30) as u8);
            }
            self.unlock(b, BD);
        }
        self.dump("  after", b, FA);

        // dump() used the rectangle for its own.
        self.rect([1, 1, 3, 2]);
        self.w32(BD, 3);
        self.w32(BD + 4, 2);
        self.w32(BD + 8, 16);
        self.w32(BD + 12, FA);
        self.wptr(BD + 16, u64::from(BITS));
        let s = self.lock(b, RECT_AT, 3 | 4, FA, BD);
        let (_, _, stride, _, scan0) = self.data();
        let same = u8::from(scan0 == u64::from(BITS));
        self.say(format!(
            "own buffer: {s}, same buffer {same} stride {stride}"
        ));
        if s == 0 {
            self.w32(BITS, 0x8012_3456);
            self.unlock(b, BD);
        }
        self.dump("  after", b, FA);

        for r in [
            [0, 0, 6, 3],
            [-1, 0, 2, 2],
            [0, 0, 0, 0],
            [5, 0, 1, 1],
            [0, 0, 5, 4],
        ] {
            self.rect(r);
            let s = self.lock(b, RECT_AT, 1, FA, BD);
            self.say(format!("lock {},{},{},{}: {s}", r[0], r[1], r[2], r[3]));
            if s == 0 {
                self.unlock(b, BD);
            }
        }
        let s = self.lock(b, 0, 0, FA, BD);
        self.say(format!("lock flags 0: {s}"));
        if s == 0 {
            self.unlock(b, BD);
        }
        let s1 = self.lock(0, 0, 1, FA, BD);
        let s2 = self.lock(b, 0, 1, FA, 0);
        let s3 = self.unlock(b, BD);
        self.say(format!(
            "lock NULL image {s1}, NULL data {s2}, unlock not locked {s3}"
        ));

        self.wptr(OUT2, 0);
        let s = self.clone_image(b, OUT2);
        let c = self.handle(OUT2);
        let other = u8::from(c != b);
        self.say(format!("clone {s}, other object {other}"));
        self.info("  clone", c);
        self.dump("  clone", c, FA);
        self.dispose(b);
        self.dump("  clone, original disposed", c, FA);
        self.dispose(c);
    }

    fn streams(&mut self) {
        let png_rgba = file("png_rgba");
        let png_rgb = file("png_rgb");
        let png_pal = file("png_pal");
        let bmp24 = file("bmp24");
        let junk = file("junk");
        let cut = file("cut");
        let cases: [(&str, &[u8], u32); 8] = [
            ("png rgba", &png_rgba, 0),
            ("png rgb", &png_rgb, 0),
            ("png palette", &png_pal, 0),
            ("bmp 24", &bmp24, 0),
            ("no picture", &junk, 0),
            ("cut short", &cut, 0),
            ("empty", &[], 0),
            ("png, stream at 3", &png_rgb, 3),
        ];
        for (title, bytes, at) in cases {
            let stream = self.stream(bytes, at);
            self.preset(OUT);
            let s = self.from_stream(stream, OUT);
            let null = u8::from(self.rptr(OUT) == 0);
            // A failed call leaves `*bitmap` alone.
            self.say(format!("stream, {title}: {s}, NULL {null}"));
            if s != 0 {
                continue;
            }
            let b = self.handle(OUT);
            self.info("  it", b);
            self.dump("  it", b, FA);
            let s = self.clone_image(b, OUT2);
            self.say(format!("  clone {s}"));
            let c = self.handle(OUT2);
            self.dispose(b);
            if s == 0 {
                self.dump("  clone, original disposed", c, FA);
                self.dispose(c);
            }
        }
        let s = self.from_stream(0, OUT);
        self.say(format!("stream NULL: {s}"));
    }

    /// The HBITMAP rows; gives the DC and the DIB section that the drawing uses, and its bits.
    fn hbitmap(&mut self) -> (HDC, crate::gdi32::HBITMAP, u32) {
        assert!(super::hbitmap::write_header(
            &mut self.ctx,
            BI,
            (12, 6),
            32,
            0
        ));
        let dc = gdi32::CreateCompatibleDC(&mut self.ctx, HDC::null());
        let hb = gdi32::CreateDIBSection(
            &mut self.ctx,
            dc,
            crate::Ptr::new(BI),
            0,
            crate::Ptr::new(PPV),
            0,
            0,
        );
        assert!(!dc.is_null() && !hb.is_null());
        let px = self.r32(PPV);
        for i in 0..72u32 {
            self.w32(px + 4 * i, 0x0010_2030 + i * 0x01_0203);
        }
        self.preset(OUT);
        let s = self.from_hbitmap(u64::from(hb.to_raw()), OUT);
        self.say(format!("from HBITMAP: {s}"));
        if s == 0 {
            let b = self.handle(OUT);
            self.info("  it", b);
            self.dump("  it", b, FA);
            self.w32(px, 0x00ff_ffff);
            self.dump("  it, HBITMAP changed", b, FA);
            self.dispose(b);
        }
        let s = self.from_hbitmap(0, OUT);
        self.say(format!("from NULL HBITMAP: {s}"));
        (dc, hb, px)
    }

    fn gray(&mut self, px: u32) {
        for i in 0..72u32 {
            self.w32(px + 4 * i, 0x00c8_c8c8);
        }
    }

    /// The DC's pixels as gdip22.c prints them, `px[...] & 0xffffff`: the recording has no
    /// fourth byte. tests_alpha compares all four.
    fn show(&mut self, title: &str, status: u32, px: u32) {
        self.say(format!("{title}: {status}"));
        for y in 0..6u32 {
            let mut line = String::from("   ");
            for x in 0..12u32 {
                line += &format!(" {:06x}", self.r32(px + 4 * (y * 12 + x)) & 0x00ff_ffff);
            }
            self.say(line);
        }
        self.gray(px);
    }

    fn drawing(&mut self, dc: HDC, hb: crate::gdi32::HBITMAP, px: u32) {
        let old = gdi32::SelectObject(&mut self.ctx, dc, hb);
        let picture = [
            0xffff_0000,
            0x8000_ff00,
            0xff00_00ff,
            0x00ff_ffff,
            0x40ff_ffff,
            0xff80_8080u32,
        ];
        for (i, v) in (0u32..).zip(picture) {
            self.w32(IP + 4 * i, v);
        }
        assert_eq!(self.create(3, 2, 12, FA, IP, OUT), 0);
        let im = self.handle(OUT);
        let s = self.from_hdc(u64::from(dc.to_raw()), OUT2);
        self.say(format!("from HDC: {s}"));
        let g = self.handle(OUT2);
        self.gray(px);
        let s = self.draw(g, im, 1, 1);
        self.show("draw at 1,1", s, px);
        let s = self.draw(g, im, -1, 5);
        self.show("draw at -1,5", s, px);
        let s = self.draw_rect(g, im, 2, 1, 3, 2);
        self.show("draw 3 x 2 at 2,1", s, px);
        for mode in [-1, 0, 1, 2, 3, 4, 5, 6, 7, 8] {
            let s = self.interpolation(g, mode);
            self.say(format!("interpolation {mode}: {s}"));
        }
        self.interpolation(g, 5);
        let s = self.draw_rect(g, im, 1, 0, 9, 6);
        self.show("draw 9 x 6, nearest neighbour (5)", s, px);
        self.interpolation(g, 3);
        let s = self.draw_rect(g, im, 1, 0, 9, 6);
        self.show("draw 9 x 6, bilinear (3)", s, px);
        self.interpolation(g, 7);
        let s = self.draw_rect(g, im, 1, 0, 9, 6);
        self.show("draw 9 x 6, high quality bicubic (7)", s, px);
        let s = self.draw_rect(g, im, 1, 0, 0, 6);
        self.show("draw 0 x 6", s, px);
        self.interpolation(g, 5);
        let s = self.draw_rect(g, im, 10, 0, -9, 6);
        self.show("draw -9 x 6", s, px);
        let s1 = self.draw(0, im, 0, 0);
        let s2 = self.draw(g, 0, 0, 0);
        self.say(format!("draw NULL graphics {s1}, NULL image {s2}"));
        let s1 = self.delete_graphics(g);
        let s2 = self.delete_graphics(0);
        self.say(format!("delete graphics {s1}, NULL {s2}"));

        assert_eq!(self.create(6, 4, 0, FA, 0, OUT), 0);
        let b = self.handle(OUT);
        assert_eq!(self.graphics_of(b, OUT2), 0);
        let g = self.handle(OUT2);
        let s = self.draw(g, im, 1, 1);
        self.say(format!("draw into a bitmap: {s}"));
        self.dump("  it", b, FA);
        self.draw(g, im, 2, 1);
        self.dump("  and again at 2,1", b, FA);
        self.delete_graphics(g);
        self.dispose(b);
        self.dispose(im);
        let s = self.from_hdc(0, OUT2);
        self.say(format!("from NULL HDC: {s}"));
        gdi32::SelectObject(&mut self.ctx, dc, old);
    }

    fn run(mut self) -> Vec<String> {
        let token = self.startups();
        let b = self.alloc(16);
        self.say(format!("alloc {}", u8::from(b != 0)));
        self.free(b);
        self.free(0);
        self.formats();
        self.scan0_cases();
        self.conversions();
        self.locks();
        self.streams();
        let (dc, hb, px) = self.hbitmap();
        self.drawing(dc, hb, px);
        let s1 = self.width(0, NUM);
        let s2 = self.dispose(0);
        let s3 = self.clone_image(0, OUT2);
        let s4 = self.graphics_of(0, OUT2);
        let s5 = self.pixel_format(0, NUM);
        self.say(format!(
            "NULL image: width {s1}, dispose {s2}, clone {s3}, graphics {s4}, format {s5}"
        ));
        self.shutdown(token);
        self.say("done".into());
        self.out
    }
}

/// The bytes of one array of the probe's files.h.
pub(super) fn file(name: &str) -> Vec<u8> {
    let all = include_str!("../comctl32/testdata/gdip22.files.h");
    let marker = format!(" {name}[] = {{");
    let start = all.find(&marker).expect("no such array") + marker.len();
    let body = &all[start..];
    let end = body.find('}').expect("an array's end");
    body[..end]
        .split(',')
        .map(|v| v.trim().parse().expect("a byte"))
        .collect()
}

/// The recording's lines, with the rows we answer otherwise (see the top of this file).
fn expected(recording: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut format = "";
    let mut skip = false;
    for line in recording.lines().filter(|l| !l.starts_with('#')) {
        if line.starts_with("create ") {
            format = line
                .strip_prefix("create 5 x 3 format ")
                .and_then(|l| l.split(':').next())
                .unwrap_or("");
            skip = matches!(format, "0" | "12345");
            if skip {
                out.push(format!("create 5 x 3 format {format}: 2, NULL 1"));
            }
        }
        if skip {
            continue;
        }
        if matches!(format, "101004" | "61007") && line == "  graphics: 0, NULL 0" {
            // Refused, the pointer left as it was.
            out.push("  graphics: 3, NULL 0".into());
        } else {
            out.push(line.into());
        }
    }
    out
}

/// Whether row `y` of the picture under `title` differs from the recorded one.
fn picture_differs(title: &str, y: usize, got: &str, want: &str) -> bool {
    let (got, want): (Vec<_>, Vec<_>) = (
        got.split_whitespace().collect(),
        want.split_whitespace().collect(),
    );
    if got.len() != 12 || want.len() != 12 {
        return true;
    }
    let channels = |s: &str| {
        let v = u32::from_str_radix(s, 16).unwrap_or(0x0100_0000);
        [v >> 16, (v >> 8) & 0xff, v & 0xff]
    };
    (0..12).any(|x| {
        if title.ends_with("(3): 0") {
            let (a, b) = (channels(got[x]), channels(want[x]));
            (0..3).any(|i| a[i].abs_diff(b[i]) > 2)
        } else {
            // Bicubic: pixels on a source pixel (columns 1, 4, 7 of rows 0 and 3) and the
            // columns outside the picture.
            let exact = matches!(x, 0 | 10 | 11) || (matches!(x, 1 | 4 | 7) && matches!(y, 0 | 3));
            exact && got[x] != want[x]
        }
    })
}

fn compare(got: &[String], recording: &str) {
    let want = expected(recording);
    let mut picture: Option<(&str, usize)> = None;
    for (n, (g, w)) in got.iter().zip(&want).enumerate() {
        let differs = match picture {
            Some((title, y)) => {
                picture = (y < 5).then_some((title, y + 1));
                picture_differs(title, y, g, w)
            }
            None => {
                if w.ends_with("(3): 0") || w.ends_with("(7): 0") {
                    picture = Some((w.as_str(), 0));
                }
                g != w
            }
        };
        assert!(
            !differs,
            "line {n} of the recording's compared lines\n  got      {g:?}\n  recorded {w:?}\n  \
             after    {:?}",
            &got[n.saturating_sub(4)..n]
        );
    }
    assert_eq!(got.len(), want.len(), "the number of lines");
}

#[test]
fn replays_gdip22_32() {
    in_own_process(concat!(module_path!(), "::replays_gdip22_32"), || {
        compare(
            &Probe::new(false).run(),
            include_str!("../comctl32/testdata/gdip22.wine.txt"),
        );
    });
}

#[cfg(feature = "x64")]
#[test]
fn replays_gdip22_64() {
    in_own_process(concat!(module_path!(), "::replays_gdip22_64"), || {
        compare(
            &Probe::new(true).run(),
            include_str!("../comctl32/testdata/gdip22.w64.wine.txt"),
        );
    });
}
