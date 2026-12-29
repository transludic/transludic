// gs_4_0 main 0
struct V { float3 p : P; }; [maxvertexcount(3)]
void main(line V v[2], inout TriangleStream<V> s) { s.Append(v[0]); s.Append(v[1]); V o; o.p = v[0].p.zyx; s.Append(o); }
