// vs_5_0 main 0
struct Inner { float a; float3 b[2]; }; struct Outer { Inner i[2]; column_major float3x2 c; row_major float2x4 r; int4 z; bool flag; };
cbuffer Big { Outer outer; float loose[5]; Inner tail; double dbl; float4 unused; uint3 u3 = uint3(1, 2, 3); float3x3 mats[2]; }; cbuffer Empty { float never; };
float4 main(uint i : SV_VertexID) : SV_Position { return outer.i[i & 1].b[1].xyzz + mul(outer.c, float2(1, 2)).xyzz + outer.r[1] + loose[i] + tail.a + u3.xyzz + mats[1][2].xyzz + (outer.flag ? (float4)outer.z : (float)dbl); }
