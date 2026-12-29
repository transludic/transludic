// ds_5_0 main 0
struct C { float e[4] : SV_TessFactor; float n[2] : SV_InsideTessFactor; float4 extra[3] : EXTRA; }; struct H { float3 p : POSITION; float2 uv : TEXCOORD0; };
[domain("quad")]
float4 main(C c, float2 l : SV_DomainLocation, const OutputPatch<H, 4> p, uint id : SV_PrimitiveID) : SV_Position
{ return float4(lerp(p[0].p, p[1].p, l.x) + lerp(p[2].p, p[3].p, l.y), 1) + c.extra[id % 3] + c.e[3] + c.n[1]; }
