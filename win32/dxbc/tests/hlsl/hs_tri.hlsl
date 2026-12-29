// hs_5_0 main 0
cbuffer T { float edge[4]; float inside; float4x4 m; };
struct V { float3 p : POSITION; float2 uv : TEXCOORD0; }; struct H { float3 p : POSITION; float2 uv : TEXCOORD0; };
struct C { float e[3] : SV_TessFactor; float n : SV_InsideTessFactor; float4 extra[3] : EXTRA; float3 one : ONE; };
C pc(InputPatch<V, 3> i, const OutputPatch<H, 3> op, uint id : SV_PrimitiveID)
{ C c; for (int q = 0; q < 3; q++) c.e[q] = edge[q] * i[q].uv.x; c.n = (c.e[0] + c.e[1] + c.e[2]) / 3; for (int k = 0; k < 3; k++) c.extra[k] = float4(i[k % 3].p * inside, k) + id; c.one = op[0].p + op[1].p; return c; }
[domain("tri")] [partitioning("fractional_odd")] [outputtopology("triangle_cw")] [outputcontrolpoints(3)] [patchconstantfunc("pc")] [maxtessfactor(15.5)]
H main(InputPatch<V, 3> i, uint c : SV_OutputControlPointID, uint id : SV_PrimitiveID) { H h; h.p = mul(float4(i[c].p, 1), m).xyz; h.uv = i[(c + 1) % 3].uv * id; return h; }
