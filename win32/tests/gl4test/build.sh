#!/bin/sh
# Build gl4test.exe: 32-bit x86, x87 floats (no SSE), no C runtime (kernel32, user32, gdi32 only).
set -e
cd "$(dirname "$0")"

inc=$(zig env | sed -n 's/.*.lib_dir = "\([^"]*\)".*/\1/p')/libc/include
zig cc -target x86-windows-gnu -O1 -march=pentium_mmx -mno-sse -fno-stack-protector -fno-builtin \
    -nostdlib -isystem "$inc/any-windows-any" -Wl,--entry=start -Wl,--subsystem,windows \
    -o gl4test.exe gl4test.c -lkernel32 -luser32 -lgdi32
