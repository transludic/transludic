// ps_5_0 main 0
void main(linear noperspective centroid float4 p : SV_Position, out float d : SV_DepthLessEqual, out float4 c : SV_Target2, out uint cov : SV_Coverage) { d = p.z - 0.25; c = p; cov = 5; }
