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

    // L18: missing default container (szContainer == NULL) fails with NTE_BAD_KEYSET.
    assert!(!CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        0,
        p_ptr,
        PROV_RSA_FULL,
        0
    ));
    assert_eq!(last_error(), NTE_BAD_KEYSET);
    assert!(!CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        0,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_DELETEKEYSET
    ));
    assert_eq!(last_error(), NTE_BAD_KEYSET);

    // L25: Wine rsaenh flag checks (CRYPT_VERIFYCONTEXT + named container -> NTE_BAD_FLAGS;
    // CRYPT_NEWKEYSET | CRYPT_DELETEKEYSET -> NTE_BAD_FLAGS).
    assert!(!CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_VERIFYCONTEXT
    ));
    assert_eq!(last_error(), NTE_BAD_FLAGS);
    assert!(!CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_NEWKEYSET | CRYPT_DELETEKEYSET
    ));
    assert_eq!(last_error(), NTE_BAD_FLAGS);

    // L25: bad out pointer does not leak a provider or hash handle.
    let provs_before = with_state(|s| s.providers.len());
    assert!(!CryptAcquireContextA(
        &mut ctx,
        0xffff_f000,
        0,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_VERIFYCONTEXT
    ));
    assert_eq!(with_state(|s| s.providers.len()), provs_before);

    // Acquire verify context to test L11/L23/L25 on hash & random.
    assert!(CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        0,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_VERIFYCONTEXT
    ));
    let hprov = ctx.memory.read::<u32>(prov_ptr);

    // L25: CryptContextAddRef ignores pdwReserved and dwFlags (Wine advapi32/crypt.c).
    assert!(CryptContextAddRef(&mut ctx, hprov, 0x1234, 0x5678));
    assert!(CryptReleaseContext(&mut ctx, hprov, 0));

    // L25: CryptGenRandom with NULL/unmapped buffer returns FALSE + NTE_FAIL.
    assert!(!CryptGenRandom(&mut ctx, hprov, 16, 0));
    assert_eq!(last_error(), NTE_FAIL);
    assert!(!CryptGenRandom(&mut ctx, hprov, 16, 0xffff_f000));
    assert_eq!(last_error(), NTE_FAIL);

    // L25: bad phHash does not leak a hash handle.
    let hashes_before = with_state(|s| s.hashes.len());
    assert!(!CryptCreateHash(
        &mut ctx,
        hprov,
        CALG_MD5,
        0,
        0,
        0xffff_f000
    ));
    assert_eq!(with_state(|s| s.hashes.len()), hashes_before);

    // L23: unsupported hash alg & params log faked!.
    let hash_ptr = 0x2010;
    assert!(!CryptCreateHash(&mut ctx, hprov, 0x8001, 0, 0, hash_ptr)); // CALG_MD2
    assert_eq!(last_error(), NTE_BAD_ALGID);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, a, w, n)| *a == "advapi32" && w.contains("CryptCreateHash") && *n > 0)
    );

    // L11 + L25: streaming multi-chunk MD5/SHA1/SHA256 across 55/56/64/65-byte boundaries +
    // CRYPT_USERDATA (1) flag accepted.
    // RFC 1321 MD5("a" * 1000) / FIPS 180-4 SHA-256("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq").
    let msg56 = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    let sha256_msg56: [u8; 32] = [
        0x24, 0x8d, 0x6a, 0x61, 0xd2, 0x06, 0x38, 0xb8, 0xe5, 0xc0, 0x26, 0x93, 0x0c, 0x3e, 0x60,
        0x39, 0xa3, 0x3c, 0xe4, 0x59, 0x64, 0xff, 0x21, 0x67, 0xf6, 0xec, 0xed, 0xd4, 0x19, 0xdb,
        0x06, 0xc1,
    ];
    let sha1_msg56: [u8; 20] = [
        0x84, 0x98, 0x3e, 0x44, 0x1c, 0x3b, 0xd2, 0x6e, 0xba, 0xae, 0x4a, 0xa1, 0xf9, 0x51, 0x29,
        0xe5, 0xe5, 0x46, 0x70, 0xf1,
    ];
    let md5_msg56: [u8; 16] = [
        0x82, 0x15, 0xef, 0x07, 0x96, 0xa2, 0x0b, 0xca, 0xaa, 0xe1, 0x16, 0xd3, 0x87, 0x6c, 0x66,
        0x4a,
    ];
    let data_ptr = 0x2300;
    let out_ptr = 0x2400;
    let len_ptr = 0x2500;
    for (alg, expected) in [
        (CALG_MD5, md5_msg56.as_slice()),
        (CALG_SHA1, sha1_msg56.as_slice()),
        (CALG_SHA_256, sha256_msg56.as_slice()),
    ] {
        assert!(CryptCreateHash(&mut ctx, hprov, alg, 0, 0, hash_ptr));
        let hh = ctx.memory.read::<u32>(hash_ptr);
        for chunk in msg56.chunks(7) {
            crate::guest::write_bytes(&mut ctx.memory, data_ptr, chunk);
            assert!(CryptHashData(&mut ctx, hh, data_ptr, chunk.len() as u32, 1));
        }
        ctx.memory.write::<u32>(len_ptr, expected.len() as u32);
        assert!(CryptGetHashParam(
            &mut ctx, hh, HP_HASHVAL, out_ptr, len_ptr, 0
        ));
        let got = crate::guest::user_bytes(&ctx.memory, out_ptr, expected.len()).unwrap();
        assert_eq!(got, expected);
        assert!(CryptDestroyHash(&mut ctx, hh));
    }

    // Verify 1000-byte incremental streaming matches single-shot digest across all 3 algorithms.
    let big: Vec<u8> = (0..1000u32)
        .map(|i| (i.wrapping_mul(31) & 0xff) as u8)
        .collect();
    for (alg, expected) in [
        (CALG_MD5, md5_digest(&big).to_vec()),
        (CALG_SHA1, sha1_digest(&big).to_vec()),
        (CALG_SHA_256, sha256_digest(&big).to_vec()),
    ] {
        assert!(CryptCreateHash(&mut ctx, hprov, alg, 0, 0, hash_ptr));
        let hh = ctx.memory.read::<u32>(hash_ptr);
        for chunk in big.chunks(73) {
            crate::guest::write_bytes(&mut ctx.memory, data_ptr, chunk);
            assert!(CryptHashData(&mut ctx, hh, data_ptr, chunk.len() as u32, 0));
        }
        ctx.memory.write::<u32>(len_ptr, expected.len() as u32);
        assert!(CryptGetHashParam(
            &mut ctx, hh, HP_HASHVAL, out_ptr, len_ptr, 0
        ));
        let got = crate::guest::user_bytes(&ctx.memory, out_ptr, expected.len()).unwrap();
        assert_eq!(got, expected.as_slice());
        assert!(CryptDestroyHash(&mut ctx, hh));
    }

    assert!(CryptReleaseContext(&mut ctx, hprov, 0));

    // W11: default container uses the user name ("user") for PP_CONTAINER (not "").
    assert!(CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        0,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_NEWKEYSET
    ));
    let hdef = ctx.memory.read::<u32>(prov_ptr);
    ctx.memory.write::<u32>(len_ptr, 64);
    assert!(CryptGetProvParam(
        &mut ctx,
        hdef,
        PP_CONTAINER,
        out_ptr,
        len_ptr,
        0
    ));
    assert_eq!(ctx.memory.read_str(out_ptr), "user");

    // W11: CryptReleaseContext with nonzero flags returns TRUE while other refs remain,
    // and only fails with NTE_BAD_FLAGS on the final release.
    assert!(CryptContextAddRef(&mut ctx, hdef, 0, 0));
    assert!(CryptReleaseContext(&mut ctx, hdef, 1));
    assert!(!CryptReleaseContext(&mut ctx, hdef, 1));
    assert_eq!(last_error(), NTE_BAD_FLAGS);

    // W11: bad phProv must neither delete an existing container nor create a new one.
    assert!(!CryptAcquireContextA(
        &mut ctx,
        0xffff_f000,
        0,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_DELETEKEYSET
    ));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    // Default container still exists, so opening succeeds.
    assert!(CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        0,
        p_ptr,
        PROV_RSA_FULL,
        0
    ));
    let hdef2 = ctx.memory.read::<u32>(prov_ptr);
    assert!(CryptReleaseContext(&mut ctx, hdef2, 0));
    assert!(CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        0,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_DELETEKEYSET
    ));

    // Bad phProv on CRYPT_NEWKEYSET must not create the container.
    assert!(!CryptAcquireContextA(
        &mut ctx,
        0xffff_f000,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        CRYPT_NEWKEYSET
    ));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    assert!(!CryptAcquireContextA(
        &mut ctx,
        prov_ptr,
        c_ptr,
        p_ptr,
        PROV_RSA_FULL,
        0
    ));
    assert_eq!(last_error(), NTE_BAD_KEYSET);

    // W11: CryptHashData and CryptGetHashParam check hHash before dwFlags.
    assert!(!CryptHashData(&mut ctx, 0x1234_5678, data_ptr, 4, 0xdead));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    assert!(!CryptGetHashParam(
        &mut ctx,
        0x1234_5678,
        HP_HASHVAL,
        out_ptr,
        len_ptr,
        0xdead
    ));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
}
