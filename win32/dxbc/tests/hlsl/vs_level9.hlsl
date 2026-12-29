// vs_4_0_level_9_3 main 0
float4x4 m; float4 main(float4 p : POSITION) : SV_Position { return mul(p, m); }
