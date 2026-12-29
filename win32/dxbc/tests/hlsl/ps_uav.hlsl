// ps_5_0 main 0
RWTexture2D<float4> u : register(u1); RWByteAddressBuffer raw : register(u2); struct P { float4 a; uint b; }; RWStructuredBuffer<P> rs : register(u3); AppendStructuredBuffer<P> ap : register(u4); globallycoherent RWTexture2D<uint> cu : register(u5);
float4 main(float4 p : SV_Position) : SV_Target
{ uint2 q = p.xy; u[q] = p; raw.Store(q.x * 4, 7); uint o; InterlockedAdd(cu[q], 1, o); P v; v.a = p; v.b = rs.IncrementCounter(); ap.Append(v); DeviceMemoryBarrier(); return o + rs[q.x].a; }
