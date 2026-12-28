use super::*;

#[test]
fn shell32_pidl_malloc_and_extract_icon_ex() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::shell32_pidl_malloc_and_extract_icon_ex"),
        || {
            let root =
                std::env::temp_dir().join(format!("winapi-shell32-extra-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("app.exe"), b"MZ").unwrap();
            std::env::set_current_dir(&root).unwrap();

            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x4_0000);

            // SHGetSpecialFolderLocation + SHGetPathFromIDListA/W round-trip
            let ppidl = 0x1_0000;
            let path_a = 0x1_0100;
            let path_w = 0x1_0400;
            assert_eq!(
                SHGetSpecialFolderLocation(&mut ctx, 0, 0x05, 0),
                E_INVALIDARG
            );
            assert_eq!(
                SHGetSpecialFolderLocation(&mut ctx, 0, 0x7f, ppidl),
                E_INVALIDARG
            );
            assert_eq!(SHGetSpecialFolderLocation(&mut ctx, 0, 0x05, ppidl), 0); // CSIDL_PERSONAL
            let pidl = ctx.memory.read::<u32>(ppidl);
            assert_ne!(pidl, 0);
            assert!(SHGetPathFromIDListA(&mut ctx, pidl, path_a));
            assert_eq!(ctx.memory.read_str(path_a), "C:\\Users\\Player\\Documents");
            assert!(SHGetPathFromIDListW(&mut ctx, pidl, path_w));
            assert_eq!(
                ctx.memory.read_wstr(path_w).to_string_lossy(),
                "C:\\Users\\Player\\Documents"
            );
            crate::ole32::CoTaskMemFree(&mut ctx, pidl);

            // Empty desktop PIDL ({0, 0}) resolves to Desktop path.
            let desk_pidl = 0x1_0800;
            ctx.memory.write::<u16>(desk_pidl, 0);
            assert!(SHGetPathFromIDListA(&mut ctx, desk_pidl, path_a));
            assert_eq!(ctx.memory.read_str(path_a), "C:\\Users\\Player\\Desktop");
            assert!(!SHGetPathFromIDListA(&mut ctx, 0, path_a));

            // SHGetMalloc rejects NULL with E_INVALIDARG.
            assert_eq!(SHGetMalloc(&mut ctx, 0), E_INVALIDARG);

            // SHGetDesktopFolder is refused with a NULL folder.
            ctx.memory.write::<u32>(ppidl, 0x1234);
            assert_eq!(SHGetDesktopFolder(&mut ctx, ppidl), 0x8000_4001);
            assert_eq!(ctx.memory.read::<u32>(ppidl), 0);

            // ExtractIconExW: count query (-1), extraction (0), missing file (u32::MAX: Wine run
            // extracticon.c). One stand-in icon, counted once for both arrays, is our choice
            // (that run: 2 for one icon with both arrays).
            let file_w = 0x1_1400;
            let large_out = 0x1_1600;
            let small_out = 0x1_1604;
            let w_app: Vec<u8> = "app.exe\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, file_w, &w_app);
            assert_eq!(ExtractIconExW(&mut ctx, file_w, -1, 0, 0, 0), 1);
            assert_eq!(
                ExtractIconExW(&mut ctx, file_w, 0, large_out, small_out, 1),
                1
            );
            assert_ne!(ctx.memory.read::<u32>(large_out), 0);
            assert_ne!(ctx.memory.read::<u32>(small_out), 0);
            let w_missing: Vec<u8> = "nope.exe\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, file_w, &w_missing);
            assert_eq!(
                ExtractIconExW(&mut ctx, file_w, 0, large_out, small_out, 1),
                u32::MAX
            );

            let _ = std::fs::remove_dir_all(&root);
        },
    );
}

const NAME: u32 = 0x1_0000;
const DIR: u32 = 0x1_0400;
const OUT: u32 = 0x1_0800;
const SMALL: u32 = 0x1_0900;
const E_FAIL: u32 = 0x8000_4005;

/// Runs `body` in a process of its own, its current directory an empty one that is removed
/// afterwards.
fn in_empty_dir(name: &str, body: fn(&mut Context)) {
    crate::test_util::in_own_process(name, || {
        let root = std::env::temp_dir().join(format!("winapi-shell32-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::env::set_current_dir(&root).unwrap();
        let mut ctx = crate::test_util::context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x4_0000);
        body(&mut ctx);
        let _ = std::fs::remove_dir_all(&root);
    });
}

/// Makes a guest file and the directories it is in.
fn touch(name: &str) {
    let path = crate::kernel32::resolve_path(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"MZ").unwrap();
}

/// A name in the current directory, in full.
fn here(ctx: &mut Context, name: &str) -> String {
    crate::kernel32::GetCurrentDirectoryA(ctx, 260, crate::Ptr::new(OUT));
    let cwd = ctx.memory.read_str(OUT).to_string();
    format!("{}\\{name}", cwd.trim_end_matches('\\'))
}

/// FindExecutableA's return value (33 for every one above 32) and what it wrote.
fn find(ctx: &mut Context, name: &str, dir: Option<&str>) -> (u32, String) {
    let put = |ctx: &mut Context, at, text: &str| {
        crate::guest::write_bytes(&mut ctx.memory, at, format!("{text}\0").as_bytes());
    };
    put(ctx, NAME, name);
    put(ctx, DIR, dir.unwrap_or(""));
    put(ctx, OUT, "your word");
    let found = FindExecutableA(ctx, NAME, if dir.is_some() { DIR } else { 0 }, OUT);
    (found.min(33), ctx.memory.read_str(OUT).to_string())
}

fn none(code: u32) -> (u32, String) {
    (code, String::new())
}

/// Wine test dlls/shell32/tests/shlexec.c test_find_executable, 2046-2063: a program of the
/// system directory is found from anywhere; a directory has no program (31).
#[test]
fn find_executable_searches_the_system_directory() {
    in_empty_dir(
        concat!(
            module_path!(),
            "::find_executable_searches_the_system_directory"
        ),
        |ctx| {
            let notepad = format!("{}\\notepad.exe", crate::kernel32::SYSTEM_DIR);
            touch(&notepad);
            touch("other\\x.txt");
            let found = (33, notepad);
            assert_eq!(find(ctx, "notepad.exe", None), found);
            assert_eq!(find(ctx, "notepad.exe", Some("other")), found);
            // Wine run shellfind.c: also without the extension, and with a directory that
            // doesn't exist.
            assert_eq!(find(ctx, "notepad", None), found);
            assert_eq!(find(ctx, "notepad.exe", Some("nowhere")), found);
            for dir in ["other", "other\\", ".\\other"] {
                assert_eq!(find(ctx, dir, None), none(31), "{dir}");
            }
            let full = here(ctx, "other");
            assert_eq!(find(ctx, &full, None), none(31));
        },
    );
}

/// Wine run shellfind.c: the result is the full path; `lpDirectory`, when it exists, stands in
/// for the current directory.
#[test]
fn find_executable_gives_the_full_path() {
    in_empty_dir(
        concat!(module_path!(), "::find_executable_gives_the_full_path"),
        |ctx| {
            for name in [
                "app.exe",
                "sub\\inner.exe",
                "notes.txt",
                "plain",
                "other\\elsewhere.exe",
            ] {
                touch(name);
            }
            let app = (33, here(ctx, "app.exe"));
            assert_eq!(find(ctx, "app.exe", None), app);
            assert_eq!(find(ctx, ".\\app.exe", None), app);
            assert_eq!(find(ctx, "app.exe", Some("")), app);
            assert_eq!(find(ctx, "app.exe", Some("nowhere")), app);
            assert_eq!(find(ctx, &app.1, Some("other")), app);
            assert_eq!(find(ctx, "app.exe", Some("other")), none(2));
            assert_eq!(find(ctx, ".\\app.exe", Some("other")), none(2));
            let inner = (33, here(ctx, "sub\\inner.exe"));
            assert_eq!(find(ctx, "sub\\inner.exe", None), inner);
            assert_eq!(find(ctx, "sub\\inner", None), inner);
            let elsewhere = (33, here(ctx, "other\\elsewhere.exe"));
            assert_eq!(find(ctx, "elsewhere.exe", Some("other")), elsewhere);
            assert_eq!(find(ctx, "elsewhere.exe", None), none(2));
            // Files without a program, and no file.
            assert_eq!(find(ctx, "notes.txt", None), none(31));
            assert_eq!(find(ctx, "plain", None), none(31));
            assert_eq!(find(ctx, "notes", None), none(2));
            assert_eq!(find(ctx, "missing.exe", None), none(2));
            assert_eq!(FindExecutableA(ctx, 0, 0, OUT), 2);
        },
    );
}

/// Wine runs shellfind3.c and shell32_find_executable.c: a name without an extension is tried with
/// .pif, .com, .exe, .bat, .lnk and .cmd in each directory in turn, and only then as it is.
#[test]
fn find_executable_tries_the_extensions_of_programs() {
    in_empty_dir(
        concat!(
            module_path!(),
            "::find_executable_tries_the_extensions_of_programs"
        ),
        |ctx| {
            for ext in ["", ".cmd", ".bat", ".exe", ".com", ".pif"] {
                touch(&format!("multi{ext}"));
            }
            for ext in [".pif", ".com", ".exe", ".bat"] {
                let first = here(ctx, &format!("multi{ext}"));
                assert_eq!(find(ctx, "multi", None), (33, first.clone()));
                std::fs::remove_file(crate::kernel32::resolve_path(&first)).unwrap();
            }
            let last = (33, here(ctx, "multi.cmd"));
            assert_eq!(find(ctx, "multi", None), last);

            let system = crate::kernel32::SYSTEM_DIR;
            touch("one.exe");
            touch(&format!("{system}\\one.pif"));
            let one = (33, here(ctx, "one.exe"));
            assert_eq!(find(ctx, "one", None), one);
            touch("two");
            touch(&format!("{system}\\two.exe"));
            assert_eq!(find(ctx, "two", None), (33, format!("{system}\\two.exe")));
            // Another extension isn't replaced.
            touch("a.b.exe");
            assert_eq!(find(ctx, "a.b", None), none(2));
        },
    );
}

/// ExtractIconExA's return value and the first two entries of both arrays (0xbad before).
fn extract(ctx: &mut Context, name: &str, index: i32, icons: u32) -> (u32, [u32; 2], [u32; 2]) {
    crate::guest::write_bytes(&mut ctx.memory, NAME, format!("{name}\0").as_bytes());
    ctx.memory.write::<[u32; 2]>(OUT, [0xbad; 2]);
    ctx.memory.write::<[u32; 2]>(SMALL, [0xbad; 2]);
    let n = ExtractIconExA(ctx, NAME, index, OUT, SMALL, icons);
    (n, ctx.memory.read(OUT), ctx.memory.read(SMALL))
}

/// How often a faked line about ExtractIconEx that has `word` in it was logged.
fn faked_about(word: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, area, what, _)| {
            *area == "shell32" && what.starts_with("ExtractIconEx") && what.contains(word)
        })
        .map(|(.., n)| n)
        .sum()
}

/// Wine run extracticon.c: a file is looked for as SearchPath does, one that isn't there is
/// UINT_MAX with ERROR_FILE_NOT_FOUND; a directory has no icons (ERROR_PATH_NOT_FOUND).
#[test]
fn extract_icon_ex_searches_for_the_file() {
    in_empty_dir(
        concat!(module_path!(), "::extract_icon_ex_searches_for_the_file"),
        |ctx| {
            touch(&format!("{}\\icons.dll", crate::kernel32::SYSTEM_DIR));
            touch("dir\\x.txt");
            crate::guest::write_bytes(&mut ctx.memory, NAME, b"icons.dll\0");
            assert_eq!(ExtractIconExA(ctx, NAME, -1, 0, 0, 0), 1);
            let (n, large, small) = extract(ctx, "icons.dll", 0, 1);
            assert_eq!(n, 1); // Our choice; Wine counts 2 with both arrays.
            assert!(large[0] != 0 && large[0] != 0xbad && small[0] != 0 && small[0] != 0xbad);

            crate::kernel32::set_last_error(0);
            assert_eq!(extract(ctx, "missing.dll", 0, 1).0, u32::MAX);
            assert_eq!(crate::kernel32::last_error(), 2);
            let (n, large, _) = extract(ctx, "dir", 0, 1);
            assert_eq!((n, large[0]), (0, 0));
            assert_eq!(crate::kernel32::last_error(), 3);
            assert_eq!(ExtractIconExA(ctx, NAME, -1, 0, 0, 0), 0);
        },
    );
}

/// One stand-in icon is all there is: an index behind it is 0 icons, as in Wine run
/// extracticon.c for notepad.exe's one icon ("notepad idx 1", "notepad idx 0 n 3"); as the file
/// may have more, each case logs a line of its own.
#[test]
fn extract_icon_ex_says_what_it_leaves_out() {
    in_empty_dir(
        concat!(module_path!(), "::extract_icon_ex_says_what_it_leaves_out"),
        |ctx| {
            touch("app.exe");
            let (n, large, _) = extract(ctx, "app.exe", 1, 1);
            assert_eq!((n, large), (0, [0, 0xbad]));
            assert_eq!((faked_about("index"), faked_about("nIcons")), (1, 0));
            let (n, large, small) = extract(ctx, "app.exe", 0, 3);
            assert_eq!((n, large[1], small[1]), (1, 0xbad, 0xbad));
            assert_ne!(large[0], 0xbad);
            assert_eq!((faked_about("index"), faked_about("nIcons")), (1, 1));
        },
    );
}

/// The items of the list SHGetSpecialFolderLocation gives, None for an error.
fn location(ctx: &mut Context, csidl: i32) -> Result<Vec<Vec<u8>>, u32> {
    ctx.memory.write::<u32>(OUT, 0xbad);
    let hr = SHGetSpecialFolderLocation(ctx, 0, csidl, OUT);
    let list = ctx.memory.read::<u32>(OUT);
    if hr != 0 {
        assert_eq!(list, 0, "{csidl:#x}");
        return Err(hr);
    }
    let mut items = Vec::new();
    let mut at = list;
    loop {
        let cb = ctx.memory.read::<u16>(at);
        if cb == 0 {
            break;
        }
        items.push(
            (2..u32::from(cb))
                .map(|i| ctx.memory.read::<u8>(at + i))
                .collect(),
        );
        at += u32::from(cb);
    }
    Ok(items)
}

/// Whether SHGetPathFromIDListA has a path for the list `location` made last.
fn has_path(ctx: &mut Context) -> bool {
    let list = ctx.memory.read::<u32>(OUT);
    let found = SHGetPathFromIDListA(ctx, list, NAME);
    assert_eq!(ctx.memory.read_str(NAME).is_empty(), !found);
    found
}

/// Wine test dlls/shell32/tests/shellpath.c: test_PidlTypes (the first byte of the last item:
/// guidType, controlPanelType, printersType) and test_GUIDs (its GUID, two bytes on), with the
/// GUIDs of shlguid.h. Microsoft, SHGetPathFromIDList: FALSE for a location that isn't part of
/// the file system.
#[test]
fn virtual_folders_have_item_lists_without_a_path() {
    in_empty_dir(
        concat!(
            module_path!(),
            "::virtual_folders_have_item_lists_without_a_path"
        ),
        |ctx| {
            const TAIL: &str = "10a2d808002b30309d";
            let cases = [
                (0x01, 0x1f, "80531c87a0426910a2ea08002b30309d".to_string()),
                (0x03, 0x2e, "2020ec21ea3a6910a2dd08002b30309d".to_string()),
                (0x04, 0x2e, "80a22722ea3a6910a2de08002b30309d".to_string()),
                (0x0a, 0x1f, "40f05f6481501b109f0800aa002f954e".to_string()),
                (0x11, 0x1f, format!("e04fd020ea3a69{TAIL}")),
                (0x12, 0x1f, "602c8d20ea3a6910a2d708002b30309d".to_string()),
            ];
            for (csidl, kind, guid) in cases {
                let items = location(ctx, csidl).unwrap();
                let last = items.last().unwrap();
                assert_eq!(last[0], kind, "{csidl:#x}");
                let hex: String = last[2..].iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(hex, guid, "{csidl:#x}");
                assert!(!has_path(ctx), "{csidl:#x}");
            }
            // Wine run shellfind2.c: the control panel and the printers are in My Computer.
            let computer = location(ctx, 0x11).unwrap();
            for csidl in [0x03, 0x04] {
                let items = location(ctx, csidl).unwrap();
                assert_eq!((items.len(), &items[0]), (2, &computer[0]), "{csidl:#x}");
            }
            // SHGetFolderPath answers as before: CSIDL_PRINTERS is the system folder.
            assert_eq!(SHGetFolderPathA(ctx, 0, 0x04 | 0x4000, 0, 0, NAME), 0);
            assert_eq!(ctx.memory.read_str(NAME), crate::kernel32::SYSTEM_DIR);
        },
    );
}

/// Wine run shellfind.c: CSIDL_ALTSTARTUP, CSIDL_COMMON_ALTSTARTUP and CSIDL_RESOURCES_LOCALIZED
/// are E_FAIL without a list.
#[test]
fn folders_that_are_not_there_have_no_item_list() {
    in_empty_dir(
        concat!(
            module_path!(),
            "::folders_that_are_not_there_have_no_item_list"
        ),
        |ctx| {
            for csidl in [0x1d, 0x1e, 0x39] {
                assert_eq!(location(ctx, csidl), Err(E_FAIL), "{csidl:#x}");
            }
        },
    );
}
