// cs_5_0 main 1024
RWBuffer<uint> o; Buffer<uint> t; uint n;
[numthreads(1, 1, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= n) return;
    uint sum = 0;
    [loop] for (uint i = 0; i < n; i++) { uint v = t[i]; if (v == 7) continue; o[v] = i; if (v > 90) break; sum += v / 10 + v % 10; o[sum] = v; }
    if (sum == 5) return;
    o[id.x] = sum;
}
