#version 300 es
precision highp float;
uniform sampler2D phos, bloom4, bloom8, overlay, art, marquee;
uniform vec4 artFit;                  // cover position on the vector tube, screen px
uniform float artAlpha;
uniform vec4 mqRect;                  // scrolling title strip, screen px; mqLoop 0 = none
uniform float mqScroll, mqLoop, mqEdge;
uniform vec2 res;
uniform vec4 panels[3];               // L scope, vector display, R scope
uniform float glowGain[3];
uniform float curvature, time;
uniform vec3 tint, bg;
in vec2 uv;
out vec4 o;

vec2 uvOf(vec2 px) { return vec2(px.x / res.x, 1.0 - px.y / res.y); }
float hash(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
float roundedBox(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
// Light catching the bevel of an opening; brighter along the top edge.
vec3 rim(float sd, vec2 c) {
    float d = (sd - 0.007) / 0.0035;
    return vec3(0.05, 0.13, 0.08) * exp(-d * d) * (0.7 - 0.35 * c.y);
}

void main() {
    vec2 px = vec2(gl_FragCoord.x, res.y - gl_FragCoord.y);
    float grain = hash(px + fract(time * 7.13) * 91.7) - 0.5;
    vec3 col = bg + tint * texture(bloom8, uvOf(px)).r * 0.12;    // glow spilling onto the bezel

    for (int k = 0; k < 3; k++) {
        vec4 r = panels[k];
        vec2 c = (px - r.xy) / r.zw * 2.0 - 1.0;
        if (abs(c.x) > 1.1 || abs(c.y) > 1.1) continue;
        float sd = roundedBox(c, vec2(1.0), 0.07);
        vec2 w = c * (1.0 + curvature * c.yx * c.yx);           // bulging faceplate
        vec2 s = uvOf(r.xy + (w * 0.5 + 0.5) * r.zw);
        float onTube = step(abs(w.x), 1.0) * step(abs(w.y), 1.0);

        float i = texture(phos, s).r * onTube;
        float glow = (texture(bloom4, s).r * 0.7 + texture(bloom8, s).r * 0.6) * onTube * glowGain[k];
        vec2 ov = texture(overlay, s).rg * onTube;

        vec3 beam = tint * (1.0 - exp(-1.2 * i)) + vec3(0.8, 1.0, 0.85) * smoothstep(1.5, 6.0, i) * 0.7;
        vec3 grat = vec3(0.15, 0.40, 0.24) * ov.r * (0.55 + 1.2 * glow);  // lit by scattered beam light
        vec3 screen = vec3(0.010, 0.026, 0.018) + grat + vec3(0.22, 0.6, 0.36) * ov.g + beam + tint * (1.0 - exp(-glow)) * 0.6;
        if (k == 1 && artAlpha > 0.0) {                       // the cover, under the beam
            vec2 q = (r.xy + (w * 0.5 + 0.5) * r.zw - artFit.xy) / artFit.zw;
            float m = artAlpha * step(0.0, min(q.x, q.y)) * step(max(q.x, q.y), 1.0);
            vec4 a = texture(art, vec2(q.x, 1.0 - q.y));
            screen = mix(screen, a.rgb, m * a.a) + beam * m * a.a;
            vec2 l = r.xy + (w * 0.5 + 0.5) * r.zw - mqRect.xy;
            if (mqLoop > 0.0 && l.y >= 0.0 && l.y < mqRect.w && l.x >= 0.0 && l.x < mqRect.z) {
                vec4 t = texture(marquee, vec2((l.x + mqScroll) / mqLoop, 1.0 - l.y / mqRect.w));
                float e = smoothstep(0.0, mqEdge, l.x) * smoothstep(mqRect.z, mqRect.z - mqEdge, l.x);
                screen = mix(screen, t.rgb, artAlpha * t.a * e);
            }
        }
        screen *= mix(0.5, 1.0, smoothstep(0.0, 0.2, -sd)) * (1.0 - 0.12 * dot(c, c));
        vec2 h = (c - vec2(-0.5, -0.62)) * vec2(1.1, 2.2);
        screen += vec3(0.020, 0.032, 0.028) * exp(-2.0 * dot(h, h));  // reflection on the glass
        screen += grain * 0.014;

        col = mix(col, screen, 1.0 - smoothstep(-0.003, 0.003, sd));
        col += rim(sd, c);
    }

    o = vec4(col + grain / 255.0, 1.0);   // dither so the glow doesn't band on the 8-bit panel
}
