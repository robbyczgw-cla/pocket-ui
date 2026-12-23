#version 300 es
// One quad from gl_VertexID, so no vertex buffer is needed. `rect` is the destination in NDC.
// Picture variants define EFFECT and picture_fx constants before this source; `ambient.rs` and `bezel.rs`
// also include this file directly without defines, so picture-only varyings stay guarded by `#ifdef EFFECT`.
uniform vec4 rect;
uniform int rot;  // quarter turns counter-clockwise (libretro SET_ROTATION)
#ifdef EFFECT
uniform highp vec2 inv_src;
uniform highp vec2 out_size;
uniform highp vec4 uv_xform;
#if SHARPNESS == 0 && (EFFECT < 2 || EFFECT == 4 || EFFECT == 6 || EFFECT == 8 || EFFECT == 9)
out highp vec2 v_tex;
#endif
#if EFFECT == 6 || EFFECT == 8
out highp vec2 v_grain;
#endif
#if EFFECT == 8
out highp vec2 v_shadow;
#endif
#if EFFECT == 9
uniform highp float lines;
out highp vec2 v_scan;
#endif
#endif
out vec2 v;
void main() {
    vec2 p = vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1));
    vec2 d = vec2(p.x, 1.0 - p.y);  // position on screen, 0..1, y down
    if (rot == 1) v = vec2(1.0 - d.y, d.x);
    else if (rot == 2) v = 1.0 - d;
    else if (rot == 3) v = vec2(d.y, 1.0 - d.x);
    else v = d;
#ifdef EFFECT
#if SHARPNESS == 0 && (EFFECT < 2 || EFFECT == 4 || EFFECT == 6 || EFFECT == 8 || EFFECT == 9)
    v_tex = v * uv_xform.xy + uv_xform.zw;
#endif
#if EFFECT == 6 || EFFECT == 8
    v_grain = v * (out_size * (1.0 / SIMPLETEX_GRAIN_SIZE));
#endif
#if EFFECT == 8
    v_shadow = (v - vec2(PT_SHADOW_DX, PT_SHADOW_DY) * inv_src) * uv_xform.xy + uv_xform.zw;
#endif
#if EFFECT == 9
    v_scan = vec2(v.x * out_size.x, v.y * lines + 0.25);
#endif
#endif
    gl_Position = vec4(mix(rect.xy, rect.zw, p), 0.0, 1.0);
}
