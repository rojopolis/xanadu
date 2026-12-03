#version 300 es
precision highp float;
uniform highp sampler2D points;
uniform vec2 origin, res, shift;     // instance i is drawn at origin + i * shift
uniform float sigma;
uniform int count;
// Burn-in saver: `effect` takes the picture apart as `progress` runs 0 -> 1 (and puts it
// back together as it runs back to 0). `center` and `box` are the picture's area, px.
uniform int effect;
uniform float progress;
uniform vec2 center;
uniform float box;
const int TEX_W = 2048;
const int DISSOLVE = 1, DISINTEGRATE = 2, CRT_OFF = 3, EXPLODE = 4, MELT = 5;
//QUAD
out float vis;

vec2 point(int i) {
    return origin + shift * float(gl_InstanceID) + texelFetch(points, ivec2(i % TEX_W, i / TEX_W), 0).rg;
}
float hash(int n) { return fract(sin(float(n) * 12.9898 + 4.1414) * 43758.5453); }

void main() {
    int seg = (gl_VertexID / 6) % count;
    vec2 a = point(seg), b = point((seg + 1) % count);
    float v = 1.0, p = progress, h = hash(seg), h2 = hash(seg + 7919);
    if (p > 0.0) {
        vec2 d = vec2(0.0);
        if (effect == DISSOLVE) {
            // Each stroke flares and blinks out at its own moment.
            float t = p * 1.15;
            v = t < h ? 1.0 + 2.5 * exp(-(h - t) * 25.0) * smoothstep(0.0, 0.05, p) : 0.0;
        } else if (effect == DISINTEGRATE) {
            // Crumbles into dust from left to right, drifting up and away.
            float delay = clamp((a.x - center.x) / box + 0.5, 0.0, 1.0) * 0.55;
            float q = clamp((p - delay) / 0.45, 0.0, 1.0);
            vec2 vel = vec2(0.2 + 0.6 * h, -(0.3 + 0.8 * h2));
            d = (vel * q + vec2(0.15 * sin(q * 6.0 + h * 40.0), -0.25) * q * q) * box * 0.35;
            v = 1.0 - smoothstep(0.15, 1.0, q);
        } else if (effect == CRT_OFF) {
            // A tube switching off: squashed to a bright line, then a dot that fades.
            float sy = smoothstep(0.0, 0.45, p), sx = smoothstep(0.45, 0.8, p);
            vec2 k = vec2(mix(1.0, 0.002, sx), mix(1.0, 0.004, sy));
            a = center + (a - center) * k;
            b = center + (b - center) * k;
            v = sqrt(k.x * k.y) * 2.0 * (1.0 - smoothstep(0.8, 1.0, p));
            v = min(v, 1.0 + sy);
        } else if (effect == EXPLODE) {
            // Blown outward from the centre, spinning off as it goes.
            vec2 r = a - center;
            vec2 dir = length(r) > 1e-3 ? normalize(r) : vec2(1.0, 0.0);
            d = (dir * (0.3 + 0.9 * h) * p * p + vec2(-dir.y, dir.x) * (h2 - 0.5) * p * 0.3) * box * 0.6;
            v = 1.0 - smoothstep(0.1, 1.0, p);
        } else if (effect == MELT) {
            // Strokes let go one by one and fall.
            float q = clamp((p - h * 0.5) / 0.5, 0.0, 1.0);
            d = vec2(0.02 * sin(h2 * 40.0) * q, 1.2 * q * q) * box;
            v = 1.0 - smoothstep(0.5, 1.0, q);
        }
        a += d;
        b += d;
    }
    emit(a, b, gl_VertexID % 6, sigma, res);
    vis = v;
}
