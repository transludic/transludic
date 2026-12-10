# Development

## Project layout

- tc/: the translator ("theseus compiler", from the project Transludic began as), exe to Rust generator
- out/: (mostly) generated exe code for a few test executables, the output of tc
- runtime/: runtime x86 support for the generated programs
- web/: web hosting implementation for running wasm output
- exe/: `.exe` format parser
- win32/winapi/: Windows API implementation (e.g. kernel32, user32)
- win32/derive/: some Rust macros for winapi
- win32/extract/: generate Rust prototypes from Windows API documentation
- dos/: (work in progress) DOS support
- host/: the host environment (SDL or web), used by winapi and DOS
- envvar/: configuration variables, read as `UTSUSHI_X` first and then the old name `THESEUS_X`

The two halves of Transludic are:

1. The `tc` compiler uses the PE loader to load a `.exe` file and generate
   source code under `out/`.
2. Building an exe relies on `runtime` for support for x86 operations and
   `win32` for Windows API or `dos` for DOS support.

## Configuration variables

Runs are configured with environment variables (natively) or `?env.` page parameters (on the
web), e.g. `THESEUS_TRACE` or `THESEUS_CMDLINE`. The project was later named Utsushi (now
Transludic), so each can also be given with the prefix `UTSUSHI_`, e.g. `UTSUSHI_TRACE`; when both
are set, the `UTSUSHI_` name wins, even if empty.
Code reads them through `host::env_var` or `envvar::var`, naming the old key so that a grep for
it finds every reader; the page passes either spelling to the program (web/envname.ts). Output
markers such as `THESEUS_FAIL` lines keep their names, since tools parse them.

## Out-of-tree builtin modules

DLLs implemented in Rust outside this repository, compiled into winapi when a checkout is
configured to: see extern-builtins.md.

## Profiling

```
$ cargo instruments -t time -p chillin --profile release --time-limit 10000
```

Run `dsymutil target/release/chillin` to get source info in the profile output.

## Web

See web/README.md for more notes.
