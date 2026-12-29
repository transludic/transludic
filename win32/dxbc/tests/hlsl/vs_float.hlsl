// vs_4_0 main 0
float4 k;
float4 main(float4 a : A, float4 b : B) : SV_Position
{
    float4 r = exp2(a) + log2(b) + sqrt(a) + rsqrt(b) + frac(a) + floor(b) + ceil(a) + trunc(b) + round(a);
    float4 s, c; sincos(a, s, c);
    r += s * c + sin(b) + min(a, b) + max(a, k) + a / b + dot(a.xy, b.xy) + dot(a.xyz, b.xyz) + dot(a, b);
    r = a.x > b.x ? r : abs(k) - r;
    return saturate(r * 0.1 + float4(0.1, 0.0000001, 123456789, -5)) + (isnan(a) || isinf(b)) + pow(abs(a), k);
}
