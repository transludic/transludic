// ps_5_0 main 1024
float4 k; int n; Texture2D t; SamplerState s;
float4 helper(float4 v, int i)
{
    [loop] for (int j = 0; j < n; j++) { if (v.x > j) continue; if (v.y < i) break; v = v * k + j; }
    return v;
}
float4 main(float4 a : A, nointerpolation int m : M) : SV_Target
{
    float4 r = 0;
    [forcecase] switch (m)
    {
    case 0: r = helper(a, 1); break;
    case 1:
    case -5: r = helper(a.yzwx, m); break;
    case 7: [loop] while (r.x < 10) { r += k; [flatten] if (r.w > 3) r.w = 1; } break;
    default: r = a; break;
    }
    [branch] if (a.x > 0.5) { r += t.SampleLevel(s, a.xy, 0); if (a.y > 0.25) return r; } else r -= 1;
    if (r.w == 0) discard;
    clip(r.x - 0.5);
    return r;
}
