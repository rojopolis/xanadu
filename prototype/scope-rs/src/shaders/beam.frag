#version 300 es
precision highp float;
uniform float sigma, energy;
uniform vec4 clip;                    // x range fades out over clipEdge px; clipEdge 0 = no clip
uniform float clipEdge;
in vec2 local;
in float len;
in float vis;                         // per-segment brightness (burn-in saver)
in vec2 scr;
out vec4 o;
float erf_(float x) {
    float x2 = x * x;
    return sign(x) * sqrt(1.0 - exp(-x2 * (1.2732395 + 0.147 * x2) / (1.0 + 0.147 * x2)));
}
void main() {
    float L = max(len, 0.5), s = sigma * 1.4142136;
    float across = exp(-local.y * local.y / (2.0 * sigma * sigma));
    float i = across * (erf_(local.x / s) - erf_((local.x - L) / s)) * 0.5 / L;
    if (clipEdge > 0.0)
        i *= smoothstep(clip.x, clip.x + clipEdge, scr.x) * smoothstep(clip.x + clip.z, clip.x + clip.z - clipEdge, scr.x)
           * step(clip.y, scr.y) * step(scr.y, clip.y + clip.w);
    o = vec4(i * energy * vis, 0.0, 0.0, 1.0);
}
