// cs_5_0 main 0
RWStructuredBuffer<uint4> o; StructuredBuffer<uint4> i; StructuredBuffer<int4> j; StructuredBuffer<double2> d; RWStructuredBuffer<double> od;
[numthreads(1, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint g : SV_GroupIndex, uint3 gi : SV_GroupID, uint3 t : SV_GroupThreadID)
{
    uint4 a = i[id.x], b = i[id.y]; int4 k = j[id.z];
    o[0] = a + b * k.wzyx; o[1] = uint4(a.x / b.y, a.y % b.z, k.x / k.y, k.z % k.w); o[2] = firstbithigh(a) + firstbitlow(b) + countbits(a) + reversebits(b); o[3] = firstbithigh(k);
    o[4] = uint4(f32tof16(asfloat(a.xy)), asuint(f16tof32(b.xy))); o[5] = max(a, b) + min(a, k) ; o[6] = max(k, 3) + min(k, -4); o[7] = (a >> b) | (k >> 3) ^ (a << 5) & ~b; o[8] = (a < b) + (k >= 3) + (k != 0) + (a == 2);
    o[9] = asuint(rcp(asfloat(a))); o[10] = asuint(mad(asfloat(a), asfloat(b), 2)); o[11] = asuint(clamp(asfloat(a), 0, 1)); o[12] = uint4(g, gi); o[13] = t.xyzz; o[14] = mad(a, b, a.x); o[15] = mad(k, k, 7);
    double2 e = d[id.x]; double2 f = d[id.y]; od[0] = e.x + f.y * e.y; od[1] = max(e.x, f.x); od[2] = min(e.x, f.x); od[3] = e.x < f.x ? e.y : f.y; od[4] = -abs(e.x) * 2.5; o[16] = uint4(e.x >= f.x, e.x == f.x, e.x != f.x, (uint)(float)e.x); od[5] = asfloat(a.x); od[6] = asdouble(a.x, a.y); uint lo, hi; asuint(e.x, lo, hi); o[17] = uint4(lo, hi, 0, 0);
}
