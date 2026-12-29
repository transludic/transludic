// ps_5_0 main 0
float4 main(float4 a : A, nointerpolation uint i : I) : SV_Target { if (i == 8) { abort(); } return a; }
