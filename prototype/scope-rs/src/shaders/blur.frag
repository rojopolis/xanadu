#version 300 es
precision mediump float;
uniform sampler2D src;
uniform vec2 dir;
in vec2 uv;
out vec4 o;
void main() {
    o = texture(src, uv) * 0.2270270
      + (texture(src, uv + dir * 1.3846154) + texture(src, uv - dir * 1.3846154)) * 0.3162162
      + (texture(src, uv + dir * 3.2307692) + texture(src, uv - dir * 3.2307692)) * 0.0702703;
}
