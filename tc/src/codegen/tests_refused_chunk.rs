//! Flags over a jump table whose arms are in another chunk of a split function: the arm reads what
//! the bounds check before the table left, as on the CPU. The jump leaves the chunk for the
//! trampoline by the way out a `ret` takes (front.rs, `End::JmpInd` of a chunk), and a `ret` stores
//! the flags only where a caller reads them; nobody calls this function.

use super::tests_tcexec_refused_cases::Body;
use super::*;
use iced_x86::IcedError;
use iced_x86::code_asm::{dword_ptr, eax, ecx, edi};

fn over_a_table(a: &mut CodeAssembler, e: &Env) -> Result<(), IcedError> {
    let mut arm = [(); 4].map(|_| a.create_label());
    let mut other = a.create_label();
    let mut end = a.create_label();
    // eax is the run's number: below 3 carry, at 3 none, above it no arm.
    a.cmp(eax, 3)?;
    a.ja(other)?;
    a.jmp(dword_ptr(eax * 4 + e.table as i32))?;
    for (n, l) in arm.iter_mut().enumerate() {
        a.set_label(l)?;
        e.labels.borrow_mut().push(*l);
        if n == 1 {
            a.jb(end)?;
            a.mov(ecx, 0x77)?;
        } else {
            a.sbb(ecx, ecx)?;
        }
        a.jmp(end)?;
    }
    a.set_label(&mut other)?;
    a.mov(ecx, 0x99)?;
    a.set_label(&mut end)?;
    a.mov(dword_ptr(edi), ecx)?;
    a.ret()
}

fn table_to_another_chunk() -> Case {
    Case {
        name: "flags_over_a_table_to_another_chunk",
        fns: vec![over_a_table as Body],
        alone: &[],
        jumps: &[],
        flags: false,
        import: None,
        known_wrong: None,
        undefined_flags: None,
    }
}

#[test]
fn flags_reach_a_table_arm_in_another_chunk() {
    // The bounds check and the jump are the first chunk.
    in_child("chunk::table_child", &[("TC_MAX_FUNC_BLOCKS", "2")]);
}

#[test]
#[ignore = "flags_reach_a_table_arm_in_another_chunk runs it, with tc's environment"]
fn table_child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let p = program(vec![table_to_another_chunk()]);
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let l = load(&out);
    let code = |pc: u32| l.owner[&pc].unwrap_or_else(|| panic!("{pc:#x} isn't compiled"));
    let whole = p.at[0][0];
    for n in 0..4 {
        let at = (TABLES - IMAGE) as usize + 4 * n;
        let arm = u32::from_le_bytes(p.image[at..][..4].try_into().unwrap());
        assert_eq!(code(arm).of, whole, "arm {n} is part of the function");
        assert_ne!(code(arm).at, code(whole).at, "arm {n} is in another chunk");
    }
    let bad = run_all(&p, l);
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}
