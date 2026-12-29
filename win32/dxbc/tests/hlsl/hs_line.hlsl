// hs_5_0 main 0
cbuffer T { float edge[4]; float inside; float4x4 m; };
struct V { float3 p : POSITION; float2 uv : TEXCOORD0; }; struct H { float3 p : POSITION; float2 uv : TEXCOORD0; };
struct C { float e[2] : SV_TessFactor; float4 extra[3] : EXTRA; float3 one : ONE; };
C pc(InputPatch<V, 2> i, const OutputPatch<H, 2> op, uint id : SV_PrimitiveID)
{ C c; c.e[0] = edge[0]; c.e[1] = edge[1]; for (int k = 0; k < 3; k++) c.extra[k] = float4(i[k % 2].p * inside, k) + id; c.one = op[0].p + op[1].p; return c; }
[domain("isoline")] [partitioning("pow2")] [outputtopology("line")] [outputcontrolpoints(2)] [patchconstantfunc("pc")] [maxtessfactor(8)]
H main(InputPatch<V, 2> i, uint c : SV_OutputControlPointID, uint id : SV_PrimitiveID) { H h; h.p = i[c].p; h.uv = i[c].uv; return h; }
