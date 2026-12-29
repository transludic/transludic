// gs_5_0 main 0
struct V { float4 p : SV_Position; }; [instance(7)] [maxvertexcount(3)]
void main(point V v[1], uint i : SV_GSInstanceID, inout TriangleStream<V> s) { for (int k = 0; k < 3; k++) { V o; o.p = v[0].p + i + k; s.Append(o); } s.RestartStrip(); }
