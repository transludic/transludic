//! The one thing asked of a program's shaders: do they need cull distances?
//! (SPIR-V specification: "Physical Layout of a SPIR-V Module and Instruction", "Logical Layout of a
//! Module", OpCapability.)

const MAGIC: u32 = 0x0723_0203;
const OP_CAPABILITY: u32 = 17;
const CULL_DISTANCE: u32 = 33;

/// Does the module declare the capability CullDistance? The capabilities come first in a module, so
/// the scan ends at the first other instruction. What isn't a module is for the driver to refuse.
pub fn declares_cull_distance(module: &[u32]) -> bool {
    let Some((&[magic, _version, _generator, _bound, _schema], mut rest)) =
        module.split_first_chunk()
    else {
        return false;
    };
    if magic != MAGIC {
        return false;
    }
    while let Some(&[first, capability]) = rest.first_chunk() {
        // An instruction's first word: its length in words above, its opcode below.
        let (words, opcode) = ((first >> 16) as usize, first & 0xffff);
        if opcode != OP_CAPABILITY || words < 2 {
            return false;
        }
        if capability == CULL_DISTANCE {
            return true;
        }
        rest = rest.get(words..).unwrap_or_default();
    }
    false
}

/// # Safety
/// `code` is valid for `bytes` bytes.
pub unsafe fn code_declares_cull_distance(code: *const u32, bytes: usize) -> bool {
    if code.is_null() || !code.is_aligned() {
        return false;
    }
    // SAFETY: whole words of it.
    declares_cull_distance(unsafe { std::slice::from_raw_parts(code, bytes.wrapping_div(4)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHADER: u32 = 1;
    const CLIP_DISTANCE: u32 = 32;

    /// A module's five header words, then these.
    fn module(rest: &[u32]) -> Vec<u32> {
        [&[MAGIC, 0x0001_0000, 0, 100, 0], rest].concat()
    }

    fn capability(c: u32) -> [u32; 2] {
        [2 << 16 | OP_CAPABILITY, c]
    }

    #[test]
    fn finds_the_capability_wherever_it_stands() {
        let one = capability(CULL_DISTANCE);
        assert!(declares_cull_distance(&module(&one)));
        let three = [capability(SHADER), capability(CLIP_DISTANCE), one].concat();
        assert!(declares_cull_distance(&module(&three)));
    }

    #[test]
    fn nothing_else_counts() {
        let others = [capability(SHADER), capability(CLIP_DISTANCE)].concat();
        assert!(!declares_cull_distance(&module(&others)));
        // OpMemoryModel Logical GLSL450 ends the capabilities; the same words later are operands.
        let later = [
            &others[..],
            &[3 << 16 | 14, 0, 1],
            &capability(CULL_DISTANCE),
        ]
        .concat();
        assert!(!declares_cull_distance(&module(&later)));
    }

    #[test]
    fn what_is_no_module_is_left_to_the_driver() {
        let no = |m: &[u32]| assert!(!declares_cull_distance(m), "{m:x?}");
        no(&[]);
        no(&[MAGIC, 0, 0, 0]);
        no(&module(&[OP_CAPABILITY, CULL_DISTANCE]));
        no(&module(&[2 << 16 | OP_CAPABILITY]));
        no(&module(&[0xffff << 16 | OP_CAPABILITY, SHADER]));
        let mut other = module(&capability(CULL_DISTANCE));
        other[0] = MAGIC.swap_bytes();
        no(&other);
    }
}
