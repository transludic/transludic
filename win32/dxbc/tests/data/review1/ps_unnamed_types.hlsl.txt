// ps_5_0 main 0
cbuffer A { matrix m; vector v; snorm float4 s; matrix<float, 1, 4> r; }; cbuffer B { float4 k; matrix n[2]; }; struct T { matrix a; vector b; }; cbuffer D { T t; };
float4 main(float4 p : SV_Position) : SV_Target { return mul(p, m) + v + s + r + mul(p, n[1]) * k + mul(p, t.a) + t.b; }
