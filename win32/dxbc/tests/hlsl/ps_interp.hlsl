// ps_4_1 main 0
struct In { float4 pos : SV_Position; linear float4 a : A; centroid float4 b : B; nointerpolation float4 c : C; noperspective float2 d : D; noperspective centroid float2 e : E; sample float4 f : F; noperspective sample float3 g : G;
  float2 clip : SV_ClipDistance0; float cull : SV_CullDistance0; uint layer : SV_RenderTargetArrayIndex; uint vp : SV_ViewportArrayIndex; };
struct Out { float4 c0 : SV_Target0; float4 c1 : SV_Target1; uint4 c3 : SV_Target3; float d : SV_Depth; uint cov : SV_Coverage; };
Out main(In i)
{
    Out o; o.c0 = i.a + i.b + i.c + i.pos; o.c1 = i.d.xyxy + i.e.xyxy + i.f + i.g.xyzz + i.clip.xyxy + i.cull; o.c3 = uint4(i.layer, i.vp, 1, 2);
    o.d = i.pos.z * 0.5; o.cov = i.layer & 3;
    return o;
}
