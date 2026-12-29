// ps_5_0 main 4
interface ILight { float3 lit(float3 n); float3 ambient(); }; interface IBase { float4 colour(float2 uv); };
class Sun : ILight { float3 dir; float power; float3 lit(float3 n) { return saturate(dot(n, dir)) * power; } float3 ambient() { return 0.1; } };
class Lamp : ILight { float3 tint; float3 lit(float3 n) { return n * tint; } float3 ambient() { return tint * 0.2; } };
class Flat : IBase { float4 c; float4 colour(float2 uv) { return c; } }; class Tex : IBase { float scale; float4 colour(float2 uv); };
Texture2D t; SamplerState s; float4 Tex::colour(float2 uv) { return t.Sample(s, uv * scale); }
cbuffer Objects { Sun sun; Lamp lamp; Flat flat_; Tex tex; }; ILight lights[3]; IBase base; uint pick;
float4 main(float3 n : NORMAL, float2 uv : UV) : SV_Target { float3 l = lights[0].lit(n) + lights[2].ambient() + lights[pick].lit(n.zyx); return base.colour(uv) * float4(l, 1); }
