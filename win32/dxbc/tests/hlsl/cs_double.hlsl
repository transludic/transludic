// cs_5_0 main 0
cbuffer C { double k; double2 d2; float4 f; uint2 bits; }; RWStructuredBuffer<double2> o; RWByteAddressBuffer r;
[numthreads(1, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    double a = f.x, b = asdouble(bits.x, bits.y); double2 v = d2 * a + b; v = min(v, d2.yx); v = max(v, k); v.x = -v.x; v.y = abs(v.y);
    if (a < b) v += 1.5L; if (a >= k) v.x = 2.0L; if (a == b) v.y = k; if (a != d2.x) v *= 0.1L;
    v = id.x > 2 ? v : d2; o[id.x] = v; float2 n = (float2)v; r.Store2(0, asuint(n)); uint lo, hi; asuint(k, lo, hi); r.Store2(8, uint2(lo, hi));
}
