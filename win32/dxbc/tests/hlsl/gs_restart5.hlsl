// gs_5_0 main 32768
struct V { float4 p : SV_Position; };
[maxvertexcount(4)]
void main(point V v[1], inout PointStream<V> s, inout PointStream<V> q) { V o = v[0]; s.Append(o); o.p.x += 1; s.Append(o); s.RestartStrip(); o.p.y += 1; q.Append(o); q.RestartStrip(); }
