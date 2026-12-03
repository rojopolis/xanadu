#version 300 es
precision highp float;
uniform highp sampler2D points;       // row per tube: the trace's points in screen px
uniform vec2 res;
uniform float sigma;
//QUAD
out float vis;

void main() {
    int seg = gl_VertexID / 6, tube = gl_InstanceID;
    vec2 a = texelFetch(points, ivec2(seg, tube), 0).rg;
    vec2 b = texelFetch(points, ivec2(seg + 1, tube), 0).rg;
    emit(a, b, gl_VertexID % 6, sigma, res);
    vis = 1.0;
}
