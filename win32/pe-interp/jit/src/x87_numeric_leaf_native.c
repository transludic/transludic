/* tests_tcexec_fns.rs tc_inline_x87_numeric_leaf's caller, LOG and EXP on the host's own x87
   (deusex-web issue 3109), EXP cut after each step: cc -O1 x87_numeric_leaf_native.c && ./a.out.
   "depth" values are on the stack before (8 - the test's top); cw as the test's, and with
   64-bit precision. The value after the step is stored as the program would (fstp m64) and as
   all 80 bits (fstp m80). A top of 0 overflows the stack: STACK FAULT, and a NaN. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>
static const char *names[] = {"", "frndint", "fsub", "f2xm1", "faddp", "fscale", "whole"};
static void run(int step, uint16_t cw, int depth, double v, int wide, double *log, double *out, uint8_t *w, uint16_t *sw) {
    uint16_t old; uint32_t s = step, d = depth, f = wide; const double fill[2] = {0.0, -3.5};
    __asm__ volatile(
        "fnstcw %[old]\n fninit\n"
        "testl %[d], %[d]\n jz 2f\n"
        "fldl %[f0]\n decl %[d]\n jz 2f\n fldl %[f1]\n decl %[d]\n jz 2f\n"
        "1: fldz\n decl %[d]\n jnz 1b\n"
        "2: fldcw %[cw]\n"
        "fld1\n fldl %[v]\n"
        "fyl2x\n fld1\n fxch\n fyl2xp1\n frndint\n fstpl %[log]\n"
        "fldl %[v]\n"
        "fld %%st(0)\n frndint\n cmpl $2, %[s]\n jb 9f\n"
        ".byte 0xdc, 0xe9\n fxch\n cmpl $3, %[s]\n jb 9f\n"          /* fsub st(1), st(0) */
        "f2xm1\n cmpl $4, %[s]\n jb 9f\n"
        "fld1\n .byte 0xde, 0xc1\n cmpl $5, %[s]\n jb 9f\n"          /* faddp st(1), st(0) */
        "fscale\n cmpl $6, %[s]\n jb 9f\n"
        "fstp %%st(1)\n"
        "9: fnstsw %[sw]\n testl %[f], %[f]\n jnz 8f\n fstpl %[out]\n jmp 7f\n 8: fstpt %[w]\n"
        "7: fninit\n fldcw %[old]\n"
        : [old] "=m"(old), [log] "=m"(*log), [out] "=m"(*out), [w] "=m"(*(uint8_t(*)[10])w), [sw] "=m"(*sw), [d] "+r"(d)
        : [f0] "m"(fill[0]), [f1] "m"(fill[1]), [cw] "m"(cw), [v] "m"(v), [s] "r"(s), [f] "r"(f)
        : "cc", "memory", "st", "st(1)", "st(2)", "st(3)", "st(4)", "st(5)", "st(6)", "st(7)");
}
static uint64_t bits(double x) { uint64_t u; memcpy(&u, &x, 8); return u; }
int main(void) {
    static const uint16_t cws[] = {0x027f, 0x007f, 0x067f, 0x0a7f, 0x0e7f};
    static const int depths[] = {0, 3, 5, 8};
    double vals[] = {1.5, -0.0, -3.25, 1024.0, 0};
    uint64_t snan = 0x7ff0000000000123ull; memcpy(&vals[4], &snan, 8);
    for (int pc = 0; pc < 2; pc++) for (int c = 0; c < 5; c++) for (int d = 0; d < 4; d++) for (int k = 0; k < 5; k++)
        for (int s = 1; s <= 6; s++) {
            uint16_t cw = cws[c] | (pc ? 0x300 : 0), sw = 0, sw2 = 0; double log = 0, out = 0; uint8_t w[10] = {0};
            run(s, cw, depths[d], vals[k], 1, &log, &out, w, &sw2); run(s, cw, depths[d], vals[k], 0, &log, &out, w, &sw);
            uint16_t e; uint64_t m; memcpy(&m, w, 8); memcpy(&e, w + 8, 2);
            printf("NATIVE cw %#06x top %d value %g after %s: %#018lx %.17g m80 %04x:%016lx log %#018lx%s\n", cw, 8 - depths[d],
                   vals[k], names[s], bits(out), out, e, m, bits(log), (sw & 0x40) ? " STACK FAULT" : "");
        }
    return 0;
}
