// vs_5_0 main 0
float4x4 m; float4 k;
void main(float4 a : A, precise out float4 p : SV_Position, out float4 q : Q) { precise float2 e = a.xy * k.zw + k.xy; p = mul(a, m); p.xy += e; q = a * k + a; }
