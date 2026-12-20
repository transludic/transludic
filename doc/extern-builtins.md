# Out-of-tree builtin modules

A builtin module implements a DLL's exports in Rust, as winapi's own modules do (kernel32,
opengl32_core...). An *extern* module is one kept outside this repository, in a private directory,
and compiled into winapi only in a checkout configured to use it. Nothing about it is committed:
the glue that mounts it is generated into cargo's `OUT_DIR`, and the setting is an untracked file
or an environment variable.

With nothing configured, winapi and every program build exactly as without this mechanism.

## Writing one

A module is a directory with a `mod.rs` (it may have submodules beside it, as usual). It is
compiled as part of winapi, mounted as `winapi::ext::<name>`, so `crate::` is winapi, and it is
written like an in-tree module: `#[win32_derive::dllexport]` functions plus a list of them,
`EXPORTS`. `<name>` is the DLL's name without `.dll`, lowercase.

The example, `win32/tests/exthello/hello/mod.rs` (a fictional hello.dll):

```rust
use crate::Ptr;
use runtime::Context;

/// The builtins this module provides.
pub const EXPORTS: &[&str] = &["HelloAnswer", "HelloWrite"];

#[win32_derive::dllexport]
pub fn HelloAnswer(_ctx: &mut Context) -> u32 {
    42
}

/// Writes a NUL-terminated string into the guest's buffer; returns its length.
#[win32_derive::dllexport]
pub fn HelloWrite(ctx: &mut Context, buf: Ptr<u8>, size: u32) -> u32 {
    let text = b"hello from an extern builtin";
    if size == 0 {
        return 0;
    }
    let n = text.len().min(size as usize - 1);
    for (i, &b) in text[..n].iter().enumerate() {
        ctx.memory.write::<u8>(buf.addr + i as u32, b);
    }
    ctx.memory.write::<u8>(buf.addr + n as u32, 0);
    n as u32
}
```

`EXPORTS` is what tc knows of the module: the functions a program's imports from the DLL resolve
to (a name not in it is a panicking stub, as for a winapi function that doesn't exist), and the
DLL's dynamic exports, found through LoadLibrary/GetProcAddress. Every name in it must be a
`dllexport` function (or a hand-written `<name>_stdcall` builtin): a missing one fails the program
crate's build.

## Configuring a checkout

The setting is the first of these that is present:

1. The environment variable `UTSUSHI_EXTERN_BUILTINS`, or its old name `THESEUS_EXTERN_BUILTINS`
   (the new name wins when both are set): entries separated by `:`, with absolute directories.
   Set but empty means no modules, whatever the file says.
2. The file `win32/winapi/extern_builtins.local` (ignored by git): one entry per line, `#`
   comments, relative directories relative to `win32/winapi`.

An entry is `<dir>` (the module's name is the directory's name) or `<name>=<dir>`. For example:

```
# win32/winapi/extern_builtins.local
/home/me/private-builtins/hello
mydrv=/home/me/private-builtins/mydrv-v2
```

The file is the robust choice: every build in the checkout (tc, a native program, the wasm build
through build-wasm.sh) reads the same setting. An environment variable has to be set for each of
them alike.

Then:

- **Rebuild tc** (`cargo build --release -p tc`, or whichever tc binary your scripts use): tc
  learns the extern modules' `EXPORTS` from the winapi it was built with. A layout naming
  `dynamic <name>` for a module tc doesn't know logs a warning; tc also logs `extern builtins:
  <name> (<dir>)` for each module it knows.
- **Regenerate the program's builtins** (`tc --emit-builtins`, e.g. tools/translate_program.sh),
  then build the program natively or with build-wasm.sh. Module crates (the translated code) don't
  change: they call builtins by address.

## Using one from a program

Only `tc --layout` programs (multi-module programs with a program crate) use extern modules; a
single exe translated without a layout gets winapi's DLLs only.

- A program that imports the DLL statically gets its functions as builtins, and its `EXPORTS`
  as dynamic exports, as for winapi's DLLs.
- A program that loads it by name (`LoadLibrary("hello.dll")`) names it in its layout:
  `dynamic hello`. Its `EXPORTS` then get builtin addresses and GetProcAddress finds them.

Builtin numbers are assigned over the sorted names a program uses, so a program that neither
imports an extern module's DLL nor names it with `dynamic` keeps every builtin number and its
generated code is unchanged.

## Overriding a winapi DLL

An extern module may have the name of one of winapi's DLLs (e.g. `wsock32`, whose functions are
stubs reporting "no network"). Per function, the builtin is:

1. the extern module's, if its `EXPORTS` lists the function;
2. else winapi's own;
3. else a stub that panics when called.

So an override implements only the functions it changes; the DLL's others stay winapi's. Its
`EXPORTS` are added to the DLL's dynamic exports (a name winapi already exports dynamically
keeps one address). Two extern modules can't have the same name. An override changes the builtin
table of every program importing that DLL, so it is a deliberate, per-checkout choice.

The fixture `win32/tests/exthello/wsock32` is an example: its WSAStartup succeeds where winapi's
fails, and WSAGetLastError stays winapi's.

## Keeping it private

- The glue (`#[path = "<dir>/mod.rs"] pub mod <name>;` and the export lists) is generated by
  `win32/winapi/build.rs` into `OUT_DIR`; the source tree is untouched.
- Keep the module's directory outside the checkout (or ignored by git).
- A program crate's `builtins.rs` generated while a module is used names it
  (`winapi::ext::<name>::...`), and so do the translated program's out/ directories: don't commit
  them for such a program.
- `extern-builtins-check.sh` warns when a configured module directory is in the checkout and
  not ignored, when a tracked or staged file has the content of a module file, when tracked files
  call extern builtins (`winapi::ext::<name>::`), or when the setting file is tracked.
  build-wasm.sh runs it on each build. As a pre-commit hook, it refuses such a commit:

  ```
  printf '#!/bin/sh\n[ -f extern-builtins-check.sh ] || exit 0\nexec bash extern-builtins-check.sh --strict\n' \
      > "$(git rev-parse --git-common-dir)/hooks/pre-commit"
  chmod +x "$(git rev-parse --git-common-dir)/hooks/pre-commit"
  ```

  (The hooks directory is shared by all worktrees of the repository; one without the script
  commits unchecked.)

## The test: win32/tests/exthello

`exthello.exe` (`build.sh`, zig) loads hello.dll by name and finds `HelloAnswer` and `HelloWrite`
with GetProcAddress (its layout says `dynamic hello`), imports WSAStartup and WSAGetLastError
from wsock32.dll, and prints the results.
With both fixture modules configured, e.g.

```
THESEUS_EXTERN_BUILTINS=$PWD/win32/tests/exthello/hello:$PWD/win32/tests/exthello/wsock32
```

(exported for every step below), translate it with its layout (`dynamic hello`) as program
`exthello` (crate `exthello_prog`) with tc, and run it
natively or as `bash build-wasm.sh --release exthello_prog` and `?exe=exthello_prog`. It prints:

```
HelloAnswer 42
HelloWrite 28
  "hello from an extern builtin"
WSAStartup 0
WSAGetLastError 10050
done
```

Without the wsock32 module, WSAStartup is winapi's: 0 as well (its null network, issue 2116), or
10091 (WSASYSNOTREADY) with THESEUS_NET=off.
