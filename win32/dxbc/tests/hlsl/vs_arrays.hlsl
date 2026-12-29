// vs_4_0 main 0
static const float4 table[5] = { {0, 1, 2, 3}, {-1, 0.5, 1e-10, 1e30}, {3.14159274, 100, 65536, 16777216}, {1.5, 2.25, -0.0, 7}, {1, 1, 1, 1} };
static const int ints[4] = { 1, -2, 70000, 2147483647 };
uniform float4 consts[8];
int which;
float4 main(uint id : SV_VertexID, float4 a : A, uint4 b : B) : T
{
    float4 t[4]; float2 s[3];
    t[0] = a; t[1] = a.wzyx; t[2] = -a; t[3] = a * a;
    s[0] = a.xy; s[1] = a.zw; s[2] = a.yx;
    t[b.x & 3] = table[id % 5];
    s[b.y & 1] = consts[b.z + 2].xy;
    float4 sum = t[which & 3];
    sum += s[id & 1].xyxy;
    sum += consts[id];
    sum += ints[id & 3];
    return sum;
}
