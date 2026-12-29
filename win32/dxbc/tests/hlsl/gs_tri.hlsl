// gs_4_0 main 0
struct V { float4 p : SV_Position; float2 uv : TEXCOORD0; }; struct O { float4 p : SV_Position; float2 uv : TEXCOORD0; uint layer : SV_RenderTargetArrayIndex; uint vp : SV_ViewportArrayIndex; }; float4 k[3];
[maxvertexcount(6)]
void main(triangle V v[3], uint id : SV_PrimitiveID, inout TriangleStream<O> s)
{ O o; for (int i = 0; i < 3; i++) { o.p = v[i].p + k[i]; o.uv = v[i].uv; o.layer = i; o.vp = id & 3; s.Append(o); } s.RestartStrip(); if (id > 5) { o.p = v[id % 3].p; s.Append(o); } }
