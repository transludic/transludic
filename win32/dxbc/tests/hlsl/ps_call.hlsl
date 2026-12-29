// ps_4_0 main 4
int n; float4 k;
float f(float x) { if (x > 1) return 2; if (n > 3) { } else { x += 1; } return x; }
float4 main(float4 v : V) : SV_Target
{
    float s = 0;
    [loop] for (int i = 0; i < n; i++) { if (v.x > i) continue; s += f(v.y + i); if (s > 9) break; }
    [call] switch (n) { case 1: s = f(s); break; case 2: { if (s > 3) return k; s += 2; } break; default: break; }
    if (s < 0) return v;
    return s;
}
