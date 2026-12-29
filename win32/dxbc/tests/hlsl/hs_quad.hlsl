// hs_5_0 main 0
cbuffer T { float edge[4]; float inside; float4x4 m; };
struct V { float3 p : POSITION; float2 uv : TEXCOORD0; }; struct H { float3 p : POSITION; float2 uv : TEXCOORD0; };
struct C { float e[4] : SV_TessFactor; float n[2] : SV_InsideTessFactor; float4 extra[3] : EXTRA; float3 one : ONE; };
C pc(InputPatch<V, 16> i, const OutputPatch<H, 4> op, uint id : SV_PrimitiveID)
{ C c; for (int q = 0; q < 4; q++) c.e[q] = edge[q]; c.n[0] = inside; c.n[1] = i[2].uv.y; for (int k = 0; k < 3; k++) c.extra[k] = float4(i[k % 16].p * inside, k) + id; c.one = op[0].p + op[1].p; return c; }
[domain("quad")] [partitioning("integer")] [outputtopology("triangle_ccw")] [outputcontrolpoints(4)] [patchconstantfunc("pc")] [maxtessfactor(64)]
H main(InputPatch<V, 16> i, uint c : SV_OutputControlPointID, uint id : SV_PrimitiveID) { H h; h.p = i[c].p; h.uv = i[c + 4].uv; return h; }
