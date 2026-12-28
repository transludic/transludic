// provenance: clean tools/wineprobe/shelllink.c (Wine 12 run outputs; the link bytes laid out from [MS-SHLLINK])
//! The shell link object against Wine 12 (deusex-web tools/wineprobe/shelllink.c and its
//! .wine.txt), and its file against [MS-SHLLINK]: the probe lays a link out byte for byte from
//! the specification (`SPEC_LNK`), Wine loads it, and Save here writes the same bytes.

use super::*;
use crate::test_util::{context_with, in_own_process};

/// tools/wineprobe/shelllink.wine.txt "spec.lnk 269": the probe's build_spec_link, a link to
/// C:\Games\RCT\RCT.EXE with a description, working directory, arguments and icon, icon
/// index 2, SW_SHOWMINNOACTIVE, hotkey 0x352, drive C: fixed with serial 0x12345678.
const SPEC_LNK: &str = "4c0000000114020000000000c000000000000046f6000000000000000000000000000000000000000000000000000000000000000000000002000000070000005203000000000000000000004300\
0000\
1c000000010000001c0000002d00000000000000420000001100000003000000785634121000000000433a5c47616d65735c5243545c5243542e4558450000140052006f006c006c006500720043006f006100730074006500720020005400790063006f006f006e000c0043003a005c00470061006d00650073005c0052004300540005002d00640065006d006f00140043003a005c00470061006d00650073005c005200430054005c005200430054002e0045005800450000000000";

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

const S: u32 = 0x10000; // strings in
const B: u32 = 0x11000; // buffers out
const OUT: u32 = 0x12000; // out pointers
const FD: u32 = 0x13000; // WIN32_FIND_DATA
const RIID: u32 = 0x14000;

fn setup() -> Context {
    crate::register_hooks();
    let mut ctx = context_with(0x40000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
    // The methods' addresses, as a program's registration gives them.
    for (i, m) in IShellLinkA::EXPORTS
        .iter()
        .chain(IShellLinkW::EXPORTS)
        .chain(IPersistFile::EXPORTS)
        .enumerate()
    {
        crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
    }
    ctx
}

fn a(ctx: &mut Context, s: &str) -> u32 {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    assert!(crate::guest::write_bytes(&mut ctx.memory, S, &b));
    S
}

fn w(ctx: &mut Context, s: &str) -> u32 {
    let mut b: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    b.extend([0, 0]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, S + 0x800, &b));
    S + 0x800
}

fn garbage(ctx: &mut Context) {
    crate::guest::write_bytes(&mut ctx.memory, B, b"garbage\0");
}

fn garbage_w(ctx: &mut Context) {
    let b: Vec<u8> = "garbage\0"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, B, &b);
}

fn got_a(ctx: &Context) -> String {
    ctx.memory.read_str(B)
}

fn got_w(ctx: &Context) -> String {
    String::from_utf16_lossy(&ctx.memory.read_wstr(B).into_vec())
}

fn make(ctx: &mut Context, iid: u128) -> u32 {
    ctx.memory.write(RIID, guid_bytes(iid));
    create(ctx, 0, RIID).unwrap()
}

fn qi(ctx: &mut Context, this: u32, iid: u128) -> (u32, u32) {
    ctx.memory.write(RIID, guid_bytes(iid));
    ctx.memory.write::<u32>(OUT, 0xdead_beef);
    let hr = IShellLinkA::QueryInterface(ctx, this, RIID, OUT);
    (hr, ctx.memory.read::<u32>(OUT))
}

/// A getter of the A interface: (hr, text).
fn get(ctx: &mut Context, sl: u32, f: fn(&mut Context, u32, u32, i32) -> u32) -> (u32, String) {
    garbage(ctx);
    let hr = f(ctx, sl, B, 300);
    (hr, got_a(ctx))
}

fn get_path(ctx: &mut Context, sl: u32) -> (u32, String) {
    garbage(ctx);
    let hr = IShellLinkA::GetPath(ctx, sl, B, 300, 0, 0);
    (hr, got_a(ctx))
}

/// "fresh", "QI ...", "AddRef", "GetClassID", "IsDirty fresh", "GetCurFile fresh",
/// "Save NULL fresh", the setters and getters, truncation, SetPath's quotes and
/// normalisation, "Resolve", as recorded under Wine 12.
#[test]
fn get_set_as_wine() {
    in_own_process(concat!(module_path!(), "::get_set_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        ctx.memory
            .write(RIID, guid_bytes(0x12345678_1234_5678_0102_030405060708));
        assert_eq!(create(ctx, 0, RIID), Err(E_NOINTERFACE));
        assert_eq!(create(ctx, 1, RIID), Err(CLASS_E_NOAGGREGATION));
        let sl = make(ctx, IID_ISHELLLINKA);

        // fresh
        assert_eq!(get(ctx, sl, IShellLinkA::GetDescription), (S_OK, "".into()));
        assert_eq!(
            get(ctx, sl, IShellLinkA::GetWorkingDirectory),
            (S_OK, "".into())
        );
        assert_eq!(get(ctx, sl, IShellLinkA::GetArguments), (S_OK, "".into()));
        assert_eq!(get_path(ctx, sl), (S_FALSE, "".into()));
        crate::guest::write_bytes(&mut ctx.memory, FD, &[0xaa; 320]);
        assert_eq!(IShellLinkA::GetPath(ctx, sl, B, 300, FD, 0), S_FALSE);
        assert_eq!(
            crate::guest::bytes(&ctx.memory, FD, 320).unwrap(),
            &[0u8; 320][..]
        );
        assert_eq!(IShellLinkA::GetShowCmd(ctx, sl, OUT), S_OK);
        assert_eq!(ctx.memory.read::<i32>(OUT), 1);
        ctx.memory.write::<u32>(OUT, 0xdead);
        garbage(ctx);
        assert_eq!(IShellLinkA::GetIconLocation(ctx, sl, B, 300, OUT), S_OK);
        assert_eq!((got_a(ctx), ctx.memory.read::<u32>(OUT)), ("".into(), 0));
        ctx.memory.write::<u16>(OUT, 0xdead);
        assert_eq!(IShellLinkA::GetHotkey(ctx, sl, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u16>(OUT), 0);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(IShellLinkA::GetIDList(ctx, sl, OUT), S_FALSE);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);

        // QueryInterface: W and IPersistFile are other pointers, IUnknown is the A one; one
        // count for all ("AddRef: 4" after three references taken and one dropped).
        let (hr, slw) = qi(ctx, sl, IID_ISHELLLINKW);
        assert_eq!(hr, S_OK);
        assert_ne!(slw, sl);
        let (hr, pf) = qi(ctx, sl, IID_IPERSISTFILE);
        assert_eq!(hr, S_OK);
        let (hr, unk) = qi(ctx, sl, IID_IUNKNOWN);
        assert_eq!((hr, unk), (S_OK, sl));
        assert_eq!(IShellLinkA::Release(ctx, unk), 3);
        assert_eq!(
            qi(ctx, sl, 0x12345678_1234_5678_0102_030405060708),
            (E_NOINTERFACE, 0)
        );
        ctx.memory.write(RIID, guid_bytes(IID_ISHELLLINKA));
        assert_eq!(IPersistFile::QueryInterface(ctx, pf, RIID, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), sl);
        assert_eq!(IShellLinkA::Release(ctx, sl), 3);
        assert_eq!(IShellLinkA::AddRef(ctx, sl), 4);
        assert_eq!(IShellLinkA::Release(ctx, sl), 3);
        assert_eq!(IPersistFile::AddRef(ctx, pf), 4);
        assert_eq!(IPersistFile::Release(ctx, pf), 3);

        // IPersistFile, fresh.
        assert_eq!(IPersistFile::GetClassID(ctx, pf, OUT), S_OK);
        assert_eq!(
            ctx.memory.read::<[u8; 16]>(OUT),
            guid_bytes(CLSID_SHELLLINK)
        );
        assert_eq!(IPersistFile::IsDirty(ctx, pf), S_FALSE);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(IPersistFile::GetCurFile(ctx, pf, OUT), S_FALSE);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        assert_eq!(IPersistFile::Save(ctx, pf, 0, false), S_OK);

        // Description; truncation ("GetDescription cch 5": five bytes, no NUL; W: lstrcpyn).
        let s = a(ctx, "Some description");
        assert_eq!(IShellLinkA::SetDescription(ctx, sl, s), S_OK);
        assert_eq!(IPersistFile::IsDirty(ctx, pf), S_OK);
        garbage(ctx);
        assert_eq!(IShellLinkA::GetDescription(ctx, sl, B, 5), S_OK);
        assert_eq!(
            crate::guest::bytes(&ctx.memory, B, 8).unwrap(),
            b"Some ge\0"
        );
        garbage_w(ctx);
        assert_eq!(IShellLinkW::GetDescription(ctx, slw, B, 5), S_OK);
        assert_eq!(got_w(ctx), "Some");
        garbage(ctx);
        assert_eq!(IShellLinkA::GetDescription(ctx, sl, B, 0), S_OK);
        assert_eq!(got_a(ctx), "garbage");
        assert_eq!(IShellLinkA::SetDescription(ctx, sl, 0), S_OK);
        assert_eq!(get(ctx, sl, IShellLinkA::GetDescription), (S_OK, "".into()));
        let s = a(ctx, "Some description");
        assert_eq!(IShellLinkA::SetDescription(ctx, sl, s), S_OK);
        let s = a(ctx, "c:\\nonexistent\\directory");
        assert_eq!(IShellLinkA::SetWorkingDirectory(ctx, sl, s), S_OK);

        // SetPath.
        assert_eq!(IShellLinkA::SetPath(ctx, sl, 0), E_INVALIDARG);
        let s = a(ctx, "");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_OK);
        assert_eq!(get_path(ctx, sl), (S_FALSE, "".into()));
        assert_eq!(
            get(ctx, sl, IShellLinkA::GetWorkingDirectory),
            (S_OK, "c:\\nonexistent\\directory".into())
        );
        // W GetPath of the empty path: S_OK, the find data zeroed (nothing looked up).
        crate::guest::write_bytes(&mut ctx.memory, FD, &[0xaa; 592]);
        assert_eq!(IShellLinkW::GetPath(ctx, slw, B, 300, FD, 0), S_OK);
        assert_eq!(
            crate::guest::bytes(&ctx.memory, FD, 592).unwrap(),
            &[0u8; 592][..]
        );
        let s = a(ctx, "c:\\nonexistent\\file\\");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_OK);
        assert_eq!(get_path(ctx, sl), (S_OK, "c:\\nonexistent\\file".into()));
        crate::guest::write_bytes(&mut ctx.memory, FD, &[0xaa; 592]);
        assert_eq!(IShellLinkA::GetPath(ctx, sl, B, 300, FD, 0), S_OK);
        assert_eq!(ctx.memory.read::<u32>(FD), 0);
        assert_eq!(ctx.memory.read_str(FD + 44), "file");
        assert_eq!(ctx.memory.read::<u8>(FD + 304), 0);
        assert_eq!(IShellLinkW::GetPath(ctx, slw, B, 300, FD, 0), S_OK);
        assert_eq!(got_w(ctx), "c:\\nonexistent\\file");
        assert_eq!(
            String::from_utf16_lossy(&ctx.memory.read_wstr(FD + 44).into_vec()),
            "file"
        );
        garbage(ctx);
        assert_eq!(IShellLinkA::GetPath(ctx, sl, B, 5, 0, 0), S_OK);
        assert_eq!(crate::guest::bytes(&ctx.memory, B, 5).unwrap(), b"c:\\no");
        garbage_w(ctx);
        assert_eq!(IShellLinkW::GetPath(ctx, slw, B, 5, 0, 0), S_OK);
        assert_eq!(got_w(ctx), "c:\\n");
        let s = a(ctx, "\"c:\\nonexistent\\quoted\"");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_OK);
        assert_eq!(get_path(ctx, sl), (S_OK, "c:\\nonexistent\\quoted".into()));
        let s = a(ctx, "c:\\foo\"");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_FALSE);
        let s = a(ctx, "\"c:\\foo");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_FALSE);
        assert_eq!(get_path(ctx, sl), (S_OK, "c:\\nonexistent\\quoted".into()));
        let s = a(ctx, "c:\\a\\.\\b\\..\\c\\game.exe");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_OK);
        assert_eq!(get_path(ctx, sl), (S_OK, "c:\\a\\c\\game.exe".into()));
        let s = a(ctx, "c:/x/y/z.exe");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_OK);
        assert_eq!(get_path(ctx, sl), (S_OK, "c:\\x\\y\\z.exe".into()));

        // The rest ("all set").
        let s = a(ctx, "param1 \"spaced param2\"");
        assert_eq!(IShellLinkA::SetArguments(ctx, sl, s), S_OK);
        assert_eq!(IShellLinkA::SetShowCmd(ctx, sl, 3), S_OK);
        let s = a(ctx, "c:\\nonexistent\\icon.ico");
        assert_eq!(
            IShellLinkA::SetIconLocation(ctx, sl, s, 0xbabecafe_u32 as i32),
            S_OK
        );
        assert_eq!(IShellLinkA::SetHotkey(ctx, sl, 0x341), S_OK);
        let s = a(ctx, "..\\rel\\game.exe");
        assert_eq!(IShellLinkA::SetRelativePath(ctx, sl, s, 0), S_OK);
        let s = a(ctx, "c:\\nonexistent\\game.exe");
        assert_eq!(IShellLinkA::SetPath(ctx, sl, s), S_OK);
        assert_eq!(
            get(ctx, sl, IShellLinkA::GetArguments),
            (S_OK, "param1 \"spaced param2\"".into())
        );
        assert_eq!(IShellLinkA::GetShowCmd(ctx, sl, OUT), S_OK);
        assert_eq!(ctx.memory.read::<i32>(OUT), 3);
        garbage(ctx);
        assert_eq!(IShellLinkA::GetIconLocation(ctx, sl, B, 300, OUT), S_OK);
        assert_eq!(
            (got_a(ctx), ctx.memory.read::<u32>(OUT)),
            ("c:\\nonexistent\\icon.ico".into(), 0xbabecafe)
        );
        assert_eq!(IShellLinkA::GetHotkey(ctx, sl, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u16>(OUT), 0x341);
        garbage_w(ctx);
        assert_eq!(IShellLinkW::GetArguments(ctx, slw, B, 300), S_OK);
        assert_eq!(got_w(ctx), "param1 \"spaced param2\"");
        garbage_w(ctx);
        assert_eq!(IShellLinkW::GetWorkingDirectory(ctx, slw, B, 300), S_OK);
        assert_eq!(got_w(ctx), "c:\\nonexistent\\directory");
        garbage_w(ctx);
        assert_eq!(IShellLinkW::GetIconLocation(ctx, slw, B, 300, OUT), S_OK);
        assert_eq!(got_w(ctx), "c:\\nonexistent\\icon.ico");

        // A SetWorkingDirectory(NULL) fails keeping the directory; the W one clears it first.
        assert_eq!(IShellLinkA::SetWorkingDirectory(ctx, sl, 0), E_OUTOFMEMORY);
        assert_eq!(
            get(ctx, sl, IShellLinkA::GetWorkingDirectory),
            (S_OK, "c:\\nonexistent\\directory".into())
        );
        assert_eq!(IShellLinkW::SetWorkingDirectory(ctx, slw, 0), E_OUTOFMEMORY);
        assert_eq!(
            get(ctx, sl, IShellLinkA::GetWorkingDirectory),
            (S_OK, "".into())
        );
        let s = a(ctx, "c:\\nonexistent\\directory");
        assert_eq!(IShellLinkA::SetWorkingDirectory(ctx, sl, s), S_OK);
        // W getters with a negative count copy the whole string (lstrcpynW's UINT count).
        garbage_w(ctx);
        assert_eq!(IShellLinkW::GetWorkingDirectory(ctx, slw, B, -1), S_OK);
        assert_eq!(got_w(ctx), "c:\\nonexistent\\directory");

        // W setters.
        let s = w(ctx, "Wide description");
        assert_eq!(IShellLinkW::SetDescription(ctx, slw, s), S_OK);
        assert_eq!(
            get(ctx, sl, IShellLinkA::GetDescription),
            (S_OK, "Wide description".into())
        );
        let s = w(ctx, "c:\\wide\\path.exe");
        assert_eq!(IShellLinkW::SetPath(ctx, slw, s), S_OK);
        assert_eq!(get_path(ctx, sl), (S_OK, "c:\\wide\\path.exe".into()));

        // Resolve: an empty icon location becomes the path's ("after Resolve").
        let sl2 = make(ctx, IID_ISHELLLINKA);
        let s = a(ctx, "c:\\nonexistent\\resolve.exe");
        assert_eq!(IShellLinkA::SetPath(ctx, sl2, s), S_OK);
        assert_eq!(IShellLinkA::Resolve(ctx, sl2, 0, 1), S_OK);
        garbage(ctx);
        assert_eq!(IShellLinkA::GetIconLocation(ctx, sl2, B, 300, OUT), S_OK);
        assert_eq!(
            (got_a(ctx), ctx.memory.read::<u32>(OUT)),
            ("c:\\nonexistent\\resolve.exe".into(), 0)
        );
        assert_eq!(IShellLinkA::Release(ctx, sl2), 0);

        assert_eq!(IShellLinkW::Release(ctx, slw), 2);
        assert_eq!(IPersistFile::Release(ctx, pf), 1);
        assert_eq!(IShellLinkA::Release(ctx, sl), 0);
    });
}

/// Save writes [MS-SHLLINK]'s layout: for the probe's link, `SPEC_LNK` byte for byte (the
/// bytes Wine 12 loads as that link). parse reads it back, with ShowCommand as the
/// specification says (Wine's Load leaves SW_SHOWNORMAL: "loaded spec GetShowCmd: 0 1").
#[test]
fn spec_layout() {
    let spec = Link {
        path: Some("C:\\Games\\RCT\\RCT.EXE".encode_utf16().collect()),
        description: Some("RollerCoaster Tycoon".encode_utf16().collect()),
        work_dir: Some("C:\\Games\\RCT".encode_utf16().collect()),
        args: Some("-demo".encode_utf16().collect()),
        icon_path: Some("C:\\Games\\RCT\\RCT.EXE".encode_utf16().collect()),
        icon_index: 2,
        show_cmd: SW_SHOWMINNOACTIVE,
        hotkey: 0x352,
        relative: None,
    };
    let bytes = unhex(SPEC_LNK);
    assert_eq!(bytes.len(), 269);
    assert_eq!(to_bytes(&spec), bytes);
    assert_eq!(parse(&bytes), Ok(spec.clone()));
    // A relative path goes between the name and the working directory, flagged (Wine writes it
    // unflagged, and reads its own file back shifted: "loaded probe1").
    let rel = Link {
        relative: Some("..\\rel\\game.exe".encode_utf16().collect()),
        ..spec.clone()
    };
    let out = to_bytes(&rel);
    assert_eq!(u32_at(&out, 0x14), Some(0xfe));
    assert_eq!(parse(&out), Ok(rel));
    // ShowCommand values other than 1, 3 and 7 are SW_SHOWNORMAL (2.1).
    let mut odd = bytes.clone();
    odd[0x3c] = 5;
    assert_eq!(parse(&odd).map(|l| l.show_cmd), Ok(SW_SHOWNORMAL));
    // Wine 12: "Load header cut", "Load linkinfo cut", "Load bad clsid" E_FAIL; "Load no
    // terminal" S_OK.
    assert_eq!(parse(&bytes[..0x40]), Err((E_FAIL, false)));
    assert_eq!(parse(&bytes[..0x60]), Err((E_FAIL, true)));
    assert_eq!(parse(&bytes[..bytes.len() - 4]), Ok(spec));
    let mut bad = bytes.clone();
    bad[4] ^= 1;
    assert_eq!(parse(&bad), Err((E_FAIL, false)));
    // Wine's own file (probe1.lnk, with an item ID list): its LinkInfo path is read past the
    // list, the strings as flagged.
    let wine = unhex(concat!(
        "4c0000000114020000000000c000000000000046f70000000000000000000000",
        "000000000000000000000000000000000000000000000000fecabeba03000000",
        "410300000000000000000000b70014001f00e04fd020ea3a6910a2d808002b30",
        "309d190023433a5c000000000000000000000000000000000000004800310000",
        "0000000000000010006e6f6e6578697374656e74002e00000000000000000000",
        "0000000000000000006e006f006e006500780069007300740065006e00740000",
        "001a00400032000000000000000000000067616d652e65786500002800000000",
        "000000000000000000000000000000670061006d0065002e0065007800650000",
        "0018000000460000001c000000010000001c0000002d00000000000000450000",
        "001100000003000000000000431000000000633a5c6e6f6e6578697374656e74",
        "5c67616d652e6578650000110053006f006d0065002000640065007300630072",
        "0069007000740069006f006e00000010002e002e005c00720065006c005c0067",
        "0061006d0065002e006500780065000000190063003a005c006e006f006e0065",
        "00780069007300740065006e0074005c006400690072006500630074006f0072",
        "0079000000170070006100720061006d00310020002200730070006100630065",
        "006400200070006100720061006d00320022000000180063003a005c006e006f",
        "006e006500780069007300740065006e0074005c00690063006f006e002e0069",
        "0063006f00000000000000",
    ));
    let l = parse(&wine).unwrap();
    assert_eq!(text(l.path.as_ref().unwrap()), "c:\\nonexistent\\game.exe");
    assert_eq!(l.icon_index, 0xbabecafe_u32 as i32);
    assert_eq!(l.hotkey, 0x341);
    assert_eq!(l.show_cmd, SW_SHOWMAXIMIZED);
    // Its strings carry their NUL, which isn't kept. (Its relative path is unflagged, so its
    // later strings are read one place early, as Wine's own Load does: "loaded probe1".)
    assert_eq!(text(l.description.as_ref().unwrap()), "Some description");
    assert_eq!(text(l.work_dir.as_ref().unwrap()), "..\\rel\\game.exe");

    // A path code page 1252 can't hold: LinkInfo with the 0x24-byte header and
    // LocalBasePathUnicode after the ANSI one ([MS-SHLLINK] 2.3); read back whole.
    let uni = Link {
        path: Some("C:\\\u{3042}.exe".encode_utf16().collect()),
        ..Link::new()
    };
    let out = to_bytes(&uni);
    let info = &out[0x4c..];
    assert_eq!(u32_at(info, 4), Some(0x24));
    assert_eq!(parse(&out).unwrap().path, uni.path);
}

/// Save and Load through files, as recorded: "Save probe1 remember", "IsDirty after save",
/// "GetCurFile after save", "Save NULL after remember", "Save probe2 no remember", "Load
/// missing" (0x80070002), "Save missing dir" (0x80070003), "IsDirty after load"; RCT's path:
/// CoCreateInstance(IShellLinkA), QueryInterface(IPersistFile), SetPath, SetDescription, Save.
#[test]
fn save_load_files() {
    in_own_process(concat!(module_path!(), "::save_load_files"), || {
        let dir = std::env::temp_dir().join(format!("shelllink-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let mut ctx = setup();
        let ctx = &mut ctx;
        let sl = make(ctx, IID_ISHELLLINKA);
        let (_, pf) = qi(ctx, sl, IID_IPERSISTFILE);
        for (f, s) in [
            (
                IShellLinkA::SetPath as fn(&mut Context, u32, u32) -> u32,
                "C:\\Games\\RCT\\RCT.EXE",
            ),
            (IShellLinkA::SetDescription, "RollerCoaster Tycoon"),
            (IShellLinkA::SetWorkingDirectory, "C:\\Games\\RCT"),
            (IShellLinkA::SetArguments, "-demo"),
        ] {
            let s = a(ctx, s);
            assert_eq!(f(ctx, sl, s), S_OK);
        }
        let s = a(ctx, "C:\\Games\\RCT\\RCT.EXE");
        assert_eq!(IShellLinkA::SetIconLocation(ctx, sl, s, 2), S_OK);
        assert_eq!(IShellLinkA::SetShowCmd(ctx, sl, 7), S_OK);
        assert_eq!(IShellLinkA::SetHotkey(ctx, sl, 0x352), S_OK);
        let name = w(ctx, "probe1.lnk");
        assert_eq!(IPersistFile::Save(ctx, pf, name, true), S_OK);
        assert_eq!(
            std::fs::read(dir.join("probe1.lnk")).unwrap(),
            unhex(SPEC_LNK)
        );
        assert_eq!(IPersistFile::IsDirty(ctx, pf), S_FALSE);
        assert_eq!(IPersistFile::SaveCompleted(ctx, pf, name), S_OK);
        assert_eq!(IPersistFile::GetCurFile(ctx, pf, OUT), S_OK);
        let p = ctx.memory.read::<u32>(OUT);
        assert_eq!(
            String::from_utf16_lossy(&ctx.memory.read_wstr(p).into_vec()),
            "probe1.lnk"
        );
        let s = a(ctx, "Changed");
        assert_eq!(IShellLinkA::SetDescription(ctx, sl, s), S_OK);
        assert_eq!(IPersistFile::Save(ctx, pf, 0, true), S_OK);
        assert_eq!(IPersistFile::IsDirty(ctx, pf), S_FALSE);
        let name = w(ctx, "probe2.lnk");
        assert_eq!(IPersistFile::Save(ctx, pf, name, false), S_OK);
        assert!(dir.join("probe2.lnk").exists());
        assert_eq!(IPersistFile::GetCurFile(ctx, pf, OUT), S_OK);
        let p = ctx.memory.read::<u32>(OUT);
        assert_eq!(
            String::from_utf16_lossy(&ctx.memory.read_wstr(p).into_vec()),
            "probe1.lnk"
        );
        let name = w(ctx, "nodir\\x.lnk");
        assert_eq!(IPersistFile::Save(ctx, pf, name, true), HR_PATH_NOT_FOUND);

        let sl2 = make(ctx, IID_ISHELLLINKA);
        let (_, pf2) = qi(ctx, sl2, IID_IPERSISTFILE);
        let name = w(ctx, "nonexistent.lnk");
        assert_eq!(IPersistFile::Load(ctx, pf2, name, 0), HR_FILE_NOT_FOUND);
        let name = w(ctx, "probe1.lnk");
        assert_eq!(IPersistFile::Load(ctx, pf2, name, 0), S_OK);
        assert_eq!(IPersistFile::IsDirty(ctx, pf2), S_FALSE);
        assert_eq!(
            get(ctx, sl2, IShellLinkA::GetDescription),
            (S_OK, "Changed".into())
        );
        assert_eq!(
            get(ctx, sl2, IShellLinkA::GetWorkingDirectory),
            (S_OK, "C:\\Games\\RCT".into())
        );
        assert_eq!(
            get(ctx, sl2, IShellLinkA::GetArguments),
            (S_OK, "-demo".into())
        );
        assert_eq!(get_path(ctx, sl2), (S_OK, "C:\\Games\\RCT\\RCT.EXE".into()));
        assert_eq!(IShellLinkA::GetHotkey(ctx, sl2, OUT), S_OK);
        assert_eq!(ctx.memory.read::<u16>(OUT), 0x352);
        // A file that isn't a link: E_FAIL, but it is the current file now and not dirty.
        std::fs::write(dir.join("bad.lnk"), b"not a link").unwrap();
        let s = a(ctx, "x");
        IShellLinkA::SetArguments(ctx, sl2, s);
        let name = w(ctx, "bad.lnk");
        assert_eq!(IPersistFile::Load(ctx, pf2, name, 0), E_FAIL);
        assert_eq!(IPersistFile::IsDirty(ctx, pf2), S_FALSE);
        assert_eq!(IPersistFile::GetCurFile(ctx, pf2, OUT), S_OK);
        let p = ctx.memory.read::<u32>(OUT);
        assert_eq!(
            String::from_utf16_lossy(&ctx.memory.read_wstr(p).into_vec()),
            "bad.lnk"
        );
        let _ = std::fs::remove_dir_all(&dir);
    });
}
