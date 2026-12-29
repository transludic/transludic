// gs_4_0 main 0
struct V { float3 p : P; }; [maxvertexcount(4)]
void main(triangleadj V v[6], inout LineStream<V> s) { for (uint i = 0; i < 6; i += 2) s.Append(v[i]); s.RestartStrip(); s.Append(v[5]); }
