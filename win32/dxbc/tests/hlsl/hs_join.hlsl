// hs_5_0 main 0
struct C { float3 p : P; }; struct K { float e[4] : SV_TessFactor; float i[2] : SV_InsideTessFactor; float3 mid : MID; };
Texture2D<float> t; SamplerState s; float scale;
K patch(InputPatch<C, 4> p, uint id : SV_PrimitiveID)
{
    K k; float3 m = 0;
    [unroll] for (uint j = 0; j < 4; j++) { k.e[j] = clamp(t.SampleLevel(s, p[j].p.xy, 0) * distance(p[j].p, p[(j + 1) % 4].p) * scale, 1, 64); m += p[j].p; }
    k.i[0] = max(k.e[0], k.e[2]) * 0.5; k.i[1] = max(k.e[1], k.e[3]) * 0.5; k.mid = m / 4;
    [unroll] for (uint q = 0; q < 2; q++) k.i[q] = min(k.i[q], k.e[q]);
    return k;
}
[domain("quad")] [partitioning("integer")] [outputtopology("triangle_cw")] [outputcontrolpoints(4)] [patchconstantfunc("patch")]
C main(InputPatch<C, 4> p, uint i : SV_OutputControlPointID) { return p[i]; }
