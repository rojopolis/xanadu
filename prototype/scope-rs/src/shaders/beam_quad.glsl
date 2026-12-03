
out vec2 local;
out float len;
out vec2 scr;
void emit(vec2 a, vec2 b, int corner, float sigma, vec2 res) {
    vec2 d = b - a;
    len = length(d);
    vec2 dir = len > 1e-4 ? d / len : vec2(1.0, 0.0);
    vec2 nrm = vec2(-dir.y, dir.x);
    float R = sigma * 4.0;
    float along = (corner == 1 || corner == 2 || corner == 4) ? 1.0 : 0.0;
    float side = (corner == 2 || corner == 4 || corner == 5) ? 1.0 : -1.0;
    local = vec2(mix(-R, len + R, along), side * R);
    vec2 p = mix(a - dir * R, b + dir * R, along) + nrm * side * R;
    scr = p;
    gl_Position = vec4((p / res * 2.0 - 1.0) * vec2(1.0, -1.0), 0.0, 1.0);
}
