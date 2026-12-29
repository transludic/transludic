// cs_4_0 main 0
RWByteAddressBuffer r : register(u0); ByteAddressBuffer b : register(t0); StructuredBuffer<float4> s : register(t1); groupshared float4 g[16];
[numthreads(16, 1, 1)]
void main(uint i : SV_GroupIndex, uint3 id : SV_DispatchThreadID) { g[i] = s[id.x]; GroupMemoryBarrierWithGroupSync(); r.Store4(i * 16, asuint(g[i]) + b.Load4(i)); }
