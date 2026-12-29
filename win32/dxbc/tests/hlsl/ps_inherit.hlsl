// ps_5_0 main 0
interface ILight { float3 lit(float3 n); }; interface ITint { float3 tint(float3 c); };
class Base : ILight { float3 colour; float power; float3 lit(float3 n) { return colour * n.x; } };
class Spot : Base, ITint { float3 dir; float3 lit(float3 n) { return colour * dot(n, dir); } float3 tint(float3 c) { return c * power; } };
class Plain : ITint { float4 k; float3 tint(float3 c) { return c * k.xyz + k.w; } };
cbuffer Lights { Base base; Spot spot; Plain plain; };
ILight light; ITint tints[2];
float4 main(float3 n : NORMAL, nointerpolation uint i : I) : SV_Target { return float4(tints[i].tint(light.lit(n)), 1); }
