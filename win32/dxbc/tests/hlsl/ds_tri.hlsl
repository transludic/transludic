// ds_5_0 main 0
struct C { float e[3] : SV_TessFactor; float n : SV_InsideTessFactor; float4 extra[3] : EXTRA; }; struct H { float3 p : POSITION; float2 uv : TEXCOORD0; };
[domain("tri")]
float4 main(C c, float3 l : SV_DomainLocation, const OutputPatch<H, 3> p, uint id : SV_PrimitiveID) : SV_Position
{ return float4(p[0].p * l.x + p[1].p * l.y + p[2].p * l.z, 1) + c.extra[id % 3] + c.e[1] + c.n; }
