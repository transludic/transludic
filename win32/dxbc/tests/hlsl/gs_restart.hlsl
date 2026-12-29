// gs_4_0 main 32768
struct V { float4 p : SV_Position; };
[maxvertexcount(4)]
void main(point V v[1], inout LineStream<V> s) { V o = v[0]; s.Append(o); o.p.x += 1; s.Append(o); s.RestartStrip(); o.p.y += 1; s.Append(o); o.p.z += 1; s.Append(o); s.RestartStrip(); }
