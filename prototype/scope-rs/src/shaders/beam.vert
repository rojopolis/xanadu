#version 300 es
precision highp float;
uniform highp sampler2D samples;
uniform vec4 rects[2];
uniform vec2 res;
uniform float gain, sigma;
uniform int n;
//QUAD

void main() {
    int seg = gl_VertexID / 6, ch = gl_InstanceID;
    vec4 r = rects[ch];
    float mid = r.y + r.w * 0.5, amp = r.w * 0.5 - 6.0, step = r.z / float(n - 1);
    float y0 = texelFetch(samples, ivec2(seg, ch), 0).r;
    float y1 = texelFetch(samples, ivec2(seg + 1, ch), 0).r;
    vec2 a = vec2(r.x + step * float(seg), mid - clamp(y0 * gain, -1.0, 1.0) * amp);
    vec2 b = vec2(a.x + step, mid - clamp(y1 * gain, -1.0, 1.0) * amp);
    emit(a, b, gl_VertexID % 6, sigma, res);
}
