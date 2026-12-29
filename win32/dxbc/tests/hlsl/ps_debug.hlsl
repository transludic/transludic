// ps_4_0 main 1
float4 k; float4 main(float4 a : A) : SV_Target { float4 r = a * k; r.x += 1; return r; }
