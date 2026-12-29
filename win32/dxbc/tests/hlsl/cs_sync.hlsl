// cs_5_0 main 0
groupshared float4 g[32]; globallycoherent RWBuffer<float4> b; globallycoherent RWByteAddressBuffer r; globallycoherent RWStructuredBuffer<float4> s;
[numthreads(16, 1, 2)]
void main(uint3 id : SV_GroupThreadID, uint i : SV_GroupIndex)
{
    g[i] = i; GroupMemoryBarrier(); b[i * 4] = g[id.x]; DeviceMemoryBarrier(); b[i * 4 + 1] = g[id.z]; AllMemoryBarrier(); r.Store(i * 4, i);
    GroupMemoryBarrierWithGroupSync(); s[i] = g[i ^ 1]; DeviceMemoryBarrierWithGroupSync(); b[i * 4 + 2] = s[0]; AllMemoryBarrierWithGroupSync(); b[i * 4 + 3] = r.Load(4);
}
