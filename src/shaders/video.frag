#version 300 es
// Variants are picked by the host with defines inserted after the version line (`video_program.rs`), followed by the
// constants of `picture_fx.rs` (GAMMA, BEAM_*, MASK, HALO*, LCD_*, GBA_*):
//   SHARPNESS n  0 sharp (NEAREST), 1 crisp, 2 soft (LINEAR)
//   EFFECT n     0 none, 1 LCD grid, 2 scanlines, 3 CRT, 4 soft glow, 5 smooth pixels, 6 SimpleTex, 7 Trinitron,
//                8 Pixel Transparency (inspired by PT-SkyWalker541 by SkyWalker541, MIT), 9 CRT Phosphor
//   LCD_COLOUR   the Game Boy Advance screen's colours (with EFFECT 1, 6 or 8)
// Every effect works from the picture's own pixel and line positions, so it stays locked to the game at any
// scale, and mixes light in linear light (decode, mix, encode). Coordinates stay highp (FP32) while colour,
// beam, grid and mask maths run in mediump (FP16) so small mobile GPUs execute at full rate without banding.
// One pass:
//   none, sharp/crisp/soft: 1 tap (crisp steers hardware bilinear); LCD: 1 tap; SimpleTex: 1 + 1 grain tile tap;
//   Pixel Transparency: 2 + 1 grain tile tap (from its per-game-pixel textures: 4 + 1); CRT Phosphor: 1 tap (0 mipmaps,
//   0 divisions/sqrt); scanlines: 1-2 taps;
//   CRT: 2-3 taps; soft glow: 2 taps (mip blend); smooth pixels: 5-9 nearest fetches (plus 1 when Crisp/Soft);
//   Trinitron: 3-4 linear taps (no mipmaps).
precision mediump float;
precision highp int;
uniform mediump sampler2D tex;
uniform highp vec2 src;        // source size in texels
uniform highp vec2 inv_src;    // 1.0 / src
uniform highp vec2 scale;      // output pixels per source texel, per axis
uniform mediump vec2 inv_scale; // 1.0 / scale
uniform highp vec2 out_size;   // src * scale (picture size in output pixels)
uniform highp vec4 uv_xform;   // xy = active_uv (y negated when flip_y), zw = uv bias
uniform highp vec4 uv_clamp;   // xy = mapped lo, zw = mapped hi
uniform highp vec2 scan_y;     // x = uv_xform.y / lines, y = 0.5 * x + uv_xform.w
uniform int flip_y;            // shared framebuffer with a bottom-left origin (used by texelFetch in EFFECT 5)
uniform int swizzle;           // 1: texture holds XRGB8888 uploaded as RGBA, so bytes are B, G, R
uniform highp float lines;     // scanlines (EFFECT 2, 3, 7): src.y, or the console's lines for a 3D core rendering above them
uniform mediump vec4 fx_a;     // precomputed per-frame effect constants (`video_program::Program::draw_region`)
uniform highp vec4 fx_b;       // precomputed per-frame Trinitron / Pixel Transparency constants
uniform mediump vec4 fx_c;     // precomputed per-frame Pixel Transparency strength constants (base_alpha, white_alpha, bezel_shadow, colour_mix)
uniform mediump vec3 u_tint;   // Soft look / Night Light / Extra Dim channel multiplier (vec3(1.0) = neutral)
in highp vec2 v;
#ifndef PT_TEXELS
out mediump vec4 o;
#endif

#ifndef EFFECT
#define EFFECT 0
#endif
#ifndef SHARPNESS
#define SHARPNESS 0
#endif

#if SHARPNESS == 0 && (EFFECT < 2 || EFFECT == 4 || EFFECT == 6 || EFFECT == 8 || EFFECT == 9)
in highp vec2 v_tex;
#endif
#if EFFECT == 6 || EFFECT == 8
in highp vec2 v_grain;
#endif
#if EFFECT == 8
in highp vec2 v_shadow;
#endif
#if EFFECT == 9
in highp vec2 v_scan;
#endif

highp vec2 map_uv(highp vec2 uv) {
    return clamp(uv * uv_xform.xy + uv_xform.zw, uv_clamp.xy, uv_clamp.zw);
}

mediump vec3 sample_rgb(highp vec2 uv, mediump float lod) {
    return textureLod(tex, map_uv(uv), lod).rgb;
}

mediump vec3 sw(mediump vec3 c) { return swizzle == 1 ? c.bgr : c; }
// Linear light with gamma 2 (a square and a square root: cheap, and within a few per cent of the panel's 2.2 for
// mixing; `picture_fx::GAMMA`).
mediump vec3 lin(mediump vec3 c) { return c * c; }
mediump vec3 enc(mediump vec3 c) { return sqrt(clamp(c, 0.0, 1.0)); }

#if EFFECT < 2 || (EFFECT >= 4 && EFFECT <= 6) || EFFECT == 8 || EFFECT == 9
// The game's colour at this pixel, encoded (before BGR swizzle), by sharpness.
mediump vec3 base_raw() {
#if SHARPNESS == 1
    // Sharp bilinear steered through the hardware bilinear unit: flat texels with a one-output-pixel ramp at their
    // edges, exactly nearest at whole-number scales, in one texture tap at any scale.
    highp vec2 p = v * src - 0.5;
    highp vec2 i = floor(p);
    highp vec2 w = clamp((p - i - 0.5) * max(scale, vec2(1.0)) + 0.5, 0.0, 1.0);
    return sample_rgb((i + 0.5 + w) * inv_src, 0.0);
#elif SHARPNESS == 0 && EFFECT != 4 && EFFECT != 5
    // Direct vertex-interpolated UV enables non-dependent texture prefetch on mobile tile GPUs.
    return texture(tex, v_tex).rgb;
#elif SHARPNESS == 0 && EFFECT == 4
    // Level 0: Soft glow's texture has mipmaps, which a plain lookup would pick when the picture is shrunk.
    return textureLod(tex, v_tex, 0.0).rgb;
#else
    // Soft (LINEAR): clamp to active region so padded shared textures never blend with padding texels.
    return sample_rgb(v, 0.0);
#endif
}
#endif

#if EFFECT == 1 || EFFECT == 6 || EFFECT == 8
// Share of this output pixel the LCD gaps cover, per axis: gaps `gap` of a texel wide at each texel's start.
mediump vec2 gap_cover(highp vec2 p, mediump float gap) {
    highp vec2 a = p - 0.5 * inv_scale;
    mediump vec2 fa = fract(a);
    mediump vec2 fb = fa + inv_scale;
    mediump vec2 o1 = max(min(fb, vec2(gap)) - fa, 0.0);
    mediump vec2 o2 = clamp(fb - 1.0, 0.0, gap);
    mediump vec2 s = scale;
    return min((o1 + o2) * s, 1.0);
}

#ifdef LCD_COLOUR
// Encoded GBA screen colour (Pokefan531's profile) from a 32x32x32 3D LUT on texture unit 2:
// exact on every 5-bit RGB555 colour and trilinearly interpolated between them, replacing 6 pow() calls per pixel.
uniform mediump sampler3D gba_lut_tex;
mediump vec3 gba_lut(mediump vec3 e) {
    return texture(gba_lut_tex, e * ((GBA_LUT_SIZE - 1.0) / GBA_LUT_SIZE) + (0.5 / GBA_LUT_SIZE)).rgb;
}
#endif
#endif

#if EFFECT == 2 || EFFECT == 3
// Both adjacent scanlines' trapezoid beams evaluated together in one packed mediump vec2 (v2f16), already
// multiplied by `scan_fade` (`scan_k = 0.5 * px * scan_fade / (2 * BEAM_EDGE)`). Uses each line's peak channel
// so bright saturated colours keep full beam width with zero clipping or hue shift, and the exact symmetry
// R(t) = t + R(-t) scaled by 2 * BEAM_EDGE so the integral runs branchless in FP16 with no -h cancellation.
mediump vec2 beam_pair(mediump vec2 peak, mediump float d0, mediump float half_h, mediump float scan_k) {
    const mediump float E = BEAM_EDGE;
    const mediump float HE = 0.5 * BEAM_EDGE;
    const mediump float TWO_E = 2.0 * BEAM_EDGE;
    mediump vec2 w = mix(vec2(BEAM_DARK), vec2(BEAM_BRIGHT), peak);
    mediump vec2 d = vec2(d0, 1.0 - d0);
    mediump vec2 ha = (HE + half_h) - d;
    mediump vec2 hb = (HE - half_h) - d;
    mediump vec2 ua = w + ha;
    mediump vec2 ub = w + hb;
    mediump vec2 qa = clamp(ua, 0.0, E);
    mediump vec2 qb = clamp(ub, 0.0, E);
    mediump vec2 q2 = max(ha - w, 0.0);
    mediump vec2 lin_part = max(ua - E, 0.0) - max(ub - E, 0.0);
    mediump vec2 num = lin_part * TWO_E + qa * qa - qb * qb - q2 * q2;
    return (num * scan_k) / w;
}
#endif

#if EFFECT == 4
// Soft glow: a halo from a blurred copy of the picture (a fractional mip level: two levels blended by the
// texture unit). Only where the blur is brighter than the picture itself (light spilling into darker pixels, so
// bright areas stay as they are) and scaled by the blur (the brighter the surroundings, the more: a dark detail
// beside a mid-tone gets none), added in linear light.
mediump vec3 soft_glow() {
    mediump vec3 c = lin(base_raw());
    mediump vec3 b = lin(sample_rgb(v, fx_a.x));
    return sw(enc(c + SOFT_GLOW_GAIN * max(b - c, 0.0) * b));
}
#endif

#if EFFECT == 5
bool same(mediump vec3 a, mediump vec3 b) {
    mediump vec3 d = abs(a - b);
    return max(d.r, max(d.g, d.b)) < SMOOTH_TOL;
}
// Smooth pixels: a one-texel stair-step of a diagonal edge, seen in the eight neighbours: the texel P is on the
// edge's dark side, two of its neighbours (a corner's two sides) are one colour and differ from the two opposite
// sides, and the two texels along the edge's direction are P's own colour. The half of P on the corner's side
// of its diagonal then takes the corner's colour, cut one output pixel wide whatever the scale, in linear light.
// Flat areas, straight edges, one-texel lines, rectangle corners and dither never match, so they stay as they
// are; longer slopes are left alone too. Cardinal neighbours filter out non-corners before fetching diagonals.
mediump vec3 smooth_pixels() {
    highp vec2 p = v * src;
    mediump vec2 f = fract(p);
    ivec2 a = ivec2(p), m = ivec2(src) - 1;
    int ay = flip_y == 1 ? m.y - a.y : a.y;
    int yd = flip_y == 1 ? -1 : 1;
#define NB(dx, dy) texelFetch(tex, clamp(ivec2(a.x + (dx), ay + (dy) * yd), ivec2(0), m), 0).rgb
    mediump vec3 pc = NB(0, 0);
    mediump vec3 n = NB(0, -1), e = NB(1, 0), s = NB(0, 1), w = NB(-1, 0);
#if SHARPNESS == 0
    mediump vec3 base_e = pc;
#else
    mediump vec3 base_e = base_raw();
#endif
    bool n_eq_p = same(n, pc), s_eq_p = same(s, pc);
    bool n_eq_e = !n_eq_p && same(n, e);
    bool n_eq_w = !n_eq_p && same(n, w);
    bool s_eq_w = !s_eq_p && same(s, w);
    bool s_eq_e = !s_eq_p && same(s, e);
    if (!(n_eq_e || n_eq_w || s_eq_w || s_eq_e)) {
        return sw(base_e);
    }
    mediump vec3 nw = NB(-1, -1), ne = NB(1, -1), sw_ = NB(-1, 1), se = NB(1, 1);
#undef NB
    mediump vec3 c = lin(base_e);
    mediump float inv_len = fx_a.x;
    bool d1 = same(nw, pc) && same(se, pc);   // the edge runs from top left to bottom right through P
    bool d2 = same(ne, pc) && same(sw_, pc);  // ... from top right to bottom left
    if (d1 && n_eq_e && !same(n, w) && !same(e, s)) c = mix(c, lin(n), clamp((f.x - f.y - 0.5) * inv_len + 0.5, 0.0, 1.0));
    if (d2 && n_eq_w && !same(n, e) && !same(w, s)) c = mix(c, lin(n), clamp((0.5 - f.x - f.y) * inv_len + 0.5, 0.0, 1.0));
    if (d1 && s_eq_w && !same(s, e) && !same(w, n)) c = mix(c, lin(s), clamp((f.y - f.x - 0.5) * inv_len + 0.5, 0.0, 1.0));
    if (d2 && s_eq_e && !same(s, w) && !same(e, n)) c = mix(c, lin(s), clamp((f.x + f.y - 1.5) * inv_len + 0.5, 0.0, 1.0));
    return sw(enc(c));
}
#endif

#if EFFECT == 6 || EFFECT == 8
// Matte-paper / LCD diffuser micro-texture: a seamless tile baked once on the CPU (`picture_fx::simpletex_grain_tile`:
// 2-pixel soft fibre mixed with 1-pixel fine grain), one nearest, repeating lookup per display pixel.
uniform mediump sampler2D grain_tex;
#endif

#if EFFECT == 6
mediump vec3 simpletex() {
    mediump vec3 e = sw(base_raw());
#ifdef LCD_COLOUR
    e = gba_lut(e);
#endif
    mediump vec2 cv = gap_cover(v * src, SIMPLETEX_GAP);
    mediump float cover = cv.x + cv.y - cv.x * cv.y;
    mediump float grid = fx_a.x - fx_a.y * cover;
    mediump float grain = texture(grain_tex, v_grain).r - SIMPLETEX_GRAIN_MID;
    mediump float lum = dot(e * e, vec3(0.2126, 0.7152, 0.0722));
    mediump float tex_m = 1.0 + fx_a.z * grain * mix(SIMPLETEX_SHADOW, 1.0, sqrt(clamp(lum, 0.0, 1.0)));
    return min(e * sqrt(max(grid * tex_m, 0.0)), 1.0);
}
#endif

#if EFFECT == 7
// Both adjacent Trinitron beams and their luminance-aware boosts computed together in one packed mediump vec2 (v2f16).
mediump vec2 trinitron_beam_pair(mediump vec2 peak, mediump float d0, mediump float half_h, mediump float scan_k) {
    const mediump float E = TRINITRON_BEAM_EDGE;
    const mediump float HE = 0.5 * TRINITRON_BEAM_EDGE;
    const mediump float TWO_E = 2.0 * TRINITRON_BEAM_EDGE;
    mediump vec2 w = mix(vec2(TRINITRON_BEAM_DARK), vec2(TRINITRON_BEAM_BRIGHT), peak);
    mediump vec2 boost = mix(vec2(TRINITRON_BOOST_DARK), vec2(TRINITRON_BOOST_BRIGHT), peak);
    mediump vec2 d = vec2(d0, 1.0 - d0);
    mediump vec2 ha = (HE + half_h) - d;
    mediump vec2 hb = (HE - half_h) - d;
    mediump vec2 ua = w + ha;
    mediump vec2 ub = w + hb;
    mediump vec2 qa = clamp(ua, 0.0, E);
    mediump vec2 qb = clamp(ub, 0.0, E);
    mediump vec2 q2 = max(ha - w, 0.0);
    mediump vec2 lin_part = max(ua - E, 0.0) - max(ub - E, 0.0);
    mediump vec2 num = lin_part * TWO_E + qa * qa - qb * qb - q2 * q2;
    return (num * (boost * scan_k)) / w;
}

mediump vec3 trinitron() {
    highp float y = v.y * lines - 0.5;
    highp float k0 = floor(y);
    mediump float d0 = y - k0;
    highp float x = v.x * src.x;
#if SHARPNESS != 2
    highp float xp = x - 0.5;
    highp float xi = floor(xp);
    x = xi + 0.5 + clamp((xp - xi - 0.5) * fx_a.w + 0.5, 0.0, 1.0);
#endif
    highp float u_c = clamp(x * inv_src.x * uv_xform.x + uv_xform.z, uv_clamp.x, uv_clamp.z);
    highp float u_raw = v.x * uv_xform.x + uv_xform.z;
    highp float u_l = clamp(u_raw - fx_b.z, uv_clamp.x, uv_clamp.z);
    highp float u_r = clamp(u_raw + fx_b.z, uv_clamp.x, uv_clamp.z);
    mediump float scan_fade = fx_a.z;
    bool near0 = d0 < 0.5;
    mediump vec3 c;
    if (scan_fade <= 0.0) {
        highp float kn = near0 ? k0 : k0 + 1.0;
        mediump float inn = (kn >= 0.0 && kn < lines) ? 1.0 : 0.0;
        highp float yn = clamp(kn * scan_y.x + scan_y.y, uv_clamp.y, uv_clamp.w);
        c = lin(textureLod(tex, vec2(u_c, yn), 0.0).rgb);
        mediump vec3 avg = 0.5 * (lin(textureLod(tex, vec2(u_l, yn), 0.0).rgb)
                                + lin(textureLod(tex, vec2(u_r, yn), 0.0).rgb));
        c = (c + TRINITRON_HALO * max(avg - c, 0.0) * avg) * inn;
    } else {
        mediump float half_h = fx_a.x;
        mediump float scan_k = fx_a.y;
        mediump float flat_w = 1.0 - scan_fade;
        highp float y0_raw = k0 * scan_y.x + scan_y.y;
        highp float y0 = clamp(y0_raw, uv_clamp.y, uv_clamp.w);
        highp float y1 = clamp(y0_raw + scan_y.x, uv_clamp.y, uv_clamp.w);
        // Horizontal halation only lifts dark pixels, whose narrow beam fades out before the far scanline,
        // so one lockstep pair of fetches on the closer scanline gives identical glow with 4 total taps.
        highp float y_near = near0 ? y0 : y1;
        mediump float in0 = step(0.0, k0);
        mediump float in1 = k0 + 1.0 < lines ? 1.0 : 0.0;
        mediump vec3 c0 = lin(textureLod(tex, vec2(u_c, y0), 0.0).rgb) * in0;
        mediump vec3 c1 = lin(textureLod(tex, vec2(u_c, y1), 0.0).rgb) * in1;
        mediump vec3 avg = 0.5 * (lin(textureLod(tex, vec2(u_l, y_near), 0.0).rgb)
                                + lin(textureLod(tex, vec2(u_r, y_near), 0.0).rgb));
        mediump vec3 c_near = near0 ? c0 : c1;
        mediump vec3 halo = TRINITRON_HALO * max(avg - c_near, 0.0) * avg;
        c0 += near0 ? halo * in0 : vec3(0.0);
        c1 += near0 ? vec3(0.0) : halo * in1;
        mediump vec2 peak = min(vec2(max(c0.r, max(c0.g, c0.b)), max(c1.r, max(c1.g, c1.b))), 1.0);
        mediump vec2 w_scan = (near0 ? vec2(flat_w, 0.0) : vec2(0.0, flat_w))
                            + trinitron_beam_pair(peak, d0, half_h, scan_k);
        c = c0 * w_scan.x + c1 * w_scan.y;
    }
    c = sw(c);
    mediump float mg = fx_b.x;
    mediump float moff = fx_b.y;
    // This pixel's column of the RGB triad (0, 1, 2) via fract((col + 0.5) / 3): half-column margin keeps it exact
    // without an integer modulo (slow on small mobile GPUs).
    highp float phase = fract((floor(v.x * out_size.x) + 0.5) * (1.0 / 3.0));
    mediump vec3 mask = phase < (1.0 / 3.0) ? vec3(mg, moff, moff) : (phase < (2.0 / 3.0) ? vec3(moff, mg, moff) : vec3(moff, moff, mg));
    return enc(c * mask);
}
#endif

#if EFFECT == 8
// Pixel Transparency: reflective handheld LCD look inspired by PT-SkyWalker541 by SkyWalker541 (MIT).
// Branchless FP16 colour maths, the baked grain tile on texture unit 1, and one upper-left neighbour for subtle
// down-right optical drop shadows on the reflective backing. The maths is in two parts: what depends on the game's
// pixel alone (`pt_texel`), and what depends on where the output pixel lies in it (`pt_pixel`: shadow, paper, grid,
// bezel). Where every output pixel shows exactly one game pixel (`video_program::splits`), the first part runs once
// per game pixel into three textures (PT_TEXELS) which the picture pass reads (PT_FROM_TEXELS); otherwise both run
// for every output pixel. Both ways draw the same picture.
//   fx_a: rgb = system backing tint, w = scale-faded grid opacity
//   fx_b: x = white threshold, y = bezel edge scale, z = scale-faded grain strength, w = scale-faded shadow opacity
//   fx_c: x = base alpha, y = white alpha, z = bezel shadow, w = GBA LCD colour mix (0..1)
struct PtTexel {
    mediump vec3 pix;       // the colour on the screen, the GBA screen's colours mixed in
    mediump float luma;     // of the game's own colour
    mediump vec3 backing;   // the reflective backing behind it, without grain and shadow
    mediump float alpha;    // how much of the backing shows through, before the shadow
    mediump float reveal;   // what a full shadow lifts that to
    mediump float bright;   // 0 darkened seams .. 1 backing-filled gaps of the grid
};

#ifndef PT_FROM_TEXELS
mediump float pt_luma(mediump vec3 c) { return dot(c, vec3(0.2126, 0.7152, 0.0722)); }

PtTexel pt_texel(mediump vec3 raw_e) {
    mediump float raw_luma = pt_luma(raw_e);
    mediump float max_ch = max(raw_e.r, max(raw_e.g, raw_e.b));
    mediump float min_ch = min(raw_e.r, min(raw_e.g, raw_e.b));
    mediump float sat = max_ch - min_ch;

#ifdef LCD_COLOUR
    mediump vec3 pix = mix(raw_e, gba_lut(raw_e), fx_c.w);
#else
    mediump vec3 pix = raw_e;
#endif

    // System-tinted reflective LCD backing preserving custom palettes and saturated colours.
    // Derive sat_backing branchlessly from fx_c.x (base_alpha: 0.07 -> 0.95, 0.14 -> 0.90 exact, 0.20 -> 0.85).
    mediump float dt = fx_c.x - PT_BASE_ALPHA;
    mediump float sat_backing = PT_SAT_BACKING - min(dt, 0.0) * (0.05 / 0.07) - max(dt, 0.0) * (0.05 / 0.06);
    mediump vec3 backing = mix(fx_a.rgb, pix * sat_backing, clamp(sat * PT_SAT_KEEP, 0.0, 0.80));

    // Brightness-dependent transparency: dark outlines/text stay opaque, bright/white pixels reveal backing & shadows.
    mediump float white_th = fx_b.x;
    mediump float white_mask = smoothstep(white_th - 0.12, white_th, raw_luma) * (1.0 - smoothstep(0.08, 0.28, sat));
    mediump float bright_t = smoothstep(0.10, 1.0, raw_luma);
    mediump float alpha = fx_c.x * bright_t * bright_t;
    alpha = mix(alpha, max(alpha, fx_c.y), white_mask);

    return PtTexel(pix, raw_luma, backing, alpha, bright_t * PT_SHADOW_REVEAL, smoothstep(0.28, 0.62, raw_luma));
}
#endif

#ifndef PT_TEXELS
// `nb_luma`: the upper-left neighbour's, whose shadow falls on this pixel.
mediump vec3 pt_pixel(PtTexel t, mediump float nb_luma) {
    // Directional optical drop shadow cast down-right from opaque pixels onto the reflective backing.
    mediump float shadow_diff = clamp((t.luma - nb_luma) * PT_SHADOW_CONTRAST, 0.0, 1.0);
    mediump float shadow_k = shadow_diff * fx_b.w;
    mediump float grain = texture(grain_tex, v_grain).r - SIMPLETEX_GRAIN_MID;
    mediump vec3 bg = clamp(t.backing * (1.0 + fx_b.z * grain) * (1.0 - shadow_k), 0.0, 1.0);
    mediump vec3 res = mix(t.pix, bg, max(t.alpha, shadow_diff * t.reveal));

    // Analytical Moire-free pixel grid: dark pixels keep a subtle darkened physical seam so dark scenes and
    // outlines never wash out; mid/bright pixels reveal the reflective backing between cells. A gap is
    // mix(res * PT_GRID_DARK_SHADE, bg * PT_GRID_SHADE, bright), mixed in by its coverage.
    mediump vec2 cv = gap_cover(v * src, PT_GAP);
    mediump float c = (cv.x + cv.y - cv.x * cv.y) * fx_a.w;
    res = res * (1.0 - c * (1.0 - PT_GRID_DARK_SHADE + PT_GRID_DARK_SHADE * t.bright)) + bg * (c * PT_GRID_SHADE * t.bright);

    // Subtle recessed-bezel edge shadow along the outer screen perimeter.
    mediump vec2 edge_uv = v * 2.0 - 1.0;
    mediump vec2 edge_s = clamp((1.0 - abs(edge_uv)) * fx_b.y, 0.0, 1.0);
    res *= mix(1.0 - fx_c.z, 1.0, edge_s.x * edge_s.y);

    return clamp(res, 0.0, 1.0);
}

#ifdef PT_FROM_TEXELS
uniform mediump sampler2D pt_pix;      // rgb = pix, a = luma
uniform mediump sampler2D pt_backing;  // rgb = backing, a = alpha
uniform mediump sampler2D pt_shade;    // r = reveal, g = bright

mediump vec3 pixel_transparency() {
    // Sharp only: the textures have the game texture's size and are sampled as it is, nearest.
    mediump vec4 a = texture(pt_pix, v_tex);
    mediump vec4 b = texture(pt_backing, v_tex);
    mediump vec2 k = texture(pt_shade, v_tex).rg;
    return pt_pixel(PtTexel(a.rgb, a.a, b.rgb, b.a, k.r, k.g), texture(pt_pix, v_shadow).a);
}
#else
mediump vec3 pixel_transparency() {
    PtTexel t = pt_texel(sw(base_raw()));
    return pt_pixel(t, pt_luma(sw(texture(tex, v_shadow).rgb)));
}
#endif
#endif
#endif

#if EFFECT == 9
// CRT Phosphor: lightweight 60-fps CRT look built for Mali-G31 (H700) and PowerVR GE8300 (TrimUI Brick).
// Single non-dependent texture tap under Sharp (and integer Crisp), 0 mipmaps, 0 divisions and 0 sqrt/pow.
//   fx_a: x = scanline fade, y = mask on gain (mg), z = mask off gain (moff), w = mask mode (0 = 2-px, 1 = 3-px)
mediump vec3 crt_phosphor() {
    mediump vec3 e = sw(base_raw());
    mediump float lum = dot(e, vec3(0.299, 0.587, 0.114));

    // Brightness-adaptive symmetric smooth-parabolic scanlines (zero 2nd harmonic -> Moire-free at fractional scales).
    mediump float t = 1.0 - abs(fract(v_scan.y) - 0.5) * 2.0;
    mediump float wave = t * t * (3.0 - 2.0 * t) * 2.0 - 1.0;
    mediump float depth = mix(PHOS_SCAN_DARK, PHOS_SCAN_BRIGHT, lum) * fx_a.x;
    mediump float scan = 1.0 + depth * wave;

    // Energy-neutral phosphor mask without modulo or division:
    // 2-px magenta/green below 960 px width (640x480 H700), 3-px RGB aperture grille at 960 px and above (Brick, 1080p).
    mediump float mg = fx_a.y;
    mediump float moff = fx_a.z;
    highp float col_c = floor(v_scan.x) + 0.5;
    mediump vec3 mask;
    if (fx_a.w > 0.5) {
        highp float phase = fract(col_c * 0.33333334);
        mask = phase < 0.33333334 ? vec3(mg, moff, moff)
             : (phase < 0.6666667 ? vec3(moff, mg, moff) : vec3(moff, moff, mg));
    } else {
        mask = fract(col_c * 0.5) < 0.5 ? vec3(mg, moff, mg) : vec3(moff, mg, moff);
    }

    // Subtle phosphor highlight warmth and gentle tube edge falloff (0 extra texture taps).
    mediump float glow = 1.0 + PHOS_GLOW_BOOST * lum * lum;
    mediump vec2 ev = v * 2.0 - 1.0;
    mediump float vig = 1.0 - PHOS_EDGE_SHADOW * 0.5 * dot(ev, ev);

    return clamp(e * (scan * glow * vig) * mask, 0.0, 1.0);
}
#endif

#ifdef PT_TEXELS
// One fragment per game texel, at the same place in its own textures (`video_program::Texels`).
layout(location = 0) out mediump vec4 pt_pix_out;
layout(location = 1) out mediump vec4 pt_backing_out;
layout(location = 2) out mediump vec4 pt_shade_out;
void main() {
    PtTexel t = pt_texel(sw(texelFetch(tex, ivec2(gl_FragCoord.xy), 0).rgb));
    pt_pix_out = vec4(t.pix, t.luma);
    pt_backing_out = vec4(t.backing, t.alpha);
    pt_shade_out = vec4(t.reveal, t.bright, 0.0, 1.0);
}
#else
void main() {
    mediump vec3 out_rgb;
#if EFFECT == 0
    out_rgb = sw(base_raw());
#elif EFFECT == 1
    mediump vec2 cv = gap_cover(v * src, LCD_GAP);
    mediump float cover = cv.x + cv.y - cv.x * cv.y;
    mediump float grid = fx_a.x - fx_a.y * cover;
#ifdef LCD_COLOUR
    mediump vec3 e = gba_lut(sw(base_raw()));
#else
    mediump vec3 e = sw(base_raw());
#endif
    out_rgb = min(e * sqrt(max(grid, 0.0)), 1.0);
#elif EFFECT == 4
    out_rgb = soft_glow();
#elif EFFECT == 5
    out_rgb = smooth_pixels();
#elif EFFECT == 6
    out_rgb = simpletex();
#elif EFFECT == 7
    out_rgb = trinitron();
#elif EFFECT == 8
    out_rgb = pixel_transparency();
#elif EFFECT == 9
    out_rgb = crt_phosphor();
#else
    // Scanlines in the picture's line space: line k's centre at y = k, this pixel between lines k0 and k0 + 1.
    highp float y = v.y * lines - 0.5;
    highp float k0 = floor(y);
    mediump float d0 = y - k0;
    // Across a line the beam is soft like a TV's: crisp steering for Sharp and Crisp (no uneven columns), plain
    // bilinear for Soft. The texture is LINEAR for these effects.
    highp float x = v.x * src.x;
#if SHARPNESS != 2
    highp float xp = x - 0.5;
    highp float xi = floor(xp);
    x = xi + 0.5 + clamp((xp - xi - 0.5) * max(scale.x, 1.0) + 0.5, 0.0, 1.0);
#endif
    highp float u = clamp(x * inv_src.x * uv_xform.x + uv_xform.z, uv_clamp.x, uv_clamp.z);
    mediump float scan_fade = fx_a.z;
    bool near0 = d0 < 0.5;
    mediump vec3 c;
    if (scan_fade <= 0.0) {
        highp float kn = near0 ? k0 : k0 + 1.0;
        mediump float inn = (kn >= 0.0 && kn < lines) ? 1.0 : 0.0;
        highp float yn = clamp(kn * scan_y.x + scan_y.y, uv_clamp.y, uv_clamp.w);
        c = lin(textureLod(tex, vec2(u, yn), 0.0).rgb) * inn;
    } else {
        mediump float half_h = fx_a.x;
        mediump float scan_k = fx_a.y;
        mediump float flat_w = 1.0 - scan_fade;
        highp float y0_raw = k0 * scan_y.x + scan_y.y;
        highp float y0 = clamp(y0_raw, uv_clamp.y, uv_clamp.w);
        highp float y1 = clamp(y0_raw + scan_y.x, uv_clamp.y, uv_clamp.w);
        mediump vec3 c0 = lin(textureLod(tex, vec2(u, y0), 0.0).rgb) * step(0.0, k0);
        mediump vec3 c1 = lin(textureLod(tex, vec2(u, y1), 0.0).rgb) * (k0 + 1.0 < lines ? 1.0 : 0.0);
        mediump vec2 peak = vec2(max(c0.r, max(c0.g, c0.b)), max(c1.r, max(c1.g, c1.b)));
        mediump vec2 w_scan = (near0 ? vec2(flat_w, 0.0) : vec2(0.0, flat_w))
                            + beam_pair(peak, d0, half_h, scan_k);
        c = c0 * w_scan.x + c1 * w_scan.y;
    }
#if EFFECT == 3
    // Glow: a little of a blurred picture: the mip level about HALO_LINES texels tall, each of its texels 1/28 of
    // the picture's height (8 lines of a SNES picture).
    c = mix(c, lin(sample_rgb(v, fx_a.w)), HALO);
    // Mask: magenta and green columns, two output pixels a pair (0.16 mm: beyond the eye at arm's length, and in
    // step with an OLED's subpixels where they come in pairs); a white pair averages white.
    const mediump float G = 1.0 / (1.0 - 0.5 * MASK);
    const mediump float OFF = (1.0 - MASK) * G;
    c *= fract(gl_FragCoord.x * 0.5) < 0.5 ? vec3(G, OFF, G) : vec3(OFF, G, OFF);
#endif
    out_rgb = sw(enc(c));
#endif
    o = vec4(out_rgb * u_tint, 1.0);
}
#endif
