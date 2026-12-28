// provenance: clean Microsoft's IStream and GdipCreateBitmapFromStream pages, recorded runs of gdip22.c
//! GdipCreateBitmapFromStream: all of the program's IStream is read, from its start, through the
//! object's vtable, then decoded. No lock of ours is held while the program's methods run.
//! A failed Seek or Read ends it, with a status by its HRESULT (the `program's stream` rows of
//! gdip_rev.c).

use runtime::Context;

use super::image::{self, MAX_BYTES};
use super::{GENERIC_ERROR, INVALID_PARAMETER, OUT_OF_MEMORY, Object, codec, pointer};
use crate::Uptr;
use crate::guest;

// IStream's vtable: IUnknown's three, then ISequentialStream's Read and Write, then Seek.
const READ: u32 = 3;
const SEEK: u32 = 5;

const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;

/// What one Read asks for.
const CHUNK: u32 = 0x1_0000;
/// The heap block of a read: pcbRead, then the bytes.
const DATA: u32 = 8;

/// Call method `slot` of the program's object; None if there is no code to call.
fn call(ctx: &mut Context, this: u32, slot: u32, args: &[u32]) -> Option<u32> {
    let vtable = u32::try_from(guest::read_ptr(ctx, this)?).ok()?;
    let entry = vtable.checked_add(slot.checked_mul(guest::ptr_size(ctx))?)?;
    let method = u32::try_from(guest::read_ptr(ctx, entry)?).ok()?;
    let method = ctx.try_indirect32(method)?;
    let mut all = vec![this];
    all.extend_from_slice(args);
    Some(ctx.call_guest(method, &all))
}

/// The status that a method's HRESULT stands for; a failed one is negative.
fn succeeded(result: u32) -> Result<(), u32> {
    match result {
        E_OUTOFMEMORY => Err(OUT_OF_MEMORY),
        E_INVALIDARG => Err(INVALID_PARAMETER),
        r if (r as i32) < 0 => Err(GENERIC_ERROR),
        _ => Ok(()),
    }
}

/// The stream's bytes, read into `block`.
fn read(ctx: &mut Context, stream: u32, block: u32) -> Result<Vec<u8>, u32> {
    // Seek to the start (STREAM_SEEK_SET is 0): the offset is one argument of a 64-bit call and
    // two of a 32-bit one.
    let to_start: &[u32] = if ctx.cpu.long_mode() {
        &[0, 0, 0]
    } else {
        &[0, 0, 0, 0]
    };
    succeeded(call(ctx, stream, SEEK, to_start).ok_or(INVALID_PARAMETER)?)?;
    let data = block.checked_add(DATA).ok_or(OUT_OF_MEMORY)?;
    let mut all = Vec::new();
    loop {
        if !guest::fill(&mut ctx.memory, block, DATA as usize, 0) {
            return Err(OUT_OF_MEMORY);
        }
        let result = call(ctx, stream, READ, &[data, CHUNK, block]).ok_or(INVALID_PARAMETER)?;
        succeeded(result)?;
        let got = super::read_u32(ctx, block).unwrap_or(0).min(CHUNK) as usize;
        if got == 0 {
            return Ok(all);
        }
        if all.len().saturating_add(got) > MAX_BYTES as usize || all.try_reserve(got).is_err() {
            return Err(OUT_OF_MEMORY);
        }
        let bytes = guest::user_bytes(&ctx.memory, data, got).ok_or(OUT_OF_MEMORY)?;
        all.extend_from_slice(bytes);
    }
}

fn read_all(ctx: &mut Context, stream: u32) -> Result<Vec<u8>, u32> {
    let size = CHUNK.saturating_add(DATA);
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let flags = crate::kernel32::HEAP_FLAGS::empty();
    let block = crate::kernel32::HeapAlloc(ctx, heap, flags, size);
    if block == 0 {
        return Err(OUT_OF_MEMORY);
    }
    let result = read(ctx, stream, block);
    crate::kernel32::HeapFree(ctx, heap, 0u32, crate::Ptr::new(block));
    result
}

pub fn from_stream(ctx: &mut Context, stream: Uptr, out: Uptr) -> u32 {
    let (Some(stream), Some(out)) = (pointer(stream), pointer(out)) else {
        return INVALID_PARAMETER;
    };
    let decoded = read_all(ctx, stream).and_then(|bytes| codec::decode(&bytes));
    match decoded {
        Ok(bitmap) => image::hand_out(ctx, out, Object::Image(Box::new(bitmap))),
        Err(status) => status,
    }
}
