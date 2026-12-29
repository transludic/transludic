// ps_4_0_level_9_1 main 0
Texture2D t; SamplerState s; float4 k; float4 main(float2 uv : TEXCOORD0) : SV_Target { return t.Sample(s, uv) * k; }
