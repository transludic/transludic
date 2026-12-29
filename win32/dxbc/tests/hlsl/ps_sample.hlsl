// ps_4_0 main 0
Texture1D<float> t1 : register(t0); Texture1DArray<float2> t1a : register(t1); Texture2D t2 : register(t2); Texture2DArray<float3> t2a : register(t3);
Texture3D<unorm float4> t3 : register(t4); TextureCube tc : register(t5); Texture2D<int4> ti : register(t6); Texture2D<uint> tu : register(t7);
Texture2DMS<float4, 4> tms : register(t8); Texture2DMSArray<float4, 2> tmsa : register(t9); Buffer<float4> buf : register(t10); Buffer<uint2> ubuf : register(t11);
Texture2D depth : register(t12); TextureCube<float> cdepth : register(t13); Texture2D arr[3] : register(t14);
SamplerState s : register(s0); SamplerState s1 : register(s3); SamplerComparisonState cmp : register(s1);
tbuffer TB : register(t20) { float4 tbv[4]; };
float4 main(float4 uv : TEXCOORD0, float4 g : TEXCOORD1, nointerpolation int4 i : I) : SV_Target
{
    float4 r = t1.Sample(s, uv.x) + t1a.Sample(s, uv.xy).xyxy + t2.Sample(s, uv.xy, int2(-8, 7)) + t2a.Sample(s1, uv.xyz).xyzz;
    r += t3.Sample(s, uv.xyz, int3(1, -2, 3)) + tc.Sample(s, uv.xyz) + ti.Load(i.xyz) + tu.Load(i.xyz, int2(2, -1));
    r += tms.Load(i.xy, 2) + tms.Load(i.xy, 3, int2(1, 1)) + tmsa.Load(i.xyz, 1) + buf.Load(i.x) + ubuf[i.y].xyxy + tbv[i.z];
    r += t2.SampleBias(s, uv.xy, 1.5) + t2.SampleLevel(s, uv.xy, uv.w, int2(3, 4)) + t2.SampleGrad(s, uv.xy, g.xy, g.zw, int2(-1, -1));
    r += tc.SampleGrad(s, uv.xyz, g.xyz, g.yzw) + depth.SampleCmp(cmp, uv.xy, uv.z) + depth.SampleCmpLevelZero(cmp, uv.xy, uv.z, int2(5, -5)) + cdepth.SampleCmp(cmp, uv.xyz, uv.w);
    r += arr[0].Sample(s, uv.xy) + arr[2].Sample(s, uv.yx).wzyx + ddx(uv) - ddy(g);
    return r;
}
