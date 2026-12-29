// cs_5_0 main 0
struct P { float3 pos; float life; uint4 id; row_major float2x3 m; }; ConsumeStructuredBuffer<P> c; AppendStructuredBuffer<P> a; RWStructuredBuffer<P> rw; RWStructuredBuffer<float> down; StructuredBuffer<P> ro : register(t0); ByteAddressBuffer raw : register(t1); Buffer<int> bi : register(t2);
RWBuffer<uint> uu;
[numthreads(1, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    P p = c.Consume(); p.life -= 1; p.m[1] = p.pos; a.Append(p); rw[id.x] = ro[id.y]; rw[id.z].id.y = down.DecrementCounter(); rw[5].id.z = rw.IncrementCounter();
    uu[id.x] = uu[id.y] + raw.Load(id.x & ~3) + bi[id.z];
    uint n, s; ro.GetDimensions(n, s); uu[0] = n * s;
}
