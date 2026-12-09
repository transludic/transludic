//! Batch 6: the C locale as msvcrt lays it out (_get_current_locale, _free_locale, threadlocinfo,
//! threadmbcinfo, the ___lc_* accessors, __pctype_func) and msvcr80's invalid-parameter handler.
//! Expected values are the lines deusex-web's tools/wineprobe/msvcrt_batch6.c printed under
//! Wine 12 (probes/msvcrt_batch6.wine.txt).

use runtime::Context;

use super::tests::{ctx, wine_in};
use super::*;
use crate::test_util::in_own_process;

const BATCH6: &str = include_str!("probes/msvcrt_batch6.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(BATCH6, line)
}

fn u32_at(ctx: &Context, a: u32) -> u32 {
    ctx.memory.read::<u32>(a)
}

fn cstr(ctx: &Context, a: u32) -> String {
    if a == 0 {
        return "(null)".into();
    }
    ctx.memory.read_cstr(a).iter().map(|&b| b as char).collect()
}

/// C's %#x: "0" for zero.
fn alt_hex(v: u32) -> String {
    if v == 0 {
        "0".into()
    } else {
        format!("{v:#x}")
    }
}

#[test]
fn c_locale_layout() {
    in_own_process(concat!(module_path!(), "::c_locale_layout"), || {
        let mut ctx = ctx();
        let l = _get_current_locale(&mut ctx);
        let li = u32_at(&ctx, l);
        let mb = u32_at(&ctx, l + 4);
        let (r0, m0) = (u32_at(&ctx, li), u32_at(&ctx, mb));
        let l2 = _get_current_locale(&mut ctx);
        let (r1, m1) = (u32_at(&ctx, li), u32_at(&ctx, mb));
        wine(&format!(
            "same locinfo {} same mbcinfo {} refcount+1 {} mbc refcount+1 {}",
            (u32_at(&ctx, l2) == li) as i32,
            (u32_at(&ctx, l2 + 4) == mb) as i32,
            (r1 == r0 + 1) as i32,
            (m1 == m0 + 1) as i32
        ));
        _free_locale(&mut ctx, l2);
        wine(&format!(
            "free_locale refcount-1 {} mbc {}",
            (u32_at(&ctx, li) == r0) as i32,
            (u32_at(&ctx, mb) == m0) as i32
        ));
        _free_locale(&mut ctx, 0);
        wine(&format!(
            "lc_codepage={} lc_collate_cp={} lc_clike={} mb_cur_max={}",
            u32_at(&ctx, li + 4),
            u32_at(&ctx, li + 8),
            u32_at(&ctx, li + 168),
            u32_at(&ctx, li + 172)
        ));
        for i in 0..6u32 {
            let id = li + 36 + 6 * i;
            let cat = li + 72 + 16 * i;
            wine(&format!(
                "lc_handle[{i}]={} lc_id[{i}]={},{},{} refs {} {}",
                u32_at(&ctx, li + 12 + 4 * i),
                ctx.memory.read::<u16>(id),
                ctx.memory.read::<u16>(id + 2),
                ctx.memory.read::<u16>(id + 4),
                (u32_at(&ctx, cat + 8) != 0) as i32,
                (u32_at(&ctx, cat + 12) != 0) as i32
            ));
            wine(&format!(
                "lc_category[{i}].locale={}",
                cstr(&ctx, u32_at(&ctx, cat))
            ));
        }
        let lconv = u32_at(&ctx, li + 188);
        wine(&format!(
            "lconv {} decimal_point={} thousands_sep=[{}] grouping=[{}] int_frac_digits={} n_sign_posn={}",
            (lconv != 0) as i32,
            cstr(&ctx, u32_at(&ctx, lconv)),
            cstr(&ctx, u32_at(&ctx, lconv + 4)),
            cstr(&ctx, u32_at(&ctx, lconv + 8)),
            ctx.memory.read::<u8>(lconv + 40),
            ctx.memory.read::<u8>(lconv + 47)
        ));
        wine(&format!(
            "lconv refcounts {} {} {} ctype1_refcount {}",
            (u32_at(&ctx, li + 176) != 0) as i32,
            (u32_at(&ctx, li + 180) != 0) as i32,
            (u32_at(&ctx, li + 184) != 0) as i32,
            (u32_at(&ctx, li + 192) != 0) as i32
        ));
        let pctype = u32_at(&ctx, li + 200);
        let ct = |c: u32| u32::from(ctx.memory.read::<u16>(pctype + 2 * c));
        wine(&format!(
            "ctype1 {} pctype==ctype1+1 0 ctype1[0]=0 pctype['A']={} pctype[' ']={} pctype[0xe9]={}",
            (u32_at(&ctx, li + 196) != 0) as i32,
            alt_hex(ct(65)),
            alt_hex(ct(32)),
            alt_hex(ct(0xe9))
        ));
        let (lmap, umap) = (u32_at(&ctx, li + 204), u32_at(&ctx, li + 208));
        let b = |a: u32| ctx.memory.read::<u8>(a);
        wine(&format!(
            "pclmap['A']={} pclmap[0xc0]={} pcumap['a']={} pcumap[0xe0]={}",
            b(lmap + 65),
            b(lmap + 0xc0),
            b(umap + 97),
            b(umap + 0xe0)
        ));
        let td = u32_at(&ctx, li + 212);
        wine(&format!(
            "time lcid={:#x} unk={} refcount={}",
            u32_at(&ctx, td + 172),
            u32_at(&ctx, td + 176),
            u32_at(&ctx, td + 180)
        ));
        for i in 0..43u32 {
            wine(&format!(
                "time str[{i}]={}",
                cstr(&ctx, u32_at(&ctx, td + 4 * i))
            ));
        }
        let w7 = u32_at(&ctx, td + 184 + 4 * 7);
        let wu = |i: u32| ctx.memory.read::<u16>(w7 + 2 * i);
        wine(&format!(
            "time wstr[7][0..2]={:04x} {:04x} {:04x}",
            wu(0),
            wu(1),
            wu(2)
        ));
        wine(&format!(
            "mbcinfo mbcodepage={} ismbcodepage={} mblcid={} mbulinfo0={} mbctype[0x82]={} mbcasemap['a']={}",
            u32_at(&ctx, mb + 4),
            u32_at(&ctx, mb + 8),
            u32_at(&ctx, mb + 12),
            ctx.memory.read::<u16>(mb + 16),
            alt_hex(u32::from(b(mb + 28 + 0x82))),
            b(mb + 285 + 97)
        ));
        let ctype: String = (0..257u32)
            .filter(|&i| b(mb + 28 + i) != 0)
            .map(|i| format!(" {i}={:x}", b(mb + 28 + i)))
            .collect();
        wine(&format!("mbctype:{ctype}"));
        let casemap: String = (0..256u32)
            .filter(|&i| b(mb + 285 + i) != 0)
            .map(|i| format!(" {i}={}", b(mb + 285 + i)))
            .collect();
        wine(&format!("mbcasemap:{casemap}"));
        wine(&format!(
            "___lc_codepage_func={} ___lc_collate_cp_func={}",
            ___lc_codepage_func(&mut ctx),
            ___lc_collate_cp_func(&mut ctx)
        ));
        wine(&format!(
            "___lc_handle_func==lc_handle {} __pctype_func==pctype {}",
            (___lc_handle_func(&mut ctx) == li + 12) as i32,
            (__pctype_func(&mut ctx) == pctype) as i32
        ));
        _free_locale(&mut ctx, l);
    });
}

#[test]
fn invalid_parameter_handler() {
    in_own_process(
        concat!(module_path!(), "::invalid_parameter_handler"),
        || {
            let mut ctx = ctx();
            // msvcrt.dll doesn't export it; msvcr90 does (Wine's msvcr*.spec).
            wine(&format!(
                "msvcrt _set_invalid_parameter_handler {}",
                (export_min_version("_set_invalid_parameter_handler") == 0) as i32
            ));
            assert!(export_min_version("_set_invalid_parameter_handler") <= 90);
            let h = 0x1234;
            let p = _set_invalid_parameter_handler(&mut ctx, h);
            let q = _set_invalid_parameter_handler(&mut ctx, h);
            let g = _get_invalid_parameter_handler(&mut ctx);
            wine(&format!(
                "_set_invalid_parameter_handler first={p:08X} again==iph {} get==iph {}",
                (q == h) as i32,
                (g == h) as i32
            ));
            let p = _set_invalid_parameter_handler(&mut ctx, 0);
            let g = _get_invalid_parameter_handler(&mut ctx);
            wine(&format!(
                "_set_invalid_parameter_handler(NULL) prev==iph {} get={g:08X}",
                (p == h) as i32
            ));
        },
    );
}
