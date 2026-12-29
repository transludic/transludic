// ps_4_1 main 0
Texture2D t; Texture2DArray<float4> ta; Texture3D t3; Texture1D t1; Texture2DMS<float4, 8> ms; TextureCubeArray ca; TextureCubeArray<float> cd; SamplerState s; SamplerComparisonState c;
float4 main(float4 uv : TEXCOORD0, uint smp : SV_SampleIndex, uint prim : SV_PrimitiveID, bool front : SV_IsFrontFace) : SV_Target
{
    uint w, h, d, l; float fw, fh, fd, fl;
    t.GetDimensions(w, h); float4 r = float4(w, h, 0, 0);
    ta.GetDimensions(1, w, h, d, l); r += float4(w, h, d, l);
    t3.GetDimensions(0, fw, fh, fd, fl); r.x += fw * fh * fd * fl;
    t1.GetDimensions(w); r.y += w;
    ms.GetDimensions(w, h, d); r.zw += float2(w, d);
    r.xy += ms.GetSamplePosition(smp) + GetRenderTargetSamplePosition(1) + GetRenderTargetSampleCount();
    r += t.Gather(s, uv.xy) + t.Gather(s, uv.xy, int2(1, -1)) + t.CalculateLevelOfDetail(s, uv.xy) + t.CalculateLevelOfDetailUnclamped(s, uv.xy);
    r += ca.Sample(s, uv) + cd.SampleCmpLevelZero(c, uv, 0.5) + ms.Load(uv.xy, smp);
    return front ? r : r * prim;
}
