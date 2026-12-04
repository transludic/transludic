#!/bin/sh
# Build exthello.exe: 32-bit x86, no C runtime. wsock32.dll's imports by name come from an import
# library made from wsock32.def (-k: undecorated names, as the DLL exports them).
set -e
cd "$(dirname "$0")"

inc=$(zig env | sed -n 's/.*.lib_dir = "\([^"]*\)".*/\1/p')/libc/include
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
zig dlltool -m i386 -k -d wsock32.def -l "$tmp/libws.a"
zig cc -target x86-windows-gnu -O1 -march=pentium_mmx -mno-sse -fno-stack-protector -fno-builtin \
    -nostdlib -isystem "$inc/any-windows-any" -Wl,--entry=start -Wl,--subsystem,console \
    -o exthello.exe exthello.c "$tmp/libws.a" -lkernel32
rm -f exthello.pdb
