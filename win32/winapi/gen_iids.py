#!/usr/bin/env python3
# provenance-file: wine-data/fact wine-12.0-rc1 include/*.h (GUIDs and interface names, generated)
"""gen_iids.py <wine source>/include > ../iids/src/lib.rs: the COM interface and class ids games ask for
(IID_*, CLSID_*), from Wine's headers and IDL files, as winapi's `iids::KNOWN` table.

winapi names a refused QueryInterface by it (faked.rs), and tc --report-imports scans a
program's images for these 16-byte constants to list the interfaces it may ask for that winapi
doesn't implement (tc/src/stubreport.rs). The families: DirectX (ddraw/d3d, d3d8, d3d9, d3dx9,
dsound, dinput, dplay, dmusic, xaudio2/x3daudio, dxgi/d3d10/d3d11), DirectShow and media,
COM/OLE basics, the shell, and WMI.

Sources: DEFINE_GUID(name, ...) and DEFINE_SHLGUID in .h files (uuids.h's OUR_GUID_ENTRY too),
and `[uuid(...)] interface|coclass|dispinterface Name` in .idl files (IID_Name, CLSID_Name).
"""
import os
import re
import sys

HEADERS = [
    # (file, family)
    ("ddraw.h", "ddraw"), ("d3d.h", "ddraw"), ("d3drm.h", "d3drm"), ("d3drmobj.h", "d3drm"),
    ("d3d8.h", "d3d8"), ("d3d9.h", "d3d9"),
    ("d3dx9core.h", "d3dx9"), ("d3dx9effect.h", "d3dx9"), ("d3dx9mesh.h", "d3dx9"),
    ("d3dx9shader.h", "d3dx9"), ("d3dx9anim.h", "d3dx9"), ("d3dx9tex.h", "d3dx9"),
    ("d3dx9xof.h", "d3dx9"), ("dxfile.h", "d3dx9"),
    ("dsound.h", "dsound"), ("dsconf.h", "dsound"),
    ("dinput.h", "dinput"), ("dinputd.h", "dinput"),
    ("dplay.h", "dplay"), ("dplobby.h", "dplay"), ("dplay8.h", "dplay"), ("dplobby8.h", "dplay"),
    ("dpaddr.h", "dplay"),
    ("dmusicc.h", "dmusic"), ("dmusici.h", "dmusic"), ("dmusics.h", "dmusic"), ("dmusicf.h", "dmusic"),
    ("dxdiag.h", "dxdiag"), ("xapofx.h", "xaudio2"), ("x3daudio.h", "xaudio2"),
    ("vfw.h", "vfw"), ("uuids.h", "dshow"), ("ksuuids.h", "dshow"), ("dmoreg.h", "dshow"),
    ("shlguid.h", "shell"), ("objbase.h", "com"), ("mfapi.h", "media"),
    # CLSID_WbemLocator is declared only in wbemcli.idl's cpp_quote'd DEFINE_GUID.
    ("wbemcli.idl", "wmi"),
]
IDLS = [
    ("unknwn.idl", "com"), ("objidlbase.idl", "com"), ("objidl.idl", "com"), ("oaidl.idl", "com"),
    ("ocidl.idl", "com"), ("oleidl.idl", "com"), ("propidl.idl", "com"), ("servprov.idl", "com"),
    ("comcat.idl", "com"),
    ("shobjidl_core.idl", "shell"), ("shobjidl.idl", "shell"), ("exdisp.idl", "shell"),
    ("strmif.idl", "dshow"), ("axcore.idl", "dshow"), ("axextend.idl", "dshow"), ("devenum.idl", "dshow"),
    ("control.idl", "dshow"), ("amstream.idl", "dshow"),
    ("ddstream.idl", "dshow"), ("mmstream.idl", "dshow"), ("austream.idl", "dshow"),
    ("qedit.idl", "dshow"), ("vmr9.idl", "dshow"), ("evr.idl", "dshow"), ("dmodshow.idl", "dshow"),
    ("mediaobj.idl", "dshow"), ("wmsdkidl.idl", "media"), ("mfobjects.idl", "media"),
    ("mfidl.idl", "media"),
    ("wbemcli.idl", "wmi"),
    ("mmdeviceapi.idl", "mmdevapi"), ("audioclient.idl", "mmdevapi"),
    ("xaudio2.idl", "xaudio2"), ("xaudio2fx.idl", "xaudio2"), ("xapo.idl", "xaudio2"),
    ("dxgi.idl", "dxgi"), ("dxgi1_2.idl", "dxgi"), ("d3dcommon.idl", "d3d11"),
    ("d3d10.idl", "d3d10"), ("d3d10_1.idl", "d3d10"), ("d3d11.idl", "d3d11"),
    ("d3d11_1.idl", "d3d11"),
]

NUM = r"\s*(0x[0-9a-fA-F]+|\d+)\s*"
DEFINE = re.compile(r"\b(?:DEFINE_GUID|OUR_GUID_ENTRY)\s*\(\s*(\w+)\s*," + ",".join([NUM] * 11) + r"\)")
SHLGUID = re.compile(r"\bDEFINE_SHLGUID\s*\(\s*(\w+)\s*," + ",".join([NUM] * 3) + r"\)")
UUID = re.compile(r"uuid\s*\(\s*([0-9a-fA-F]{8})-([0-9a-fA-F]{4})-([0-9a-fA-F]{4})-([0-9a-fA-F]{4})-([0-9a-fA-F]{12})\s*\)")
DECL = re.compile(r"\]\s*(?:\[[^\]]*\]\s*)*(interface|coclass|dispinterface)\s+(\w+)\s*[:{]")


def le_bytes(d1, d2, d3, d4):
    return list(d1.to_bytes(4, "little")) + list(d2.to_bytes(2, "little")) + \
        list(d3.to_bytes(2, "little")) + list(d4)


def from_header(text):
    text = re.sub(r"/\*.*?\*/", " ", text, flags=re.S)
    for m in DEFINE.finditer(text):
        v = [int(x, 0) for x in m.groups()[1:]]
        yield m.group(1), le_bytes(v[0], v[1], v[2], v[3:])
    for m in SHLGUID.finditer(text):
        v = [int(x, 0) for x in m.groups()[1:]]
        yield m.group(1), le_bytes(v[0], v[1], v[2], [0xC0, 0, 0, 0, 0, 0, 0, 0x46])


def from_idl(text):
    text = re.sub(r"/\*.*?\*/", " ", text, flags=re.S)
    text = re.sub(r"//[^\n]*", " ", text)
    for m in UUID.finditer(text):
        # The declaration this attribute block belongs to: the first `] interface X` after it,
        # with no other uuid in between.
        d = DECL.search(text, m.end())
        if not d or UUID.search(text, m.end(), d.start()):
            continue
        kind, name = d.groups()
        g = m.groups()
        d4 = bytes.fromhex(g[3] + g[4])
        prefix = "CLSID_" if kind == "coclass" else ("DIID_" if kind == "dispinterface" else "IID_")
        yield prefix + name, le_bytes(int(g[0], 16), int(g[1], 16), int(g[2], 16), d4)


def main():
    inc = sys.argv[1]
    seen = {}
    rows = []
    for files, parse in ((HEADERS, from_header), (IDLS, from_idl)):
        for f, fam in files:
            path = os.path.join(inc, f)
            if not os.path.exists(path):
                print(f"gen_iids: no {path}", file=sys.stderr)
                continue
            for name, b in parse(open(path, errors="replace").read()):
                if not name.startswith(("IID_", "CLSID_", "DIID_")) or name in seen:
                    continue
                if name.startswith("DIID_"):
                    name = "IID_" + name[5:]
                    if name in seen:
                        continue
                seen[name] = b
                rows.append((name, b, fam))
    rows.sort(key=lambda r: r[0])
    out = ["// Generated by win32/winapi/gen_iids.py from Wine 12.0-rc1's include/ (see there):",
           "// the COM interface and class ids games ask for. Don't edit; rerun the script.",
           "",
           "/// (name, GUID bytes as in memory, family), sorted by name.",
           "pub const KNOWN: &[(&str, [u8; 16], &str)] = &["]
    for name, b, fam in rows:
        out.append(f'    ("{name}", [{", ".join(f"0x{x:02x}" for x in b)}], "{fam}"),')
    out.append("];")
    print("\n".join(out))


if __name__ == "__main__":
    main()
