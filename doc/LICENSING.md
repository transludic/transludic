# Licensing: where code comes from

Transludic's own code, original and modified from Theseus, is Apache-2.0 (LICENSE). Some files hold code or
data derived from other projects, and keep those projects' licences. This page lists them and says how
every file was classified. NOTICE carries the same list in short, and LICENSES/ holds the licence texts.

Swept on 2026-12-08 (issue 600), over the 507 tracked files outside out/ and third_party/. Wine is
wine-12.0-rc1.

## How a file was classified
The classes are the project's provenance scheme's:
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
- **`wine-informed` and `wine-data/fact` (no licence obligation):** the code matches another project's *documented or observed
  behaviour* and cites it. That covers:
  - `// Wine: dlls/x/y.c Function` comments;
  - "semantics follow …, read, not linked";
  - return codes, error codes, flag lists and argument checks: single facts (`wine-data/fact`).

  **Correction (issue 628):** the first version of this page also called reference-only "tests whose
  assertions restate the expected values of Wine's conformance tests". That was wrong. A test carrying
  Wine's vectors or case tables is `wine-data`. The files below were reclassified for it, and the
  mechanically swept files still need reading for it (see the limits).

  The structure, names and code are this project's own. This is the project's policy of checking
  Windows behaviour against Wine.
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
- **Files only swept mechanically:** about 148 Wine-citing files were checked by the mechanical sweeps only at
  first; they are being read function by function.
- **Not compared against upstream source:**
  - dos/ against DOSBox (not needed: DOSBox's source wasn't used; see the last section);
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
| win32/winapi_d3dx9/src/d3dx9_27/fx.rs | the effect parser and runtime (port) | dlls/d3dx9_36/effect.c |
| d3dx9_27/values.rs | the effect Set*/Get* value methods (port) | effect.c |
| d3dx9_27/preshader.rs | the preshader and the constant table parser (port) | preshader.c, shader.c |
| d3dx9_27/shader.rs | the shader bytecode helpers, profiles and semantics (port) | shader.c |
| d3dx9_27/ctab.rs | ID3DXConstantTable and D3DXGetShaderConstantTable(Ex) (port) | shader.c |
| d3dx9_27/pixel.rs | pixel formats and the pixel loader, and the format table (port) | d3dx_helpers.c, util.c |
| d3dx9_27/math.rs | D3DX math, the same operations in the same order (port) | math.c, mesh.c, include/d3dx9math.inl |
| d3dx9_27/image.rs | the DDS, TGA and BMP readers (in part; the PNG/JPEG paths use crates) | d3dx_helpers.c, util.c, dlls/windowscodecs/bmpdecode.c |
| d3dx9_27/surface.rs | format matching, the DDS and TGA writers (in part; judgement) | surface.c, d3dx_helpers.c, util.c |
| d3dx9_27/texture.rs | D3DXCheckTextureRequirements' scoring and others (in part; judgement) | texture.c, surface.c, volume.c, core.c |
| d3dx9_27/effect.rs | the effect's COM side (whole file, as a precaution: its structure is its own) | effect.c |
| d3dx9_27/mesh.rs | ID3DXMesh and the mesh functions (whole file, as a precaution: its header says ported) | mesh.c |
| win32/winapi/src/d3d9/stateblock.rs | state blocks (port) | dlls/wined3d/stateblock.c, dlls/d3d9/stateblock.c |
| d3d9/ffp.rs | the vertex lighting, texgen GLSL, and `compute_texture_matrix` (in part; judgement); `fragment` (port, in part) | dlls/wined3d/glsl_shader.c, dlls/wined3d/utils.c |
| d3d9/ffp_wgsl.rs | the same lighting, from ffp.rs, in WGSL (in part) | glsl_shader.c |
| d3d9/mod.rs | `vdecl_convert_fvf`, `clip_and_viewport_vertex` (in part) | dlls/d3d9/vertexdeclaration.c, dlls/wined3d/device.c |
| win32/winapi/src/d3d8/mod.rs | ValidateVertexShader, ValidatePixelShader with Wine's message strings (in part; issue 628); `lock_rect` (port, in part) | dlls/d3d8/d3d8_main.c, dlls/d3d8/surface.c |
| win32/winapi/src/d3d6/d3d.rs | `map_blend`, `fixup_modulate`: TEXTUREMAPBLEND (in part; issue 628); `get_viewport`: D3DVIEWPORT/D3DVIEWPORT2 conversion (issue 1700) | dlls/ddraw/device.c, dlls/ddraw/viewport.c |
| win32/winapi_dsound/src/dsound.rs | `gains_3d`: DSOUND_Calc3DBuffer (in part; issue 628) | dlls/dsound/sound3d.c |
| win32/winapi/src/kernel32/sync.rs | Initialize/Enter/DeleteSynchronizationBarrier: RtlInitBarrier, RtlBarrier, RtlDeleteBarrier (port, in part) | dlls/kernelbase/sync.c, dlls/ntdll/sync.c |
| win32/winapi/src/kernel32/vista.rs | `temp_file_name`: GetTempFileNameW, line by line (in part; issue 628); `mapping_protect_valid`: CreateFileMappingW's protection check (port, in part); `lstrcpynW`, `map_view_internal` (port, in part) | dlls/kernelbase/file.c, dlls/kernelbase/sync.c, dlls/kernelbase/string.c, dlls/ntdll/unix/virtual.c |
| win32/winapi/src/kernel32/file.rs (when present) | the FindFirstFile pattern-matching functions `fixup_mask` and `match_filename_part` (in part; issue 628). They come with the branch reviewfix-fixes. Whichever of utsushi-fixes and reviewfix-fixes merges second adds the `// provenance: wine-port dlls/kernelbase/file.c dlls/ntdll/unix/file.c [...] (LGPL-2.1-or-later)` marker beside each function, and the file's SPDX header | dlls/kernelbase/file.c, dlls/ntdll/unix/file.c |
| win32/winapi/src/user32/dialog.rs | `restore_focus`: DEFDLG_RestoreFocus with DEFDLG_SetFocus, step by step (port, in part; dlgconf review); `MapDialogRect` (port, in part) | dlls/user32/defdlg.c, dlls/user32/dialog.c |
| win32/winapi/src/user32/dialog_wine.rs | the message box: MSGBOX template, MSGBOX_OnInit's buttons and layout, MSGBOX_DlgProc (port) | dlls/user32/msgbox.c, dlls/user32/user32.rc |
| win32/winapi/src/user32/cursoricon.rs (when present) | icons from bitmaps: CreateIconIndirect, stretch_blt_icon, create_color_bitmap; GetIconInfo's copies (NtUserGetIconInfo, copy_bitmap) (port; issue 2295) | dlls/user32/cursoricon.c, dlls/win32u/cursoricon.c |
| win32/winapi/src/user32/combo.rs | the ComboBox control: part creation, text area/button/list layout, drop-down and roll-up, CBN_* notifications, CB_* handlers, GetComboBoxInfo (port) | dlls/user32/combo.c |
| win32/winapi/src/user32/edit.rs | the Edit control: creation style fix-ups, format rectangle, limit, replace-selection, WM_CHAR editing, EM_* handlers (port) | dlls/user32/edit.c |
| win32/winapi/src/user32/listbox.rs | the ListBox control: selection, caret and anchor rules, creation style fix-ups, LB_* handlers (port) | dlls/user32/listbox.c |
| win32/winapi/src/user32/text.rs | DrawText and tabbed text, function by function (port) | dlls/user32/text.c |
| win32/winapi/src/user32/wnd.rs | `min_max_info`: get_min_max_info, line by line (port, in part; issue 1447) | dlls/win32u/window.c |
| win32/winapi/src/kernel32/hlocal.rs | moveable memory: LocalAlloc, LocalFree, LocalLock, LocalReAlloc, LocalUnlock, GlobalAlloc, GlobalUnlock, GlobalReAlloc, GlobalFlags, LocalFlags, LocalHandle, LocalSize (port, in part) | dlls/kernelbase/memory.c, dlls/kernel32/heap.c |
| win32/winapi/src/kernel32/format_msg.rs | the message formatter: RtlFormatMessageEx, add_format, get_arg (in part; judgement) | dlls/ntdll/rtlstr.c, dlls/kernelbase/locale.c |
| win32/winapi/src/gdi32/font.rs | the font metric formulas and `load_vdmx` (in part; judgement) | dlls/win32u/freetype.c, dlls/win32u/font.c |
| gdi32/text.rs | `enum_entry` (in part); `GdiGetCharDimensions` (port, in part) | dlls/win32u/font.c, dlls/gdi32/text.c |
| win32/winapi_dx_legacy/src/dplayx.rs | `create_compound` (in part) | dlls/dplayx/dplobby.c and the dplayx files named in it |
| win32/winapi/src/advapi32/crypt.rs | `acquire_context` (port, in part) | dlls/advapi32/crypt.c, dlls/rsaenh/rsaenh.c |
| win32/winapi/src/d3d9/wgpu/mod.rs | `rotate_surfaces_inner` (port, in part) | dlls/wined3d/swapchain.c |
| win32/winapi/src/gdi32/clip_region.rs | `SetMetaRgn` (port, in part) | dlls/win32u/clipping.c |
| win32/winapi/src/gdi32/dibits.rs | `query` (port, in part) | dlls/win32u/dib.c |
| win32/winapi/src/gdi32/extra.rs | `CreateBitmapIndirect`, `CreateDIBitmap` (port, in part) | dlls/gdi32/objects.c, dlls/win32u/dib.c |
| win32/winapi/src/gdi32/object.rs | `select_object` (port, in part) | dlls/win32u/bitmap.c |
| win32/winapi/src/gdi32/shapes.rs | `RoundRect`, `Arc` (port, in part) | dlls/win32u/dibdrv/graphics.c |
| win32/winapi/src/ole32_stg/storage.rs | `stg_open_storage_ex` (port, in part) | dlls/ole32/storage32.c |
| win32/winapi/src/shell32.rs | `sh_get_file_info` (port, in part) | dlls/shell32/shell32_main.c |
| win32/winapi/src/user32/paint.rs | `redraw` (port, in part) | dlls/win32u/dce.c |
| win32/winapi/src/user32/resource.rs | `is_dib_monochrome` (port, in part) | dlls/user32/cursoricon.c |
| win32/winapi/src/user32/window_rgn.rs | `InvalidateRgn`, `ValidateRgn` (port, in part) | dlls/win32u/dce.c |
| win32/winapi_winmm/src/winmm/play_sound.rs | `sndPlaySoundA`, `sndPlaySoundW` (port, in part) | dlls/winmm/playsound.c |
| win32/winapi_misc/src/dbghelp.rs | `default_search_path` (port, in part) | dlls/dbghelp/dbghelp.c |
| win32/winapi_misc/src/msacm32/driver.rs | `acmFormatEnumA` (port, in part) | dlls/msacm32/format.c |
| win32/winapi_misc/src/msvfw32.rs | `num_colours`, `DrawDibBegin`, `DrawDibDraw` (port, in part) | dlls/msvfw32/drawdib.c |
| win32/winapi_misc/src/oleaut32/date.rs | `udate_from_date` (port, in part) | dlls/oleaut32/variant.c |
| win32/winapi_misc/src/oleaut32/safearray.rs | `clear_elements`, `get`, `SafeArrayCreateEx`, `SafeArrayCreateVectorEx` (port, in part) | dlls/oleaut32/safearray.c |
| win32/winapi_misc/src/oleaut32/variant.rs | `VectorFromBstr`, `BstrFromVector`, `format_real_bstr`, `VariantChangeTypeEx` (port, in part) | dlls/oleaut32/safearray.c, dlls/oleaut32/vartype.c, dlls/oleaut32/variant.c |
| win32/winapi_misc/src/setupapi.rs | `SetupDiEnumDeviceInterfaces` (port, in part) | dlls/setupapi/devinst.c |
| win32/winapi_misc/src/shlwapi/path.rs | `is_unc_server_share_w`, `is_relative_w`, `skip_root_w`, `PathFindFileNameW`, `PathFindExtensionW`, `PathAppendA`, `PathAppendW` (port, in part) | dlls/kernelbase/path.c |
| win32/winapi_misc/src/version.rs | `VerQueryValueW` (port, in part) | dlls/kernelbase/version.c |

| win32/winapi/src/bitmap_format.rs | `field` (port, in part; provenance review; has borderline items) | dlls/win32u/dibdrv/dc.c, dlls/win32u/dibdrv/primitives.c |
| win32/winapi/src/d3d8/translate.rs | `register_usage`, `type_size`, `token_len`, `convert_declaration`, `stage_state`, `caps_8` (port, in part; provenance review; has borderline items) | dlls/d3d8/device.c, dlls/d3d8/shader.c, dlls/d3d8/vertexdeclaration.c |
| win32/winapi/src/d3d9/backend.rs | `ffp_ps_key`, `solve_depth_bias_scale`, `probe_depth_bias_scale` (port, in part; provenance review; has borderline items); `stage_texture_matrix`, `rotate_surfaces_gx` (port, in part) | dlls/wined3d/utils.c, dlls/wined3d/swapchain.c |
| win32/winapi_dsound/src/dsound8.rs | `SetOrientation`, `UNSERVED_CLASSES` (port, in part; provenance review; has borderline items) | dlls/dsound/dsound_main.c, dlls/dsound/sound3d.c |
| win32/winapi_misc/src/imagehlp.rs | `map_and_load_at`, `pe_bytes`, `image_load_unload` (port, in part; provenance review) | dlls/imagehlp/access.c, dlls/imagehlp/tests/image.c |
| win32/winapi/src/kernel32/dll.rs | `loader_errors_as_wine`, `trim_tests` (Wine's data or test data, in part; provenance review; has borderline items) | dlls/kernel32/tests/module.c |
| win32/winapi_msvcrt/src/msvcrt/stdio.rs | `open` (port, in part; provenance review; has borderline items) | dlls/msvcrt/file.c |
| win32/winapi_msvcrt/src/msvcrt/time.rs | `civil`, `asctime` (port, in part; provenance review; has borderline items) | dlls/msvcrt/time.c |
| win32/winapi_misc/src/netapi32.rs | `netbios` (port, in part; provenance review; has borderline items); `DsRoleGetPrimaryDomainInformation`, `NetWkstaUserGetInfo` (port, in part) | dlls/netapi32/netbios.c, dlls/dsrole/dsrole.c, dlls/netapi32/netapi32.c |
| win32/winapi_misc/src/powrprof.rs | `power_capabilities`, `levels` (Wine's data or test data, in part; provenance review; has borderline items) | dlls/ntdll/unix/system.c |
| win32/winapi_misc/src/rpcrt4.rs | `hex2bin`, `parse_uuid` (port, in part; provenance review; has borderline items) | dlls/rpcrt4/rpcrt4_main.c |
| win32/winapi_misc/src/shlwapi.rs | `file_name_at`, `PathFindExtensionA` (port, in part; provenance review; has borderline items) | dlls/kernelbase/path.c |
| win32/winapi_misc/src/shlwapi/path_wine.rs | `canonicalize_w`, `combine_w`: PathCanonicalizeW, PathCombineW (port, whole file) | dlls/kernelbase/path.c |
| win32/winapi_misc/src/shlwapi/printf_wine.rs | `format_shlwapi`: shlwapi/ntdll printf format parser and conversion dispatch (port, whole file) | dlls/ntdll/printf.h |
| win32/winapi_misc/src/shlwapi/tests_string_wine.rs | `run_printf_tests`, `run_cmp_tests`: `test_printf_format` and `test_StrCmpLogicalW` case tables (Wine test data, in part) | dlls/shlwapi/tests/string.c |
| win32/winapi_misc/src/urlmon.rs | `CopyStgMedium` (port, in part; provenance review) | dlls/urlmon/urlmon_main.c |
| win32/winapi_winmm/src/winmm/wave.rs | `waveOutGetDevCapsA` (Wine's data or test data, in part; provenance review; has borderline items) | dlls/winmm/waveform.c |
| win32/winapi_misc/src/wintrust.rs | `WinVerifyTrust` (port, in part; provenance review; has borderline items); `WTHelperGetProvSignerFromChain`, `WTHelperGetProvCertFromChain` (port, in part) | dlls/wintrust/wintrust_main.c |
| win32/winapi/src/d3dim/caps.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/ddraw.c, dlls/ddraw/device.c |
| win32/winapi/src/d3dim/d3d.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/ddraw.c |
| win32/winapi/src/d3dim/device.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/device.c |
| win32/winapi/src/d3dim/execbuf.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/executebuffer.c |
| win32/winapi/src/d3dim/light.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/light.c |
| win32/winapi/src/d3dim/material.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/material.c |
| win32/winapi/src/d3dim/mod.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/main.c, dlls/ddraw/utils.c |
| win32/winapi/src/d3dim/texture.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/surface.c, dlls/ddraw/device.c (d3d_device3_GetTexture) |
| win32/winapi/src/d3dim/vertex.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/wined3d/device.c |
| win32/winapi/src/d3dim/viewport.rs (when present) | (port; comes with d3dlegacy-fixes) | dlls/ddraw/viewport.c |
| win32/winapi/src/ddraw/flip_chain.rs (when present) | the whole file: flip-chain attach, detach, back buffer counts and release cleanup (port; comes with ddcov-fixes) | dlls/ddraw/surface.c |
| win32/winapi_dx_legacy/src/dinput.rs (when present) | `objects`, `input_guid`, `object_table_like_wine` (data; comes with todo2-fixes) | dlls/dinput/keyboard.c, dlls/dinput/mouse.c, include/dinput.h |
| win32/winapi/src/gdi32/dc.rs (when present) | `rop2_pixel`, `line_tests::rop2_modes` (data; comes with todo2-fixes) | dlls/win32u/dibdrv/objects.c |
| win32/winapi/src/gdi32/palette.rs (when present) | `TABLE_8`, `CreateHalftonePalette`, `AnimatePalette`, `GetNearestPaletteIndex` (port; comes with wing-fixes) | dlls/win32u/dib.c |
| win32/winapi/src/gdi32/stretch_wine.rs (when present) | (port; comes with wing-fixes) | dlls/gdi32/dc.c, dlls/win32u/bitblt.c, dlls/win32u/dibdrv/bitblt.c, dlls/win32u/dibdrv/primitives.c, dlls/win32u/dib.c (nulldrv_StretchDIBits) |
| win32/winapi/src/gdi32/emf_play.rs | (port; comes with gdimf3-fixes) | dlls/gdi32/enhmetafile.c (EnumEnhMetaFile, PlayEnhMetaFile, PlayEnhMetaFileRecord) |
| win32/winapi/src/gdi32/bitmap.rs | `SetDIBitsToDevice`, `SetDIBits`, `pal_indices_table` (port; comes with gdisdtd-fixes), `put_rle`, `decode_rle` (port; comes with gdirle-fixes); the rest of the file is wine-informed | dlls/win32u/dib.c (NtGdiSetDIBitsToDeviceInternal, nulldrv_SetDIBitsToDevice, set_di_bits, bitmapinfo_from_user_bitmapinfo, build_rle_bitmap), dlls/gdi32/dc.c (SetDIBitsToDevice) |
| win32/winapi/src/gdi32/pen.rs | (port; comes with gdipen-fixes) | dlls/win32u/pen.c (create_pen, NtGdiExtCreatePen, PEN_GetObject), dlls/gdi32/objects.c (CreatePenIndirect, ExtCreatePen), dlls/win32u/brush.c (store_brush_pattern) |
| win32/winapi/src/gdi32/wmf_play.rs (when present) | (port; comes with gdiwmf-fixes) | dlls/gdi32/metafile.c (PlayMetaFile, EnumMetaFile, PlayMetaFileRecord), dlls/gdi32/enhmetafile.c (SetWinMetaFileBits), dlls/gdi32/emfdc.c (GdiComment) |
| win32/winapi/src/gdi32/polygon_rgn_wine.rs (when present) | (port; comes with gdirgn-fixes) | dlls/win32u/region.c (create_polypolygon_region and its edge table, scan_convert, REGION_Coalesce, translate) |
| win32/winapi/src/kernel32/file.rs (when present) | `fixup_mask`, `is_wildcard`, `match_filename_part`, `dos_match` (port; comes with reviewfix-fixes) | dlls/kernelbase/file.c, dlls/ntdll/unix/file.c |
| win32/winapi_msvcrt/src/msvcrt/cxx_eh.rs (when present) | (port; comes with crtcxx-fixes) | dlls/msvcrt/cpp.c, dlls/msvcrt/cppexcept.h, dlls/msvcrt/except.c, dlls/msvcrt/except_i386.c |
| win32/winapi_msvcrt/src/msvcrt/locale.rs (when present) | (data; comes with crtcov8-fixes) | dlls/msvcrt/locale.c |
| win32/winapi_msvcrt/src/msvcrt/msvcr71.rs (when present) | (port; comes with crtcov7-fixes) | dlls/msvcrt/except.c, dlls/msvcrt/locale.c, dlls/msvcrt/math.c, dlls/msvcrt/thread.c |
| win32/winapi_msvcrt/src/msvcrt/rtti.rs (when present) | (port; comes with crtcxx-fixes) | dlls/msvcrt/cpp.c, dlls/msvcrt/cppexcept.h, dlls/msvcrt/cxx.h, dlls/msvcrt/undname.c |
| win32/winapi_msvcrt/src/msvcrt/startup.rs (when present) | `exception_filter` (port; comes with todo2-fixes) | dlls/msvcrt/except.c |
| win32/winapi_msvcrt/src/msvcrt/strftime.rs (when present) | (port; comes with crtcov7-fixes) | dlls/msvcrt/time.c |
| win32/winapi/src/opengl32/pixelformat.rs (when present) | `best_format` (port; `choose` is the wine-informed wrapper; comes with glcov2-fixes) | dlls/opengl32/wgl.c |
| win32/winapi_compat/src/wing32.rs (when present) | (port; comes with wing-fixes) | dlls/wing32/wing32.c |
| win32/winapi/src/user32/dce.rs (when present) | (port; comes with u32wl2-fixes) | dlls/win32u/dce.c |
| win32/winapi/src/advapi32/sddl.rs (when present) | (port; comes with advsddl-fixes) | dlls/sechost/security.c, dlls/advapi32/security.c |
| win32/winapi/src/kernel32/memstatus_wine.rs (when present) | (port; comes with k32cov2-fixes) | dlls/kernel32/heap.c GlobalMemoryStatus |
| win32/winapi/src/kernel32/codepage_wine.rs (when present) | (port; comes with k32cpconv-fixes) | dlls/kernelbase/locale.c (UTF-7, double-byte table conversions), dlls/ntdll/locale_private.h |
| win32/winapi/src/kernel32/console_wine.rs (when present) | (port; comes with jksw3-fixes; `new_line`, `write_char`, `write_console` with k32con-fixes) | programs/conhost/conhost.c, dlls/kernelbase/console.c |
| win32/winapi/src/kernel32/expand_env_wine.rs | `expand`: %VAR% expansion with its partial-buffer rules, RtlExpandEnvironmentStrings (port, whole file) | dlls/ntdll/env.c |
| win32/winapi/src/kernel32/verify_version_wine.rs | `verify`, `update_condition`, `compare`: VerifyVersionInfoW and its helpers (port, whole file) | dlls/kernel32/version.c |
| win32/winapi/src/kernel32/profile_wine.rs | (port; k32crys1-fixes) | dlls/kernel32/profile.c |
| win32/winapi/src/kernel32/find_short_wine.rs (when present) | `hash_short_file_name`, `is_legal_8dot3_name`, `is_invalid_dos_char`, `lower`, `wine_short_name`, `matches_short` (port, whole file; comes with cov-k32file3-fixes) | dlls/ntdll/unix/file.c |
| win32/winapi/src/dxdiagn/tree_wine.rs | `system_info`, `display_device` (port; crysdx-fixes) | dlls/dxdiagn/provider.c |
| win32/winapi_winmm/src/winmm/errtext_wine.rs (when present) | (data and a port; comes with jksw3-fixes) | dlls/winmm/winmm.rc, waveform.c, winmm.c |
| win32/winapi_misc/src/msacm32_adpcm_wine.rs (when present) | (port; comes with misccov-fixes) | dlls/msadp32.acm/msadp32.c |
| win32/winapi_misc/src/oleaut32/numparse_wine.rs | `parse_num_from_str`, `num_from_parse_num`, `parse_num_f64`, `parse_num_for_vt`: OLE Automation numeric string parser (port, whole file) | dlls/oleaut32/variant.c |
| win32/winapi_winmm/src/winmm/mmio_wine.rs (when present) | (port; comes with jksw4-fixes) | dlls/winmm/mmio.c |
| win32/winapi_dsound/src/dsound_wine.rs | `check_desc` (port) | dlls/dsound/dsound.c |
| win32/winapi/src/program.rs | `LoadError::win32_error` (two status-to-error entries; data) | dlls/ntdll/error.c |
| win32/winapi_msvcrt/src/msvcrt/locale_wine.rs (when present) | (port; comes with locale-fixes) | dlls/msvcrt/locale.c |
| win32/winapi_msvcrt/src/msvcrt/string.rs | `strtok` (port; `ERRLIST` data comes with crtcov7-fixes) | dlls/msvcrt/string.c, dlls/msvcrt/errno.c |
| win32/winapi/src/gdi32/misc.rs (when present) | `GetDeviceCaps` constants (data; comes with uicov-fixes) | dlls/win32u/driver.c |
| win32/winapi/src/kernel32/nls.rs (when present) | (data; comes with k32cov-fixes) | nls/*.nls |
| win32/winapi/src/kernel32/nls_casemap.bin (when present) | (data; comes with k32cov-fixes) | nls/l_intl.nls |
| win32/winapi/src/kernel32/nls_ctype.bin (when present) | (data; comes with k32cov-fixes) | nls/*.nls |
| win32/winapi/src/user32/misc.rs | `SYS_COLORS` entries 25-30, the default system colors (data) | dlls/win32u/sysparams.c |
| win32/winapi/src/advapi32.rs | `IsTextUnicode` (port, in part) | dlls/ntdll/rtlstr.c |
| win32/winapi/src/gdi32/bounds.rs | `pen_device_width`, `pen_bounds_inflate`, `line_bounds` (port, in part) | dlls/win32u/dibdrv/graphics.c, dlls/win32u/dibdrv/objects.c |
| win32/winapi/src/gdi32/shapes_wine.rs | `zingl_ellipse_quadrant`, `round_rect_outline`, `ellipse_ray_index`, `arc_points` (port, whole file) | dlls/win32u/dibdrv/graphics.c |
| win32/winapi/src/kernel32/ms_sort.rs | `decimal_digit`, `append_digit_weights` (port, in part; the rest is clean) | dlls/kernelbase/locale.c |
| win32/winapi/src/kernel32/process.rs | `GetThreadSelectorEntry` (port, in part) | dlls/ntdll/unix/signal_i386.c |
| win32/winapi/src/ole32/dragdrop.rs | `find_registered_hwnd`, `DragSession`, `DoDragDrop` (port, in part); `query_key_state`, `notify_feedback`, `leave_active_target`, `switch_target`, `step`, `finish` (port, in part) | dlls/ole32/ole2.c |
| win32/winapi/src/ole32/propvariant.rs | `free_clipdata_payload`, `prop_variant_clear_inner` (port, in part); `prop_variant_copy_inner` (port, in part) | dlls/combase/combase.c |
| win32/winapi/src/user32/extra.rs | `GrayStringW`, `DrawIconEx` (port, in part); `FrameRect`, `AnimateWindow` (port, in part) | dlls/user32/text.c, dlls/win32u/cursoricon.c, dlls/user32/uitools.c, dlls/user32/win.c |
| win32/winapi/src/user32/mdi.rs | `TranslateMDISysAccel` (port, in part) | dlls/user32/mdi.c |
| win32/winapi/src/user32/unimpl.rs | `FlashWindowEx`, `flash_window_impl` (port, in part) | dlls/win32u/window.c |
| win32/winapi/src/user32/window.rs | `CloseWindow`, `OpenIcon` (port, in part) | dlls/user32/win.c |
| win32/winapi_misc/src/comdlg32.rs | `extract_file_title`, `GetFileTitleW` (port, in part); `find_replace_dialog`, `page_setup_dlg_common`, `GetFileTitleA`, `print_dlg_ex_common` (port, in part) | dlls/comdlg32/filedlg.c, dlls/comdlg32/finddlg.c, dlls/comdlg32/printdlg.c |
| win32/winapi_misc/src/oleaut32/variant_ops.rs | `VariantCopyInd`, `VarBstrCmp` (port, in part); `VarBstrCat`, `VarCat`, `cmp_bstr_against_other`, `choose_numeric_domain`, `compare_numeric`, `VarCmp` (port, in part) | dlls/oleaut32/variant.c, dlls/oleaut32/vartype.c |
| win32/winapi_misc/src/shlwapi/istream.rs | `SHCreateStreamOnFileEx`, `SHCreateStreamOnFileW`, `SHCreateStreamOnFileA` (port, whole file) | dlls/shcore/main.c |
| win32/winapi_misc/src/shlwapi/string.rs | `parse_i64_ex` (port, in part); `StrChrNW`, `StrCmpW`, `StrCmpIW`, `StrCmpNA`, `StrCmpNIA`, `StrCmpNW`, `StrCmpNIW`, `IntlStrEqWorkerA`, `IntlStrEqWorkerW`, `StrDupA`, `StrDupW`, `SHStrDupA`, `SHStrDupW`, `wvnsprintf_impl`, `wnsprintfA`, `wnsprintfW` (port, in part) | dlls/kernelbase/string.c, dlls/shcore/main.c, dlls/shlwapi/shlwapi_main.c |
| win32/winapi_misc/src/shlwapi/url_assoc.rs | `utf8_seq_len`, `UrlUnescapeW` (port, in part) | dlls/kernelbase/path.c |
| win32/winapi_misc/src/shlwapi_stream.rs | `FileStreamObj`, `Read`, `Write`, `SetSize`, `CopyTo`, `Stat`, `create_file_stream` (port, whole file) | dlls/shcore/main.c |
| win32/winapi_misc/src/wininet/extra.rs | `HttpAddRequestHeadersW` (port, in part); `InternetErrorDlg` (port, in part) | dlls/wininet/http.c, dlls/wininet/dialogs.c |
| win32/winapi_misc/src/wininet/url_wine.rs | `InternetCrackUrlW`, `file:` DOS/UNC path conversion, `percent_encode` (port, whole file) | dlls/kernelbase/path.c, dlls/wininet/internet.c |

The provenance review (issue 628 follow-up) also found more in files listed above: gdi32/text.rs `ext_text_out`, `outline_fields`, `outline_metrics`, `textmetric_a`, `GetTextFaceA` (ports), `stock_logfont` and two font tests (Wine's data); dplayx.rs `write_conn`, `conn_size`, `dpl::CreateAddress`, `dpl::EnumAddress` (ports) and three tests; gdi32/text.rs `enum_fonts` (port); kernel32/format_msg.rs `FormatMessageA`/`FormatMessageW`; d3dx9_27/dxt.rs `encode` (Wine's d3dx_compress_block, LGPL); d3d9/ffp.rs and ffp_wgsl.rs the fragment stages (`arg`, `op`, `fragment`); d3d9/mod.rs `get_private_data`; d3d8/translate.rs `caps_8` (issue 0672). The markers in each file and PROVENANCE.d/ have the exact ranges.

"Judgement": the header said only "Wine's …" or "reference". A side-by-side reading found Wine's internal
names, scoring constants or copied comments, so the file is listed.

### Others
| File | Upstream | Licence |
|---|---|---|
| win32/winapi_d3dx9/src/d3dx9_27/dxt.rs | bcdec v0.96 (Sergii Kudlai), stb_dxt v1.12 (Sean Barrett), as Wine carries them, with Wine's alpha-block tweak | MIT AND LGPL-2.1-or-later |
| dos/src/flat/opl3.rs | ymfm (Aaron Giles), commit 81aec25c | BSD-3-Clause |
| win32/winapi_msvcrt/src/msvcrt/printf.rs, scanf.rs, qsort.rs; string.rs (`parse_int`) | FreeBSD libc vfprintf.c, vfscanf.c, qsort.c, strtoll.c | BSD-3-Clause (in part) |
| win32/winapi_msvcrt/src/msvcrt/musl.rs, musl_data.rs | Arm optimized-routines as musl ships them (read from Wine's libs/musl) | MIT |
| win32/winapi_misc/src/x3daudio1_1.rs | FAudio F3DAudio (altered source version) | Zlib |
| web/scalers.ts | xBR (Hyllian), ScaleFX (Sp00kyFox), MMPX (McGuire & Gagiu), FSR 1 (AMD, via libretro), crt-lottes, sharp bilinear (libretro sharp-bilinear-simple, rsn8887 after TheMaister) | MIT; crt-lottes and sharp bilinear public domain |
| web/public/coi-serviceworker.min.js | coi-serviceworker v0.1.7 (Guido Zuidhof), unmodified | MIT |
| win32/winapi_msvcrt/src/msvcrt/undname.rs | LLVM's MicrosoftDemangle (llvm/lib/Demangle/MicrosoftDemangle.cpp, MicrosoftDemangleNodes.cpp); replaced the Wine undname.c port in 629e60b4, a clean-room rewrite whose evidence (the specification, the transcripts and their audit) is kept by the project | Apache-2.0 WITH LLVM-exception (LICENSES/LLVM-exception.txt) |
| win32/winapi/src/fxhash.rs | rustc-hash's FxHash | MIT OR Apache-2.0 (used as Apache-2.0) |
| win32/vk_host/vk.xml | Khronos's Vulkan API registry, 1.3.275, unchanged | Apache-2.0 OR MIT (used as Apache-2.0) |
| win32/winapi_d3dx9/src/d3dx9_27/mod.rs, win32/winapi/src/gl/state.rs (`inverse`), win32/winapi/src/glu32.rs (`perspective_matrix`, `normalize3`, `cross3`, `look_at_rotation`, `gluPerspective`, `gluLookAt`, `gluUnProject`, `gluSphere`, `gluErrorString`) | SGI GLU's __gluInvertMatrixd, projection helpers, gluSphere and gluErrorString (libutil/project.c, libutil/quad.c, libutil/error.c; Wine carries the first two in dlls/glu32, not error.c). Issue 628 / LS4 | SGI-B-2.0 (LICENSES/SGI-B-2.0.txt) |
| win32/winapi/src/opengl32/lighting.rs, texenv.rs (when present; glcov2-fixes) | Mesa | MIT (in part) |
| dos/src/flat/bios.rs, win32/winapi/src/kernel32/time.rs, kernel32/extra.rs, kernel32/wide.rs, win32/winapi_msvcrt/src/msvcrt/time.rs | Howard Hinnant's civil-date algorithms (days_from_civil, civil_from_days), "chrono-Compatible Low-Level Date Algorithms" | public domain ("Consider these donated to the public domain."; in part) |
| third_party/libm | the Rust port of musl's libm | MIT |

## Behaviour only (wine-informed), factual, or own
Per-function classes are in the code's `provenance:` markers and in PROVENANCE.d/; this section is the
file-level summary.
- **`wine-informed` (Wine-cited behaviour, this project's own code):**
  - **Graphics:** d3d6/, d3d8/, ddraw/, d3d9's backend, format, gfx, glsl, wgsl, shader, pipeline and
    wgpu files, and d3dx9_27's compile, mod, sdk and store.
  - **Input and sound:** dinput, dinput8, dsound, dsound8, dsound_propset, xinput1_3, winmm/ (except play_sound.rs's `sndPlaySoundA`/`sndPlaySoundW`).
  - **GDI:** gdi32/ (except bitmap.rs, bounds.rs, clip_region.rs's `SetMetaRgn`, dibits.rs's `query`, emf_play.rs, extra.rs's `CreateBitmapIndirect`/`CreateDIBitmap`, font.rs, object.rs's `select_object`, palette.rs, pen.rs, polygon_rgn_wine.rs, shapes.rs's `RoundRect`/`Arc`, shapes_wine.rs, stretch_wine.rs, text.rs and wmf_play.rs), msimg32.
  - **Kernel and user:** kernel32/ (except codepage_wine.rs, console_wine.rs, expand_env_wine.rs, file.rs, find_short_wine.rs, format_msg.rs, hlocal.rs, memstatus_wine.rs, ms_sort.rs's `decimal_digit`/`append_digit_weights`, process.rs's `GetThreadSelectorEntry`, profile_wine.rs, sync.rs, verify_version_wine.rs and vista.rs), user32/ (except text.rs, dialog_wine.rs, cursoricon.rs, combo.rs, dce.rs, edit.rs, extra.rs's `GrayStringW`/`DrawIconEx`, listbox.rs, mdi.rs's `TranslateMDISysAccel`, unimpl.rs's `FlashWindowEx`, wnd.rs's `min_max_info` and dialog.rs's `restore_focus`).
  - **C runtime:** msvcrt/'s heap, math, mod, setjmp, startup, stdio, time and version.
  - **Other small DLLs:** advapi32 (except `IsTextUnicode` and sddl.rs), avifil32, comctl32, comdlg32 (except comdlg32.rs's `extract_file_title`/`GetFileTitleW`/`GetFileTitleA`/`find_replace_dialog`/`page_setup_dlg_common`/`print_dlg_ex_common`), crypt32, glu32 (except SGI GLU projection/sphere helpers), imagehlp, iphlpapi, ole32 (except dragdrop.rs's `DragSession`/`DoDragDrop` and propvariant.rs's `free_clipdata_payload`/`prop_variant_clear_inner`), oleaut32 (except numparse_wine.rs and variant_ops.rs's `VariantCopyInd`/`VarBstrCmp`), shell32, shlwapi (except shlwapi.rs, shlwapi_stream.rs, istream.rs, path_wine.rs, printf_wine.rs, string.rs's `parse_i64_ex`, tests_string_wine.rs and url_assoc.rs's `utf8_seq_len`/`UrlUnescapeW`), urlmon, version, wininet (except extra.rs's `HttpAddRequestHeadersW`/`InternetErrorDlg` and url_wine.rs), wintrust, ws2_32, wsock32 and the rest.
  - **Tests not yet read for `wine-data`** (issue 628: the old rule called them reference only):
    - the edge tests (d3d6, d3d8, user32, dsound, kernel32 file; d3d9's is reclassified above);
    - bad_input_tests;
    - d3dx9_27's sdk, sdk_version and store tests.

    They are read with the mechanically swept files, as part of the provenance work.
  - d3d8/translate.rs convert_declaration and caps_8 and rpcrt4.rs hex2bin, once "plausible, not confirmed"
    (issue 628), are `wine-informed`: this project's structure, following Wine's behaviour.
- **Mesa, the GL specification, piglit:** gl/, opengl32/, opengl32_core/ and webgpu/ cite Mesa functions
  and GL rules. Only GL names are shared. Piglit appears only as test names.
- **DOS:** dos/ follows Ralf Brown's Interrupt List and the hardware references. DOSBox's source wasn't used
  (the user, 2026-12-08); a few values match DOSBox's observed runtime state (the last section).
  dos/src/flat/sb.rs returns Creative's DSP copyright string, which is hardware-interface data a program checks.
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
- Every shipped file with ported code has an entry in PROVENANCE.d/ (one TOML per file). A check before
  each merge refuses port wording in a file without a registry entry, a registered port that NOTICE and this
  file don't name, and a NOTICE or LICENSING.md name that isn't registered.

## DOS values once suspected to follow DOSBox
No DOSBox code is in the tree. The author confirmed on 2026-12-08 that DOSBox wasn't used, and a structural check on the same day found no DOSBox identifiers, control flow, comments or quirks. The values themselves are under Apache-2.0 with the rest.

| Value | Where | Origin |
|---|---|---|
| INT 21h 4Ah and 4B03h return registers | dos/src/dosapi.rs | Documented in Ralf Brown's Interrupt List, which the markers cite. |
| Default INT 33h arrow cursor | dos/src/flat/bios.rs | Documented in Ralf Brown's Interrupt List, which the marker cites. |
| .COM load segment 0813h | dos/src/lib.rs | Matches DOSBox's observed runtime values. |
| Environment strings and segment 07CAh | dos/src/lib.rs | Matches DOSBox's observed runtime values. |
| A DOS EXE's initial ESI/EDI/EBP | tc/src/codegen/mod.rs | Matches DOSBox's observed runtime values, taken from a DOSBox CPU log (dos/dosbox-log.sh). |

The observed values were read from DOSBox at run time, not from its source. Each is a value, not code, and the markers say so.
