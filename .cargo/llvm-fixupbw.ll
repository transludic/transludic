; Reduced from runtime registers::tests::byte_load_into_al_keeps_ah (rustc 1.94.1 -O, LLVM 21.1.8):
; eax = zext(load16 p); eax = (eax & 0xff00) | load8(p + eax + 2), stored as i32.
; The IR keeps the high byte (`and i16 %ax, -256` ORed with the byte); X86FixupBWInsts then turns
; the byte load into al (MOV8rm) into a zero-extending MOVZX32rm8, so ah is lost:
;   llc -O2 -x86-asm-syntax=intel llvm-fixupbw.ll -o -
;     movzx eax, word ptr [rsi]; movzx eax, byte ptr [rsi + rax + 2]   (wrong)
;   llc -O2 -x86-asm-syntax=intel -fixup-byte-word-insts=false llvm-fixupbw.ll -o -
;     movzx eax, word ptr [rsi]; mov al, byte ptr [rsi + rax + 2]      (right)
; Seen with LLVM 18.1.3, 21.1.8 (rustc 1.94.1) and 23.1.6 (rust nightly 1.102). Upstream:
; llvm/llvm-project#238220. The flag in config.toml can go once #238220 is fixed and llc gives the
; right code for this file without the flag.
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

define void @f(ptr %r, ptr %p) {
  %ax = load i16, ptr %p, align 1
  %idx = zext i16 %ax to i64
  %q0 = getelementptr inbounds i8, ptr %p, i64 %idx
  %q = getelementptr inbounds i8, ptr %q0, i64 2
  %b = load i8, ptr %q, align 1
  %hi = and i16 %ax, -256
  %bz = zext i8 %b to i16
  %v16 = or disjoint i16 %hi, %bz
  %v = zext i16 %v16 to i32
  store i32 %v, ptr %r, align 4
  ret void
}
