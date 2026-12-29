// gs_5_0 main 0
struct A { float4 p : SV_Position; float2 uv : TEXCOORD0; }; struct B { float3 q : Q; }; struct D { uint z : Z; float w : W; };
[maxvertexcount(8)]
void main(point A v[1], uint id : SV_PrimitiveID, inout PointStream<A> s0, inout PointStream<B> s1, inout PointStream<D> s3)
{ s0.Append(v[0]); B b; b.q = v[0].p.xyz; s1.Append(b); s1.RestartStrip(); D d; d.z = id; d.w = 1; s3.Append(d); s3.RestartStrip(); s0.RestartStrip(); }
