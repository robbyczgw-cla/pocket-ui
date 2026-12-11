#version 300 es
// Variants are picked by the host with defines inserted after the version line (`video.rs`), followed by the
// constants of `picture_fx.rs` (GAMMA, BEAM_*, MASK, HALO*, LCD_*, GBA_*):
//   SHARPNESS n  0 sharp (NEAREST), 1 crisp, 2 soft (LINEAR)
//   EFFECT n     0 none, 1 LCD grid, 2 scanlines, 3 CRT, 4 soft glow, 5 smooth pixels, 6 SimpleTex, 7 Trinitron
//   LCD_COLOUR   the Game Boy Advance screen's colours (with EFFECT 1 or 6)
// Every effect works from the picture's own pixel and line positions, so it stays locked to the game at any
// scale, and mixes light in linear light (decode, mix, encode). One pass:
//   none, sharp/soft: 1 tap; crisp: 4 texel fetches; LCD / SimpleTex: as its sharpness; scanlines: 2 taps; CRT: 3 taps;
//   soft glow: its sharpness's taps + 1 (a mip level blend); smooth pixels: 9 nearest fetches (Crisp: + 4);
//   Trinitron: 6 linear taps across 2 scanlines (no mipmaps).
precision highp float;
uniform mediump sampler2D tex;
uniform vec2 src;     // source size in texels
uniform vec2 scale;   // output pixels per source texel, per axis
uniform vec2 active_uv; // visible fraction of the backing texture on each axis
uniform int flip_y;   // shared framebuffer with a bottom-left origin
uniform int swizzle;  // 1: texture holds XRGB8888 uploaded as RGBA, so bytes are B, G, R
uniform float lines;  // scanlines (EFFECT 2, 3, 7): src.y, or the console's lines for a 3D core rendering above them
in vec2 v;
out vec4 o;

#ifndef EFFECT
#define EFFECT 0
#endif
#ifndef SHARPNESS
#define SHARPNESS 0
#endif

vec3 sample_rgb(vec2 uv, float lod) {
    if (flip_y == 1) uv.y = 1.0 - uv.y;
    if (any(lessThan(active_uv, vec2(1.0)))) {
        vec2 half_texel = 0.5 / src;
        uv = clamp(uv, half_texel, 1.0 - half_texel) * active_uv;
    }
    return textureLod(tex, uv, lod).rgb;
}

vec3 fetch_rgb(ivec2 p) {
    if (flip_y == 1) p.y = int(src.y) - 1 - p.y;
    return texelFetch(tex, p, 0).rgb;
}

vec3 sw(vec3 c) { return swizzle == 1 ? c.bgr : c; }
// Linear light with gamma 2 (a square and a square root: cheap, and within a few per cent of the panel's 2.2 for
// mixing; `picture_fx::GAMMA`).
vec3 lin(vec3 c) { return c * c; }
vec3 enc(vec3 c) { return sqrt(clamp(c, 0.0, 1.0)); }

// Crisp: the far texel's weight for a position t (0..1) between two texel centres at s output pixels per texel.
// Flat texels, a ramp one output pixel wide around their edge; exactly 0 or 1 at whole-number scales.
vec2 crisp_w(vec2 t, vec2 s) { return clamp((t - 0.5) * max(s, vec2(1.0)) + 0.5, 0.0, 1.0); }

#if EFFECT < 2 || (EFFECT >= 4 && EFFECT <= 6)
// The game's colour at this pixel, encoded, by sharpness.
vec3 base() {
#if SHARPNESS == 1
    // Crisp in linear light: the texture unit would blend
    // the encoded values, which makes a bright pixel on a dark ground lighter or heavier with its phase.
    vec2 p = v * src - 0.5;
    vec2 i = floor(p);
    vec2 w = crisp_w(p - i, scale);
    ivec2 a = ivec2(i), m = ivec2(src) - 1;
    vec3 c00 = fetch_rgb(clamp(a, ivec2(0), m));
    vec3 c10 = fetch_rgb(clamp(a + ivec2(1, 0), ivec2(0), m));
    vec3 c01 = fetch_rgb(clamp(a + ivec2(0, 1), ivec2(0), m));
    vec3 c11 = fetch_rgb(clamp(a + ivec2(1, 1), ivec2(0), m));
    vec3 top = mix(lin(c00), lin(c10), w.x);
    vec3 bot = mix(lin(c01), lin(c11), w.x);
    return sw(enc(mix(top, bot, w.y)));
#else
    // Level 0: the Soft glow's texture has mipmaps, which a plain lookup would pick when the picture is shrunk.
    return sw(sample_rgb(v, 0.0));
#endif
}
#endif

#if EFFECT == 1 || EFFECT == 6
// Share of this output pixel the LCD gaps cover, per axis: gaps `gap` of a texel wide at each texel's start.
vec2 gap_cover(vec2 p, vec2 s, float gap) {
    vec2 hp = 0.5 / s;
    vec2 a = p - hp, b = p + hp;
    vec2 k = floor(a);
    vec2 o1 = max(min(b, k + gap) - max(a, k), 0.0);
    vec2 o2 = max(min(b, k + 1.0 + gap) - max(a, k + 1.0), 0.0);
    return min((o1 + o2) * s, 1.0);
}

// Game colour decoded into linear light (GAMMA), with the GBA screen's colour profile when LCD_COLOUR is set.
vec3 lcd_linear(vec3 e) {
#ifdef LCD_COLOUR
    // Pokefan531's GBA screen profile (public domain): darker decoding, then the screen's colour mix.
    vec3 c = clamp(GBA_MATRIX * min(pow(e, vec3(GBA_GAMMA + GBA_DARKEN)) * GBA_LUM, 1.0), 0.0, 1.0);
    return pow(c, vec3(GAMMA / GBA_GAMMA));  // from the profile's gamma 2.2 to ours
#else
    return lin(e);
#endif
}
#endif

#if EFFECT == 2 || EFFECT == 3
// Antiderivative of the beam's soft edge: 0 below -BEAM_EDGE/2, 1 above BEAM_EDGE/2, linear between.
vec3 ramp_integral(vec3 t) {
    vec3 q = clamp(t + 0.5 * BEAM_EDGE, 0.0, BEAM_EDGE);
    return q * q / (2.0 * BEAM_EDGE) + max(t - 0.5 * BEAM_EDGE, 0.0);
}
// One scanline's beam seen by this output pixel, whose centre is d lines from the line's centre and which is h
// lines tall: a plateau with soft edges, its half-height w following each channel's brightness (a TV's three
// guns), averaged exactly over the pixel and divided by its area (2w), so each line gives off the light of its
// colour whatever its height and whatever the scale, and the plateau never needs more than full brightness.
vec3 beam(vec3 e, float d, float h) {
    vec3 w = mix(vec3(BEAM_DARK), vec3(BEAM_BRIGHT), e * e);
    float a = d - 0.5 * h, b = d + 0.5 * h;
    vec3 ga = ramp_integral(w + a) - ramp_integral(w - a);
    vec3 gb = ramp_integral(w + b) - ramp_integral(w - b);
    return (gb - ga - h) / (h * 2.0 * w);
}
#endif

#if EFFECT == 4
// Soft glow: a halo from a blurred copy of the picture (a fractional mip level: two levels blended by the
// texture unit). Only where the blur is brighter than the picture itself (light spilling into darker pixels, so
// bright areas stay as they are) and scaled by the blur (the brighter the surroundings, the more: a dark detail
// beside a mid-tone gets none), added in linear light.
vec3 soft_glow() {
    vec3 c = lin(base());
    float lod = max(log2(src.y / SOFT_GLOW_LINES), 0.0);
    vec3 b = lin(sw(sample_rgb(v, lod)));
    return enc(c + SOFT_GLOW_GAIN * max(b - c, 0.0) * b);
}
#endif

#if EFFECT == 5
bool same(vec3 a, vec3 b) {
    vec3 d = abs(a - b);
    return max(d.r, max(d.g, d.b)) < SMOOTH_TOL;
}
// Smooth pixels: a one-texel stair-step of a diagonal edge, seen in the eight neighbours: the texel P is on the
// edge's dark side, two of its neighbours (a corner's two sides) are one colour and differ from the two opposite
// sides, and the two texels along the edge's direction are P's own colour. The half of P on the corner's side
// of its diagonal then takes the corner's colour, cut one output pixel wide whatever the scale, in linear light.
// Flat areas, straight edges, one-texel lines, rectangle corners and dither never match, so they stay as they
// are; longer slopes are left alone too. One pass: 8 nearest fetches around P's own.
vec3 smooth_pixels() {
    vec2 p = v * src;
    vec2 f = fract(p);
    ivec2 a = ivec2(p), m = ivec2(src) - 1;
#define NB(dx, dy) sw(fetch_rgb(clamp(a + ivec2(dx, dy), ivec2(0), m)))
    vec3 pc = NB(0, 0);
    vec3 n = NB(0, -1), e = NB(1, 0), s = NB(0, 1), w = NB(-1, 0);
    vec3 nw = NB(-1, -1), ne = NB(1, -1), sw_ = NB(-1, 1), se = NB(1, 1);
#undef NB
#if SHARPNESS == 0
    vec3 c = lin(pc);
#else
    vec3 c = lin(base());
#endif
    float len = length(1.0 / scale);  // change of a diagonal's distance (texels) per output pixel
    bool d1 = same(nw, pc) && same(se, pc);   // the edge runs from top left to bottom right through P
    bool d2 = same(ne, pc) && same(sw_, pc);  // ... from top right to bottom left
    if (d1 && same(n, e) && !same(n, w) && !same(e, s) && !same(n, pc)) c = mix(c, lin(n), clamp((f.x - f.y - 0.5) / len + 0.5, 0.0, 1.0));
    if (d2 && same(n, w) && !same(n, e) && !same(w, s) && !same(n, pc)) c = mix(c, lin(n), clamp((0.5 - f.x - f.y) / len + 0.5, 0.0, 1.0));
    if (d1 && same(s, w) && !same(s, e) && !same(w, n) && !same(s, pc)) c = mix(c, lin(s), clamp((f.y - f.x - 0.5) / len + 0.5, 0.0, 1.0));
    if (d2 && same(s, e) && !same(s, w) && !same(e, n) && !same(s, pc)) c = mix(c, lin(s), clamp((f.x + f.y - 1.5) / len + 0.5, 0.0, 1.0));
    return enc(c);
}
#endif

#if EFFECT == 6
// Bit-exact 2D PCG integer hash (32-bit highp uint so mobile GLES never truncates to 16-bit), returning 0..1.
float paper_hash(highp uvec2 p) {
    highp uvec2 v = p * 1664525u + 1013904223u;
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> 16u;
    v.x += v.y * 1664525u;
    v.x ^= v.x >> 16u;
    return float(v.x >> 8u) * (1.0 / 16777215.0);
}

// Procedural matte-paper / LCD diffuser micro-texture in display-pixel coordinates, zero-mean in [-0.5, 0.5].
// Blends 2-pixel soft paper fiber with 1-pixel fine grain so it looks tactile rather than harsh static.
float paper_grain(vec2 out_px) {
    vec2 half_px = out_px * 0.5;
    vec2 fl = floor(half_px);
    vec2 f = half_px - fl;
    vec2 u = f * f * (3.0 - 2.0 * f);
    highp uvec2 c0 = uvec2(max(fl, vec2(0.0)));
    float n00 = paper_hash(c0);
    float n10 = paper_hash(c0 + uvec2(1u, 0u));
    float n01 = paper_hash(c0 + uvec2(0u, 1u));
    float n11 = paper_hash(c0 + uvec2(1u, 1u));
    float coarse = mix(mix(n00, n10, u.x), mix(n01, n11, u.x), u.y) - 0.5;
    float fine = paper_hash(uvec2(max(floor(out_px), vec2(0.0)))) - 0.5;
    return SIMPLETEX_COARSE * coarse + (1.0 - SIMPLETEX_COARSE) * fine;
}

vec3 simpletex() {
    vec3 c = lcd_linear(base());
    float fade = smoothstep(LCD_FADE_LO, LCD_FADE_HI, min(scale.x, scale.y));
    vec2 cv = gap_cover(v * src, scale, SIMPLETEX_GAP);
    float cover = cv.x + cv.y - cv.x * cv.y;
    float avg_cover = 2.0 * SIMPLETEX_GAP - SIMPLETEX_GAP * SIMPLETEX_GAP;
    float gain = 1.0 / (1.0 - SIMPLETEX_DARK * avg_cover);
    float grid = 1.0 + fade * (gain * (1.0 - SIMPLETEX_DARK * cover) - 1.0);
    float lum = dot(c, vec3(0.2126, 0.7152, 0.0722));
    float grain = paper_grain(v * src * scale);
    float tex = 1.0 + fade * SIMPLETEX_PAPER * grain * mix(SIMPLETEX_SHADOW, 1.0, sqrt(clamp(lum, 0.0, 1.0)));
    return enc(c * grid * tex);
}
#endif

#if EFFECT == 7
vec3 trinitron_ramp_integral(vec3 t) {
    vec3 q = clamp(t + 0.5 * TRINITRON_BEAM_EDGE, 0.0, TRINITRON_BEAM_EDGE);
    return q * q / (2.0 * TRINITRON_BEAM_EDGE) + max(t - 0.5 * TRINITRON_BEAM_EDGE, 0.0);
}

vec3 trinitron_beam(vec3 c, float d, float h) {
    vec3 w = mix(vec3(TRINITRON_BEAM_DARK), vec3(TRINITRON_BEAM_BRIGHT), clamp(c, 0.0, 1.0));
    float a = d - 0.5 * h, b = d + 0.5 * h;
    vec3 ga = trinitron_ramp_integral(w + a) - trinitron_ramp_integral(w - a);
    vec3 gb = trinitron_ramp_integral(w + b) - trinitron_ramp_integral(w - b);
    return (gb - ga - h) / (h * 2.0 * w);
}

float trinitron_boost(vec3 c) {
    float peak = clamp(max(c.r, max(c.g, c.b)), 0.0, 1.0);
    return mix(TRINITRON_BOOST_DARK, TRINITRON_BOOST_BRIGHT, peak);
}

vec3 trinitron_line(float u_core, float u_raw, float row_v) {
    float half_tx = 0.5 / src.x;
    float dx = TRINITRON_HALO_DX / src.x;
    vec3 c = lin(sw(sample_rgb(vec2(u_core, row_v), 0.0)));
    vec3 cl = lin(sw(sample_rgb(vec2(clamp(u_raw - dx, half_tx, 1.0 - half_tx), row_v), 0.0)));
    vec3 cr = lin(sw(sample_rgb(vec2(clamp(u_raw + dx, half_tx, 1.0 - half_tx), row_v), 0.0)));
    vec3 avg = 0.5 * (cl + cr);
    return c + TRINITRON_HALO * max(avg - c, 0.0) * avg;
}

vec3 trinitron() {
    float y = v.y * lines - 0.5;
    float k0 = floor(y);
    float d0 = y - k0;
    float px = scale.y * src.y / lines;
    float h = 1.0 / max(px, 0.25);
    float x = v.x * src.x;
#if SHARPNESS != 2
    float xp = x - 0.5;
    float xi = floor(xp);
    x = xi + 0.5 + crisp_w(vec2(xp - xi), vec2(min(scale.x, TRINITRON_H_SHARP))).x;
#endif
    float u_core = x / src.x;
    vec3 c0 = k0 < 0.0 ? vec3(0.0) : trinitron_line(u_core, v.x, (k0 + 0.5) / lines);
    vec3 c1 = k0 + 1.0 >= lines ? vec3(0.0) : trinitron_line(u_core, v.x, (k0 + 1.5) / lines);
    vec3 lit = c0 * trinitron_boost(c0) * trinitron_beam(c0, d0, h)
             + c1 * trinitron_boost(c1) * trinitron_beam(c1, d0 - 1.0, h);
    vec3 c = mix(d0 < 0.5 ? c0 : c1, lit, smoothstep(SCAN_FADE_LO, SCAN_FADE_HI, px));
    float mfade = smoothstep(TRINITRON_MASK_FADE_LO, TRINITRON_MASK_FADE_HI, min(scale.x, scale.y));
    float m = TRINITRON_MASK * mfade;
    float mg = 1.0 / (1.0 - (2.0 / 3.0) * m);
    float moff = (1.0 - m) * mg;
    highp uint col = uint(max(floor(v.x * src.x * scale.x), 0.0)) % 3u;
    vec3 mask = col == 0u ? vec3(mg, moff, moff) : (col == 1u ? vec3(moff, mg, moff) : vec3(moff, moff, mg));
    return enc(c * mask);
}
#endif

void main() {
#if EFFECT == 0
    o = vec4(base(), 1.0);
#elif EFFECT == 1
    vec3 c = lcd_linear(base());
    vec2 cv = gap_cover(v * src, scale, LCD_GAP);
    float cover = cv.x + cv.y - cv.x * cv.y;
    float fade = smoothstep(LCD_FADE_LO, LCD_FADE_HI, min(scale.x, scale.y));
    c *= 1.0 + fade * (LCD_GAIN - 1.0 - LCD_DARK * cover * LCD_GAIN);
    o = vec4(enc(c), 1.0);
#elif EFFECT == 4
    o = vec4(soft_glow(), 1.0);
#elif EFFECT == 5
    o = vec4(smooth_pixels(), 1.0);
#elif EFFECT == 6
    o = vec4(simpletex(), 1.0);
#elif EFFECT == 7
    o = vec4(trinitron(), 1.0);
#else
    // Scanlines in the picture's line space: line k's centre at y = k, this pixel between lines k0 and k0 + 1.
    float y = v.y * lines - 0.5;
    float k0 = floor(y);
    float d0 = y - k0;
    float px = scale.y * src.y / lines;  // output pixels per line
    float h = 1.0 / max(px, 0.25);       // and one pixel's height in lines
    // Across a line the beam is soft like a TV's: crisp steering for Sharp and Crisp (no uneven columns), plain
    // bilinear for Soft. The texture is LINEAR for these effects.
    float x = v.x * src.x;
#if SHARPNESS != 2
    float xp = x - 0.5;
    float xi = floor(xp);
    x = xi + 0.5 + crisp_w(vec2(xp - xi), scale).x;
#endif
    float u = x / src.x;
    vec3 e0 = k0 < 0.0 ? vec3(0.0) : sw(sample_rgb(vec2(u, (k0 + 0.5) / lines), 0.0));
    vec3 e1 = k0 + 1.0 >= lines ? vec3(0.0) : sw(sample_rgb(vec2(u, (k0 + 1.5) / lines), 0.0));
    vec3 c0 = lin(e0), c1 = lin(e1);
    vec3 lit = c0 * beam(e0, d0, h) + c1 * beam(e1, d0 - 1.0, h);
    vec3 c = mix(d0 < 0.5 ? c0 : c1, lit, smoothstep(SCAN_FADE_LO, SCAN_FADE_HI, px));
#if EFFECT == 3
    // Glow: a little of a blurred picture: the mip level about HALO_LINES texels tall, each of its texels 1/28 of
    // the picture's height (8 lines of a SNES picture).
    float lod = max(log2(src.y / HALO_LINES), 0.0);
    c = mix(c, lin(sw(sample_rgb(v, lod))), HALO);
    // Mask: magenta and green columns, two output pixels a pair (0.16 mm: beyond the eye at arm's length, and in
    // step with an OLED's subpixels where they come in pairs); a white pair averages white.
    float g = 1.0 / (1.0 - 0.5 * MASK);
    c *= mod(gl_FragCoord.x, 2.0) < 1.0 ? vec3(g, (1.0 - MASK) * g, g) : vec3((1.0 - MASK) * g, g, (1.0 - MASK) * g);
#endif
    o = vec4(enc(c), 1.0);
#endif
}
