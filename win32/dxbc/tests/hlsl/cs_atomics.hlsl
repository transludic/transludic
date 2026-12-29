// cs_5_0 main 0
RWByteAddressBuffer raw : register(u0); RWTexture2D<int> ti : register(u1); RWTexture1D<uint> tu : register(u2); struct S { uint a; int b; }; RWStructuredBuffer<S> sb : register(u3); RWBuffer<uint> bu : register(u4);
groupshared uint gu; groupshared int gi[64]; groupshared S gs[64];
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi_ : SV_GroupIndex)
{
    uint o = 0, p; int q;
    if (gi_ == 0) gu = 0;
    gi[gi_] = 1; gs[gi_].a = 2; gs[gi_].b = 3;
    GroupMemoryBarrierWithGroupSync();
    raw.InterlockedAdd(id.x, 1); raw.InterlockedAnd(id.x, 2); raw.InterlockedOr(id.x, 3); raw.InterlockedXor(id.x, 4); raw.InterlockedMin(id.x, 5u); raw.InterlockedMax(id.x, 6u); raw.InterlockedCompareStore(id.x, 7, 8);
    raw.InterlockedAdd(id.y, 1, p); o += p; raw.InterlockedAnd(id.y, 2, p); o += p; raw.InterlockedOr(id.y, 3, p); o += p; raw.InterlockedXor(id.y, 4, p); o += p; raw.InterlockedMin(id.y, 5u, p); o += p; raw.InterlockedMax(id.y, 6u, p); o += p; raw.InterlockedExchange(id.y, 9, p); o += p; raw.InterlockedCompareExchange(id.y, 7, 8, p); o += p;
    InterlockedMin(ti[id.xy], -4); InterlockedMax(ti[id.xy], -5); InterlockedMin(ti[id.xy], -4, q); o += q; InterlockedMax(ti[id.yx], -5, q); o += q;
    InterlockedAdd(tu[id.x], o); InterlockedXor(sb[id.x].a, 1); InterlockedMax(sb[id.y].b, -1, q); o += q; InterlockedOr(bu[id.z], 5);
    InterlockedAdd(gu, 1); InterlockedMin(gi[gi_ & 15], -1); InterlockedMax(gi[gi_ & 15], 3, q); o += q; InterlockedCompareExchange(gs[id.x & 7].a, 1, 2, p); o += p;
    InterlockedCompareStore(gs[id.y & 7].b, 1, 2); InterlockedExchange(gu, o, p);
    GroupMemoryBarrierWithGroupSync(); raw.Store(0, p + gu + gi[id.x & 15]);
}
