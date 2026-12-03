#version 300 es
precision highp float;
uniform float keep, keepVec, keepFast;   // per-frame retention: scopes, vector tube, scrolling title
uniform vec4 vecRect, fastRect;
uniform float height;
out vec4 o;
void main() {
    vec2 px = vec2(gl_FragCoord.x, height - gl_FragCoord.y);
    bool vec = all(greaterThanEqual(px, vecRect.xy)) && all(lessThan(px, vecRect.xy + vecRect.zw));
    bool fast = all(greaterThanEqual(px, fastRect.xy)) && all(lessThan(px, fastRect.xy + fastRect.zw));
    o = vec4(0.0, 0.0, 0.0, fast ? keepFast : vec ? keepVec : keep);   // blended as dst * src.a
}
