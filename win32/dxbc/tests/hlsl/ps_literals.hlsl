// ps_4_0 main 0
float4 k; int4 n;
float4 main(float4 a : A, nointerpolation int4 i : I) : SV_Target
{
    float4 r = a * float4(1, 2, 3, 4) + float4(0.5, -0.25, 1e-7, 1e20); r += a * float4(1e-38, 123456.789, 16777217, 0.1) + a.x * 1e38 + max(a, float4(1.#INF, -1.#INF, 0, -0.0));
    int4 j = i * int4(5, -7, 100000, 0x7fffffff) + int4(0x3f800000, 0x80000000, 255, 1065353216); j ^= int4(0xffffffff, 0xff800000, 0x7fc00000, 9999); j += (i == 10000) + (i > int4(10001, -9999, -10000, -10001));
    return r + j;
}
