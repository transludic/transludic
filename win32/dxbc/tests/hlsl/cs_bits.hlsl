// cs_5_0 main 0
uint4 a; int4 b; float4 f; RWByteAddressBuffer o;
[numthreads(4, 2, 1)]
void main(uint3 id : SV_DispatchThreadID, uint3 g : SV_GroupID, uint3 t : SV_GroupThreadID, uint i : SV_GroupIndex)
{
    uint4 r = countbits(a) + reversebits(a) + firstbithigh(a) + firstbithigh(b) + firstbitlow(a) + f32tof16(f) + (uint4)f16tof32(a) + (uint4)rcp(f);
    uint4 bf = (a >> 3) & 0x1f; int4 ib = (b << 20) >> 27; r += bf + ib;
    r += (a & 0xffffff00) | (r & 0xff); r += (a << 8) & 0xff00 | (r & ~0xff00);
    r = mad(r, a, 3u); r += (uint4)mad(b, b, (int4)id.x);
    float4 x = f, y = f.wzyx; if (id.x > 3) { float4 z = x; x = y; y = z; }
    r += asuint(x) + asuint(y) * 3;
    o.Store4(i * 16, r); o.Store3(g.x, id); o.Store2(t.y, t.xy); o.Store(4, i);
}
