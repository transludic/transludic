// ps_5_0 main 0
float4 main(float4 a : A, nointerpolation uint i : I) : SV_Target { if (i == 7) { printf("value %f index %u", a.x, i); } if (i == 8) { errorf("bad %d", i); abort(); } return a; }
