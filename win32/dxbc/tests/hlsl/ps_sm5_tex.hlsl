// ps_5_0 main 0
Texture2D t; Texture2D<float> d; Texture2DArray ta; TextureCube tc; TextureCubeArray tca; Texture2D<int4> ti; Texture2DMS<uint4> ms; Buffer<float4> b; ByteAddressBuffer raw; Buffer<snorm float2> sn;
struct S { float4 a; int2 b; uint c; float m[3]; }; StructuredBuffer<S> sb : register(t12); StructuredBuffer<float> sf : register(t13);
SamplerState s; SamplerComparisonState c;
float4 main(float4 uv : TEXCOORD0, nointerpolation int4 o : O) : SV_Target
{
    float4 r = t.Gather(s, uv.xy) + t.GatherRed(s, uv.xy) + t.GatherGreen(s, uv.xy, int2(1, 2)) + t.GatherBlue(s, uv.xy) + t.GatherAlpha(s, uv.xy, int2(-3, 4));
    r += t.GatherRed(s, uv.xy, o.xy) + t.GatherGreen(s, uv.xy, int2(1, 1), int2(2, 2), int2(3, 3), int2(-4, -4));
    r += d.GatherCmp(c, uv.xy, uv.z) + d.GatherCmp(c, uv.xy, uv.z, o.zw) + d.GatherCmpRed(c, uv.xy, 0.5, int2(1, 1)) + tc.Gather(s, uv.xyz) + ta.Gather(s, uv.xyz, int2(2, 2));
    r += tca.Sample(s, uv) + ti.Load(o.xyz) + ms.Load(o.xy, o.z) + b[o.x] + asfloat(raw.Load(o.y)) + asfloat(raw.Load4(o.y + 4)) + sn[o.z].xyxy;
    r += sb[o.x].a + sb[o.y].b.xyxy + sb[3].c + sb[o.z].m[o.w] + sf[o.x];
    r += t.SampleLevel(s, uv.xy, 1, o.xy & 0) ;
    uint n, st, w, h, lv; sb.GetDimensions(n, st); r += n + st; raw.GetDimensions(n); r += n; b.GetDimensions(n); r += n;
    t.GetDimensions(0, w, h, lv); r += float4(w, h, lv, 0);
    r += ddx_coarse(uv) + ddx_fine(uv) + ddy_coarse(uv) + ddy_fine(uv) + t.CalculateLevelOfDetail(s, uv.xy) + t.SampleCmp(c, uv.xy, 0.25);
    return r;
}
