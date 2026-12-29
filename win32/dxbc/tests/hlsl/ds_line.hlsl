// ds_5_0 main 0
struct C { float e[2] : SV_TessFactor; float4 extra[3] : EXTRA; }; struct H { float3 p : POSITION; float2 uv : TEXCOORD0; };
[domain("isoline")]
float4 main(C c, float2 l : SV_DomainLocation, const OutputPatch<H, 2> p, uint id : SV_PrimitiveID) : SV_Position
{ return float4(lerp(p[0].p, p[1].p, l.x) + p[id & 1].p, 1) + c.extra[id % 3] + c.e[0]; }
