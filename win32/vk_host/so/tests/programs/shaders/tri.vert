#version 450
layout(location = 0) in vec3 pos;
layout(location = 1) in vec4 col;
layout(location = 2) in vec2 uv;
layout(location = 0) out vec4 o_col;
layout(location = 1) out vec2 o_uv;
void main() { gl_Position = vec4(pos, 1); o_col = col; o_uv = uv; }
