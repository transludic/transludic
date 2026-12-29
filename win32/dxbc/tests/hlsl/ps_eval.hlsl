// ps_5_0 main 0
float4 main(float4 a : A, noperspective float2 b : B, uint i : SV_SampleIndex, nointerpolation int2 o : O) : SV_Target
{ return EvaluateAttributeCentroid(a) + EvaluateAttributeAtSample(a, i) + EvaluateAttributeSnapped(b, o).xyxy + EvaluateAttributeAtSample(b, 3).xxyy; }
