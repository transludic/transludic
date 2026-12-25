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
    fn name(&self, i: usize) -> &'static str {
        let start = i.checked_sub(1).map_or(0, |before| self.ends[before].0);
        &self.names[start as usize..self.ends[i].0 as usize]
    }

    /// The address of the export `name`.
    pub fn find(&self, name: &str) -> Option<u32> {
        let (mut lo, mut hi) = (0, self.ends.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.name(mid).cmp(name) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Equal => return Some(self.ends[mid].1),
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
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

/// For `module_exports!`: the length of ModuleExports::names.
pub const fn names_len(exports: &[(&str, u32)]) -> usize {
    let (mut len, mut i) = (0, 0);
    while i < exports.len() {
        assert!(
            i == 0 || before(exports[i - 1].0, exports[i].0),
            "exports out of order"
        );
        len += exports[i].0.len();
        i += 1;
    }
    len
}

/// For `module_exports!`: ModuleExports::names.
pub const fn names<const LEN: usize>(exports: &[(&str, u32)]) -> [u8; LEN] {
    let mut names = [0; LEN];
    let (mut at, mut i) = (0, 0);
    while i < exports.len() {
        let name = exports[i].0.as_bytes();
        let mut j = 0;
        while j < name.len() {
            names[at] = name[j];
            at += 1;
            j += 1;
        }
        i += 1;
    }
    names
}

/// For `module_exports!`: ModuleExports::ends.
pub const fn ends<const N: usize>(exports: &[(&str, u32)]) -> [(u32, u32); N] {
    let mut ends = [(0, 0); N];
    let (mut at, mut i) = (0, 0);
    while i < N {
        at += exports[i].0.len();
        ends[i] = (at as u32, exports[i].1);
        i += 1;
    }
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
