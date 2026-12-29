// gs_4_0 main 0
struct V { float4 p : SV_Position; };
struct O { float4 p : SV_Position; uint prim : SV_PrimitiveID; };
[maxvertexcount(3)]
void main(triangle V v[3], inout TriangleStream<O> s) { for (int i = 0; i < 3; i++) { O o; o.p = v[i].p; o.prim = 9; s.Append(o); } }
