// vs_4_0 main 0
int4 si; uint4 ui;
struct Out { float4 p : SV_Position; int4 a : A; uint4 b : B; float4 c : C; };
Out main(int4 x : X, uint4 y : Y, float4 f : F)
{
    Out o;
    o.a = x * si + (x << 3) - (x >> si) + min(x, si) + max(x, -si) + (x / si.w) + (x % 7) + ~x + -x;
    o.b = y * ui + (y >> 5) + (y >> ui) + min(y, ui) + max(y, ui) + y / ui + y % ui + (y & 0xff00ff) + (y | 12345) + (y ^ 0x80000000);
    o.a += (x < si) + (x >= si) + (x == si) + (x != si) + (int4)f;
    o.b += (y < ui) + (y >= ui) + (uint4)f;
    o.c = (float4)x + (float4)y + (f < 1) + (f >= 2) + (f == 3) + (f != 4);
    o.p = f;
    return o;
}
