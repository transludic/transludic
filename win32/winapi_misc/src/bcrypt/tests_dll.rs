// provenance: clean tools probe bcrypt15.c and its recorded runs, Microsoft's bcrypt pages
//! The probe bcrypt15.c again, over our functions, line by line against its recorded runs (32-bit
//! and 64-bit), and what the probe can't ask.
//!
//! Wine: comctl32/testdata/bcrypt15.wine.txt and bcrypt15.w64.wine.txt are those recordings.

use runtime::Context;

use super::*;
use crate::guest;
use crate::test_util::context_with;

const NAME: u32 = 0x1_0000;
const VALUE: u32 = 0x1_0100;
const OUT: u32 = 0x1_0200;
const RESULT: u32 = 0x1_0210;
const PROPERTY: u32 = 0x1_0300;
const MESSAGE: u32 = 0x1_0400;
const BIG: u32 = 0x1_0800;
const KEY: u32 = 0x1_1000;
const IV: u32 = 0x1_1040;
const PLAIN: u32 = 0x1_1080;
const CIPHER: u32 = 0x1_1100;
const BACK: u32 = 0x1_1200;
const TAG: u32 = 0x1_1300;
const AAD: u32 = 0x1_1320;
const NONCE: u32 = 0x1_1340;
const INFO: u32 = 0x1_1400;
const OBJECT: u32 = 0x1_2000;
const OBJECT2: u32 = 0x1_4000;
const LONG_KEY: u32 = 0x1_6000;
const SENTINEL: u64 = 0xaaaa_aaaa_5a5a_5a5a;

#[derive(Clone, Copy)]
enum Api {
    Open,
    Close,
    GetProperty,
    SetProperty,
    CreateHash,
    HashData,
    FinishHash,
    DestroyHash,
    DuplicateHash,
    GenerateKey,
    Encrypt,
    Decrypt,
    DestroyKey,
    DuplicateKey,
    Random,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn yes(condition: bool) -> u32 {
    u32::from(condition)
}

struct Probe {
    ctx: Context,
    /// The caller is 64-bit code, going through the `_win64` wrappers.
    wide: bool,
    lines: Vec<String>,
}

impl Probe {
    fn new(wide: bool) -> Probe {
        let mut probe = Probe {
            ctx: context_with(0x4_0000),
            wide,
            lines: Vec::new(),
        };
        #[cfg(feature = "x64")]
        {
            probe.ctx.cpu.long_mode = wide;
        }
        let key: Vec<u8> = (0..32u8)
            .map(|i| i.wrapping_mul(11).wrapping_add(1))
            .collect();
        probe.put(KEY, &key);
        let plain: Vec<u8> = (0..64u8).map(|i| i ^ 0x35).collect();
        probe.put(PLAIN, &plain);
        let big: Vec<u8> = (0..1000u32)
            .map(|i| i.wrapping_mul(7).wrapping_add(3) as u8)
            .collect();
        probe.put(BIG, &big);
        probe.put(MESSAGE, b"The quick brown fox jumps over the lazy dog\0");
        probe
    }

    fn say(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    fn put(&mut self, at: u32, bytes: &[u8]) {
        assert!(
            guest::write_user(&mut self.ctx.memory, at, bytes),
            "{at:#x}"
        );
    }

    fn get(&self, at: u32, len: u32) -> Vec<u8> {
        guest::user_bytes(&self.ctx.memory, at, len as usize)
            .unwrap_or_default()
            .to_vec()
    }

    fn dword_at(&self, at: u32) -> u32 {
        self.get(at, 4)
            .try_into()
            .map(u32::from_le_bytes)
            .unwrap_or_default()
    }

    fn wide_string(&mut self, at: u32, text: &str) -> u64 {
        let bytes = wide_bytes(text);
        self.put(at, &bytes);
        u64::from(at)
    }

    fn call(&mut self, api: Api, args: &[u64]) -> u32 {
        #[cfg(feature = "x64")]
        if self.wide {
            let wrapper: fn(&mut Context) -> runtime::Cont = match api {
                Api::Open => BCryptOpenAlgorithmProvider_win64,
                Api::Close => BCryptCloseAlgorithmProvider_win64,
                Api::GetProperty => BCryptGetProperty_win64,
                Api::SetProperty => BCryptSetProperty_win64,
                Api::CreateHash => BCryptCreateHash_win64,
                Api::HashData => BCryptHashData_win64,
                Api::FinishHash => BCryptFinishHash_win64,
                Api::DestroyHash => BCryptDestroyHash_win64,
                Api::DuplicateHash => BCryptDuplicateHash_win64,
                Api::GenerateKey => BCryptGenerateSymmetricKey_win64,
                Api::Encrypt => BCryptEncrypt_win64,
                Api::Decrypt => BCryptDecrypt_win64,
                Api::DestroyKey => BCryptDestroyKey_win64,
                Api::DuplicateKey => BCryptDuplicateKey_win64,
                Api::Random => BCryptGenRandom_win64,
            };
            return crate::test_util::call_win64(&mut self.ctx, wrapper, args) as u32;
        }
        let at = |i: usize| args.get(i).copied().unwrap_or_default();
        let n = |i: usize| at(i) as u32;
        let h = Uptr(at(0));
        let c = &mut self.ctx;
        match api {
            Api::Open => BCryptOpenAlgorithmProvider(c, n(0), n(1), n(2), n(3)),
            Api::Close => BCryptCloseAlgorithmProvider(c, h, n(1)),
            Api::GetProperty => BCryptGetProperty(c, h, n(1), n(2), n(3), n(4), n(5)),
            Api::SetProperty => BCryptSetProperty(c, h, n(1), n(2), n(3), n(4)),
            Api::CreateHash => BCryptCreateHash(c, h, n(1), n(2), n(3), n(4), n(5), n(6)),
            Api::HashData => BCryptHashData(c, h, n(1), n(2), n(3)),
            Api::FinishHash => BCryptFinishHash(c, h, n(1), n(2), n(3)),
            Api::DestroyHash => BCryptDestroyHash(c, h),
            Api::DuplicateHash => BCryptDuplicateHash(c, h, n(1), n(2), n(3), n(4)),
            Api::GenerateKey => {
                BCryptGenerateSymmetricKey(c, h, n(1), n(2), n(3), n(4), n(5), n(6))
            }
            Api::Encrypt => {
                BCryptEncrypt(c, h, n(1), n(2), n(3), n(4), n(5), n(6), n(7), n(8), n(9))
            }
            Api::Decrypt => {
                BCryptDecrypt(c, h, n(1), n(2), n(3), n(4), n(5), n(6), n(7), n(8), n(9))
            }
            Api::DestroyKey => BCryptDestroyKey(c, h),
            Api::DuplicateKey => BCryptDuplicateKey(c, h, n(1), n(2), n(3), n(4)),
            Api::Random => BCryptGenRandom(c, h, n(1), n(2), n(3)),
        }
    }

    /// A poisoned place for a handle.
    fn slot(&mut self) -> u64 {
        self.put(OUT, &SENTINEL.to_le_bytes());
        u64::from(OUT)
    }

    /// The handle the last call put into the slot, as the program reads it; None if it didn't.
    fn made(&self) -> Option<u64> {
        let all: [u8; 8] = self.get(OUT, 8).try_into().unwrap_or_default();
        let all = u64::from_le_bytes(all);
        if all == SENTINEL {
            return None;
        }
        if self.wide {
            assert_eq!(all >> 32, 0, "a 64-bit handle is 8 bytes");
            Some(all)
        } else {
            assert_eq!(all >> 32, SENTINEL >> 32, "a 32-bit handle is 4 bytes");
            Some(all & 0xffff_ffff)
        }
    }

    /// pcbResult holding `before`, with poison after it.
    fn result(&mut self, before: u32) -> u64 {
        self.put(RESULT, &before.to_le_bytes());
        self.put(RESULT + 4, &[0xaa; 4]);
        u64::from(RESULT)
    }

    fn size(&self) -> u32 {
        assert_eq!(self.get(RESULT + 4, 4), [0xaa; 4], "pcbResult is a ULONG");
        self.dword_at(RESULT)
    }

    fn open(&mut self, name: &str, provider: Option<&str>, flags: u64) -> (u32, Option<u64>) {
        let name = self.wide_string(NAME, name);
        let provider = provider.map_or(0, |p| self.wide_string(VALUE, p));
        let slot = self.slot();
        let status = self.call(Api::Open, &[slot, name, provider, flags]);
        (status, self.made())
    }

    /// `open` of a name that has to work.
    fn algorithm(&mut self, name: &str, flags: u64) -> u64 {
        let (status, handle) = self.open(name, None, flags);
        assert_eq!(status, 0, "{name}");
        handle.unwrap_or_default()
    }

    fn close(&mut self, handle: u64) -> u32 {
        self.call(Api::Close, &[handle, 0])
    }

    fn get_property(&mut self, handle: u64, name: &str, out: u32, len: u32, before: u32) -> u32 {
        let name = self.wide_string(NAME, name);
        let result = self.result(before);
        let args = [handle, name, out.into(), len.into(), result, 0];
        self.call(Api::GetProperty, &args)
    }

    /// The probe's prop().
    fn property(&mut self, what: &str, handle: u64, name: &str) {
        self.put(PROPERTY, &[0xcc; 256]);
        let status = self.get_property(handle, name, PROPERTY, 256, 7777);
        let size = self.size();
        let bytes = self.get(PROPERTY, 256);
        let line = format!("{what} {name}: {status:x}, size {size}");
        let written = if status == 0 { size.min(256) } else { 0 };
        assert!(
            bytes.iter().skip(written as usize).all(|&b| b == 0xcc),
            "{line}: written past the size"
        );
        let text = || {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes(c.try_into().unwrap_or_default()))
                .take_while(|&u| u != 0)
                .collect();
            String::from_utf16_lossy(&units)
        };
        let tail = match name {
            "ObjectLength" if status == 0 => " (figure of the implementation)".to_string(),
            "ProviderHandle" if status == 0 => " (a handle)".to_string(),
            "AlgorithmName" | "ChainingMode" if status == 0 => format!(" \"{}\"", text()),
            _ => {
                let shown = written.min(64) as usize;
                format!(" {}", hex(bytes.get(..shown).unwrap_or_default()))
            }
        };
        self.say(line + &tail);
    }

    fn create(&mut self, algorithm: u64, secret: u32, len: u64, flags: u64) -> (u32, Option<u64>) {
        let slot = self.slot();
        let args = [algorithm, slot, 0, 0, secret.into(), len, flags];
        let status = self.call(Api::CreateHash, &args);
        (status, self.made())
    }

    fn hash_data(&mut self, hash: u64, at: u32, len: u32) -> u32 {
        self.call(Api::HashData, &[hash, at.into(), len.into(), 0])
    }

    fn finish(&mut self, hash: u64, out: u32, len: u32, flags: u64) -> u32 {
        self.call(Api::FinishHash, &[hash, out.into(), len.into(), flags])
    }

    fn destroy(&mut self, hash: u64) -> u32 {
        self.call(Api::DestroyHash, &[hash])
    }

    fn duplicate(&mut self, hash: u64, object: u32, len: u32) -> (u32, Option<u64>) {
        let slot = self.slot();
        let args = [hash, slot, object.into(), len.into(), 0];
        let status = self.call(Api::DuplicateHash, &args);
        (status, self.made())
    }

    fn key(&mut self, algorithm: u64, secret: u32, len: u32) -> (u32, Option<u64>) {
        let slot = self.slot();
        let args = [algorithm, slot, 0, 0, secret.into(), len.into(), 0];
        let status = self.call(Api::GenerateKey, &args);
        (status, self.made())
    }

    /// Encrypt or Decrypt; `iv`: (address, length).
    #[allow(clippy::too_many_arguments)]
    fn crypt(
        &mut self,
        api: Api,
        key: u64,
        input: u32,
        len: u32,
        info: u32,
        iv: (u32, u32),
        out: u32,
        out_len: u32,
        flags: u32,
    ) -> (u32, u32) {
        let result = self.result(7777);
        let args = [
            key,
            input.into(),
            len.into(),
            info.into(),
            iv.0.into(),
            iv.1.into(),
            out.into(),
            out_len.into(),
            result,
            flags.into(),
        ];
        let status = self.call(api, &args);
        (status, self.size())
    }

    fn set_property(&mut self, handle: u64, name: &str, value: u32, len: u32) -> u32 {
        let name = self.wide_string(NAME, name);
        self.call(
            Api::SetProperty,
            &[handle, name, value.into(), len.into(), 0],
        )
    }

    fn set_mode(&mut self, handle: u64, mode: &str) -> u32 {
        self.wide_string(VALUE, mode);
        let len = wide_bytes(mode).len() as u32;
        self.set_property(handle, "ChainingMode", VALUE, len)
    }

    fn random(&mut self, algorithm: u64, buffer: u32, len: u32, flags: u32) -> u32 {
        let args = [algorithm, buffer.into(), len.into(), flags.into()];
        self.call(Api::Random, &args)
    }

    fn providers(&mut self) {
        const NAMES: [&str; 15] = [
            "MD2",
            "MD4",
            "MD5",
            "SHA1",
            "SHA256",
            "SHA384",
            "SHA512",
            "AES",
            "RNG",
            "RSA",
            "ECDSA_P256",
            "3DES",
            "RC4",
            "aes",
            "Nosuch",
        ];
        const PROPERTIES: [&str; 14] = [
            "AlgorithmName",
            "ObjectLength",
            "HashDigestLength",
            "HashBlockLength",
            "BlockLength",
            "ChainingMode",
            "KeyLengths",
            "AuthTagLength",
            "ProviderHandle",
            "BlockSizeList",
            "KeyLength",
            "KeyStrength",
            "IV",
            "Nosuch",
        ];
        let state = |made: Option<u64>| match made {
            None => "untouched",
            Some(0) => "NULL",
            Some(_) => "set",
        };
        for name in NAMES {
            let (status, handle) = self.open(name, None, 0);
            self.say(format!("open {name}: {status:x}, handle {}", state(handle)));
            if status != 0 {
                continue;
            }
            let handle = handle.unwrap_or_default();
            for property in PROPERTIES {
                self.property(&format!("  {name}"), handle, property);
            }
            let status = self.close(handle);
            self.say(format!("  close: {status:x}"));
        }
        for flags in [0u64, 1, 2, 4, 8, 0x20, 0x80] {
            for name in ["SHA1", "AES"] {
                let (status, handle) = self.open(name, None, flags);
                self.say(format!(
                    "open {name} flags {flags:x}: {status:x}, set {}",
                    yes(handle.is_some())
                ));
                if status == 0 {
                    self.close(handle.unwrap_or_default());
                }
            }
        }
        let sha1 = self.wide_string(NAME, "SHA1");
        let status = self.call(Api::Open, &[0, sha1, 0, 0]);
        self.say(format!("open NULL result: {status:x}"));
        let slot = self.slot();
        let status = self.call(Api::Open, &[slot, 0, 0, 0]);
        self.say(format!("open NULL name: {status:x}"));
        let (status, _) = self.open("SHA1", Some("Microsoft Primitive Provider"), 0);
        self.say(format!("open Microsoft Primitive Provider: {status:x}"));
        let (status, _) = self.open("SHA1", Some("Nosuch Provider"), 0);
        self.say(format!("open other provider: {status:x}"));
        let status = self.close(0);
        self.say(format!("close NULL: {status:x}"));
    }

    fn hashes(&mut self) {
        const NAMES: [&str; 7] = ["MD2", "MD4", "MD5", "SHA1", "SHA256", "SHA384", "SHA512"];
        const LENGTHS: [u32; 15] = [
            0, 1, 55, 56, 63, 64, 65, 111, 112, 119, 120, 127, 128, 129, 1000,
        ];
        self.put(VALUE, b"key");
        for name in NAMES {
            for hmac in 0..2u32 {
                let (status, a) = self.open(name, None, if hmac != 0 { 8 } else { 0 });
                if status != 0 {
                    self.say(format!("{name} hmac {hmac}: open {status:x}"));
                    continue;
                }
                let a = a.unwrap_or_default();
                self.get_property(a, "HashDigestLength", PROPERTY, 4, 0);
                let digest = self.dword_at(PROPERTY);
                let (secret, secret_len) = if hmac != 0 { (VALUE, 3u64) } else { (0, 0) };
                for len in LENGTHS {
                    self.put(VALUE, b"key");
                    let (status, h) = self.create(a, secret, secret_len, 0);
                    if status != 0 {
                        self.say(format!("create {status:x}"));
                        break;
                    }
                    let h = h.unwrap_or_default();
                    if len > 10 {
                        self.hash_data(h, BIG, 10);
                        self.hash_data(h, BIG + 10, len.saturating_sub(10));
                    } else {
                        self.hash_data(h, BIG, len);
                    }
                    let status = self.finish(h, OBJECT2, digest, 0);
                    let out = hex(&self.get(OBJECT2, digest));
                    self.say(format!("{name} hmac {hmac}, {len} bytes: {status:x} {out}"));
                    self.destroy(h);
                }
                self.put(VALUE, b"key");
                let (status, h) = self.create(a, secret, secret_len, 0);
                if status != 0 {
                    self.close(a);
                    continue;
                }
                let h = h.unwrap_or_default();
                self.hash_data(h, MESSAGE, 20);
                let (status, h2) = self.duplicate(h, 0, 0);
                self.say(format!(
                    "  duplicate: {status:x}, set {}",
                    yes(h2.is_some())
                ));
                self.hash_data(h, MESSAGE + 20, 23);
                let status = self.finish(h, OBJECT2, digest, 0);
                let out = hex(&self.get(OBJECT2, digest));
                self.say(format!("  whole: {status:x} {out}"));
                let status = h2.map_or(u32::MAX, |h2| self.finish(h2, OBJECT2, digest, 0));
                let out = hex(&self.get(OBJECT2, digest));
                self.say(format!("  duplicate's 20 bytes: {status:x} {out}"));
                self.destroy(h);
                if let Some(h2) = h2 {
                    self.destroy(h2);
                }
                self.close(a);
            }
        }
        self.hash_edges();
    }

    fn hash_edges(&mut self) {
        let a = self.algorithm("SHA256", 0);
        let m = self.algorithm("SHA256", 8);
        self.get_property(a, "ObjectLength", PROPERTY, 4, 0);
        let ol = self.dword_at(PROPERTY);
        assert!((1..=8192).contains(&ol), "{ol}");
        self.put(OBJECT, &[0xcc; 8192]);
        let slot = self.slot();
        let args = [a, slot, OBJECT.into(), ol.into(), 0, 0, 0];
        let status = self.call(Api::CreateHash, &args);
        let h = self.made();
        let inside = yes(h == Some(u64::from(OBJECT)));
        let after = yes(self.get(OBJECT.saturating_add(ol), 1) == [0xcc]);
        self.say(format!(
            "own object, full length: {status:x}, handle in the object {inside}, byte after untouched {after}"
        ));
        if status == 0 {
            let h = h.unwrap_or_default();
            let (status, h2) = self.duplicate(h, OBJECT2, ol);
            let inside = yes(h2 == Some(u64::from(OBJECT2)));
            self.say(format!(
                "  duplicate into an object: {status:x}, handle in it {inside}"
            ));
            if status == 0 {
                self.destroy(h2.unwrap_or_default());
            }
            let (status, h2) = self.duplicate(h, OBJECT2, ol.saturating_sub(1));
            self.say(format!("  duplicate, object one short: {status:x}"));
            if status == 0 {
                self.destroy(h2.unwrap_or_default());
            }
            let status = self.hash_data(h, 0, 0);
            self.say(format!("  data NULL, 0: {status:x}"));
            for property in [
                "HashDigestLength",
                "AlgorithmName",
                "ObjectLength",
                "HashBlockLength",
            ] {
                self.property("  hash", h, property);
            }
            for len in [31, 33] {
                let status = self.finish(h, OBJECT2, len, 0);
                self.say(format!("  finish {len} bytes: {status:x}"));
            }
            let status = self.finish(h, OBJECT2, 32, 1);
            self.say(format!("  finish flags 1: {status:x}"));
            let status = self.destroy(h);
            self.say(format!("  destroy: {status:x}"));
        }
        let slot = self.slot();
        let short = ol.saturating_sub(1);
        let args = [a, slot, OBJECT.into(), short.into(), 0, 0, 0];
        let status = self.call(Api::CreateHash, &args);
        let h = self.made();
        self.say(format!(
            "own object, one short: {status:x}, set {}",
            yes(h.is_some())
        ));
        if status == 0 {
            self.destroy(h.unwrap_or_default());
        }
        let slot = self.slot();
        let status = self.call(Api::CreateHash, &[a, slot, 0, ol.into(), 0, 0, 0]);
        self.say(format!("NULL object with a length: {status:x}"));
        if status == 0 {
            let h = self.made().unwrap_or_default();
            self.destroy(h);
        }
        self.put(VALUE, b"key");
        let (status, h) = self.create(a, VALUE, 3, 0);
        self.say(format!("secret without the HMAC flag: {status:x}"));
        if status == 0 {
            self.destroy(h.unwrap_or_default());
        }
        let (status, h) = self.create(m, 0, 0, 0);
        self.say(format!("HMAC without a secret: {status:x}"));
        if status == 0 {
            let h = h.unwrap_or_default();
            let status = self.finish(h, OBJECT2, 32, 0);
            let out = hex(&self.get(OBJECT2, 32));
            self.say(format!("  finish: {status:x} {out}"));
            self.destroy(h);
        }
        self.put(LONG_KEY, &[0x61; 200]);
        for len in [64u64, 65] {
            let (_, h) = self.create(m, LONG_KEY, len, 0);
            let h = h.unwrap_or_default();
            self.finish(h, OBJECT2, 32, 0);
            let out = hex(&self.get(OBJECT2, 32));
            self.say(format!("HMAC, {len} byte secret: {out}"));
            self.destroy(h);
        }
        let (status, h) = self.create(a, 0, 0, 0x20);
        self.say(format!("reusable: {status:x}"));
        if status == 0 {
            let h = h.unwrap_or_default();
            self.put(VALUE, b"abc");
            for round in 0..2 {
                self.hash_data(h, VALUE, 3);
                let status = self.finish(h, OBJECT2, 32, 0);
                let out = hex(&self.get(OBJECT2, 32));
                self.say(format!("  round {round}: {status:x} {out}"));
            }
            self.destroy(h);
        }
        let (status, _) = self.create(a, 0, 0, 1);
        self.say(format!("create flags 1: {status:x}"));
        let (status, _) = self.create(0, 0, 0, 0);
        self.say(format!("create NULL algorithm: {status:x}"));
        let status = self.call(Api::CreateHash, &[a, 0, 0, 0, 0, 0, 0]);
        self.say(format!("create NULL result: {status:x}"));
        let status = self.hash_data(0, OBJECT, 1);
        self.say(format!("data NULL handle: {status:x}"));
        let status = self.finish(0, OBJECT, 32, 0);
        self.say(format!("finish NULL handle: {status:x}"));
        let status = self.destroy(0);
        self.say(format!("destroy NULL: {status:x}"));
        let (status, _) = self.duplicate(0, 0, 0);
        self.say(format!("duplicate NULL: {status:x}"));

        let status = self.get_property(a, "HashDigestLength", 0, 0, 7777);
        let size = self.size();
        self.say(format!("property, NULL buffer: {status:x}, size {size}"));
        let status = self.get_property(a, "HashDigestLength", OBJECT, 3, 7777);
        let size = self.size();
        self.say(format!("property, 3 bytes: {status:x}, size {size}"));
        let name = self.wide_string(NAME, "HashDigestLength");
        let status = self.call(Api::GetProperty, &[a, name, OBJECT.into(), 4, 0, 0]);
        self.say(format!("property, NULL size: {status:x}"));
        let result = self.result(7777);
        let status = self.call(Api::GetProperty, &[a, name, OBJECT.into(), 4, result, 1]);
        self.say(format!("property, flags 1: {status:x}"));
        let status = self.call(Api::GetProperty, &[0, name, OBJECT.into(), 4, result, 0]);
        self.say(format!("property, NULL handle: {status:x}"));
        let status = self.call(Api::GetProperty, &[a, 0, OBJECT.into(), 4, result, 0]);
        self.say(format!("property, NULL name: {status:x}"));
        let (status, _) = self.key(a, OBJECT, 16);
        self.say(format!("symmetric key of SHA256: {status:x}"));
        self.close(a);
        self.close(m);
    }

    fn fresh_iv(&mut self) {
        let iv: Vec<u8> = (0..16u8).map(|i| 0xf0u8.wrapping_add(i)).collect();
        self.put(IV, &iv);
    }

    /// The probe's crypt1().
    #[allow(clippy::too_many_arguments)]
    fn round_trip(
        &mut self,
        what: &str,
        algorithm: u64,
        key_len: u32,
        use_iv: bool,
        len: u32,
        out_len: u32,
        flags: u32,
    ) {
        self.fresh_iv();
        self.put(CIPHER, &[0xcc; 96]);
        self.put(BACK, &[0xcc; 96]);
        let (status, k) = self.key(algorithm, KEY, key_len);
        if status != 0 {
            self.say(format!("{what} key {key_len}: {status:x}"));
            return;
        }
        let k = k.unwrap_or_default();
        let iv = if use_iv { (IV, 16) } else { (0, 0) };
        let (status, n) = self.crypt(Api::Encrypt, k, PLAIN, len, 0, iv, 0, 0, flags);
        self.say(format!(
            "{what} key {key_len} iv {}, {len} bytes, flags {flags:x}: size query {status:x}, {n}",
            yes(use_iv)
        ));
        let (status, n) = self.crypt(Api::Encrypt, k, PLAIN, len, 0, iv, CIPHER, out_len, flags);
        let out = hex(&self.get(CIPHER, if status == 0 { n } else { 0 }));
        self.say(format!("  encrypt into {out_len}: {status:x}, {n} {out}"));
        if use_iv {
            let now = hex(&self.get(IV, 16));
            self.say(format!("  iv after: {now}"));
        }
        if status == 0 {
            let slot = self.slot();
            self.call(Api::DuplicateKey, &[k, slot, 0, 0, 0]);
            let k2 = self.made();
            self.fresh_iv();
            let with = k2.unwrap_or(k);
            let (status, m) = self.crypt(Api::Decrypt, with, CIPHER, n, 0, iv, BACK, 96, flags);
            let out = hex(&self.get(BACK, if status == 0 { m } else { 0 }));
            self.say(format!("  decrypt with a duplicate: {status:x}, {m} {out}"));
            if let Some(k2) = k2 {
                self.call(Api::DestroyKey, &[k2]);
            }
        }
        self.call(Api::DestroyKey, &[k]);
    }

    fn ciphers(&mut self) {
        const MODES: [&str; 7] = [
            "ChainingModeCBC",
            "ChainingModeECB",
            "ChainingModeCFB",
            "ChainingModeGCM",
            "ChainingModeN/A",
            "ChainingModeCCM",
            "Nosuch",
        ];
        for (m, mode) in MODES.into_iter().enumerate() {
            let a = self.algorithm("AES", 0);
            let status = self.set_mode(a, mode);
            self.say(format!("set {mode}: {status:x}"));
            for property in ["ChainingMode", "BlockLength", "AuthTagLength"] {
                self.property("  after", a, property);
            }
            if status == 0 && m < 3 {
                let w = mode.strip_prefix("ChainingMode").unwrap_or_default();
                for key_len in [16, 24, 32] {
                    self.round_trip(w, a, key_len, true, 32, 96, 0);
                }
                for (use_iv, len, out_len, flags) in [
                    (false, 16, 96, 0),
                    (true, 0, 96, 0),
                    (true, 15, 96, 0),
                    (true, 15, 96, 1),
                    (true, 16, 96, 1),
                    (true, 0, 96, 1),
                    (true, 32, 31, 0),
                    (true, 17, 31, 1),
                ] {
                    self.round_trip(w, a, 16, use_iv, len, out_len, flags);
                }
            }
            if m == 0 {
                self.key_edges(a);
            }
            if m == 3 && status == 0 {
                self.gcm(a);
            }
            self.close(a);
        }
        let size = if self.wide { 88 } else { 64 };
        self.say(format!(
            "sizeof BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {size}"
        ));
        let a = self.algorithm("AES", 0);
        let status = self.set_property(a, "BlockLength", RESULT, 4);
        self.say(format!("set BlockLength: {status:x}"));
        let status = self.set_property(a, "Nosuch", RESULT, 4);
        self.say(format!("set Nosuch: {status:x}"));
        let status = self.set_property(0, "ChainingMode", RESULT, 4);
        self.say(format!("set NULL handle: {status:x}"));
        let (status, _) = self.key(0, KEY, 16);
        self.say(format!("key NULL algorithm: {status:x}"));
        let status = self.call(Api::DestroyKey, &[0]);
        self.say(format!("destroy NULL key: {status:x}"));
        let slot = self.slot();
        let status = self.call(Api::DuplicateKey, &[0, slot, 0, 0, 0]);
        self.say(format!("duplicate NULL key: {status:x}"));
        let (status, _) = self.create(a, 0, 0, 0);
        self.say(format!("hash of AES: {status:x}"));
        self.close(a);
    }

    fn key_edges(&mut self, a: u64) {
        for len in [0, 8, 15, 17, 31, 33] {
            let (status, k) = self.key(a, KEY, len);
            self.say(format!(
                "AES key of {len} bytes: {status:x}, set {}",
                yes(k.is_some())
            ));
            if status == 0 {
                self.call(Api::DestroyKey, &[k.unwrap_or_default()]);
            }
        }
        let (_, k) = self.key(a, KEY, 16);
        let k = k.unwrap_or_default();
        for property in [
            "KeyLength",
            "ChainingMode",
            "BlockLength",
            "KeyStrength",
            "AlgorithmName",
            "ObjectLength",
        ] {
            self.property("AES key", k, property);
        }
        let iv = (IV, 16);
        let e = Api::Encrypt;
        let d = Api::Decrypt;
        self.fresh_iv();
        let (status, _) = self.crypt(e, k, PLAIN, 16, 0, iv, CIPHER, 32, 0);
        let out = hex(&self.get(CIPHER, 16));
        self.say(format!("two calls, first: {status:x} {out}"));
        let (status, _) = self.crypt(e, k, PLAIN + 16, 16, 0, iv, CIPHER, 32, 0);
        let out = hex(&self.get(CIPHER, 16));
        self.say(format!(
            "two calls, second with the returned iv: {status:x} {out}"
        ));
        self.fresh_iv();
        let (status, _) = self.crypt(e, k, PLAIN, 16, 0, (IV, 15), CIPHER, 32, 0);
        self.say(format!("iv of 15 bytes: {status:x}"));
        let (status, _) = self.crypt(e, 0, PLAIN, 16, 0, iv, CIPHER, 32, 0);
        self.say(format!("NULL key: {status:x}"));
        let (status, _) = self.crypt(e, k, PLAIN, 16, 0, iv, CIPHER, 32, 0x80);
        self.say(format!("flags 80: {status:x}"));
        self.fresh_iv();
        let plain = self.get(PLAIN, 32);
        self.put(CIPHER, &plain);
        let (status, _) = self.crypt(e, k, CIPHER, 32, 0, iv, CIPHER, 32, 0);
        let out = hex(&self.get(CIPHER, 32));
        self.say(format!("in place: {status:x} {out}"));
        self.fresh_iv();
        let (status, _) = self.crypt(d, k, CIPHER, 32, 0, iv, CIPHER, 32, 0);
        let out = hex(&self.get(CIPHER, 32));
        self.say(format!("back in place: {status:x} {out}"));
        self.fresh_iv();
        self.put(CIPHER, &[0x11; 32]);
        let (status, r) = self.crypt(d, k, CIPHER, 32, 0, iv, OBJECT, 64, 1);
        self.say(format!("decrypt with bad padding: {status:x}, {r}"));
        let (status, r) = self.crypt(d, k, CIPHER, 32, 0, iv, 0, 0, 1);
        self.say(format!("decrypt size query with padding: {status:x}, {r}"));
        let (status, r) = self.crypt(d, k, CIPHER, 17, 0, iv, OBJECT, 64, 0);
        self.say(format!("decrypt 17 bytes: {status:x}, {r}"));
        self.wide_string(VALUE, "ChainingModeECB");
        let status = self.set_property(k, "ChainingMode", VALUE, 32);
        self.say(format!("set the key's mode to ECB: {status:x}"));
        self.property("  key", k, "ChainingMode");
        let status = self.call(Api::DestroyKey, &[k]);
        self.say(format!("destroy key: {status:x}"));
    }

    /// BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO at INFO, in the caller's layout.
    #[allow(clippy::too_many_arguments)]
    fn info(&mut self, size: Option<u32>, nonce_len: u32, aad_len: u32, tag_len: u32) {
        let full = if self.wide { 88 } else { 64 };
        let pointer = if self.wide { 8 } else { 4 };
        self.put(INFO, &[0; 88]);
        self.put(INFO, &size.unwrap_or(full).to_le_bytes());
        self.put(INFO + 4, &1u32.to_le_bytes());
        // Pointer and length pairs: nonce, additional data, tag.
        let mut at = INFO + 8;
        for (address, len) in [(NONCE, nonce_len), (AAD, aad_len), (TAG, tag_len)] {
            self.put(at, &address.to_le_bytes());
            self.put(at.saturating_add(pointer), &len.to_le_bytes());
            at = at.saturating_add(pointer.saturating_mul(2));
        }
    }

    fn gcm(&mut self, a: u64) {
        self.put(AAD, &[0xaa; 20]);
        self.put(NONCE, &[0x42; 12]);
        let (_, k) = self.key(a, KEY, 16);
        let k = k.unwrap_or_default();
        let (e, d, none) = (Api::Encrypt, Api::Decrypt, (0, 0));
        for len in [0, 1, 16, 33] {
            self.put(TAG, &[0xcc; 16]);
            self.info(None, 12, if len != 0 { 20 } else { 0 }, 16);
            let (status, r) = self.crypt(e, k, PLAIN, len, INFO, none, CIPHER, 64, 0);
            let out = hex(&self.get(CIPHER, if status == 0 { len } else { 0 }));
            self.say(format!("GCM {len} bytes: {status:x}, {r} {out}"));
            let tag = hex(&self.get(TAG, 16));
            self.say(format!("  tag {tag}"));
            let (status, r) = self.crypt(d, k, CIPHER, len, INFO, none, BACK, 64, 0);
            let out = hex(&self.get(BACK, if status == 0 { len } else { 0 }));
            self.say(format!("  decrypt: {status:x}, {r} {out}"));
            let mut tag = self.get(TAG, 16);
            if let Some(first) = tag.first_mut() {
                *first ^= 1;
            }
            self.put(TAG, &tag);
            self.put(BACK, &[0xcc; 64]);
            let (status, r) = self.crypt(d, k, CIPHER, len, INFO, none, BACK, 64, 0);
            let untouched = yes(self.get(BACK, 1) == [0xcc]);
            self.say(format!(
                "  wrong tag: {status:x}, {r}, output untouched {untouched}"
            ));
        }
        let (status, _) = self.crypt(e, k, PLAIN, 16, 0, none, CIPHER, 64, 0);
        self.say(format!("GCM without info: {status:x}"));
        self.info(None, 12, 0, 11);
        let (status, _) = self.crypt(e, k, PLAIN, 16, INFO, none, CIPHER, 64, 0);
        self.say(format!("GCM tag of 11: {status:x}"));
        self.info(None, 12, 0, 12);
        self.put(TAG, &[0xcc; 16]);
        let (status, _) = self.crypt(e, k, PLAIN, 16, INFO, none, CIPHER, 64, 0);
        let tag = hex(&self.get(TAG, 16));
        self.say(format!("GCM tag of 12: {status:x} {tag}"));
        self.info(None, 8, 0, 16);
        let (status, _) = self.crypt(e, k, PLAIN, 16, INFO, none, CIPHER, 64, 0);
        self.say(format!("GCM nonce of 8: {status:x}"));
        self.info(Some(4), 12, 0, 16);
        let (status, _) = self.crypt(e, k, PLAIN, 16, INFO, none, CIPHER, 64, 0);
        self.say(format!("GCM cbSize 4: {status:x}"));
        self.call(Api::DestroyKey, &[k]);
    }

    fn randoms(&mut self) {
        self.put(BACK, &[0; 32]);
        let status = self.random(0, BACK, 32, 2);
        let zeros = self.get(BACK, 32).iter().filter(|&&b| b == 0).count();
        self.say(format!(
            "random, system: {status:x}, mostly set {}",
            yes(zeros < 8)
        ));
        let status = self.random(0, BACK, 32, 0);
        self.say(format!("random, NULL handle without the flag: {status:x}"));
        let a = self.algorithm("RNG", 0);
        let status = self.random(a, BACK, 32, 0);
        self.say(format!("random, RNG: {status:x}"));
        let status = self.random(a, BACK, 32, 1);
        self.say(format!("random, RNG, flag 1: {status:x}"));
        let status = self.random(a, BACK, 32, 2);
        self.say(format!("random, RNG and system flag: {status:x}"));
        let status = self.random(a, 0, 32, 0);
        self.say(format!("random, NULL buffer: {status:x}"));
        let status = self.random(a, BACK, 0, 0);
        self.say(format!("random, 0 bytes: {status:x}"));
        self.close(a);
        let a = self.algorithm("SHA1", 0);
        let status = self.random(a, BACK, 32, 0);
        self.say(format!("random, SHA1's handle: {status:x}"));
        self.close(a);
    }

    fn run(wide: bool) -> Vec<String> {
        let mut probe = Probe::new(wide);
        probe.say("== providers");
        probe.providers();
        probe.say("== hashes");
        probe.hashes();
        probe.say("== ciphers");
        probe.ciphers();
        probe.say("== random");
        probe.randoms();
        probe.say("done");
        probe.lines
    }
}

/// The names the recording's implementation opens and ours doesn't: 3DES, RC4, RSA and ECDSA are
/// not implemented, so their open rows are STATUS_NOT_FOUND and their property and close rows
/// are left out.
const NOT_IMPLEMENTED: [&str; 4] = ["RSA", "ECDSA_P256", "3DES", "RC4"];

/// A recorded row we answer differently on purpose: the row before it (where the row's own text
/// is not enough to find it), the row, what ours prints for it, and why.
struct Differs {
    /// Entries with one are for CFB's rows only: CBC records the same text.
    after: Option<&'static str>,
    row: &'static str,
    ours: &'static [&'static str],
    why: &'static str,
}

const fn differs(row: &'static str, ours: &'static [&'static str], why: &'static str) -> Differs {
    Differs {
        after: None,
        row,
        ours,
        why,
    }
}

const NOT_FOUND_DOCUMENTED: &str = "BCryptOpenAlgorithmProvider documents STATUS_NOT_FOUND";
const BAD_FLAGS: &str = "BCryptOpenAlgorithmProvider documents STATUS_NOT_SUPPORTED for a flag";
const DISPATCH: &str = "BCRYPT_PROV_DISPATCH is a documented flag";
const BY_DOCUMENT: &str = "a documented status instead of STATUS_NOT_IMPLEMENTED";
const OBJECT_SHORT: &str = "pbHashObject's documentation: STATUS_BUFFER_TOO_SMALL";
const CFB8: &str = "the message block length of CFB is 1 (BCRYPT_MESSAGE_BLOCK_LENGTH), so \
                    15 bytes are whole blocks; Wine's test expects so of Windows";
const EMPTY_GCM: &str = "BCryptDecrypt's documentation: a call without data is authenticated";

/// A property the object doesn't have: BCryptGetProperty's documented status instead of
/// STATUS_NOT_IMPLEMENTED.
const NO_PROPERTY: &str = "BCryptGetProperty documents STATUS_NOT_SUPPORTED";

const DIFFERS: &[Differs] = &[
    differs(
        "  MD2 BlockLength: c0000002, size 7777 ",
        &["  MD2 BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 ChainingMode: c0000002, size 7777 ",
        &["  MD2 ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 KeyLengths: c0000002, size 7777 ",
        &["  MD2 KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 AuthTagLength: c0000002, size 7777 ",
        &["  MD2 AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 ProviderHandle: c0000002, size 7777 ",
        &["  MD2 ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 BlockSizeList: c0000002, size 7777 ",
        &["  MD2 BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 KeyLength: c0000002, size 7777 ",
        &["  MD2 KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 KeyStrength: c0000002, size 7777 ",
        &["  MD2 KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 IV: c0000002, size 7777 ",
        &["  MD2 IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD2 Nosuch: c0000002, size 7777 ",
        &["  MD2 Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 BlockLength: c0000002, size 7777 ",
        &["  MD4 BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 ChainingMode: c0000002, size 7777 ",
        &["  MD4 ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 KeyLengths: c0000002, size 7777 ",
        &["  MD4 KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 AuthTagLength: c0000002, size 7777 ",
        &["  MD4 AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 ProviderHandle: c0000002, size 7777 ",
        &["  MD4 ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 BlockSizeList: c0000002, size 7777 ",
        &["  MD4 BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 KeyLength: c0000002, size 7777 ",
        &["  MD4 KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 KeyStrength: c0000002, size 7777 ",
        &["  MD4 KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 IV: c0000002, size 7777 ",
        &["  MD4 IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD4 Nosuch: c0000002, size 7777 ",
        &["  MD4 Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 BlockLength: c0000002, size 7777 ",
        &["  MD5 BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 ChainingMode: c0000002, size 7777 ",
        &["  MD5 ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 KeyLengths: c0000002, size 7777 ",
        &["  MD5 KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 AuthTagLength: c0000002, size 7777 ",
        &["  MD5 AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 ProviderHandle: c0000002, size 7777 ",
        &["  MD5 ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 BlockSizeList: c0000002, size 7777 ",
        &["  MD5 BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 KeyLength: c0000002, size 7777 ",
        &["  MD5 KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 KeyStrength: c0000002, size 7777 ",
        &["  MD5 KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 IV: c0000002, size 7777 ",
        &["  MD5 IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  MD5 Nosuch: c0000002, size 7777 ",
        &["  MD5 Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 BlockLength: c0000002, size 7777 ",
        &["  SHA1 BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 ChainingMode: c0000002, size 7777 ",
        &["  SHA1 ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 KeyLengths: c0000002, size 7777 ",
        &["  SHA1 KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 AuthTagLength: c0000002, size 7777 ",
        &["  SHA1 AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 ProviderHandle: c0000002, size 7777 ",
        &["  SHA1 ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 BlockSizeList: c0000002, size 7777 ",
        &["  SHA1 BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 KeyLength: c0000002, size 7777 ",
        &["  SHA1 KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 KeyStrength: c0000002, size 7777 ",
        &["  SHA1 KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 IV: c0000002, size 7777 ",
        &["  SHA1 IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA1 Nosuch: c0000002, size 7777 ",
        &["  SHA1 Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 BlockLength: c0000002, size 7777 ",
        &["  SHA256 BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 ChainingMode: c0000002, size 7777 ",
        &["  SHA256 ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 KeyLengths: c0000002, size 7777 ",
        &["  SHA256 KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 AuthTagLength: c0000002, size 7777 ",
        &["  SHA256 AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 ProviderHandle: c0000002, size 7777 ",
        &["  SHA256 ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 BlockSizeList: c0000002, size 7777 ",
        &["  SHA256 BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 KeyLength: c0000002, size 7777 ",
        &["  SHA256 KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 KeyStrength: c0000002, size 7777 ",
        &["  SHA256 KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 IV: c0000002, size 7777 ",
        &["  SHA256 IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA256 Nosuch: c0000002, size 7777 ",
        &["  SHA256 Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 BlockLength: c0000002, size 7777 ",
        &["  SHA384 BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 ChainingMode: c0000002, size 7777 ",
        &["  SHA384 ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 KeyLengths: c0000002, size 7777 ",
        &["  SHA384 KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 AuthTagLength: c0000002, size 7777 ",
        &["  SHA384 AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 ProviderHandle: c0000002, size 7777 ",
        &["  SHA384 ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 BlockSizeList: c0000002, size 7777 ",
        &["  SHA384 BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 KeyLength: c0000002, size 7777 ",
        &["  SHA384 KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 KeyStrength: c0000002, size 7777 ",
        &["  SHA384 KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 IV: c0000002, size 7777 ",
        &["  SHA384 IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA384 Nosuch: c0000002, size 7777 ",
        &["  SHA384 Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 BlockLength: c0000002, size 7777 ",
        &["  SHA512 BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 ChainingMode: c0000002, size 7777 ",
        &["  SHA512 ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 KeyLengths: c0000002, size 7777 ",
        &["  SHA512 KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 AuthTagLength: c0000002, size 7777 ",
        &["  SHA512 AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 ProviderHandle: c0000002, size 7777 ",
        &["  SHA512 ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 BlockSizeList: c0000002, size 7777 ",
        &["  SHA512 BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 KeyLength: c0000002, size 7777 ",
        &["  SHA512 KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 KeyStrength: c0000002, size 7777 ",
        &["  SHA512 KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 IV: c0000002, size 7777 ",
        &["  SHA512 IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  SHA512 Nosuch: c0000002, size 7777 ",
        &["  SHA512 Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  AES ProviderHandle: c0000002, size 7777 ",
        &["  AES ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  AES BlockSizeList: c0000002, size 7777 ",
        &["  AES BlockSizeList: 0, size 4 10000000"],
        "BCRYPT_BLOCK_SIZE_LIST is documented for encryption algorithms",
    ),
    differs(
        "  AES KeyLength: c0000002, size 7777 ",
        &["  AES KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  AES KeyStrength: c0000002, size 7777 ",
        &["  AES KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  AES IV: c0000002, size 7777 ",
        &["  AES IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  AES Nosuch: c0000002, size 7777 ",
        &["  AES Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG BlockLength: c0000002, size 7777 ",
        &["  RNG BlockLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG ChainingMode: c0000002, size 7777 ",
        &["  RNG ChainingMode: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG KeyLengths: c0000002, size 7777 ",
        &["  RNG KeyLengths: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG AuthTagLength: c0000002, size 7777 ",
        &["  RNG AuthTagLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG ProviderHandle: c0000002, size 7777 ",
        &["  RNG ProviderHandle: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG BlockSizeList: c0000002, size 7777 ",
        &["  RNG BlockSizeList: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG KeyLength: c0000002, size 7777 ",
        &["  RNG KeyLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG KeyStrength: c0000002, size 7777 ",
        &["  RNG KeyStrength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG IV: c0000002, size 7777 ",
        &["  RNG IV: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "  RNG Nosuch: c0000002, size 7777 ",
        &["  RNG Nosuch: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "AES key AlgorithmName: c0000002, size 7777 ",
        &["AES key AlgorithmName: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "AES key ObjectLength: c0000002, size 7777 ",
        &["AES key ObjectLength: c00000bb, size 7777 "],
        NO_PROPERTY,
    ),
    differs(
        "open aes: c0000002, handle untouched",
        &["open aes: c0000225, handle untouched"],
        NOT_FOUND_DOCUMENTED,
    ),
    differs(
        "open Nosuch: c0000002, handle untouched",
        &["open Nosuch: c0000225, handle untouched"],
        NOT_FOUND_DOCUMENTED,
    ),
    differs(
        "open other provider: c0000002",
        &["open other provider: c0000225"],
        NOT_FOUND_DOCUMENTED,
    ),
    differs(
        "open SHA1 flags 1: c0000002, set 0",
        &["open SHA1 flags 1: 0, set 1"],
        DISPATCH,
    ),
    differs(
        "open AES flags 1: c0000002, set 0",
        &["open AES flags 1: 0, set 1"],
        DISPATCH,
    ),
    differs(
        "open SHA1 flags 2: c0000002, set 0",
        &["open SHA1 flags 2: c00000bb, set 0"],
        BAD_FLAGS,
    ),
    differs(
        "open AES flags 2: c0000002, set 0",
        &["open AES flags 2: c00000bb, set 0"],
        BAD_FLAGS,
    ),
    differs(
        "open SHA1 flags 4: c0000002, set 0",
        &["open SHA1 flags 4: c00000bb, set 0"],
        BAD_FLAGS,
    ),
    differs(
        "open AES flags 4: c0000002, set 0",
        &["open AES flags 4: c00000bb, set 0"],
        BAD_FLAGS,
    ),
    differs(
        "open SHA1 flags 80: c0000002, set 0",
        &["open SHA1 flags 80: c00000bb, set 0"],
        BAD_FLAGS,
    ),
    differs(
        "open AES flags 80: c0000002, set 0",
        &["open AES flags 80: c00000bb, set 0"],
        BAD_FLAGS,
    ),
    differs(
        "  duplicate, object one short: 0",
        &["  duplicate, object one short: c0000023"],
        OBJECT_SHORT,
    ),
    differs(
        "own object, one short: 0, set 1",
        &["own object, one short: c0000023, set 0"],
        OBJECT_SHORT,
    ),
    differs(
        "create flags 1: c0000002",
        &["create flags 1: c000000d"],
        BY_DOCUMENT,
    ),
    differs(
        "property, NULL buffer: c0000023, size 4",
        &["property, NULL buffer: 0, size 4"],
        "BCryptGetProperty's documentation: a NULL pbOutput asks for the size",
    ),
    differs(
        "symmetric key of SHA256: c0000002",
        &["symmetric key of SHA256: c00000bb"],
        BY_DOCUMENT,
    ),
    differs(
        "hash of AES: c0000002",
        &["hash of AES: c00000bb"],
        BY_DOCUMENT,
    ),
    differs("flags 80: c0000002", &["flags 80: c000000d"], BY_DOCUMENT),
    differs(
        "set ChainingModeN/A: c0000002",
        &["set ChainingModeN/A: c00000bb"],
        BY_DOCUMENT,
    ),
    differs(
        "set ChainingModeCCM: c0000002",
        &["set ChainingModeCCM: c00000bb"],
        "AES-CCM is not implemented (faked!)",
    ),
    differs(
        "set Nosuch: c0000002",
        &["set Nosuch: c00000bb"],
        BY_DOCUMENT,
    ),
    differs(
        "set BlockLength: c0000002",
        &["set BlockLength: c00000bb"],
        BY_DOCUMENT,
    ),
    differs(
        "AES key KeyLength: c0000002, size 7777 ",
        &["AES key KeyLength: 0, size 4 80000000"],
        "BCRYPT_KEY_LENGTH is a property of symmetric keys",
    ),
    differs(
        "CFB key 16 iv 1, 15 bytes, flags 0: size query c0000206, 15",
        &["CFB key 16 iv 1, 15 bytes, flags 0: size query 0, 15"],
        CFB8,
    ),
    Differs {
        after: Some("CFB key 16 iv 1, 15 bytes, flags 0: size query c0000206, 15"),
        row: "  encrypt into 96: c0000206, 15 ",
        ours: &["  encrypt into 96: 0, 15 c9de95352218c254c154b9fc269563"],
        why: CFB8,
    },
    Differs {
        after: Some("  encrypt into 96: c0000206, 15 "),
        row: "  iv after: f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
        ours: &[
            "  iv after: ffc9de95352218c254c154b9fc269563",
            "  decrypt with a duplicate: 0, 15 35343736313033323d3c3f3e39383b",
        ],
        why: CFB8,
    },
    differs(
        "  tag cccccccccccccccccccccccccccccccc",
        &["  tag 96bb9b1f7c9d9ae9bf1841817ac71473"],
        EMPTY_GCM,
    ),
    differs("  decrypt: c000a002, 0 ", &["  decrypt: 0, 0 "], EMPTY_GCM),
    differs(
        "random, RNG and system flag: 0",
        &["random, RNG and system flag: c000000d"],
        "BCryptGenRandom's documentation: hAlgorithm must be NULL with that flag",
    ),
];

/// The recording as ours should print it.
fn expected(recording: &str) -> Vec<String> {
    let mut rows = Vec::new();
    let mut before = "";
    // The section whose rows are left out.
    let mut skipping = false;
    // Whether the last "size query" heading was CFB's.
    let mut cfb = false;
    let mut used = vec![false; DIFFERS.len()];
    for row in recording.lines().filter(|row| !row.starts_with('#')) {
        if skipping && row.starts_with("  ") {
            continue;
        }
        skipping = false;
        if let Some(name) = NOT_IMPLEMENTED
            .iter()
            .find(|name| row == format!("open {name}: 0, handle set"))
        {
            rows.push(format!("open {name}: c0000225, handle untouched"));
            skipping = true;
            continue;
        }
        if row.contains(" key ") && row.contains("size query") {
            cfb = row.starts_with("CFB");
        }
        let entry = DIFFERS.iter().zip(&mut used).find(|(d, _)| {
            d.row == row
                && d.after.is_none_or(|after| after == before)
                // The CFB entries share their text with CBC's rows.
                && (d.after.is_none() || cfb)
        });
        if let Some((entry, used)) = entry {
            assert!(!entry.why.is_empty());
            *used = true;
            rows.extend(entry.ours.iter().map(|r| r.to_string()));
        } else {
            rows.push(row.to_string());
        }
        before = row;
    }
    for (entry, used) in DIFFERS.iter().zip(used) {
        assert!(used, "no recorded row {:?}", entry.row);
    }
    rows
}

fn compare(recording: &str, wide: bool) {
    let want = expected(recording);
    let got = Probe::run(wide);
    let wrong: Vec<String> = want
        .iter()
        .zip(&got)
        .enumerate()
        .filter(|(_, (want, got))| want != got)
        .take(20)
        .map(|(row, (want, got))| format!("row {row}:\n  want {want:?}\n  got  {got:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(got.len(), want.len());
}

#[test]
fn the_recorded_run_of_a_32_bit_program() {
    compare(
        include_str!("../comctl32/testdata/bcrypt15.wine.txt"),
        false,
    );
}

#[cfg(feature = "x64")]
#[test]
fn the_recorded_run_of_a_64_bit_program() {
    compare(
        include_str!("../comctl32/testdata/bcrypt15.w64.wine.txt"),
        true,
    );
}

/// A handle of one kind is not one of another, and a duplicate lives on its own.
fn kinds_and_copies(wide: bool) {
    const BAD: u32 = STATUS_INVALID_HANDLE;
    let mut p = Probe::new(wide);
    let sha = p.algorithm("SHA256", 0);
    let aes = p.algorithm("AES", 0);
    let (_, hash) = p.create(sha, 0, 0, 0);
    let hash = hash.unwrap_or_default();
    let (_, key) = p.key(aes, KEY, 16);
    let key = key.unwrap_or_default();
    for handle in [sha, aes, key] {
        assert_eq!(p.hash_data(handle, BIG, 1), BAD);
        assert_eq!(p.destroy(handle), BAD);
    }
    for handle in [sha, aes, hash] {
        assert_eq!(p.call(Api::DestroyKey, &[handle]), BAD);
        let (status, _) = p.crypt(Api::Encrypt, handle, PLAIN, 16, 0, (0, 0), 0, 0, 0);
        assert_eq!(status, BAD);
    }
    assert_eq!(p.close(hash), BAD);
    assert_eq!(p.close(key), BAD);

    // The hash's provider is the handle it was made with.
    assert_eq!(p.get_property(hash, "ProviderHandle", PROPERTY, 8, 0), 0);
    assert_eq!(p.size(), if wide { 8 } else { 4 });
    assert_eq!(u64::from(p.dword_at(PROPERTY)), sha);

    // Closing the algorithm leaves what was made with it usable.
    assert_eq!(p.close(sha), 0);
    assert_eq!(p.close(sha), BAD);
    p.hash_data(hash, BIG, 3);
    let (status, twin) = p.duplicate(hash, 0, 0);
    assert_eq!(status, 0);
    let twin = twin.unwrap_or_default();
    assert_ne!(twin, hash);
    assert_eq!(p.finish(hash, OBJECT2, 32, 0), 0);
    let first = p.get(OBJECT2, 32);
    assert_eq!(p.finish(hash, OBJECT2, 32, 0), BAD);
    assert_eq!(p.hash_data(hash, BIG, 1), BAD);
    let (status, _) = p.duplicate(hash, 0, 0);
    assert_eq!(status, BAD);
    assert_eq!(p.destroy(hash), 0);
    assert_eq!(p.destroy(hash), STATUS_INVALID_PARAMETER);
    assert_eq!(p.finish(twin, OBJECT2, 32, 0), 0);
    assert_eq!(p.get(OBJECT2, 32), first);

    // A duplicate key keeps its own chaining mode.
    let slot = p.slot();
    assert_eq!(p.call(Api::DuplicateKey, &[key, slot, 0, 0, 0]), 0);
    let copy = p.made().unwrap_or_default();
    assert_eq!(p.set_mode(key, "ChainingModeECB"), 0);
    assert_eq!(p.call(Api::DestroyKey, &[key]), 0);
    assert_eq!(p.call(Api::DestroyKey, &[key]), BAD);
    p.property("copy", copy, "ChainingMode");
    assert_eq!(
        p.lines.last().map(String::as_str),
        Some("copy ChainingMode: 0, size 64 \"ChainingModeCBC\"")
    );

    if wide {
        // The program's own values can have all 64 bits.
        let high = copy | 1 << 32;
        let (status, _) = p.crypt(Api::Encrypt, high, PLAIN, 16, 0, (0, 0), 0, 0, 0);
        assert_eq!(status, BAD);
        assert_eq!(p.call(Api::DestroyKey, &[high]), BAD);
        assert_eq!(p.close(aes | 1 << 32), BAD);
    }
}

#[test]
fn kinds_and_copies_32() {
    kinds_and_copies(false);
}

#[cfg(feature = "x64")]
#[test]
fn kinds_and_copies_64() {
    kinds_and_copies(true);
}

/// BCRYPT_MESSAGE_BLOCK_LENGTH 16 makes CFB of 128 bits (SP 800-38A F.3.13).
#[test]
fn full_block_cfb() {
    let mut p = Probe::new(false);
    let aes = p.algorithm("AES", 0);
    assert_eq!(p.set_mode(aes, "ChainingModeCFB"), 0);
    p.put(VALUE, &16u32.to_le_bytes());
    assert_eq!(p.set_property(aes, "MessageBlockLength", VALUE, 4), 0);
    let bytes = |text: &str| -> Vec<u8> {
        text.as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let pair = std::str::from_utf8(pair).unwrap_or_default();
                u8::from_str_radix(pair, 16).unwrap_or_default()
            })
            .collect()
    };
    p.put(KEY, &bytes("2b7e151628aed2a6abf7158809cf4f3c"));
    p.put(IV, &bytes("000102030405060708090a0b0c0d0e0f"));
    p.put(
        PLAIN,
        &bytes("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51"),
    );
    let (_, key) = p.key(aes, KEY, 16);
    let key = key.unwrap_or_default();
    let (status, _) = p.crypt(Api::Encrypt, key, PLAIN, 17, 0, (IV, 16), CIPHER, 64, 0);
    assert_eq!(status, STATUS_INVALID_BUFFER_SIZE);
    let (status, n) = p.crypt(Api::Encrypt, key, PLAIN, 32, 0, (IV, 16), CIPHER, 64, 0);
    assert_eq!((status, n), (0, 32));
    assert_eq!(
        hex(&p.get(CIPHER, 32)),
        "3b3fd92eb72dad20333449f8e83cfb4ac8a64537a0b3a93fcde3cdad9f1ce58b"
    );
}

/// More than one piece of the stack buffer, in place, with padding: every mode comes back, and a
/// call in two halves gives the same as one.
#[test]
fn long_data_in_place() {
    let mut p = Probe::new(false);
    let data: Vec<u8> = (0..2000u32).map(|i| (i % 251) as u8).collect();
    let (buffer, whole) = (0x2_0000u32, 0x2_1000u32);
    let iv: Vec<u8> = (0..16).collect();
    for (mode, segment) in [("CBC", 1u32), ("ECB", 1), ("CFB", 1), ("CFB", 16)] {
        let aes = p.algorithm("AES", 0);
        assert_eq!(p.set_mode(aes, &format!("ChainingMode{mode}")), 0);
        if mode == "CFB" {
            p.put(VALUE, &segment.to_le_bytes());
            assert_eq!(p.set_property(aes, "MessageBlockLength", VALUE, 4), 0);
        }
        let (_, key) = p.key(aes, KEY, 32);
        let key = key.unwrap_or_default();
        let with = if mode == "ECB" { (0, 0) } else { (IV, 16) };
        let (e, d) = (Api::Encrypt, Api::Decrypt);
        p.put(buffer, &data);
        p.put(IV, &iv);
        let (status, n) = p.crypt(e, key, buffer, 2000, 0, with, buffer, 4096, 1);
        assert_eq!((status, n), (0, 2016), "{mode} {segment}");
        let cipher = p.get(buffer, n);
        // The same in two calls, without padding on the first.
        p.put(whole, &data);
        p.put(IV, &iv);
        let (status, _) = p.crypt(e, key, whole, 1024, 0, with, whole, 1024, 0);
        assert_eq!(status, 0);
        let (status, _) = p.crypt(e, key, whole + 1024, 976, 0, with, whole + 1024, 992, 1);
        assert_eq!(status, 0);
        assert!(p.get(whole, n) == cipher, "{mode} {segment}: in two calls");
        p.put(IV, &iv);
        let (status, m) = p.crypt(d, key, buffer, n, 0, with, buffer, 2000, 1);
        assert_eq!((status, m), (0, 2000), "{mode} {segment}");
        assert!(p.get(buffer, m) == data, "{mode} {segment}: back");
        p.close(aes);
    }
}

/// The plain text of a message with a wrong tag is cleared, also where it is deciphered in place.
#[test]
fn a_wrong_tag_leaves_no_plain_text() {
    let mut p = Probe::new(false);
    let aes = p.algorithm("AES", 0);
    assert_eq!(p.set_mode(aes, "ChainingModeGCM"), 0);
    let (_, key) = p.key(aes, KEY, 16);
    let key = key.unwrap_or_default();
    p.put(NONCE, &[0x42; 12]);
    let buffer = 0x2_0000u32;
    p.put(buffer, &[0x5a; 1200]);
    p.info(None, 12, 0, 16);
    let (status, _) = p.crypt(
        Api::Encrypt,
        key,
        buffer,
        1100,
        INFO,
        (0, 0),
        buffer,
        1100,
        0,
    );
    assert_eq!(status, 0);
    let mut tag = p.get(TAG, 16);
    if let Some(first) = tag.first_mut() {
        *first ^= 1;
    }
    p.put(TAG, &tag);
    let (status, _) = p.crypt(
        Api::Decrypt,
        key,
        buffer,
        1100,
        INFO,
        (0, 0),
        buffer,
        1100,
        0,
    );
    assert_eq!(status, STATUS_AUTH_TAG_MISMATCH);
    assert_eq!(p.get(buffer, 1100), vec![0; 1100]);
    assert_eq!(p.get(buffer + 1100, 100), vec![0x5a; 100]);
}

/// Lengths and pointers the program gets wrong fail without reading, writing or reserving.
#[test]
fn bad_arguments() {
    const BAD: u32 = STATUS_INVALID_PARAMETER;
    const HUGE: u32 = 0xffff_fff0;
    let mut p = Probe::new(false);
    let sha = p.algorithm("SHA1", 8);
    let (status, _) = p.create(sha, BIG, HUGE.into(), 0);
    assert_eq!(status, BAD);
    let (status, _) = p.create(sha, 0, 4, 0);
    assert_eq!(status, BAD);
    let (_, hash) = p.create(sha, 0, 0, 0);
    let hash = hash.unwrap_or_default();
    assert_eq!(p.hash_data(hash, BIG, HUGE), BAD);
    assert_eq!(p.hash_data(hash, 0, 1), BAD);
    assert_eq!(p.finish(hash, 0, 20, 0), BAD);
    assert_eq!(p.finish(hash, 8, 20, 0), BAD);
    assert_eq!(p.random(0, BACK, HUGE, 2), BAD);

    let aes = p.algorithm("AES", 0);
    let (status, _) = p.key(aes, 0, 16);
    assert_eq!(status, BAD);
    let (_, key) = p.key(aes, KEY, 16);
    let key = key.unwrap_or_default();
    let (e, d, none) = (Api::Encrypt, Api::Decrypt, (0, 0));
    let (status, _) = p.crypt(e, key, PLAIN, HUGE, 0, none, CIPHER, u32::MAX, 0);
    assert_eq!(status, BAD);
    let (status, _) = p.crypt(e, key, PLAIN, u32::MAX, 0, none, 0, 0, 1);
    assert_eq!(status, STATUS_INVALID_BUFFER_SIZE);
    let (status, _) = p.crypt(d, key, PLAIN, HUGE, 0, none, CIPHER, u32::MAX, 1);
    assert_eq!(status, BAD);
    let (status, _) = p.crypt(e, key, 0, 16, 0, none, CIPHER, 16, 0);
    assert_eq!(status, BAD);
    let (status, _) = p.crypt(e, key, PLAIN, 16, INFO, none, CIPHER, 16, 0);
    assert_eq!(
        status, BAD,
        "padding information without an authenticated mode"
    );

    assert_eq!(p.set_mode(aes, "ChainingModeGCM"), 0);
    let (_, key) = p.key(aes, KEY, 16);
    let key = key.unwrap_or_default();
    p.put(NONCE, &[0x42; 12]);
    for (nonce, tag) in [(0, 16), (12, 17), (12, 0)] {
        p.info(None, nonce, 0, tag);
        let (status, _) = p.crypt(e, key, PLAIN, 16, INFO, none, CIPHER, 64, 0);
        assert_eq!(status, BAD, "nonce {nonce}, tag {tag}");
    }
    p.info(None, 12, 0, 16);
    p.put(INFO + 4, &2u32.to_le_bytes());
    let (status, _) = p.crypt(e, key, PLAIN, 16, INFO, none, CIPHER, 64, 0);
    assert_eq!(status, BAD, "version 2");
    p.info(None, 12, 0, 16);
    p.put(INFO + 56, &1u32.to_le_bytes());
    let (status, _) = p.crypt(e, key, PLAIN, 16, INFO, none, CIPHER, 64, 0);
    assert_eq!(status, STATUS_NOT_SUPPORTED, "chained calls");
    p.info(None, HUGE, 0, 16);
    let (status, _) = p.crypt(e, key, PLAIN, 16, INFO, none, CIPHER, 64, 0);
    assert_eq!(status, BAD, "a nonce longer than memory");
}

/// Only the low half of a 64-bit program's pointer in the mode information is not enough.
#[cfg(feature = "x64")]
#[test]
fn a_pointer_above_4_gb_in_the_mode_information() {
    let mut p = Probe::new(true);
    let aes = p.algorithm("AES", 0);
    assert_eq!(p.set_mode(aes, "ChainingModeGCM"), 0);
    let (_, key) = p.key(aes, KEY, 16);
    let key = key.unwrap_or_default();
    p.put(NONCE, &[0x42; 12]);
    p.info(None, 12, 0, 16);
    // pbNonce's high half.
    p.put(INFO + 12, &1u32.to_le_bytes());
    let (status, _) = p.crypt(Api::Encrypt, key, PLAIN, 16, INFO, (0, 0), CIPHER, 64, 0);
    assert_eq!(status, STATUS_INVALID_PARAMETER);
}

#[cfg(test)]
#[path = "tests_vector.rs"]
mod vector;
