# Licensing: where code comes from

Utsushi's own code, original and modified from Theseus, is Apache-2.0 (LICENSE). Some files hold code or
data derived from other projects, and keep those projects' licences. This page lists them and says how
every file was classified. NOTICE carries the same list in short, and LICENSES/ holds the licence texts.

Swept on 2026-12-08 (issue 600), over the 507 tracked files outside out/ and third_party/. Wine is
wine-12.0-rc1.

## How a file was classified
The classes are the provenance scheme's (deusex-web plans/PROVENANCE.md, which the provenance lane owns):
- `wine-port`: Wine's code, translated;
- `wine-data`: Wine's tables, constants or test data, copied, including the vectors and case tables of
  ported Wine tests;
- `wine-data/fact`: single facts such as a return code;
- `wine-informed`: behaviour read from Wine, in this project's own structure;
- `clean`;
- `other-<SPDX>`: another project's code.

`wine-port` and `wine-data` are LGPL obligations. `wine-data/fact` and `wine-informed` aren't, though the
latter are candidates for replacement later.

The code carries markers: `// provenance: <class> <upstream path> [<function>] (<SPDX>)`.
- **A whole file:** the marker sits in the file's leading comment.
- **Part of a file:** the marker sits beside each derived function, table or constant.

- **Derived (listed below):** the file is a port or a translation of another project's code, or it copies
  that project's data. Signs of this:
  - the header says "ported", "a port of", "function by function", or "the same operations in the same
    order";
  - the code keeps the upstream's internal decomposition, branch order, helper or local names, arbitrary
    constants or comments;
  - it copies tables, byte arrays, shader source, or test cases row for row;
  - a test carries a Wine test's vectors or case tables: that is `wine-data`, even when the test code
    around it is this project's.

  Each such file starts with an `SPDX-License-Identifier` line and the upstream copyright lines:
  - `LGPL-2.1-or-later`: the file as a whole is derived;
  - `Apache-2.0 AND LGPL-2.1-or-later` (or `AND SGI-B-2.0`, and so on): part of it is. The header says
    which part, the `provenance:` markers show where, and the rest is Apache-2.0.
- **Reference only (no licence obligation):** the code matches another project's *documented or observed
  behaviour* and cites it. That covers:
  - `// Wine: dlls/x/y.c Function` comments;
  - "semantics follow …, read, not linked";
  - return codes, error codes, flag lists and argument checks: single facts (`wine-data/fact`).

  **Correction (issue 628):** the first version of this page also called reference-only "tests whose
  assertions restate the expected values of Wine's conformance tests". That was wrong. A test carrying
  Wine's vectors or case tables is `wine-data`. The files below were reclassified for it, and the
  mechanically swept files still need reading for it (see the limits).

  The structure, names and code are this project's own. This is the CLAUDE.md policy "checked against
  Wine".
- **Factual or generated:** names, GUIDs, export lists and argument counts, ABI layouts (vtable order),
  and GL prototypes, generated from headers or .spec files. They are interface facts, not expression.
- **Method:**
  - headers and comments were read for port or copy wording;
  - four mechanical sweeps of win32/winapi/src against Wine's dlls/ and libs/, looking for shared long
    comments, runs of 12 numbers from Wine's array initialisers, distinctive Wine-internal function,
    local and `#define` names, and Wine's GLSL and C string literals (Mesa was swept the same way, with
    only GL entry-point names in common);
  - a side-by-side reading of every flagged file.

## Limits of this sweep
- **What the sweeps miss:** a function-level port with renamed identifiers and no copied comments, strings or
  tables.
- **Files only swept mechanically:** about 148 Wine-citing files were checked by the mechanical sweeps only, not
  read one by one against Wine.
- **Not compared against upstream source:**
  - dos/ against DOSBox;
  - sdl2.rs and setupapi.rs against SDL.
- **Copyright lines not checked upstream:**
  - The Wine copyright lines in the headers were checked against the Wine 12.0-rc1 files (102 lines).
  - The ymfm, FreeBSD and libretro/shader lines are as the files already carried them, without an upstream copy.
  - The FSR shader in scalers.ts came to libretro through an intermediate port (shadertoy stXSWB, MIT), whose
    porter's notice isn't reproduced.
- **Not swept:**
  - out/ (generated code and test programs);
  - branches not yet merged.

## Derived files

### Wine: LGPL-2.1-or-later (LICENSES/LGPL-2.1-or-later.txt)
| File | What is derived | Wine source |
|---|---|---|
| win32/winapi/src/d3dx9_27/fx.rs | the effect parser and runtime (port) | dlls/d3dx9_36/effect.c |
| d3dx9_27/values.rs | the effect Set*/Get* value methods (port) | effect.c |
| d3dx9_27/preshader.rs | the preshader and the constant table parser (port) | preshader.c, shader.c |
| d3dx9_27/shader.rs | shader helpers, ID3DXConstantTable (port) | shader.c |
| d3dx9_27/pixel.rs | pixel formats and the pixel loader, and the format table (port) | d3dx_helpers.c, util.c |
| d3dx9_27/math.rs | D3DX math, the same operations in the same order (port) | math.c, mesh.c, include/d3dx9math.inl |
| d3dx9_27/image.rs | the DDS, TGA and BMP readers (in part; the PNG/JPEG paths use crates) | d3dx_helpers.c, util.c, dlls/windowscodecs/bmpdecode.c |
| d3dx9_27/surface.rs | format matching, the DDS and TGA writers (in part; judgement) | surface.c, d3dx_helpers.c, util.c |
| d3dx9_27/texture.rs | D3DXCheckTextureRequirements' scoring and others (in part; judgement) | texture.c, surface.c, volume.c, core.c |
| d3dx9_27/effect.rs | the effect's COM side (whole file, as a precaution: its structure is its own) | effect.c |
| d3dx9_27/image_test_data.rs | test images, copied | tests/d3dx9_test_images.h, tests/texture.c |
| d3dx9_27/math_tests.rs | Wine's math test vectors (most expected values; issue 628) | tests/math.c |
| d3dx9_27/shader_tests.rs | Wine's shader test case tables (issue 628) | tests/shader.c |
| d3dx9_27/texture_tests.rs | `FILTERS`, test_filter_values' data (in part; issue 628) | tests/texture.c |
| d3dx9_27/surface_test_data.rs | test data, copied | tests/surface.c, tests/d3dx9_test_images.h |
| d3dx9_27/shader_test_data.rs | test data, generated from Wine's test | tests/shader.c |
| d3dx9_27/image_tests.rs | case tables row for row (e.g. test_dds_header_handling; in part) | tests/surface.c |
| d3dx9_27/surface_tests.rs | case tables row for row (e.g. test_color_key; in part) | tests/surface.c |
| win32/winapi/src/d3d9/stateblock.rs | state blocks (port) | dlls/wined3d/stateblock.c, dlls/d3d9/stateblock.c |
| d3d9/stateblock_tests.rs | the state block test framework and event chains (port) | dlls/d3d9/tests/stateblock.c, tests/device.c |
| d3d9/ffp.rs | the vertex lighting and texgen GLSL (in part; judgement) | dlls/wined3d/glsl_shader.c |
| d3d9/ffp_wgsl.rs | the same lighting, from ffp.rs, in WGSL (in part) | glsl_shader.c |
| d3d9/mod.rs | `vdecl_convert_fvf` (in part) | dlls/d3d9/vertexdeclaration.c |
| d3d9/edge_tests.rs | `fvf_to_declaration`: fvf_to_decl_tests' rows (in part; issue 628) | dlls/d3d9/tests/device.c |
| win32/winapi/src/d3d8/mod.rs | ValidateVertexShader, ValidatePixelShader with Wine's message strings (in part; issue 628) | dlls/d3d8/d3d8_main.c |
| win32/winapi/src/d3d6/d3d.rs | `map_blend`, `fixup_modulate`: TEXTUREMAPBLEND (in part; issue 628) | dlls/ddraw/device.c |
| win32/winapi/src/dsound.rs | `gains_3d`: DSOUND_Calc3DBuffer (in part; issue 628) | dlls/dsound/sound3d.c |
| win32/winapi/src/kernel32/vista.rs | `temp_file_name`: GetTempFileNameW, line by line (in part; issue 628) | dlls/kernelbase/file.c |
| win32/winapi/src/kernel32/file.rs (when present) | the FindFirstFile pattern-matching functions `fixup_mask` and `match_filename_part` (in part; issue 628). They come with the branch reviewfix-fixes. Whichever of utsushi-fixes and reviewfix-fixes merges second adds the `// provenance: wine-port dlls/kernelbase/file.c dlls/ntdll/unix/file.c [...] (LGPL-2.1-or-later)` marker beside each function, and the file's SPDX header | dlls/kernelbase/file.c, dlls/ntdll/unix/file.c |
| win32/winapi/src/user32/text.rs | DrawText and tabbed text, function by function (port) | dlls/user32/text.c |
| win32/winapi/src/kernel32/format_msg.rs | the message formatter: RtlFormatMessageEx, add_format, get_arg (in part; judgement) | dlls/ntdll/rtlstr.c, dlls/kernelbase/locale.c |
| win32/winapi/src/gdi32/font.rs | the font metric formulas (in part; judgement) | dlls/win32u/freetype.c, dlls/win32u/font.c |
| gdi32/text.rs | `enum_entry` (in part) | dlls/win32u/font.c |
| win32/winapi/src/dplayx.rs | `create_compound` (in part) | dlls/dplayx/dplobby.c and the dplayx files named in it |

"Judgement": the header said only "Wine's …" or "reference". A side-by-side reading found Wine's internal
names, scoring constants or copied comments, so the file is listed.

### Others
| File | Upstream | Licence |
|---|---|---|
| win32/winapi/src/d3dx9_27/dxt.rs | bcdec v0.96 (Sergii Kudlai), stb_dxt v1.12 (Sean Barrett), as Wine carries them, with Wine's alpha-block tweak | MIT AND LGPL-2.1-or-later |
| dos/src/flat/opl3.rs | ymfm (Aaron Giles), commit 81aec25c | BSD-3-Clause |
| win32/winapi/src/msvcrt/printf.rs, scanf.rs, qsort.rs; string.rs (`parse_int`) | FreeBSD libc vfprintf.c, vfscanf.c, qsort.c, strtoll.c | BSD-3-Clause (in part) |
| win32/winapi/src/msvcrt/musl.rs, musl_data.rs | Arm optimized-routines as musl ships them (read from Wine's libs/musl) | MIT |
| win32/winapi/src/x3daudio1_1.rs | FAudio F3DAudio (altered source version) | Zlib |
| web/scalers.ts | xBR (Hyllian), ScaleFX (Sp00kyFox), MMPX (McGuire & Gagiu), FSR 1 (AMD, via libretro), crt-lottes | MIT; crt-lottes public domain |
| web/public/coi-serviceworker.min.js | coi-serviceworker v0.1.7 (Guido Zuidhof), unmodified | MIT |
| win32/winapi/src/fxhash.rs | rustc-hash's FxHash | MIT OR Apache-2.0 (used as Apache-2.0) |
| win32/winapi/src/d3dx9_27/mod.rs, win32/winapi/src/gl/state.rs (`inverse`) | SGI GLU's __gluInvertMatrixd (libutil/project.c; Wine carries it in dlls/glu32/project.c). Issue 628 | SGI-B-2.0 (LICENSES/SGI-B-2.0.txt) |
| third_party/libm | the Rust port of musl's libm | MIT |

## Reference only, factual, or own
- **Reference only (Wine-cited behaviour):**
  - **Graphics:** d3d6/, d3d8/, ddraw/, d3d9's backend, format, gfx, glsl, wgsl, shader, pipeline and
    wgpu files, and d3dx9_27's compile, mod, sdk and store.
  - **Input and sound:** dinput, dinput8, dsound, dsound8, dsound_propset, xinput1_3, winmm/.
  - **GDI:** gdi32/ (except font.rs and text.rs), msimg32.
  - **Kernel and user:** kernel32/ (except format_msg.rs), user32/ (except text.rs).
  - **C runtime:** msvcrt/'s heap, math, mod, setjmp, startup, stdio, time and version.
  - **Other small DLLs:** advapi32, avifil32, comctl32, comdlg32, crypt32, imagehlp, iphlpapi, ole32,
    oleaut32, shell32, shlwapi, urlmon, version, wininet, wintrust, ws2_32, wsock32 and the rest.
  - **Tests not yet read for `wine-data`** (issue 628: the old rule called them reference only):
    - the edge tests (d3d6, d3d8, user32, dsound, kernel32 file; d3d9's is reclassified above);
    - bad_input_tests;
    - d3dx9_27's sdk, sdk_version and store tests.

    The provenance lane reads these with the mechanically swept files.
  - **Plausible, not confirmed (issue 628):** d3d8/translate.rs convert_declaration and caps_8 (the sweep read
    them as this project's structure), rpcrt4.rs hex2bin (a hex-digit conversion named after Wine's table:
    `wine-informed` at most).
- **Mesa, the GL specification, piglit:** gl/, opengl32/, opengl32_core/ and webgpu/ cite Mesa functions
  and GL rules. Only GL names are shared. Piglit appears only as test names.
- **DOS:** dos/ cites DOSBox and DOSBox-X (GPL) and Ralf Brown's Interrupt List for behaviour. Its code was
  **not compared** with DOSBox's source, since no copy is local; see the limits below. dos/src/flat/sb.rs
  returns Creative's DSP copyright string, which is hardware-interface data a program checks.
- **Factual or generated:**
  - iids.rs (from Wine's include/: Microsoft-defined GUIDs);
  - the unimpl.rs and legacy_stubs.rs export lists (from Wine's .spec files);
  - opengl32/compat.rs and opengl32_ext/ (from GL headers);
  - the COM layouts made by gen_com.py (vtable order);
  - tc's ordinal names.
- **Own code:**
  - tc, runtime, exe, host, envvar, logger, win32/derive, win32/extract, pe-interp;
  - web/ (except scalers.ts and coi-serviceworker.min.js), including web/public/sw.js;
  - scripts and docs.

  The files from upstream Theseus are Evan Martin's, under Apache-2.0.
- **Not code:**
  - **Fonts:** none are in the repository. gdi32 reads Wine's fonts (LGPL) and Liberation (OFL-1.1) at
    run time from the program's C:\windows\Fonts, so their notices go with whatever serves those files.
  - **web/public/icons:** flat two-colour glyphs, not game art.
  - **web/sbtalker/disasm.png:** upstream Theseus's screenshot of a disassembly.
  - **win32/tests/*.exe:** built from the repository's own C.
  - **storm.rs:** short byte signatures of a game DLL's functions, used only to recognise them.

## Keeping it true
- A new port or copy gets the SPDX header and the upstream copyright lines when it's written, and a line
  here and in NOTICE.
- Code that only follows Wine's behaviour keeps citing it (`// Wine: …`). It doesn't need a header.
- Issue 600 notes a planned gate: a grep for licence and port wording ("Copyright", "LGPL", "port of",
  "ported") that is checked against NOTICE.
