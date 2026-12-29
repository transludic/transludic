// provenance: clean Microsoft's BCryptEncrypt and BCryptDecrypt pages, Wine's dlls/bcrypt/tests, recorded runs of bcrypt15.c
//! BCryptEncrypt and BCryptDecrypt over the program's memory. Data goes through a small buffer on
//! the stack, so input and output may be the same bytes and no length of the program's is
//! allocated.

use runtime::Context;

use super::aes::{Gcm, Mode};
use super::{
    BCRYPT_BLOCK_PADDING, Chaining, Key, STATUS_AUTH_TAG_MISMATCH, STATUS_BUFFER_TOO_SMALL,
    STATUS_INVALID_BUFFER_SIZE, STATUS_INVALID_PARAMETER, STATUS_NOT_SUPPORTED,
    STATUS_UNSUCCESSFUL, input, output, require, table,
};
use crate::Uptr;
use crate::guest;

/// How much is processed at a time; a multiple of 16.
const PIECE: u32 = 512;

const BCRYPT_AUTH_MODE_CHAIN_CALLS_FLAG: u32 = 1;

/// The arguments of one call.
pub(super) struct Call {
    pub(super) key: Uptr,
    pub(super) input: u32,
    pub(super) input_len: u32,
    pub(super) info: u32,
    pub(super) iv: u32,
    pub(super) iv_len: u32,
    pub(super) output: u32,
    pub(super) output_len: u32,
    pub(super) result: u32,
    pub(super) flags: u32,
}

pub(super) fn crypt(ctx: &mut Context, decrypt: bool, call: &Call) -> Result<(), u32> {
    let mut table = table();
    let key = table.key(call.key)?;
    require(call.result != 0, STATUS_INVALID_PARAMETER)?;
    require(
        call.flags & !BCRYPT_BLOCK_PADDING == 0,
        STATUS_INVALID_PARAMETER,
    )?;
    require(
        call.input != 0 || call.input_len == 0,
        STATUS_INVALID_PARAMETER,
    )?;
    size(ctx, call, call.input_len)?;
    if key.modes.chaining == Chaining::Gcm {
        gcm(ctx, key, decrypt, call)
    } else {
        blocks(ctx, key, decrypt, call)
    }
}

/// *pcbResult.
fn size(ctx: &mut Context, call: &Call, value: u32) -> Result<(), u32> {
    output(ctx, call.result, &value.to_le_bytes())
}

/// The length with PKCS #7 padding added: the next multiple of 16 above it.
fn padded(len: u32) -> Result<u32, u32> {
    (len | 15).checked_add(1).ok_or(STATUS_INVALID_BUFFER_SIZE)
}

/// Fails unless all `len` bytes at `addr` are the program's.
fn readable(ctx: &Context, addr: u32, len: u32) -> Result<(), u32> {
    input(ctx, addr, len).map(|_| ())
}

fn fetch(ctx: &Context, addr: u32, to: &mut [u8]) -> Result<(), u32> {
    // `to` is at most PIECE bytes long.
    let from = input(ctx, addr, to.len() as u32)?;
    for (to, from) in to.iter_mut().zip(from) {
        *to = *from;
    }
    Ok(())
}

fn block_at(ctx: &Context, addr: u32) -> Result<[u8; 16], u32> {
    let mut block = [0; 16];
    fetch(ctx, addr, &mut block)?;
    Ok(block)
}

fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

/// Runs `len` output bytes through `apply` in pieces: the input's first `input_len` bytes, then
/// `fill`. The caller has checked both ranges.
fn pieces(
    ctx: &mut Context,
    call: &Call,
    len: u32,
    input_len: u32,
    fill: u8,
    mut apply: impl FnMut(&mut [u8]),
) -> Result<(), u32> {
    let mut buffer = [0u8; PIECE as usize];
    let mut done = 0u32;
    let mut result = Ok(());
    while result.is_ok() && done < len {
        let take = len.saturating_sub(done).min(PIECE);
        let Some(piece) = buffer.get_mut(..take as usize) else {
            result = Err(STATUS_INVALID_PARAMETER);
            break;
        };
        piece.fill(fill);
        let from_input = input_len.saturating_sub(done).min(take);
        if from_input != 0
            && let Some(start) = piece.get_mut(..from_input as usize)
        {
            result = fetch(ctx, call.input.wrapping_add(done), start);
        }
        if result.is_ok() {
            apply(piece);
            result = output(ctx, call.output.wrapping_add(done), piece);
        }
        done = done.wrapping_add(take);
    }
    wipe(&mut buffer);
    result
}

/// ECB, CBC and CFB.
fn blocks(ctx: &mut Context, key: &mut Key, decrypt: bool, call: &Call) -> Result<(), u32> {
    // Padding information belongs to the asymmetric and authenticated modes only.
    require(call.info == 0, STATUS_INVALID_PARAMETER)?;
    let modes = key.modes;
    if call.iv != 0 {
        require(
            modes.chaining != Chaining::Ecb && call.iv_len == 16,
            STATUS_INVALID_PARAMETER,
        )?;
    }
    // The input's length is a multiple of this unless it is padded.
    let (mode, unit) = match (modes.chaining, modes.segment) {
        (Chaining::Ecb, _) => (Mode::Ecb, 16),
        (Chaining::Cfb, 1) => (Mode::Cfb8, 1),
        (Chaining::Cfb, _) => (Mode::Cfb128, 16),
        _ => (Mode::Cbc, 16),
    };
    let padding = call.flags & BCRYPT_BLOCK_PADDING != 0;
    let len = call.input_len;
    let multiple_of = if padding && decrypt { 16 } else { unit };
    require(
        (padding && !decrypt) || len.checked_rem(multiple_of) == Some(0),
        STATUS_INVALID_BUFFER_SIZE,
    )?;
    let need = if padding && !decrypt {
        padded(len)?
    } else {
        len
    };
    size(ctx, call, need)?;
    if call.output == 0 {
        return Ok(());
    }
    // Without a vector the call goes on where the key's last one ended.
    let mut iv = if call.iv != 0 {
        block_at(ctx, call.iv)?
    } else {
        key.chain
    };
    if padding && decrypt {
        let result = unpad(ctx, key, mode, call, &mut iv);
        if result == Err(STATUS_UNSUCCESSFUL) {
            // Everything was deciphered before the padding turned out wrong: the recorded chain
            // stands at the last block of cipher text (bcrypt_chain.wine.txt).
            key.chain = iv;
        }
        result?;
    } else {
        require(call.output_len >= need, STATUS_BUFFER_TOO_SMALL)?;
        readable(ctx, call.input, len)?;
        readable(ctx, call.output, need)?;
        // With padding, need - len is 1 to 16; without, nothing is filled in.
        let fill = need.wrapping_sub(len) as u8;
        pieces(ctx, call, need, len, fill, |piece| {
            key.aes.run(mode, decrypt, &mut iv, piece);
        })?;
    }
    if call.iv != 0 {
        output(ctx, call.iv, &iv)?;
    }
    // Only now: a size query or a refused call leaves the chain where it was.
    key.chain = iv;
    Ok(())
}

/// A padded decryption: the last block first, which says how long the plain text is, so that
/// nothing is written when it doesn't fit or the padding is wrong.
fn unpad(
    ctx: &mut Context,
    key: &Key,
    mode: Mode,
    call: &Call,
    iv: &mut [u8; 16],
) -> Result<(), u32> {
    // A whole number of blocks, and at least the one with the padding.
    let before = call
        .input_len
        .checked_sub(16)
        .ok_or(STATUS_INVALID_BUFFER_SIZE)?;
    require(call.output_len >= before, STATUS_BUFFER_TOO_SMALL)?;
    readable(ctx, call.input, call.input_len)?;
    // What the chain holds before the last block is the cipher text just before it.
    let mut chain = if before == 0 {
        *iv
    } else {
        block_at(ctx, call.input.wrapping_add(before).wrapping_sub(16))?
    };
    let mut last = block_at(ctx, call.input.wrapping_add(before))?;
    key.aes.run(mode, true, &mut chain, &mut last);
    let result = unpad_end(ctx, key, mode, call, iv, before, &last);
    wipe(&mut last);
    if matches!(result, Ok(()) | Err(STATUS_UNSUCCESSFUL)) {
        *iv = chain;
    }
    wipe(&mut chain);
    result
}

/// The rest of `unpad`: `last` is the deciphered last block, after `before` bytes.
fn unpad_end(
    ctx: &mut Context,
    key: &Key,
    mode: Mode,
    call: &Call,
    iv: &mut [u8; 16],
    before: u32,
    last: &[u8; 16],
) -> Result<(), u32> {
    let [.., count] = *last;
    let keep = 16usize.checked_sub(usize::from(count));
    let (plain, pad) = keep
        .and_then(|keep| last.split_at_checked(keep))
        .ok_or(STATUS_UNSUCCESSFUL)?;
    require(
        count != 0 && pad.iter().all(|&b| b == count),
        STATUS_UNSUCCESSFUL,
    )?;
    // plain.len() is below 16.
    let need = before.wrapping_add(plain.len() as u32);
    if call.output_len < need {
        size(ctx, call, need)?;
        return Err(STATUS_BUFFER_TOO_SMALL);
    }
    readable(ctx, call.output, need)?;
    size(ctx, call, need)?;
    pieces(ctx, call, before, before, 0, |piece| {
        key.aes.run(mode, true, iv, piece);
    })?;
    output(ctx, call.output.wrapping_add(before), plain)
}

/// BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO, as far as it is used.
struct Info {
    nonce: u32,
    nonce_len: u32,
    aad: u32,
    aad_len: u32,
    tag: u32,
    tag_len: u32,
}

fn info(ctx: &Context, at: u32) -> Result<Info, u32> {
    require(at != 0, STATUS_INVALID_PARAMETER)?;
    let long = ctx.cpu.long_mode();
    // bcrypt.h's layout: cbSize, dwInfoVersion, then pointer and length pairs (nonce,
    // additional data, tag, MAC context), cbAAD, cbData, dwFlags.
    let offsets: [usize; 8] = if long {
        [88, 8, 16, 24, 32, 40, 48, 80]
    } else {
        [64, 8, 12, 16, 20, 24, 28, 56]
    };
    let [size, nonce, nonce_len, aad, aad_len, tag, tag_len, flags] = offsets;
    let bytes = guest::user_bytes(&ctx.memory, at, size).ok_or(STATUS_INVALID_PARAMETER)?;
    let dword = |offset: usize| {
        bytes
            .get(offset..)
            .and_then(|b| b.first_chunk::<4>())
            .map(|b| u32::from_le_bytes(*b))
            .ok_or(STATUS_INVALID_PARAMETER)
    };
    let pointer = |offset: usize| {
        if long {
            // Everything of ours is below 4 GB.
            require(
                dword(offset.wrapping_add(4))? == 0,
                STATUS_INVALID_PARAMETER,
            )?;
        }
        dword(offset)
    };
    require(dword(4)? == 1, STATUS_INVALID_PARAMETER)?;
    if dword(flags)? & BCRYPT_AUTH_MODE_CHAIN_CALLS_FLAG != 0 {
        crate::faked::faked!("bcrypt", "chained AES-GCM calls are not supported");
        return Err(STATUS_NOT_SUPPORTED);
    }
    Ok(Info {
        nonce: pointer(nonce)?,
        nonce_len: dword(nonce_len)?,
        aad: pointer(aad)?,
        aad_len: dword(aad_len)?,
        tag: pointer(tag)?,
        tag_len: dword(tag_len)?,
    })
}

fn gcm(ctx: &mut Context, key: &Key, decrypt: bool, call: &Call) -> Result<(), u32> {
    let len = call.input_len;
    if call.flags & BCRYPT_BLOCK_PADDING != 0 {
        // Never valid; a buffer too small for the padded length is reported first (Wine's test).
        require(
            call.output == 0 || call.output_len >= padded(len)?,
            STATUS_BUFFER_TOO_SMALL,
        )?;
        return Err(STATUS_INVALID_PARAMETER);
    }
    let info = info(ctx, call.info)?;
    require(
        info.nonce != 0 && info.nonce_len != 0,
        STATUS_INVALID_PARAMETER,
    )?;
    require(
        info.tag != 0 && (12..=16).contains(&info.tag_len),
        STATUS_INVALID_PARAMETER,
    )?;
    require(info.aad != 0 || info.aad_len == 0, STATUS_INVALID_PARAMETER)?;
    // Without an output buffer a call with input asks for the size; without both it is a call
    // on no data, which makes or checks the tag.
    if call.output == 0 && call.input != 0 {
        return Ok(());
    }
    require(
        call.output == 0 || call.output_len >= len,
        STATUS_BUFFER_TOO_SMALL,
    )?;
    readable(ctx, call.input, len)?;
    if call.output != 0 {
        readable(ctx, call.output, len)?;
    }
    // Read before anything is written, wherever the output is.
    let mut given = [0u8; 16];
    let tag_bytes = given
        .get_mut(..info.tag_len as usize)
        .ok_or(STATUS_INVALID_PARAMETER)?;
    fetch(ctx, info.tag, tag_bytes)?;
    let mut gcm = Gcm::new(
        &key.aes,
        input(ctx, info.nonce, info.nonce_len)?,
        input(ctx, info.aad, info.aad_len)?,
    );
    pieces(ctx, call, len, len, 0, |piece| gcm.apply(decrypt, piece))?;
    let made = gcm.tag();
    let made = made
        .get(..info.tag_len as usize)
        .ok_or(STATUS_INVALID_PARAMETER)?;
    if decrypt {
        // All bytes are compared, however early they differ.
        let difference = made
            .iter()
            .zip(&given)
            .fold(0u8, |seen, (a, b)| seen | (a ^ b));
        if difference != 0 {
            // No plain text of a message that isn't authentic stays with the program.
            if call.output != 0 {
                pieces(ctx, call, len, 0, 0, |_| {})?;
            }
            return Err(STATUS_AUTH_TAG_MISMATCH);
        }
        Ok(())
    } else {
        output(ctx, info.tag, made)
    }
}
