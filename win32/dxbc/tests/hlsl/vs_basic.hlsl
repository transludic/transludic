// vs_4_0 main 0
cbuffer Frame : register(b0) { row_major float4x4 world; float4x4 viewproj[2]; };
cbuffer Packed : register(b1) { float3 eye : packoffset(c2); float fog : packoffset(c2.w); float2 late : packoffset(c4.y); };
cbuffer Object : register(b2) { float4 tint = float4(1, 0.5, 0.25, 1); int2 pick; bool on; uint count = 3; float2 pairs[3]; };
struct In { float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0; uint id : SV_VertexID; uint inst : SV_InstanceID; };
struct Out { float4 pos : SV_Position; float3 nrm : NORMAL; float fog : FOG; float2 uv[2] : TEXCOORD0; float clip : SV_ClipDistance0; float cull : SV_CullDistance0; nointerpolation uint id : ID; };
Out main(In i)
{
    Out o;
    float4 p = mul(float4(i.pos, 1), world);
    o.pos = mul(p, viewproj[i.inst & 1]);
    o.nrm = normalize(mul(i.nrm, (float3x3)world));
    o.fog = saturate(distance(p.xyz, eye) * fog);
    o.uv[0] = late * on ? i.uv : -i.uv.yx;
    o.uv[1] = pairs[i.id % count] + tint.xy + pick;
    o.clip = p.y; o.cull = abs(p.x);
    o.id = i.id ^ i.inst;
    return o;
}
