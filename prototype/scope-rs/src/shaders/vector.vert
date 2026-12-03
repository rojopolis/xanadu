#version 300 es
precision highp float;
uniform highp sampler2D points;
uniform vec2 origin, res, shift;     // instance i is drawn at origin + i * shift
uniform float sigma;
uniform int count;
const int TEX_W = 2048;
//QUAD

vec2 point(int i) {
    return origin + shift * float(gl_InstanceID) + texelFetch(points, ivec2(i % TEX_W, i / TEX_W), 0).rg;
}
void main() {
    int seg = (gl_VertexID / 6) % count;
    emit(point(seg), point((seg + 1) % count), gl_VertexID % 6, sigma, res);
}
