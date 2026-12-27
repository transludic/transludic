//! What GetProcAddress and GetModuleHandle find of the builtin DLLs in a translated program:
//! constants, written when it is translated (tc tables.rs). `register_export` is for what a
//! program without such tables has (pe-interp's, and tests).

/// A builtin DLL's exports: the functions the translator reserved an address for, by name (an
/// export by ordinal is named `ordinal<n>`). A DLL without any is loaded all the same.
#[derive(Clone, Copy)]
pub struct ModuleExports {
    /// Lowercase and without ".dll".
    pub dll: &'static str,
    /// The names one after the other, in ascending order.
    pub names: &'static str,
    /// For each name, where it ends in `names`, and the function's address.
    pub ends: &'static [(u32, u32)],
}

impl ModuleExports {
    /// The name and the address of the export at `i`. None past the last one, and where `ends`
    /// doesn't fit `names`, which no table from `module_exports!` has.
    fn export(&self, i: usize) -> Option<(&'static str, u32)> {
        let start = match i.checked_sub(1) {
            Some(before) => self.ends.get(before)?.0,
            None => 0,
        };
        let &(end, addr) = self.ends.get(i)?;
        Some((self.names.get(start as usize..end as usize)?, addr))
    }

    /// The address of the export `name`.
    pub fn find(&self, name: &str) -> Option<u32> {
        let (mut lo, mut hi) = (0usize, self.ends.len());
        while lo < hi {
            let mid = lo.midpoint(hi);
            let Some((at, addr)) = self.export(mid) else {
                log::error!(
                    "{}: its export table is wrong at entry {mid}: {name} not found",
                    self.dll
                );
                return None;
            };
            match at.cmp(name) {
                std::cmp::Ordering::Less => lo = mid.saturating_add(1),
                std::cmp::Ordering::Equal => return Some(addr),
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }

    /// Whether an export is at `addr`.
    pub fn has_address(&self, addr: u32) -> bool {
        self.ends.iter().any(|e| e.1 == addr)
    }
}

/// A `ModuleExports` constant from a DLL's name and its constant exports
/// `[(name, address); N]`, computed by the compiler: names out of order don't compile.
#[macro_export]
macro_rules! module_exports {
    ($dll:expr, $rows:expr) => {{
        const EXPORTS: &[(&str, u32)] = &$rows;
        const LEN: usize = $crate::kernel32::export_table::names_len(EXPORTS);
        static NAMES: [u8; LEN] = $crate::kernel32::export_table::names(EXPORTS);
        static ENDS: [(u32, u32); EXPORTS.len()] = $crate::kernel32::export_table::ends(EXPORTS);
        $crate::kernel32::ModuleExports {
            dll: $dll,
            names: match std::str::from_utf8(&NAMES) {
                Ok(names) => names,
                Err(_) => panic!("not UTF-8"),
            },
            ends: &ENDS,
        }
    }};
}

/// Whether `a` sorts before `b`, as `str`'s order has it.
const fn before(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while let ([x, after_x @ ..], [y, after_y @ ..]) = (a, b) {
        if *x != *y {
            return *x < *y;
        }
        (a, b) = (after_x, after_y);
    }
    a.len() < b.len()
}

/// For `module_exports!`: the length of ModuleExports::names.
pub const fn names_len(mut exports: &[(&str, u32)]) -> usize {
    let mut len = 0usize;
    while let [(name, _), rest @ ..] = exports {
        if let [(next, _), ..] = rest {
            assert!(before(name, next), "exports out of order");
        }
        // (No array has the length this stops at.)
        len = len.saturating_add(name.len());
        exports = rest;
    }
    len
}

/// For `module_exports!`: ModuleExports::names. A LEN that isn't `names_len` doesn't compile.
pub const fn names<const LEN: usize>(mut exports: &[(&str, u32)]) -> [u8; LEN] {
    let mut names = [0; LEN];
    let mut left: &mut [u8] = &mut names;
    while let [(name, _), rest @ ..] = exports {
        let mut bytes = name.as_bytes();
        while let [byte, more @ ..] = bytes {
            let [to, after @ ..] = left else {
                break;
            };
            *to = *byte;
            left = after;
            bytes = more;
        }
        assert!(bytes.is_empty(), "the names are longer than LEN");
        exports = rest;
    }
    assert!(left.is_empty(), "the names are shorter than LEN");
    names
}

/// For `module_exports!`: ModuleExports::ends. An N that isn't the number of exports doesn't
/// compile.
pub const fn ends<const N: usize>(mut exports: &[(&str, u32)]) -> [(u32, u32); N] {
    let mut ends = [(0, 0); N];
    let mut left: &mut [(u32, u32)] = &mut ends;
    let mut at = 0usize;
    while let [(name, addr), rest @ ..] = exports {
        let [end, after @ ..] = left else {
            break;
        };
        at = at.saturating_add(name.len());
        assert!(at <= u32::MAX as usize, "the names are too long");
        *end = (at as u32, *addr);
        left = after;
        exports = rest;
    }
    assert!(
        exports.is_empty() && left.is_empty(),
        "N is not the number of exports"
    );
    ends
}

#[cfg(test)]
mod tests {
    use super::ModuleExports;
    use crate::kernel32::{DLLs, Exports};

    static TABLES: &[ModuleExports] = &[
        module_exports!(
            "winmm",
            [
                ("PlaySound", 0xfafb_0004),
                ("PlaySoundA", 0xfafb_0005),
                ("ordinal2", 0xfafb_0006),
                ("timeGetTime", 0xfafb_0007),
            ]
        ),
        module_exports!("ole32", []),
        module_exports!("kernel32", [("Sleep", 0xfafb_0001)]),
    ];

    /// By name and by ordinal, in two DLLs: the first, the last and missing ones; a DLL without
    /// exports is loaded; handles are in the tables' order, and an address finds its DLL.
    #[test]
    fn exports_by_name_and_ordinal() {
        let mut dlls = Exports::default();
        dlls.add_exports(TABLES);
        let winmm = dlls.load_library("C:\\Windows\\WINMM.DLL");
        let kernel32 = dlls.module_handle("kernel32").unwrap();
        for (h, name, addr) in [
            (winmm, "PlaySound", 0xfafb_0004),
            (winmm, "PlaySoundA", 0xfafb_0005),
            (winmm, "ordinal2", 0xfafb_0006),
            (winmm, "timeGetTime", 0xfafb_0007),
            (winmm, "ordinal3", 0),
            (winmm, "PlaySoundW", 0),
            (winmm, "", 0),
            (winmm, "A", 0),
            (winmm, "z", 0),
            (winmm, "Sleep", 0),
            (kernel32, "Sleep", 0xfafb_0001),
            (kernel32, "timeGetTime", 0),
        ] {
            assert_eq!(dlls.get_proc_address(h, name), addr, "{name}");
        }
        let ole32 = dlls.module_handle("ole32.dll").unwrap();
        assert_eq!((ole32 - winmm, kernel32 - winmm), (1, 2));
        assert_eq!(dlls.get_proc_address(ole32, "Sleep"), 0);
        assert_eq!(dlls.module_handle("user32"), None);
        assert_eq!(dlls.module_name(ole32).as_deref(), Some("ole32"));
        assert_eq!(dlls.module_name(kernel32 + 1), None);
        assert_eq!(dlls.module_of_address(0xfafb_0001), Some(kernel32));
        assert_eq!(dlls.module_of_address(0xfafb_0002), None);
        // One registered while the program runs is found beside them.
        dlls.register_export("Kernel32.DLL", "Beep", 0xfafb_0002);
        dlls.register_export("user32", "MessageBeep", 0xfafb_0003);
        assert_eq!(dlls.get_proc_address(kernel32, "Beep"), 0xfafb_0002);
        assert_eq!(dlls.get_proc_address(kernel32, "Sleep"), 0xfafb_0001);
        assert_eq!(dlls.module_handle("user32"), Some(kernel32 + 1));
    }
}
