// gs_4_0 main 0
cbuffer c { int n; uint m; float4 k[4]; };
struct V { float4 p : SV_Position; float3 t : T; };
float4 f(float4 a) { if (a.x > 3) return a; return a * 2; }
[maxvertexcount(20)]
void main(triangle V v[3], inout TriangleStream<V> s, uint id : SV_PrimitiveID)
{
    V o = v[0]; int i = 0;
    [loop] while (true) { if (i >= n) break; i++; if (i == 3) continue; o.p += f(v[i % 3].p); if (o.p.x < 0) return; s.Append(o); [branch] switch (m) { case 0: s.RestartStrip(); break; case 5: case 7: o.t.x += 1; break; default: o.t = sin(o.t) + cos(o.t); break; } }
    uint a = m * id, b = m / id; o.t.xy = float2(a, b); s.Append(o); s.RestartStrip();
}
