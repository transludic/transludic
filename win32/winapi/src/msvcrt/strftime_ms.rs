//! strftime and _Strftime. In msvcrt.dll and msvcr71 they work as Microsoft's runtimes do
//! (issue 0735, observed with msvcrt.dll 6.00.8797 and msvcr71.dll 7.10.3052.4 by deusex-web's
//! tools/wineprobe/msvcrt_ms.c): errno is never set; numbers print as they are, out of range or
//! not, digit by digit (%m of month 12 is "13", %y of 1899 "0/"); a number goes in only when it
//! is shorter than the room left, text one character at a time; an unknown conversion is
//! skipped. When the buffer fills the result is 0: msvcr71 writes the terminator over the last
//! character written (the byte before the buffer when nothing fit), msvcrt.dll clears the result
//! as Wine does (6.00 leaves it unterminated).
//! %Z takes three characters of TZ's names, read once (issue 0736). msvcr80 and later, and what
//! Microsoft's runtimes do by accident (fault on a NULL tm, read past a table or the format),
//! use the Wine port in strftime.rs: 0 and EINVAL.

use runtime::Context;

/// __lc_time_data's str.names, by index into str[43].
const SHORT_WDAY: usize = 0;
const WDAY: usize = 7;
const SHORT_MON: usize = 14;
const MON: usize = 26;
const AM: usize = 38;
const PM: usize = 39;
const SHORT_DATE: usize = 40;
const DATE: usize = 41;
const TIME: usize = 42;

/// struct tm's fields, by index.
struct Tm([i32; 9]);

impl Tm {
    fn sec(&self) -> i32 {
        self.0[0]
    }
    fn min(&self) -> i32 {
        self.0[1]
    }
    fn hour(&self) -> i32 {
        self.0[2]
    }
    fn mday(&self) -> i32 {
        self.0[3]
    }
    fn mon(&self) -> i32 {
        self.0[4]
    }
    fn year(&self) -> i32 {
        self.0[5]
    }
    fn wday(&self) -> i32 {
        self.0[6]
    }
    fn yday(&self) -> i32 {
        self.0[7]
    }
    fn isdst(&self) -> i32 {
        self.0[8]
    }
}

/// Why formatting gave up: Microsoft's runtime would read memory it shouldn't (a name past the
/// table, past the format's end); the Wine port's answer is used instead.
struct Undefined(&'static str);

// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 strftime (observed)
struct Out<'a> {
    ctx: &'a mut Context,
    td: u32,
    str: u32,
    pos: u32,
    left: u32,
}

impl Out<'_> {
    fn name(&self, i: usize) -> Vec<u8> {
        let p = self
            .ctx
            .memory
            .read::<u32>(self.td.wrapping_add((i as u32).wrapping_mul(4)));
        self.ctx.memory.read_cstr(p).to_vec()
    }

    /// Text goes in one character at a time while there is room.
    fn text(&mut self, s: &[u8]) {
        for &c in s {
            if self.left == 0 {
                return;
            }
            self.ctx
                .memory
                .write::<u8>(self.str.wrapping_add(self.pos), c);
            self.pos = self.pos.wrapping_add(1);
            self.left = self.left.wrapping_sub(1);
        }
    }

    /// `n` in `digits` digits, each '0' plus that place's remainder (so a negative number gives
    /// characters below '0'), or, `trim`, without leading zeros. It goes in whole when shorter
    /// than the room left; otherwise nothing does and the buffer counts as full.
    fn num(&mut self, n: i32, digits: usize, trim: bool) {
        let mut d = vec![b'0'; digits];
        let mut v = n;
        for slot in d.iter_mut().rev() {
            *slot = (i32::from(b'0').wrapping_add(v.wrapping_rem(10))) as u8;
            v = v.wrapping_div(10);
        }
        let d = if trim {
            let zeros = d.iter().take_while(|&&c| c == b'0').count();
            d.get(zeros.min(digits.saturating_sub(1))..)
                .unwrap_or(&[])
                .to_vec()
        } else {
            d
        };
        if (d.len() as u32) < self.left {
            self.text(&d);
        } else {
            self.left = 0;
        }
    }

    /// A number with "1 digit, no padding" (count 1) or two digits.
    fn num12(&mut self, n: i32, count: usize) {
        if count == 1 {
            self.num(n, 10, true)
        } else {
            self.num(n, 2, false)
        }
    }

    fn ampm(&self, tm: &Tm) -> Vec<u8> {
        self.name(if tm.hour() < 12 { AM } else { PM })
    }

    fn hour12(tm: &Tm) -> i32 {
        let h = tm.hour().wrapping_rem(12);
        if h == 0 { 12 } else { h }
    }

    fn day_name(&self, base: usize, tm: &Tm) -> Result<Vec<u8>, Undefined> {
        if !(0..=6).contains(&tm.wday()) {
            return Err(Undefined("a day name past the table"));
        }
        Ok(self.name(base.wrapping_add(tm.wday() as usize)))
    }

    fn month_name(&self, base: usize, tm: &Tm) -> Result<Vec<u8>, Undefined> {
        if !(0..=11).contains(&tm.mon()) {
            return Err(Undefined("a month name past the table"));
        }
        Ok(self.name(base.wrapping_add(tm.mon() as usize)))
    }

    /// A locale date or time pattern ("MM/dd/yy", "dddd, MMMM dd, yyyy", "HH:mm:ss"): runs of one
    /// letter pick a field, 'quoted' text is copied.
    // provenance: wine-informed dlls/msvcrt/time.c strftime_format (the picture letters as
    // Microsoft documents them for GetDateFormat/GetTimeFormat; Microsoft 7.10's output is the
    // same as Wine's for _Strftime's patterns: msvcrt_batch7.msvcr71.native.txt)
    fn pattern(&mut self, tm: &Tm, fmt: &[u8]) -> Result<(), Undefined> {
        let mut f = fmt;
        while let Some(&c) = f.first() {
            if self.left == 0 {
                break;
            }
            let mut count = f.iter().take_while(|&&x| x == c).count();
            let extra = |keep: usize| f.get(..count.saturating_sub(keep)).unwrap_or(&[]).to_vec();
            match c {
                b'\'' => {
                    if count % 2 != 0 {
                        let rest = f.get(count..).unwrap_or(&[]);
                        let quoted = rest.iter().take_while(|&&x| x != b'\'').count();
                        self.text(rest.get(..quoted).unwrap_or(&[]));
                        count = count.wrapping_add(quoted);
                        if f.get(count) == Some(&b'\'') {
                            count = count.wrapping_add(1);
                        }
                    }
                }
                b'd' => match count {
                    1 | 2 => self.num12(tm.mday(), count),
                    3 => self.text(&self.day_name(SHORT_WDAY, tm)?),
                    _ => {
                        self.text(&extra(4));
                        self.text(&self.day_name(WDAY, tm)?);
                    }
                },
                b'M' => match count {
                    1 | 2 => self.num12(tm.mon().wrapping_add(1), count),
                    3 => self.text(&self.month_name(SHORT_MON, tm)?),
                    _ => {
                        self.text(&extra(4));
                        self.text(&self.month_name(MON, tm)?);
                    }
                },
                b'y' => match count {
                    1 => self.text(b"y"),
                    2 | 3 => {
                        self.text(&extra(2));
                        self.num(tm.year().wrapping_rem(100), 2, false);
                    }
                    _ => {
                        self.text(&extra(4));
                        self.num(tm.year().wrapping_add(1900), 4, false);
                    }
                },
                b'h' => {
                    self.text(&extra(2));
                    self.num12(Self::hour12(tm), count);
                }
                b'H' | b'm' | b's' => {
                    self.text(&extra(2));
                    let v = match c {
                        b'H' => tm.hour(),
                        b'm' => tm.min(),
                        _ => tm.sec(),
                    };
                    self.num12(v, count);
                }
                b'a' | b'A' | b't' => {
                    let ampm = self.ampm(tm);
                    if c == b't' && count == 1 {
                        self.text(ampm.get(..1).unwrap_or(&[]));
                    } else {
                        self.text(&ampm);
                    }
                }
                _ => self.text(f.get(..count).unwrap_or(&[])),
            }
            f = f.get(count..).unwrap_or(&[]);
        }
        Ok(())
    }

    fn conversions(&mut self, fmt: &[u8], tm: &Tm) -> Result<(), Undefined> {
        let mut i = 0;
        while self.left > 0 {
            let Some(&c) = fmt.get(i) else { break };
            i = i.wrapping_add(1);
            if c != b'%' {
                self.text(&[c]);
                continue;
            }
            let mut conv = fmt.get(i).copied().unwrap_or(0);
            let alt = conv == b'#';
            if alt {
                i = i.wrapping_add(1);
                conv = fmt.get(i).copied().unwrap_or(0);
            }
            i = i.wrapping_add(1);
            let n2 = |n: i32| (n, if alt { 10 } else { 2 });
            let (n, digits) = match conv {
                0 => return Err(Undefined("a '%' at the format's end")),
                b'a' => {
                    self.text(&self.day_name(SHORT_WDAY, tm)?);
                    continue;
                }
                b'A' => {
                    self.text(&self.day_name(WDAY, tm)?);
                    continue;
                }
                b'b' => {
                    self.text(&self.month_name(SHORT_MON, tm)?);
                    continue;
                }
                b'B' => {
                    self.text(&self.month_name(MON, tm)?);
                    continue;
                }
                b'c' => {
                    self.pattern(tm, &self.name(if alt { DATE } else { SHORT_DATE }))?;
                    self.text(b" ");
                    self.pattern(tm, &self.name(TIME))?;
                    continue;
                }
                b'x' => {
                    self.pattern(tm, &self.name(if alt { DATE } else { SHORT_DATE }))?;
                    continue;
                }
                b'X' => {
                    self.pattern(tm, &self.name(TIME))?;
                    continue;
                }
                b'p' => {
                    let ampm = self.ampm(tm);
                    self.text(&ampm);
                    continue;
                }
                b'z' | b'Z' => {
                    let name = ms_tzname(self.ctx, tm.isdst() != 0);
                    self.text(&name);
                    continue;
                }
                b'%' => {
                    self.text(b"%");
                    continue;
                }
                b'd' => n2(tm.mday()),
                b'H' => n2(tm.hour()),
                b'I' => n2(Self::hour12(tm)),
                b'j' => (tm.yday().wrapping_add(1), if alt { 10 } else { 3 }),
                b'm' => n2(tm.mon().wrapping_add(1)),
                b'M' => n2(tm.min()),
                b'S' => n2(tm.sec()),
                b'w' => (tm.wday(), 1),
                b'y' => n2(tm.year().wrapping_rem(100)),
                b'Y' => (tm.year().wrapping_add(1900), if alt { 10 } else { 4 }),
                b'U' => n2(tm
                    .yday()
                    .wrapping_add(7)
                    .wrapping_sub(tm.wday())
                    .wrapping_div(7)),
                b'W' => {
                    let monday = if tm.wday() == 0 {
                        6
                    } else {
                        tm.wday().wrapping_sub(1)
                    };
                    n2(tm
                        .yday()
                        .wrapping_add(7)
                        .wrapping_sub(monday)
                        .wrapping_div(7))
                }
                // Any other conversion: skipped ("a%Qb" is "ab").
                _ => continue,
            };
            self.num(n, digits, alt);
        }
        Ok(())
    }
}

/// The time zone's standard (`dst` false) or daylight name as Microsoft's runtimes give it: TZ
/// ("tzn[+|-]hh[:mm[:ss]][dzn]") read once, at the first use; the first three characters are
/// the standard name, and after the offset up to three more the daylight one (empty when there
/// are none). With no TZ, the system's names (GetTimeZoneInformation), as Wine has them.
// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 _tzset and %Z (observed)
fn ms_tzname(ctx: &mut Context, dst: bool) -> Vec<u8> {
    let cached = super::state().ms_tzname.clone();
    let names = match cached {
        Some(n) => n,
        None => {
            let tz_name = super::static_str(ctx, "TZ");
            let tz = super::getenv(ctx, tz_name);
            let tz = if tz == 0 {
                Vec::new()
            } else {
                ctx.memory.read_cstr(tz).to_vec()
            };
            let n = if tz.is_empty() {
                [
                    super::strftime::tzname(ctx, false),
                    super::strftime::tzname(ctx, true),
                ]
            } else {
                tz_names(&tz)
            };
            super::state().ms_tzname = Some(n.clone());
            n
        }
    };
    let [std, dl] = names;
    if dst { dl } else { std }
}

/// TZ's two names, Microsoft's way: "XY-1:30:15QRS" is "XY-" and "QRS", "ABCD+05DEFG" is "ABC"
/// and "D+0".
fn tz_names(tz: &[u8]) -> [Vec<u8>; 2] {
    let std = tz.get(..3).unwrap_or(tz).to_vec();
    if tz.len() < 3 {
        // Microsoft's _tzset reads on past the terminator here.
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "TZ shorter than three characters: no daylight name (Microsoft reads past its end)"
        );
        return [std, Vec::new()];
    }
    let mut p = 3;
    if matches!(tz.get(p), Some(b'+' | b'-')) {
        p = p.saturating_add(1);
    }
    let digits = |p: &mut usize| {
        while tz.get(*p).is_some_and(u8::is_ascii_digit) {
            *p = p.saturating_add(1);
        }
    };
    digits(&mut p);
    for _ in 0..2 {
        if tz.get(p) == Some(&b':') {
            p = p.saturating_add(1);
            digits(&mut p);
        }
    }
    let rest = tz.get(p..).unwrap_or(&[]);
    [std, rest.get(..3).unwrap_or(rest).to_vec()]
}

/// strftime in msvcrt.dll and msvcr71, or None for the Wine port: a NULL argument (Microsoft's
/// runtime faults) or a format Microsoft's would read past (the buffer may hold part of the
/// output then; the Wine port writes it again).
fn strftime_ms(
    ctx: &mut Context,
    str: u32,
    max: u32,
    format: u32,
    tm: u32,
    td: u32,
) -> Option<u32> {
    if str == 0 || format == 0 || tm == 0 {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "strftime with a NULL argument: Wine's EINVAL and 0 (Microsoft's runtime faults)"
        );
        return None;
    }
    let td = if td != 0 {
        td
    } else {
        super::locale::c_time_data(ctx)
    };
    let fmt = ctx.memory.read_cstr(format).to_vec();
    let mut f = [0i32; 9];
    for (i, v) in f.iter_mut().enumerate() {
        *v = ctx
            .memory
            .read::<i32>(tm.wrapping_add((i as u32).wrapping_mul(4)));
    }
    let tm = Tm(f);
    let mut out = Out {
        ctx,
        td,
        str,
        pos: 0,
        left: max,
    };
    if let Err(Undefined(what)) = out.conversions(&fmt, &tm) {
        // What Microsoft's runtime does here depends on memory past a table or the format: the
        // Wine port's answer (0, EINVAL) instead, from the start.
        log::warn!(
            "msvcrt strftime: {what}: the Wine port's answer (Microsoft's runtime reads past it)"
        );
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "strftime: a name past its table or a '%' at the format's end: Wine's 0 and EINVAL (Microsoft's runtime reads past it)"
        );
        return None;
    }
    if out.left > 0 {
        out.ctx.memory.write::<u8>(str.wrapping_add(out.pos), 0);
        return Some(out.pos);
    }
    // Full. msvcr71 puts the terminator over the last character written, which is the byte
    // before the buffer when none was (it writes there: deusex-web's msvcrt_ms probe sees it);
    // msvcrt.dll clears the result, as Wine does (6.00 leaves it unterminated).
    if super::ms::ms71() {
        if out.pos == 0 {
            // Microsoft's msvcr71 does write here, outside the caller's buffer: logged so a byte
            // changed before a strftime buffer can be traced.
            log::warn!(
                "msvcrt strftime: nothing fit in {max} bytes at {str:#x}; msvcr71 writes its terminator at {:#x}, before the buffer",
                str.wrapping_sub(1)
            );
            crate::faked::faked!(
                kind: "differs",
                "msvcrt",
                "strftime (msvcr71): nothing fit, so the terminator goes in the byte before the buffer, as Microsoft's msvcr71 does"
            );
        }
        out.ctx
            .memory
            .write::<u8>(str.wrapping_add(out.pos).wrapping_sub(1), 0);
    } else if max != 0 {
        out.ctx.memory.write::<u8>(str, 0);
    }
    Some(0)
}

fn strftime_any(ctx: &mut Context, str: u32, max: u32, format: u32, tm: u32, td: u32) -> u32 {
    if super::ms::ms_crt() {
        if let Some(n) = strftime_ms(ctx, str, max, format, tm, td) {
            return n;
        }
    }
    super::strftime::strftime_impl(ctx, str, max, format, tm, td)
}

/// strftime: format `tm` by `format` in the C locale.
// provenance: wine-informed dlls/msvcrt/time.c strftime _Strftime
// Wine: dlls/msvcrt/time.c strftime (strftime_helper with no time data: the locale's); in
// msvcrt.dll and msvcr71 Microsoft's (tools/wineprobe/msvcrt_ms, issue 0735).
#[win32_derive::dllexport(cdecl)]
pub fn strftime(ctx: &mut Context, str: u32, max: u32, format: u32, tm: u32) -> u32 {
    strftime_any(ctx, str, max, format, tm, 0)
}

/// _Strftime: strftime with the names and patterns of `time_data` (the C locale's when NULL).
// provenance: wine-informed dlls/msvcrt/time.c strftime _Strftime
// Wine: dlls/msvcrt/time.c _Strftime (strftime_helper with time_data); in msvcrt.dll and
// msvcr71 Microsoft's (tools/wineprobe/msvcrt_ms, issue 0735).
#[win32_derive::dllexport(cdecl)]
pub fn _Strftime(
    ctx: &mut Context,
    str: u32,
    max: u32,
    format: u32,
    tm: u32,
    time_data: u32,
) -> u32 {
    strftime_any(ctx, str, max, format, tm, time_data)
}
