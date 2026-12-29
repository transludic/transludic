// gs_4_1 main 0
struct V { float3 p : P; }; [maxvertexcount(2)]
void main(lineadj V v[4], inout PointStream<V> s) { s.Append(v[1]); V o; o.p = v[0].p - v[3].p; s.Append(o); }
