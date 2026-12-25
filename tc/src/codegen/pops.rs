//! What the functions behind the import table take off the stack (deusex-web issue 2972), as
//! `facts::Outside`'s words: a builtin by its signature (`winapi::EXPORT_POPS`), a function of
//! another module of the program (tc --layout) by its own `ret`s. One that isn't known gets no
//! word, and the log says so: the facts then solve it as a callee nothing is known of.

use super::func;
use super::tcir_facts::facts::pops::{OUT_NO_RETURN, out_pops};
use crate::layout::Layout;
use crate::{Import, Module};
use iced_x86::{Decoder, DecoderOptions, FlowControl, Mnemonic};
use std::collections::{BTreeSet, HashMap};

/// Whether the builtin (its hint, "dll::func_stdcall") never returns to its caller.
pub(super) fn no_return(hint: &str) -> bool {
    matches!(
        func::builtin_base_name(hint),
        "ExitProcess"
            | "ExitThread"
            | "FatalExit"
            | "FatalAppExitA"
            | "FatalAppExitW"
            | "exit"
            | "_exit"
            | "_Exit"
            | "quick_exit"
            | "abort"
            | "_amsg_exit"
            | "_endthread"
            | "_endthreadex"
            | "longjmp"
            | "_CxxThrowException"
    )
}

/// The builtin (its hint, "dll::func_stdcall") takes these bytes, doesn't come back, or isn't
/// known (0).
pub(super) fn builtin(hint: &str) -> u32 {
    let key = hint.strip_suffix("_stdcall").unwrap_or(hint);
    if no_return(hint) {
        return OUT_NO_RETURN;
    }
    let table = winapi::EXPORT_POPS;
    match table.binary_search_by(|(k, _)| (*k).cmp(key)) {
        Ok(i) if table[i].1 != u16::MAX => out_pops(table[i].1 as u32),
        Ok(_) => by_hand(key).map_or(0, out_pops),
        Err(_) => 0,
    }
}

/// The wrappers written without `#[dllexport]`: cdecl helpers of the C runtime and its
/// exception classes' members (thiscall), whose decorated names end in their arguments.
fn by_hand(key: &str) -> Option<u32> {
    let name = key.rsplit("::").next()?;
    match name {
        "__RTtypeid" | "__RTDynamicCast" | "__RTCastToVoid" | "__CxxFrameHandler"
        | "__CxxFrameHandler2" | "__CxxFrameHandler3" | "_except_handler3" => return Some(0),
        "RaiseException" => return Some(16),
        _ => {}
    }
    let member = ["QAE", "UAE", "AAE", "QBE", "UBE"];
    if !member.iter().any(|m| name.contains(m)) {
        return None;
    }
    if name.ends_with("XZ") {
        Some(0)
    } else if name.ends_with("DH_Z") {
        Some(8)
    } else {
        name.ends_with("_Z").then_some(4)
    }
}

/// The word per import table slot of the module.
pub(super) fn slots(module: &Module, layout: Option<&Layout>) -> HashMap<u32, u32> {
    let Module::Windows(m) = module else {
        return HashMap::new();
    };
    let mut images: HashMap<String, Option<(u32, Vec<u8>)>> = HashMap::new();
    let mut out = HashMap::new();
    let mut unknown = Vec::new();
    for i in m.imports.iter().filter(|i| !i.data) {
        let word = match i.module {
            false => builtin(&format!("{}::{}", i.dll, i.func)),
            true => {
                let image = images.entry(i.dll.clone()).or_insert_with(|| {
                    let m = layout?.module(&i.dll)?;
                    Some((m.base, m.image().ok()?))
                });
                let pops = image
                    .as_ref()
                    .and_then(|(base, code)| exported(code, i.addr.checked_sub(*base)?));
                pops.map_or(0, out_pops)
            }
        };
        match word {
            0 => unknown.push(name(i)),
            w => _ = out.insert(i.iat_addr, w),
        }
    }
    if !unknown.is_empty() {
        log::info!(
            "imports whose stack cleanup isn't known ({}): {}",
            unknown.len(),
            unknown.join(" ")
        );
    }
    out
}

fn name(i: &Import) -> String {
    format!("{}::{}", i.dll, i.func)
}

/// The bytes the function at `rva` of a module's image pops: what each `ret` found on the ways
/// from its entry says, if they agree.
pub(super) fn exported(image: &[u8], rva: u32) -> Option<u32> {
    let mut pops = None;
    let (mut todo, mut seen) = (vec![rva], BTreeSet::new());
    while let Some(at) = todo.pop() {
        let code = image.get(at as usize..)?;
        for i in Decoder::with_ip(32, code, at as u64, DecoderOptions::NONE).iter() {
            if !seen.insert(i.ip32()) || i.is_invalid() || i.mnemonic() == Mnemonic::Int3 {
                break;
            }
            if seen.len() > 20_000 {
                return None;
            }
            match i.flow_control() {
                FlowControl::Return => {
                    let n = if i.op_count() == 1 {
                        i.immediate16()
                    } else {
                        0
                    };
                    if pops.is_some_and(|p| p != n as u32) {
                        return None;
                    }
                    pops = Some(n as u32);
                    break;
                }
                FlowControl::ConditionalBranch => todo.push(i.near_branch32()),
                FlowControl::UnconditionalBranch => {
                    todo.push(i.near_branch32());
                    break;
                }
                FlowControl::IndirectBranch | FlowControl::Exception => break,
                _ => {}
            }
        }
    }
    pops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn by_signature() {
        // Sleep(ms), a cdecl function, one that doesn't return, one there is nothing of.
        assert_eq!(builtin("kernel32::Sleep_stdcall"), out_pops(4));
        assert_eq!(builtin("kernel32::CreateFileA_stdcall"), out_pops(28));
        assert_eq!(builtin("msvcrt::memcpy_stdcall"), out_pops(0));
        assert_eq!(builtin("kernel32::ExitProcess_stdcall"), OUT_NO_RETURN);
        assert_eq!(builtin("stub_imports::a__b_stdcall"), 0);
        // By hand: exception::exception(const char* const&) and ~exception.
        assert_eq!(by_hand("msvcrt::__0exception__QAE_ABQBD_Z"), Some(4));
        assert_eq!(by_hand("msvcrt::__1exception__UAE_XZ"), Some(0));
        assert_eq!(by_hand("msvcrt::_EH_prolog"), None);
    }

    #[test]
    fn of_another_module() {
        // jne +4; ret 8; nop; ret 8
        let two = [0x75, 4, 0xc2, 8, 0, 0x90, 0xc2, 8, 0];
        assert_eq!(exported(&two, 0), Some(8));
        // The same with a plain ret on the other way.
        let mut mixed = two;
        mixed[6..].fill(0xc3);
        assert_eq!(exported(&mixed, 0), None);
        // jmp [0]: another module's slot.
        assert_eq!(exported(&[0xff, 0x25, 0, 0, 0, 0], 0), None);
    }
}
