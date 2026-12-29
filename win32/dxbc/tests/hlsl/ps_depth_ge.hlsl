// ps_5_0 main 0
Texture2D t; SamplerState s;
[earlydepthstencil]
float4 main(linear noperspective centroid float4 p : SV_Position, uint cov : SV_Coverage, float2 uv : UV, out float d : SV_DepthGreaterEqual) : SV_Target { d = p.z + 0.25; return t.Sample(s, uv) * cov; }
