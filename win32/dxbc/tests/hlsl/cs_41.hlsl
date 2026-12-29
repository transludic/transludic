// cs_4_1 main 0
struct S { float4 a; uint b; }; RWStructuredBuffer<S> r : register(u0); StructuredBuffer<S> s : register(t0); Texture2D<float> t : register(t1);
[numthreads(4, 4, 1)]
void main(uint3 id : SV_DispatchThreadID, uint3 g : SV_GroupID) { S v = s[id.x]; v.a += t.Load(int3(id.xy, 0)); v.b ^= g.x; r[id.y] = v; }
