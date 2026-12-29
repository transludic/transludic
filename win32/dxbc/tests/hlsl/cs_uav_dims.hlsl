// cs_5_0 main 0
RWTexture1D<float> u1; RWTexture1DArray<float2> u1a; RWTexture2DArray<unorm float4> u2a; RWTexture3D<int3> u3; RWBuffer<snorm float4> ub; RWTexture2D<float> uf; globallycoherent RWBuffer<uint> uu;
[numthreads(1, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    u1[id.x] = 2; u1a[id.xy] = id.xy; u2a[id] = id.xyzz; u3[id] = id.zyx; ub[id.y] = -1; uf[id.xy] = uf[id.yx] + 1;
    uint w, h, d; u3.GetDimensions(w, h, d); uint k; ub.GetDimensions(k); uu[id.x] = w * h * d + k;
}
