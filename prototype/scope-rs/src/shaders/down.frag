#version 300 es
precision mediump float;
uniform sampler2D src;
uniform vec2 texel;
in vec2 uv;
out vec4 o;
void main() {
    o = 0.25 * (texture(src, uv + texel * vec2(-1.0, -1.0)) + texture(src, uv + texel * vec2(1.0, -1.0))
              + texture(src, uv + texel * vec2(-1.0, 1.0)) + texture(src, uv + texel * vec2(1.0, 1.0)));
}
