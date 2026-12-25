// SPDX-License-Identifier: Apache-2.0
//! Unit tests for the pure-Rust in-memory CryptoAPI CSP: provider lifecycle, refcounting,
//! CryptGetProvParam, CryptGenRandom, and MD5 / SHA-1 / SHA-256 test vectors.

use super::*;
use crate::kernel32::last_error;

fn write_cstr(ctx: &mut Context, addr: u32, s: &str) {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

fn write_wstr(ctx: &mut Context, addr: u32, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

#[test]
fn md5_sha1_sha256_vectors() {
    // RFC 1321 MD5("abc"), FIPS 180-4 SHA-1("abc"), FIPS 180-4 SHA-256("abc").
    assert_eq!(
        md5_digest(b"abc"),
        [
            0x90, 0x01, 0x50, 0x98, 0x3c, 0xd2, 0x4f, 0xb0, 0xd6, 0x96, 0x3f, 0x7d, 0x28, 0xe1,
            0x7f, 0x72,
        ]
    );
    assert_eq!(
        md5_digest(b""),
        [
            0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04, 0xe9, 0x80, 0x09, 0x98, 0xec, 0xf8,
            0x42, 0x7e,
        ]
    );
    assert_eq!(
        sha1_digest(b"abc"),
        [
            0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50,
            0xc2, 0x6c, 0x9c, 0xd0, 0xd8, 0x9d,
        ]
    );
    assert_eq!(
        sha256_digest(b"abc"),
        [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ]
    );
}

#[test]
fn provider_hash_and_random_lifecycle() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::provider_hash_and_random_lifecycle"),
        run_provider_hash_and_random_lifecycle,
    );
}

fn run_provider_hash_and_random_lifecycle() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    let prov_ptr = 0x2000;
    let hash_ptr = 0x2010;
    let data_ptr = 0x2100;
    let out_ptr = 0x2200;
    let len_ptr = 0x2300;
    let name_ptr = 0x2400;

    // Acquire PROV_RSA_AES via W variant with CRYPT_VERIFYCONTEXT.
    write_wstr(&mut ctx, name_ptr, MS_ENH_RSA_AES_PROV);
    assert!(CryptAcquireContextW(
        &mut ctx,
        prov_ptr,
        0,
        name_ptr,
        PROV_RSA_AES,
        CRYPT_VERIFYCONTEXT
    ));
    let prov = ctx.memory.read::<u32>(prov_ptr);
    assert_ne!(prov, 0);
    assert_ne!(
        ctx.memory.read::<u32>(prov),
        0,
        "*(void **)hProv must be non-null"
    );

    // CryptContextAddRef + CryptReleaseContext refcounting.
    assert!(CryptContextAddRef(&mut ctx, prov, 0, 0));
    assert!(CryptReleaseContext(&mut ctx, prov, 0));

    // CryptGetProvParam(PP_PROVTYPE) and PP_KEYSET_SEC_DESCR sizing.
    ctx.memory.write::<u32>(len_ptr, 4);
    assert!(CryptGetProvParam(
        &mut ctx,
        prov,
        PP_PROVTYPE,
        out_ptr,
        len_ptr,
        0
    ));
    assert_eq!(ctx.memory.read::<u32>(out_ptr), PROV_RSA_AES);

    ctx.memory.write::<u32>(len_ptr, 0);
    assert!(CryptGetProvParam(
        &mut ctx,
        prov,
        PP_KEYSET_SEC_DESCR,
        0,
        len_ptr,
        1
    ));
    assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
    let sd_len = ctx.memory.read::<u32>(len_ptr);
    assert!(sd_len >= 20);
    assert!(CryptGetProvParam(
        &mut ctx,
        prov,
        PP_KEYSET_SEC_DESCR,
        out_ptr,
        len_ptr,
        1
    ));

    // CryptGenRandom produces non-zero, distinct draws.
    assert!(CryptGenRandom(&mut ctx, prov, 16, out_ptr));
    let r1 = ctx.memory.read::<[u8; 16]>(out_ptr);
    assert!(CryptGenRandom(&mut ctx, prov, 16, out_ptr));
    let r2 = ctx.memory.read::<[u8; 16]>(out_ptr);
    assert_ne!(r1, r2);

    // Multi-chunk SHA-1("abc") via CryptCreateHash / CryptHashData / CryptGetHashParam.
    assert!(CryptCreateHash(&mut ctx, prov, CALG_SHA1, 0, 0, hash_ptr));
    let h = ctx.memory.read::<u32>(hash_ptr);
    crate::guest::write_bytes(&mut ctx.memory, data_ptr, b"ab");
    assert!(CryptHashData(&mut ctx, h, data_ptr, 2, 0));
    crate::guest::write_bytes(&mut ctx.memory, data_ptr, b"c");
    assert!(CryptHashData(&mut ctx, h, data_ptr, 1, 0));

    ctx.memory.write::<u32>(len_ptr, 4);
    assert!(CryptGetHashParam(
        &mut ctx,
        h,
        HP_HASHSIZE,
        out_ptr,
        len_ptr,
        0
    ));
    assert_eq!(ctx.memory.read::<u32>(out_ptr), 20);

    ctx.memory.write::<u32>(len_ptr, 20);
    assert!(CryptGetHashParam(
        &mut ctx, h, HP_HASHVAL, out_ptr, len_ptr, 0
    ));
    assert_eq!(ctx.memory.read::<[u8; 20]>(out_ptr), sha1_digest(b"abc"));

    // Hashing after finalize fails with NTE_BAD_HASH_STATE.
    assert!(!CryptHashData(&mut ctx, h, data_ptr, 1, 0));
    assert_eq!(last_error(), NTE_BAD_HASH_STATE);

    assert!(CryptDestroyHash(&mut ctx, h));
    assert!(!CryptDestroyHash(&mut ctx, h));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

    // Nonzero dwFlags releases the provider AND returns FALSE + NTE_BAD_FLAGS.
    assert!(!CryptReleaseContext(&mut ctx, prov, 1));
    assert_eq!(last_error(), NTE_BAD_FLAGS);
    assert!(!CryptReleaseContext(&mut ctx, prov, 0));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
}

#[test]
fn container_create_open_delete() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::container_create_open_delete"),
        run_container_create_open_delete,
    );
}

fn run_container_create_open_delete() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    let prov_ptr = 0x2000;
    let c_ptr = 0x2100;
    let p_ptr = 0x2200;
    write_cstr(&mut ctx, c_ptr, "unit_test_container_a707");
    write_cstr(&mut ctx, p_ptr, MS_DEF_PROV);

    // Nonexistent container fails with NTE_BAD_KEYSET.
    assert!(!CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        0
    ));
    assert_eq!(last_error(), NTE_BAD_KEYSET);

    // CRYPT_NEWKEYSET creates it.
    assert!(CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_NEWKEYSET
    ));
    let h1 = ctx.memory.read::<u32>(prov_ptr);
    assert!(CryptReleaseContext(&mut ctx, h1, 0));

    // Re-opening succeeds; creating again fails with NTE_EXISTS.
    assert!(CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        0
    ));
    let h2 = ctx.memory.read::<u32>(prov_ptr);
    assert!(CryptReleaseContext(&mut ctx, h2, 0));
    assert!(!CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_NEWKEYSET
    ));
    assert_eq!(last_error(), NTE_EXISTS);

    // CRYPT_DELETEKEYSET deletes and zeroes *phProv.
    ctx.memory.write::<u32>(prov_ptr, 0xdead_beef);
    assert!(CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_DELETEKEYSET
    ));
    assert_eq!(ctx.memory.read::<u32>(prov_ptr), 0);
}
