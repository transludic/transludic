// SPDX-License-Identifier: Apache-2.0 AND MIT
// Ported shaders, each with its notice beside it (MIT; crt-lottes is public domain); SHARP and
// the glue are Apache-2.0.
// See NOTICE and doc/LICENSING.md.

/** Fragment shaders for the presenter's scalers (present.ts): each is GLSL ES 3.00 after
 * PRELUDE, which declares the pass's input (`Source`, `SourceSize` in pixels), its output's size
 * (`OutputSize`) and `vTex`, the output position from 0 to 1 with v = 0 at the top row (every
 * texture here holds the image top row first, at its exact size).
 *
 * Ported from open-source shaders: libretro's glsl-shaders at commit a3506986 (2026-11-12,
 * https://github.com/libretro/glsl-shaders) unless noted, with their licence notices kept
 * beside each. Changes are for WebGL2: highp everywhere (the originals fall back to mediump on
 * GL ES, which is genuinely low precision on Apple's GPUs), textureOffset/texelFetch for
 * neighbours, parameters as constants, and per-pass inputs named for this pipeline. */

export const PRELUDE = `#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D Source;
uniform vec2 SourceSize;
uniform vec2 OutputSize;
in vec2 vTex;
out vec4 FragColor;
`;

/** 8-bit surfaces: palette indices (Index, R8UI) to colors (Source is the palette, 256x1). */
export const RESOLVE = `
uniform highp usampler2D Index;
void main() {
  uint i = texelFetch(Index, ivec2(vTex * OutputSize), 0).r;
  FragColor = vec4(texelFetch(Source, ivec2(int(i), 0), 0).rgb, 1.0);
}`;

/** pixel (nearest-neighbour) and smooth (bilinear): the sampler does it. */
export const COPY = `
void main() { FragColor = vec4(texture(Source, vTex).rgb, 1.0); }`;

// provenance: other-LicenseRef-PublicDomain libretro glsl-shaders interpolation/shaders/sharp-bilinear-simple.glsl (rsn8887, based on TheMaister; "License: Public domain") (LicenseRef-PublicDomain)
/** Sharp bilinear: as if scaled nearest-neighbour to the largest whole multiple that fits, then
 * bilinearly for the rest; one bilinear sample at a position moved toward its texel's center.
 * After the idea of Themaister's sharp-bilinear (libretro, public domain). */
/** Sharp bilinear (written here; the technique of libretro's sharp-bilinear shaders): nearest
 * to the largest whole multiple, then bilinear for the rest, in one sample. The sample moves
 * toward its texel's center, so each texel fills a whole block and only a one-pixel band at its
 * edges blends with the next. */
export const SHARP = `
void main() {
  vec2 texel = vTex * SourceSize;
  vec2 scale = max(floor(OutputSize / SourceSize), vec2(1.0));
  vec2 dist = fract(texel) - 0.5;
  vec2 range = 0.5 - 0.5 / scale;
  vec2 f = (dist - clamp(dist, -range, range)) * scale + 0.5;
  FragColor = vec4(texture(Source, (floor(texel) + f) / SourceSize).rgb, 1.0);
}`;

/*
   Hyllian's xBR-lv2 Shader (xbr/shaders/xbr-lv2.glsl; CORNER_C, SMOOTH_TIPS, as there)

   Copyright (C) 2011-2016 Hyllian - sergiogdb@gmail.com

   Permission is hereby granted, free of charge, to any person obtaining a copy
   of this software and associated documentation files (the "Software"), to deal
   in the Software without restriction, including without limitation the rights
   to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
   copies of the Software, and to permit persons to whom the Software is
   furnished to do so, subject to the following conditions:

   The above copyright notice and this permission notice shall be included in
   all copies or substantial portions of the Software.

   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
   IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
   FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
   AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
   LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
   OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
   THE SOFTWARE.

   Incorporates some of the ideas from SABR shader. Thanks to Joshua Street.
*/
/** xBR-lv2, drawn at a whole multiple (`Scale`) of its input; the presenter scales the rest. */
// provenance: other-MIT libretro glsl-shaders xbr/shaders/xbr-lv2.glsl (MIT)
export const XBR = `
uniform float Scale;
const float XBR_EQ_THRESHOLD = 15.0;
const float lv2_cf = 2.0; // XBR_LV2_COEFFICIENT
const vec3 rgbw = vec3(14.352, 28.176, 5.472);
const vec4 Ao = vec4( 1.0, -1.0, -1.0, 1.0 );
const vec4 Bo = vec4( 1.0,  1.0, -1.0,-1.0 );
const vec4 Co = vec4( 1.5,  0.5, -0.5, 0.5 );
const vec4 Ax = vec4( 1.0, -1.0, -1.0, 1.0 );
const vec4 Bx = vec4( 0.5,  2.0, -0.5,-2.0 );
const vec4 Cx = vec4( 1.0,  1.0, -0.5, 0.0 );
const vec4 Ay = vec4( 1.0, -1.0, -1.0, 1.0 );
const vec4 By = vec4( 2.0,  0.5, -2.0,-0.5 );
const vec4 Cy = vec4( 2.0,  0.0, -1.0, 0.5 );
const vec4 Ci = vec4(0.25, 0.25, 0.25, 0.25);

vec4 df(vec4 A, vec4 B) { return vec4(abs(A-B)); }
vec4 diff(vec4 A, vec4 B) { return vec4(notEqual(A, B)); }
vec4 eq(vec4 A, vec4 B) { return (step(df(A, B), vec4(XBR_EQ_THRESHOLD))); }
vec4 neq(vec4 A, vec4 B) { return (vec4(1.0, 1.0, 1.0, 1.0) - eq(A, B)); }
vec4 wd(vec4 a, vec4 b, vec4 c, vec4 d, vec4 e, vec4 f, vec4 g, vec4 h) {
  return (df(a,b) + df(a,c) + df(d,e) + df(d,f) + 4.0*df(g,h));
}
float c_df(vec3 c1, vec3 c2) { vec3 df = abs(c1 - c2); return df.r + df.g + df.b; }
#define T(x, y) textureOffset(Source, vTex, ivec2(x, y)).rgb

void main() {
  vec4 delta   = vec4(1.0/Scale);
  vec4 delta_l = vec4(0.5/Scale, 1.0/Scale, 0.5/Scale, 1.0/Scale);
  vec4 delta_u = delta_l.yxwz;
  vec4 edri, edr, edr_l, edr_u, px; // px = pixel, edr = edge detection rule
  vec4 irlv0, irlv1, irlv2l, irlv2u;
  vec4 fx, fx_l, fx_u; // inequations of straight lines.
  vec2 fp = fract(vTex * SourceSize);

  vec3 A1 = T(-1,-2), B1 = T( 0,-2), C1 = T( 1,-2);
  vec3 A  = T(-1,-1), B  = T( 0,-1), C  = T( 1,-1);
  vec3 D  = T(-1, 0), E  = T( 0, 0), F  = T( 1, 0);
  vec3 G  = T(-1, 1), H  = T( 0, 1), I  = T( 1, 1);
  vec3 G5 = T(-1, 2), H5 = T( 0, 2), I5 = T( 1, 2);
  vec3 A0 = T(-2,-1), D0 = T(-2, 0), G0 = T(-2, 1);
  vec3 C4 = T( 2,-1), F4 = T( 2, 0), I4 = T( 2, 1);

  vec4 b = vec4(dot(B ,rgbw), dot(D ,rgbw), dot(H ,rgbw), dot(F ,rgbw));
  vec4 c = vec4(dot(C ,rgbw), dot(A ,rgbw), dot(G ,rgbw), dot(I ,rgbw));
  vec4 d = b.yzwx;
  vec4 e = vec4(dot(E,rgbw));
  vec4 f = b.wxyz;
  vec4 g = c.zwxy;
  vec4 h = b.zwxy;
  vec4 i = c.wxyz;
  vec4 i4 = vec4(dot(I4,rgbw), dot(C1,rgbw), dot(A0,rgbw), dot(G5,rgbw));
  vec4 i5 = vec4(dot(I5,rgbw), dot(C4,rgbw), dot(A1,rgbw), dot(G0,rgbw));
  vec4 h5 = vec4(dot(H5,rgbw), dot(F4,rgbw), dot(B1,rgbw), dot(D0,rgbw));
  vec4 f4 = h5.yzwx;

  // These inequations define the line below which interpolation occurs.
  fx   = (Ao*fp.y+Bo*fp.x);
  fx_l = (Ax*fp.y+Bx*fp.x);
  fx_u = (Ay*fp.y+By*fp.x);

  irlv1 = irlv0 = diff(e,f) * diff(e,h);
  irlv1 = (irlv0 * ( neq(f,b) * neq(f,c) + neq(h,d) * neq(h,g) + eq(e,i) * (neq(f,f4) * neq(f,i4) + neq(h,h5) * neq(h,i5)) + eq(e,g) + eq(e,c)) );
  irlv2l = diff(e,g) * diff(d,g);
  irlv2u = diff(e,c) * diff(b,c);

  vec4 fx45i = clamp((fx   + delta   -Co - Ci)/(2.0*delta  ), 0.0, 1.0);
  vec4 fx45  = clamp((fx   + delta   -Co     )/(2.0*delta  ), 0.0, 1.0);
  vec4 fx30  = clamp((fx_l + delta_l -Cx     )/(2.0*delta_l), 0.0, 1.0);
  vec4 fx60  = clamp((fx_u + delta_u -Cy     )/(2.0*delta_u), 0.0, 1.0);

  vec4 wd1 = wd( e, c,  g, i, h5, f4, h, f);
  vec4 wd2 = wd( h, d, i5, f, i4,  b, e, i);

  edri  = step(wd1, wd2) * irlv0;
  edr   = step(wd1 + vec4(0.1, 0.1, 0.1, 0.1), wd2) * step(vec4(0.5, 0.5, 0.5, 0.5), irlv1);
  edr_l = step( lv2_cf*df(f,g), df(h,c) ) * irlv2l * edr;
  edr_u = step( lv2_cf*df(h,c), df(f,g) ) * irlv2u * edr;

  fx45  = edr   * fx45;
  fx30  = edr_l * fx30;
  fx60  = edr_u * fx60;
  fx45i = edri  * fx45i;

  px = step(df(e,f), df(e,h));
  vec4 maximos = max(max(fx30, fx60), max(fx45, fx45i));

  vec3 res1 = E;
  res1 = mix(res1, mix(H, F, px.x), maximos.x);
  res1 = mix(res1, mix(B, D, px.z), maximos.z);
  vec3 res2 = E;
  res2 = mix(res2, mix(F, B, px.y), maximos.y);
  res2 = mix(res2, mix(D, H, px.w), maximos.w);
  vec3 res = mix(res1, res2, step(c_df(E, res1), c_df(E, res2)));
  FragColor = vec4(res, 1.0);
}`;

/*
	ScaleFX (scalefx/shaders/scalefx-pass0..4.glsl, the 3x preset scalefx.glslp)
	by Sp00kyFox, 2017-03-01

ScaleFX is an edge interpolation algorithm specialized in pixel art. It was
originally intended as an improvement upon Scale3x but became a new filter in
its own right.
ScaleFX interpolates edges up to level 6 and makes smooth transitions between
different slopes. The filtered picture will only consist of colours present
in the original.

Copyright (c) 2016 Sp00kyFox - ScaleFX@web.de

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
*/
/** ScaleFX pass 0: color distances to neighbours (into a float target, 1x). */
// provenance: other-MIT libretro glsl-shaders scalefx/shaders/scalefx-pass0.glsl (MIT)
export const SFX0 = `
// Reference: http://www.compuphase.com/cmetric.htm
float dist(vec3 A, vec3 B) {
  float r = 0.5 * (A.r + B.r);
  vec3 d = A - B;
  vec3 c = vec3(2. + r, 4., 3. - r);
  return sqrt(dot(c*d, d)) / 3.;
}
#define TEX(x, y) textureOffset(Source, vTex, ivec2(x, y)).rgb
void main() {
  /*  grid    metric
      A B C   x y z
        E F     o w  */
  vec3 A = TEX(-1,-1), B = TEX( 0,-1), C = TEX( 1,-1);
  vec3 E = TEX( 0, 0), F = TEX( 1, 0);
  FragColor = vec4(dist(E,A), dist(E,B), dist(E,C), dist(E,F));
}`;

/** ScaleFX pass 1: corner strength (float target, 1x). Source is pass 0. */
// provenance: other-MIT libretro glsl-shaders scalefx/shaders/scalefx-pass1.glsl (MIT)
export const SFX1 = `
const float SFX_CLR = 0.5;
const float SFX_SAA = 1.0;
float str(float d, vec2 a, vec2 b){
  float diff = a.x - a.y;
  float wght1 = max(SFX_CLR - d, 0.) / SFX_CLR;
  float wght2 = clamp((1.-d) + (min(a.x, b.x) + a.x > min(a.y, b.y) + a.y ? diff : -diff), 0., 1.);
  return (SFX_SAA == 1. || 2.*d < a.x + a.y) ? (wght1 * wght2) * (a.x * a.y) : 0.;
}
#define TEX(x, y) textureOffset(Source, vTex, ivec2(x, y))
void main() {
  vec4 A = TEX(-1,-1), B = TEX( 0,-1);
  vec4 D = TEX(-1, 0), E = TEX( 0, 0), F = TEX( 1, 0);
  vec4 G = TEX(-1, 1), H = TEX( 0, 1), I = TEX( 1, 1);
  vec4 res;
  res.x = str(D.z, vec2(D.w, E.y), vec2(A.w, D.y));
  res.y = str(F.x, vec2(E.w, E.y), vec2(B.w, F.y));
  res.z = str(H.z, vec2(E.w, H.y), vec2(H.w, I.y));
  res.w = str(H.x, vec2(D.w, H.y), vec2(G.w, G.y));
  FragColor = res;
}`;

/** ScaleFX pass 2: junctions and edges (1x). Source is pass 1, Metric pass 0. */
// provenance: other-MIT libretro glsl-shaders scalefx/shaders/scalefx-pass2.glsl (MIT)
export const SFX2 = `
uniform highp sampler2D Metric;
#define LE(x, y) (1. - step(y, x))
#define GE(x, y) (1. - step(x, y))
#define LEQ(x, y) step(x, y)
#define GEQ(x, y) step(y, x)
#define NOT(x) (1. - (x))
vec4 dom(vec3 x, vec3 y, vec3 z, vec3 w){
  return 2. * vec4(x.y, y.y, z.y, w.y) - (vec4(x.x, y.x, z.x, w.x) + vec4(x.z, y.z, z.z, w.z));
}
float clear(vec2 crn, vec2 a, vec2 b){
  return (crn.x >= max(min(a.x, a.y), min(b.x, b.y))) && (crn.y >= max(min(a.x, b.y), min(b.x, a.y))) ? 1. : 0.;
}
#define TEXm(x, y) textureOffset(Metric, vTex, ivec2(x, y))
#define TEXs(x, y) textureOffset(Source, vTex, ivec2(x, y))
void main() {
  vec4 A = TEXm(-1,-1), B = TEXm( 0,-1);
  vec4 D = TEXm(-1, 0), E = TEXm( 0, 0), F = TEXm( 1, 0);
  vec4 G = TEXm(-1, 1), H = TEXm( 0, 1), I = TEXm( 1, 1);
  vec4 As = TEXs(-1,-1), Bs = TEXs( 0,-1), Cs = TEXs( 1,-1);
  vec4 Ds = TEXs(-1, 0), Es = TEXs( 0, 0), Fs = TEXs( 1, 0);
  vec4 Gs = TEXs(-1, 1), Hs = TEXs( 0, 1), Is = TEXs( 1, 1);

  vec4 jSx = vec4(As.z, Bs.w, Es.x, Ds.y), jDx = dom(As.yzw, Bs.zwx, Es.wxy, Ds.xyz);
  vec4 jSy = vec4(Bs.z, Cs.w, Fs.x, Es.y), jDy = dom(Bs.yzw, Cs.zwx, Fs.wxy, Es.xyz);
  vec4 jSz = vec4(Es.z, Fs.w, Is.x, Hs.y), jDz = dom(Es.yzw, Fs.zwx, Is.wxy, Hs.xyz);
  vec4 jSw = vec4(Ds.z, Es.w, Hs.x, Gs.y), jDw = dom(Ds.yzw, Es.zwx, Hs.wxy, Gs.xyz);

  vec4 zero4 = vec4(0.);
  vec4 jx = min(GE(jDx, zero4) * (LEQ(jDx.yzwx, zero4) * LEQ(jDx.wxyz, zero4) + GE(jDx + jDx.zwxy, jDx.yzwx + jDx.wxyz)), 1.);
  vec4 jy = min(GE(jDy, zero4) * (LEQ(jDy.yzwx, zero4) * LEQ(jDy.wxyz, zero4) + GE(jDy + jDy.zwxy, jDy.yzwx + jDy.wxyz)), 1.);
  vec4 jz = min(GE(jDz, zero4) * (LEQ(jDz.yzwx, zero4) * LEQ(jDz.wxyz, zero4) + GE(jDz + jDz.zwxy, jDz.yzwx + jDz.wxyz)), 1.);
  vec4 jw = min(GE(jDw, zero4) * (LEQ(jDw.yzwx, zero4) * LEQ(jDw.wxyz, zero4) + GE(jDw + jDw.zwxy, jDw.yzwx + jDw.wxyz)), 1.);

  vec4 res;
  res.x = min(jx.z + NOT(jx.y) * NOT(jx.w) * GE(jSx.z, 0.) * (jx.x + GE(jSx.x + jSx.z, jSx.y + jSx.w)), 1.);
  res.y = min(jy.w + NOT(jy.z) * NOT(jy.x) * GE(jSy.w, 0.) * (jy.y + GE(jSy.y + jSy.w, jSy.x + jSy.z)), 1.);
  res.z = min(jz.x + NOT(jz.w) * NOT(jz.y) * GE(jSz.x, 0.) * (jz.z + GE(jSz.x + jSz.z, jSz.y + jSz.w)), 1.);
  res.w = min(jw.y + NOT(jw.x) * NOT(jw.z) * GE(jSw.y, 0.) * (jw.w + GE(jSw.y + jSw.w, jSw.x + jSw.z)), 1.);
  res = min(res * (vec4(jx.z, jy.w, jz.x, jw.y) + NOT(res.wxyz * res.yzwx)), 1.);

  vec4 clr;
  clr.x = clear(vec2(D.z, E.x), vec2(D.w, E.y), vec2(A.w, D.y));
  clr.y = clear(vec2(F.x, E.z), vec2(E.w, E.y), vec2(B.w, F.y));
  clr.z = clear(vec2(H.z, I.x), vec2(E.w, H.y), vec2(H.w, I.y));
  clr.w = clear(vec2(H.x, G.z), vec2(D.w, H.y), vec2(G.w, G.y));
  vec4 h = vec4(min(D.w, A.w), min(E.w, B.w), min(E.w, H.w), min(D.w, G.w));
  vec4 v = vec4(min(E.y, D.y), min(E.y, F.y), min(H.y, I.y), min(H.y, G.y));
  vec4 or   = GE(h + vec4(D.w, E.w, E.w, D.w), v + vec4(E.y, E.y, H.y, H.y)); // orientation
  vec4 hori = LE(h, v) * clr; // horizontal edges
  vec4 vert = GE(h, v) * clr; // vertical edges
  FragColor = (res + 2. * hori + 4. * vert + 8. * or) / 15.;
}`;

/** ScaleFX pass 3: edge levels and subpixel tags (1x). Source is pass 2. */
// provenance: other-MIT libretro glsl-shaders scalefx/shaders/scalefx-pass3.glsl (MIT)
export const SFX3 = `
const float SFX_SCN = 1.0;
bvec4 loadCorn(vec4 x){ return bvec4(floor(mod(x*15. + 0.5, 2.))); }
bvec4 loadHori(vec4 x){ return bvec4(floor(mod(x*7.5 + 0.25, 2.))); }
bvec4 loadVert(vec4 x){ return bvec4(floor(mod(x*3.75 + 0.125, 2.))); }
bvec4 loadOr(vec4 x){ return bvec4(floor(mod(x*1.875 + 0.0625, 2.))); }
#define TEX(x, y) textureOffset(Source, vTex, ivec2(x, y))
void main() {
  vec4 E = TEX( 0, 0);
  vec4 D = TEX(-1, 0), D0 = TEX(-2, 0), D1 = TEX(-3, 0);
  vec4 F = TEX( 1, 0), F0 = TEX( 2, 0), F1 = TEX( 3, 0);
  vec4 B = TEX( 0,-1), B0 = TEX( 0,-2), B1 = TEX( 0,-3);
  vec4 H = TEX( 0, 1), H0 = TEX( 0, 2), H1 = TEX( 0, 3);

  bvec4 Ec = loadCorn(E), Eh = loadHori(E), Ev = loadVert(E), Eo = loadOr(E);
  bvec4 Dc = loadCorn(D), Dh = loadHori(D), Do = loadOr(D), D0c = loadCorn(D0), D0h = loadHori(D0), D1h = loadHori(D1);
  bvec4 Fc = loadCorn(F), Fh = loadHori(F), Fo = loadOr(F), F0c = loadCorn(F0), F0h = loadHori(F0), F1h = loadHori(F1);
  bvec4 Bc = loadCorn(B), Bv = loadVert(B), Bo = loadOr(B), B0c = loadCorn(B0), B0v = loadVert(B0), B1v = loadVert(B1);
  bvec4 Hc = loadCorn(H), Hv = loadVert(H), Ho = loadOr(H), H0c = loadCorn(H0), H0v = loadVert(H0), H1v = loadVert(H1);

  // lvl1 corners (hori, vert)
  bool lvl1x = Ec.x && (Dc.z || Bc.z || SFX_SCN == 1.);
  bool lvl1y = Ec.y && (Fc.w || Bc.w || SFX_SCN == 1.);
  bool lvl1z = Ec.z && (Fc.x || Hc.x || SFX_SCN == 1.);
  bool lvl1w = Ec.w && (Dc.y || Hc.y || SFX_SCN == 1.);

  // lvl2 mid (left, right / up, down)
  bvec2 lvl2x = bvec2((Ec.x && Eh.y) && Dc.z, (Ec.y && Eh.x) && Fc.w);
  bvec2 lvl2y = bvec2((Ec.y && Ev.z) && Bc.w, (Ec.z && Ev.y) && Hc.x);
  bvec2 lvl2z = bvec2((Ec.w && Eh.z) && Dc.y, (Ec.z && Eh.w) && Fc.x);
  bvec2 lvl2w = bvec2((Ec.x && Ev.w) && Bc.z, (Ec.w && Ev.x) && Hc.y);

  // lvl3 corners (hori, vert)
  bvec2 lvl3x = bvec2(lvl2x.y && (Dh.y && Dh.x) && Fh.z, lvl2w.y && (Bv.w && Bv.x) && Hv.z);
  bvec2 lvl3y = bvec2(lvl2x.x && (Fh.x && Fh.y) && Dh.w, lvl2y.y && (Bv.z && Bv.y) && Hv.w);
  bvec2 lvl3z = bvec2(lvl2z.x && (Fh.w && Fh.z) && Dh.x, lvl2y.x && (Hv.y && Hv.z) && Bv.x);
  bvec2 lvl3w = bvec2(lvl2z.y && (Dh.z && Dh.w) && Fh.y, lvl2w.x && (Hv.x && Hv.w) && Bv.y);

  // lvl4 corners (hori, vert)
  bvec2 lvl4x = bvec2((Dc.x && Dh.y && Eh.x && Eh.y && Fh.x && Fh.y) && (D0c.z && D0h.w), (Bc.x && Bv.w && Ev.x && Ev.w && Hv.x && Hv.w) && (B0c.z && B0v.y));
  bvec2 lvl4y = bvec2((Fc.y && Fh.x && Eh.y && Eh.x && Dh.y && Dh.x) && (F0c.w && F0h.z), (Bc.y && Bv.z && Ev.y && Ev.z && Hv.y && Hv.z) && (B0c.w && B0v.x));
  bvec2 lvl4z = bvec2((Fc.z && Fh.w && Eh.z && Eh.w && Dh.z && Dh.w) && (F0c.x && F0h.y), (Hc.z && Hv.y && Ev.z && Ev.y && Bv.z && Bv.y) && (H0c.x && H0v.w));
  bvec2 lvl4w = bvec2((Dc.w && Dh.z && Eh.w && Eh.z && Fh.w && Fh.z) && (D0c.y && D0h.x), (Hc.w && Hv.x && Ev.w && Ev.x && Bv.w && Bv.x) && (H0c.y && H0v.z));

  // lvl5 mid (left, right / up, down)
  bvec2 lvl5x = bvec2(lvl4x.x && (F0h.x && F0h.y) && (D1h.z && D1h.w), lvl4y.x && (D0h.y && D0h.x) && (F1h.w && F1h.z));
  bvec2 lvl5y = bvec2(lvl4y.y && (H0v.y && H0v.z) && (B1v.w && B1v.x), lvl4z.y && (B0v.z && B0v.y) && (H1v.x && H1v.w));
  bvec2 lvl5z = bvec2(lvl4w.x && (F0h.w && F0h.z) && (D1h.y && D1h.x), lvl4z.x && (D0h.z && D0h.w) && (F1h.x && F1h.y));
  bvec2 lvl5w = bvec2(lvl4x.y && (H0v.x && H0v.w) && (B1v.z && B1v.y), lvl4w.y && (B0v.w && B0v.x) && (H1v.y && H1v.z));

  // lvl6 corners (hori, vert)
  bvec2 lvl6x = bvec2(lvl5x.y && (D1h.y && D1h.x), lvl5w.y && (B1v.w && B1v.x));
  bvec2 lvl6y = bvec2(lvl5x.x && (F1h.x && F1h.y), lvl5y.y && (B1v.z && B1v.y));
  bvec2 lvl6z = bvec2(lvl5z.x && (F1h.w && F1h.z), lvl5y.x && (H1v.y && H1v.z));
  bvec2 lvl6w = bvec2(lvl5z.y && (D1h.z && D1h.w), lvl5w.x && (H1v.x && H1v.w));

  // subpixels - 0 = E, 1 = D, 2 = D0, 3 = F, 4 = F0, 5 = B, 6 = B0, 7 = H, 8 = H0
  vec4 crn;
  crn.x = (lvl1x && Eo.x || lvl3x.x && Eo.y || lvl4x.x && Do.x || lvl6x.x && Fo.y) ? 5. : (lvl1x || lvl3x.y && !Eo.w || lvl4x.y && !Bo.x || lvl6x.y && !Ho.w) ? 1. : lvl3x.x ? 3. : lvl3x.y ? 7. : lvl4x.x ? 2. : lvl4x.y ? 6. : lvl6x.x ? 4. : lvl6x.y ? 8. : 0.;
  crn.y = (lvl1y && Eo.y || lvl3y.x && Eo.x || lvl4y.x && Fo.y || lvl6y.x && Do.x) ? 5. : (lvl1y || lvl3y.y && !Eo.z || lvl4y.y && !Bo.y || lvl6y.y && !Ho.z) ? 3. : lvl3y.x ? 1. : lvl3y.y ? 7. : lvl4y.x ? 4. : lvl4y.y ? 6. : lvl6y.x ? 2. : lvl6y.y ? 8. : 0.;
  crn.z = (lvl1z && Eo.z || lvl3z.x && Eo.w || lvl4z.x && Fo.z || lvl6z.x && Do.w) ? 7. : (lvl1z || lvl3z.y && !Eo.y || lvl4z.y && !Ho.z || lvl6z.y && !Bo.y) ? 3. : lvl3z.x ? 1. : lvl3z.y ? 5. : lvl4z.x ? 4. : lvl4z.y ? 8. : lvl6z.x ? 2. : lvl6z.y ? 6. : 0.;
  crn.w = (lvl1w && Eo.w || lvl3w.x && Eo.z || lvl4w.x && Do.w || lvl6w.x && Fo.z) ? 7. : (lvl1w || lvl3w.y && !Eo.x || lvl4w.y && !Ho.w || lvl6w.y && !Bo.x) ? 1. : lvl3w.x ? 3. : lvl3w.y ? 5. : lvl4w.x ? 2. : lvl4w.y ? 8. : lvl6w.x ? 4. : lvl6w.y ? 6. : 0.;

  vec4 mid;
  mid.x = (lvl2x.x &&  Eo.x || lvl2x.y &&  Eo.y || lvl5x.x &&  Do.x || lvl5x.y &&  Fo.y) ? 5. : lvl2x.x ? 1. : lvl2x.y ? 3. : lvl5x.x ? 2. : lvl5x.y ? 4. : (Ec.x && Dc.z && Ec.y && Fc.w) ? ( Eo.x ?  Eo.y ? 5. : 3. : 1.) : 0.;
  mid.y = (lvl2y.x && !Eo.y || lvl2y.y && !Eo.z || lvl5y.x && !Bo.y || lvl5y.y && !Ho.z) ? 3. : lvl2y.x ? 5. : lvl2y.y ? 7. : lvl5y.x ? 6. : lvl5y.y ? 8. : (Ec.y && Bc.w && Ec.z && Hc.x) ? (!Eo.y ? !Eo.z ? 3. : 7. : 5.) : 0.;
  mid.z = (lvl2z.x &&  Eo.w || lvl2z.y &&  Eo.z || lvl5z.x &&  Do.w || lvl5z.y &&  Fo.z) ? 7. : lvl2z.x ? 1. : lvl2z.y ? 3. : lvl5z.x ? 2. : lvl5z.y ? 4. : (Ec.z && Fc.x && Ec.w && Dc.y) ? ( Eo.z ?  Eo.w ? 7. : 1. : 3.) : 0.;
  mid.w = (lvl2w.x && !Eo.x || lvl2w.y && !Eo.w || lvl5w.x && !Bo.x || lvl5w.y && !Ho.w) ? 1. : lvl2w.x ? 5. : lvl2w.y ? 7. : lvl5w.x ? 6. : lvl5w.y ? 8. : (Ec.w && Hc.y && Ec.x && Bc.z) ? (!Eo.w ? !Eo.x ? 1. : 5. : 7.) : 0.;

  FragColor = (crn + 9. * mid) / 80.;
}`;

/** ScaleFX pass 4: the 3x output, each subpixel a copy of a neighbour. Source is pass 3,
 * Original the image. */
// provenance: other-MIT libretro glsl-shaders scalefx/shaders/scalefx-pass4.glsl (MIT)
export const SFX4 = `
uniform highp sampler2D Original;
vec4 loadCrn(vec4 x){ return floor(mod(x*80. + 0.5, 9.)); }
vec4 loadMid(vec4 x){ return floor(mod(x*8.888888 + 0.055555, 9.)); }
void main() {
  vec4 E = texture(Source, vTex);
  vec4 crn = loadCrn(E);
  vec4 mid = loadMid(E);
  vec2 fp = floor(3.0 * fract(vTex * SourceSize));
  float sp = fp.y == 0. ? (fp.x == 0. ? crn.x : fp.x == 1. ? mid.x : crn.y) : (fp.y == 1. ? (fp.x == 0. ? mid.w : fp.x == 1. ? 0. : mid.y) : (fp.x == 0. ? crn.w : fp.x == 1. ? mid.z : crn.z));
  // 0 = E, 1 = D, 2 = D0, 3 = F, 4 = F0, 5 = B, 6 = B0, 7 = H, 8 = H0
  vec2 res = sp == 0. ? vec2(0.,0.) : sp == 1. ? vec2(-1.,0.) : sp == 2. ? vec2(-2.,0.) : sp == 3. ? vec2(1.,0.) : sp == 4. ? vec2(2.,0.) : sp == 5. ? vec2(0,-1) : sp == 6. ? vec2(0.,-2.) : sp == 7. ? vec2(0.,1.) : vec2(0.,2.);
  FragColor = vec4(texture(Original, vTex + res / SourceSize).rgb, 1.0);
}`;

/*
   MMPX (code/data-files/MMPX.glc in the paper's supplement, McGuire2021PixelArt-supplement.zip
   from https://casual-effects.com/research/McGuire2021PixelArt/): a compute shader there, here
   a fragment shader that works out a source pixel's four outputs and keeps its own.

   Copyright 2020 Morgan McGuire & Mara Gagiu

   Permission is hereby granted, free of charge, to any person obtaining a copy of this software
   and associated documentation files (the "Software"), to deal in the Software without
   restriction, including without limitation the rights to use, copy, modify, merge, publish,
   distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
   Software is furnished to do so, subject to the following conditions:

   The above copyright notice and this permission notice shall be included in all copies or
   substantial portions of the Software.

   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
   BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
   NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
   DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
   OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
*/
/** MMPX: 2x, colors compared exactly (as 32-bit ABGR). */
// provenance: other-MIT MMPX.glc (McGuire & Gagiu 2021) (MIT)
export const MMPX = `
#define ABGR8 uint
ivec2 srcMax;
ABGR8 src(int x, int y) {
  uvec4 c = uvec4(texelFetch(Source, clamp(ivec2(x, y), ivec2(0), srcMax), 0) * 255.0 + 0.5);
  return c.r | (c.g << 8) | (c.b << 16) | (c.a << 24);
}
vec4 color(ABGR8 c) {
  return vec4(uvec4(c, c >> 8, c >> 16, c >> 24) & 0xFFu) / 255.0;
}
uint luma(ABGR8 C) {
  uint alpha = (C & 0xFF000000u) >> 24;
  return (((C & 0x00FF0000u) >> 16) + ((C & 0x0000FF00u) >> 8) + (C & 0x000000FFu) + 1u) * (256u - alpha);
}
bool all_eq2(ABGR8 B, ABGR8 A0, ABGR8 A1) { return ((B ^ A0) | (B ^ A1)) == 0u; }
bool all_eq3(ABGR8 B, ABGR8 A0, ABGR8 A1, ABGR8 A2) { return ((B ^ A0) | (B ^ A1) | (B ^ A2)) == 0u; }
bool all_eq4(ABGR8 B, ABGR8 A0, ABGR8 A1, ABGR8 A2, ABGR8 A3) { return ((B ^ A0) | (B ^ A1) | (B ^ A2) | (B ^ A3)) == 0u; }
bool any_eq3(ABGR8 B, ABGR8 A0, ABGR8 A1, ABGR8 A2) { return B == A0 || B == A1 || B == A2; }
bool none_eq2(ABGR8 B, ABGR8 A0, ABGR8 A1) { return (B != A0) && (B != A1); }
bool none_eq4(ABGR8 B, ABGR8 A0, ABGR8 A1, ABGR8 A2, ABGR8 A3) { return B != A0 && B != A1 && B != A2 && B != A3; }

void main() {
  srcMax = ivec2(SourceSize) - 1;
  ivec2 out2 = ivec2(vTex * OutputSize);
  int srcX = out2.x >> 1, srcY = out2.y >> 1;

  ABGR8 A = src(srcX - 1, srcY - 1), B = src(srcX, srcY - 1), C = src(srcX + 1, srcY - 1);
  ABGR8 D = src(srcX - 1, srcY + 0), E = src(srcX, srcY + 0), F = src(srcX + 1, srcY + 0);
  ABGR8 G = src(srcX - 1, srcY + 1), H = src(srcX, srcY + 1), I = src(srcX + 1, srcY + 1);

  ABGR8 J = E, K = E, L = E, M = E;

  if (((A ^ E) | (B ^ E) | (C ^ E) | (D ^ E) | (F ^ E) | (G ^ E) | (H ^ E) | (I ^ E)) != 0u) {
    ABGR8 P = src(srcX, srcY - 2), S = src(srcX, srcY + 2);
    ABGR8 Q = src(srcX - 2, srcY), R = src(srcX + 2, srcY);
    ABGR8 Bl = luma(B), Dl = luma(D), El = luma(E), Fl = luma(F), Hl = luma(H);

    // 1:1 slope rules
    if ((D == B && D != H && D != F) && (El >= Dl || E == A) && any_eq3(E, A, C, G) && ((El < Dl) || A != D || E != P || E != Q)) J = D;
    if ((B == F && B != D && B != H) && (El >= Bl || E == C) && any_eq3(E, A, C, I) && ((El < Bl) || C != B || E != P || E != R)) K = B;
    if ((H == D && H != F && H != B) && (El >= Hl || E == G) && any_eq3(E, A, G, I) && ((El < Hl) || G != H || E != S || E != Q)) L = H;
    if ((F == H && F != B && F != D) && (El >= Fl || E == I) && any_eq3(E, C, G, I) && ((El < Fl) || I != H || E != R || E != S)) M = F;

    // Intersection rules
    if ((E != F && all_eq4(E, C, I, D, Q) && all_eq2(F, B, H)) && (F != src(srcX + 3, srcY))) K = M = F;
    if ((E != D && all_eq4(E, A, G, F, R) && all_eq2(D, B, H)) && (D != src(srcX - 3, srcY))) J = L = D;
    if ((E != H && all_eq4(E, G, I, B, P) && all_eq2(H, D, F)) && (H != src(srcX, srcY + 3))) L = M = H;
    if ((E != B && all_eq4(E, A, C, H, S) && all_eq2(B, D, F)) && (B != src(srcX, srcY - 3))) J = K = B;
    if (Bl < El && all_eq4(E, G, H, I, S) && none_eq4(E, A, D, C, F)) J = K = B;
    if (Hl < El && all_eq4(E, A, B, C, P) && none_eq4(E, D, G, I, F)) L = M = H;
    if (Fl < El && all_eq4(E, A, D, G, Q) && none_eq4(E, B, C, I, H)) K = M = F;
    if (Dl < El && all_eq4(E, C, F, I, R) && none_eq4(E, B, A, G, H)) J = L = D;

    // 2:1 slope rules
    if (H != B) {
      if (H != A && H != E && H != C) {
        if (all_eq3(H, G, F, R) && none_eq2(H, D, src(srcX + 2, srcY - 1))) L = M;
        if (all_eq3(H, I, D, Q) && none_eq2(H, F, src(srcX - 2, srcY - 1))) M = L;
      }
      if (B != I && B != G && B != E) {
        if (all_eq3(B, A, F, R) && none_eq2(B, D, src(srcX + 2, srcY + 1))) J = K;
        if (all_eq3(B, C, D, Q) && none_eq2(B, F, src(srcX - 2, srcY + 1))) K = J;
      }
    }
    if (F != D) {
      if (D != I && D != E && D != C) {
        if (all_eq3(D, A, H, S) && none_eq2(D, B, src(srcX + 1, srcY + 2))) J = L;
        if (all_eq3(D, G, B, P) && none_eq2(D, H, src(srcX + 1, srcY - 2))) L = J;
      }
      if (F != E && F != A && F != G) {
        if (all_eq3(F, C, H, S) && none_eq2(F, B, src(srcX - 1, srcY + 2))) K = M;
        if (all_eq3(F, I, B, P) && none_eq2(F, H, src(srcX - 1, srcY - 2))) M = K;
      }
    }
  }
  // J K over L M: this output's quarter.
  bool right = (out2.x & 1) == 1, below = (out2.y & 1) == 1;
  FragColor = color(below ? (right ? M : L) : (right ? K : J));
}`;

/*
   PUBLIC DOMAIN CRT STYLED SCAN-LINE SHADER (crt/shaders/crt-lottes.glsl)

     by Timothy Lottes

   This is more along the style of a really good CGA arcade monitor.
   With RGB inputs instead of NTSC.
   The shadow mask example has the mask rotated 90 degrees for less chromatic aberration.

   Left it unoptimized to show the theory behind the algorithm.

   It is an example what I personally would want as a display option for pixel art games.
   Please take and use, change, or whatever.
*/
/** CRT (Lottes): scanlines, a shadow mask and a little bloom, drawn at the output's size. The
 * screen isn't curved (warp 0): input maps to a flat picture. */
// provenance: other-LicenseRef-public-domain libretro glsl-shaders crt/shaders/crt-lottes.glsl
export const CRT = `
const float hardScan = -8.0;
const float hardPix = -3.0;
const float maskDark = 0.5;
const float maskLight = 1.5;
const float shadowMask = 3.0;
const float brightBoost = 1.0;
const float hardBloomPix = -1.5;
const float hardBloomScan = -2.0;
const float bloomAmount = 0.15;
const float shape = 2.0;

float ToLinear1(float c) { return (c<=0.04045) ? c/12.92 : pow((c + 0.055)/1.055, 2.4); }
vec3 ToLinear(vec3 c) { return vec3(ToLinear1(c.r), ToLinear1(c.g), ToLinear1(c.b)); }
float ToSrgb1(float c) { return(c<0.0031308 ? c*12.92 : 1.055*pow(c, 0.41666) - 0.055); }
vec3 ToSrgb(vec3 c) { return vec3(ToSrgb1(c.r), ToSrgb1(c.g), ToSrgb1(c.b)); }

// Nearest emulated sample given floating point position and texel offset.
vec3 Fetch(vec2 pos, vec2 off){
  pos = (floor(pos*SourceSize+off)+vec2(0.5,0.5))/SourceSize;
  return ToLinear(brightBoost * texture(Source,pos.xy).rgb);
}
// Distance in emulated pixels to nearest texel.
vec2 Dist(vec2 pos) { pos = pos*SourceSize; return -((pos - floor(pos)) - vec2(0.5)); }
// 1D Gaussian.
float Gaus(float pos, float scale) { return exp2(scale*pow(abs(pos), shape)); }
// 3-tap Gaussian filter along horz line.
vec3 Horz3(vec2 pos, float off) {
  vec3 b = Fetch(pos, vec2(-1.0, off));
  vec3 c = Fetch(pos, vec2( 0.0, off));
  vec3 d = Fetch(pos, vec2( 1.0, off));
  float dst = Dist(pos).x;
  float scale = hardPix;
  float wb = Gaus(dst-1.0,scale);
  float wc = Gaus(dst+0.0,scale);
  float wd = Gaus(dst+1.0,scale);
  return (b*wb+c*wc+d*wd)/(wb+wc+wd);
}
// 5-tap Gaussian filter along horz line.
vec3 Horz5(vec2 pos,float off){
  vec3 a = Fetch(pos,vec2(-2.0, off));
  vec3 b = Fetch(pos,vec2(-1.0, off));
  vec3 c = Fetch(pos,vec2( 0.0, off));
  vec3 d = Fetch(pos,vec2( 1.0, off));
  vec3 e = Fetch(pos,vec2( 2.0, off));
  float dst = Dist(pos).x;
  float scale = hardPix;
  float wa = Gaus(dst - 2.0, scale);
  float wb = Gaus(dst - 1.0, scale);
  float wc = Gaus(dst + 0.0, scale);
  float wd = Gaus(dst + 1.0, scale);
  float we = Gaus(dst + 2.0, scale);
  return (a*wa+b*wb+c*wc+d*wd+e*we)/(wa+wb+wc+wd+we);
}
// 7-tap Gaussian filter along horz line.
vec3 Horz7(vec2 pos,float off) {
  vec3 a = Fetch(pos, vec2(-3.0, off));
  vec3 b = Fetch(pos, vec2(-2.0, off));
  vec3 c = Fetch(pos, vec2(-1.0, off));
  vec3 d = Fetch(pos, vec2( 0.0, off));
  vec3 e = Fetch(pos, vec2( 1.0, off));
  vec3 f = Fetch(pos, vec2( 2.0, off));
  vec3 g = Fetch(pos, vec2( 3.0, off));
  float dst = Dist(pos).x;
  float scale = hardBloomPix;
  float wa = Gaus(dst - 3.0, scale);
  float wb = Gaus(dst - 2.0, scale);
  float wc = Gaus(dst - 1.0, scale);
  float wd = Gaus(dst + 0.0, scale);
  float we = Gaus(dst + 1.0, scale);
  float wf = Gaus(dst + 2.0, scale);
  float wg = Gaus(dst + 3.0, scale);
  return (a*wa+b*wb+c*wc+d*wd+e*we+f*wf+g*wg)/(wa+wb+wc+wd+we+wf+wg);
}
// Return scanline weight.
float Scan(vec2 pos, float off) { return Gaus(Dist(pos).y + off, hardScan); }
// Return scanline weight for bloom.
float BloomScan(vec2 pos, float off) { return Gaus(Dist(pos).y + off, hardBloomScan); }
// Allow nearest three lines to effect pixel.
vec3 Tri(vec2 pos) {
  vec3 a = Horz3(pos,-1.0);
  vec3 b = Horz5(pos, 0.0);
  vec3 c = Horz3(pos, 1.0);
  float wa = Scan(pos,-1.0);
  float wb = Scan(pos, 0.0);
  float wc = Scan(pos, 1.0);
  return a*wa + b*wb + c*wc;
}
// Small bloom.
vec3 Bloom(vec2 pos) {
  vec3 a = Horz5(pos,-2.0);
  vec3 b = Horz7(pos,-1.0);
  vec3 c = Horz7(pos, 0.0);
  vec3 d = Horz7(pos, 1.0);
  vec3 e = Horz5(pos, 2.0);
  float wa = BloomScan(pos,-2.0);
  float wb = BloomScan(pos,-1.0);
  float wc = BloomScan(pos, 0.0);
  float wd = BloomScan(pos, 1.0);
  float we = BloomScan(pos, 2.0);
  return a*wa+b*wb+c*wc+d*wd+e*we;
}
// Stretched VGA style shadow mask (shadowMask 3).
vec3 Mask(vec2 pos) {
  vec3 mask = vec3(maskDark, maskDark, maskDark);
  pos.x += pos.y*3.0;
  pos.x  = fract(pos.x*0.166666666);
  if      (pos.x < 0.333) mask.r = maskLight;
  else if (pos.x < 0.666) mask.g = maskLight;
  else                    mask.b = maskLight;
  return mask;
}
void main() {
  vec2 pos = vTex;
  vec3 outColor = Tri(pos);
  outColor.rgb += Bloom(pos)*bloomAmount;
  outColor.rgb *= Mask(floor(vTex * OutputSize) + 0.5);
  FragColor = vec4(ToSrgb(outColor.rgb), 1.0);
}`;

/*
   FSR 1 - EASU and RCAS (fsr/shaders/fsr-pass0.glsl, fsr-pass1.glsl, "Ported from
   https://www.shadertoy.com/view/stXSWB, MIT license"), from AMD FidelityFX Super Resolution
   1.0 (https://github.com/GPUOpen-Effects/FidelityFX-FSR, ffx_fsr1.h, at a21ffb8f), whose
   licence is:

   Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.

   Permission is hereby granted, free of charge, to any person obtaining a copy
   of this software and associated documentation files (the "Software"), to deal
   in the Software without restriction, including without limitation the rights
   to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
   copies of the Software, and to permit persons to whom the Software is
   furnished to do so, subject to the following conditions:

   The above copyright notice and this permission notice shall be included in
   all copies or substantial portions of the Software.

   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
   IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
   FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL THE
   AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
   LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
   OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
   THE SOFTWARE.
*/
/** FSR EASU: edge-adaptive upsampling to the output's size. The integer output position is
 * the pixel's index, as in AMD's code (the libretro port passed its center, half a pixel off). */
// provenance: other-MIT libretro glsl-shaders fsr/shaders/fsr-pass0.glsl, AMD FidelityFX ffx_fsr1.h (MIT)
export const EASU = `
vec3 FsrEasuCF(vec2 p) { return texture(Source, p).rgb; }
void FsrEasuCon(out vec4 con0, out vec4 con1, out vec4 con2, out vec4 con3,
    vec2 inputViewportInPixels, vec2 inputSizeInPixels, vec2 outputSizeInPixels) {
  con0 = vec4(
    inputViewportInPixels.x/outputSizeInPixels.x,
    inputViewportInPixels.y/outputSizeInPixels.y,
    .5*inputViewportInPixels.x/outputSizeInPixels.x-.5,
    .5*inputViewportInPixels.y/outputSizeInPixels.y-.5);
  con1 = vec4(1,1,1,-1)/inputSizeInPixels.xyxy;
  con2 = vec4(-1,2,1,2)/inputSizeInPixels.xyxy;
  con3 = vec4(0,4,0,0)/inputSizeInPixels.xyxy;
}
void FsrEasuTapF(inout vec3 aC, inout float aW, vec2 off, vec2 dir, vec2 len, float lob, float clp, vec3 c) {
  vec2 v = vec2(dot(off, dir), dot(off,vec2(-dir.y,dir.x)));
  v *= len;
  float d2 = min(dot(v,v),clp);
  float wB = .4 * d2 - 1.;
  float wA = lob * d2 -1.;
  wB *= wB;
  wA *= wA;
  wB = 1.5625*wB-.5625;
  float w = wB * wA;
  aC += c*w;
  aW += w;
}
void FsrEasuSetF(inout vec2 dir, inout float len, float w, float lA,float lB,float lC,float lD,float lE) {
  float lenX = max(abs(lD - lC), abs(lC - lB));
  float dirX = lD - lB;
  dir.x += dirX * w;
  lenX = clamp(abs(dirX)/lenX,0.,1.);
  lenX *= lenX;
  len += lenX * w;
  float lenY = max(abs(lE - lC), abs(lC - lA));
  float dirY = lE - lA;
  dir.y += dirY * w;
  lenY = clamp(abs(dirY) / lenY,0.,1.);
  lenY *= lenY;
  len += lenY * w;
}
void FsrEasuF(out vec3 pix, vec2 ip, vec4 con0, vec4 con1, vec4 con2, vec4 con3) {
  vec2 pp = ip * con0.xy + con0.zw;
  vec2 fp = floor(pp);
  pp -= fp;
  vec2 p0 = fp * con1.xy + con1.zw;
  vec2 p1 = p0 + con2.xy;
  vec2 p2 = p0 + con2.zw;
  vec2 p3 = p0 + con3.xy;
  // textureGather isn't in WebGL2: the texels' centers instead.
  vec4 off = vec4(-.5,.5,-.5,.5)*con1.xxyy;
  vec3 bC = FsrEasuCF(p0 + off.xw); float bL = bC.g + 0.5 *(bC.r + bC.b);
  vec3 cC = FsrEasuCF(p0 + off.yw); float cL = cC.g + 0.5 *(cC.r + cC.b);
  vec3 iC = FsrEasuCF(p1 + off.xw); float iL = iC.g + 0.5 *(iC.r + iC.b);
  vec3 jC = FsrEasuCF(p1 + off.yw); float jL = jC.g + 0.5 *(jC.r + jC.b);
  vec3 fC = FsrEasuCF(p1 + off.yz); float fL = fC.g + 0.5 *(fC.r + fC.b);
  vec3 eC = FsrEasuCF(p1 + off.xz); float eL = eC.g + 0.5 *(eC.r + eC.b);
  vec3 kC = FsrEasuCF(p2 + off.xw); float kL = kC.g + 0.5 *(kC.r + kC.b);
  vec3 lC = FsrEasuCF(p2 + off.yw); float lL = lC.g + 0.5 *(lC.r + lC.b);
  vec3 hC = FsrEasuCF(p2 + off.yz); float hL = hC.g + 0.5 *(hC.r + hC.b);
  vec3 gC = FsrEasuCF(p2 + off.xz); float gL = gC.g + 0.5 *(gC.r + gC.b);
  vec3 oC = FsrEasuCF(p3 + off.yz); float oL = oC.g + 0.5 *(oC.r + oC.b);
  vec3 nC = FsrEasuCF(p3 + off.xz); float nL = nC.g + 0.5 *(nC.r + nC.b);
  vec2 dir = vec2(0);
  float len = 0.;
  FsrEasuSetF(dir, len, (1.-pp.x)*(1.-pp.y), bL, eL, fL, gL, jL);
  FsrEasuSetF(dir, len,    pp.x  *(1.-pp.y), cL, fL, gL, hL, kL);
  FsrEasuSetF(dir, len, (1.-pp.x)*  pp.y  , fL, iL, jL, kL, nL);
  FsrEasuSetF(dir, len,    pp.x  *  pp.y  , gL, jL, kL, lL, oL);
  vec2 dir2 = dir * dir;
  float dirR = dir2.x + dir2.y;
  bool zro = dirR < (1.0/32768.0);
  dirR = inversesqrt(dirR);
  dirR = zro ? 1.0 : dirR;
  dir.x = zro ? 1.0 : dir.x;
  dir *= vec2(dirR);
  len = len * 0.5;
  len *= len;
  float stretch = dot(dir,dir) / (max(abs(dir.x), abs(dir.y)));
  vec2 len2 = vec2(1. +(stretch-1.0)*len, 1. -.5 * len);
  float lob = .5 - .29 * len;
  float clp = 1./lob;
  vec3 min4 = min(min(fC,gC),min(jC,kC));
  vec3 max4 = max(max(fC,gC),max(jC,kC));
  vec3 aC = vec3(0);
  float aW = 0.;
  FsrEasuTapF(aC, aW, vec2( 0,-1)-pp, dir, len2, lob, clp, bC);
  FsrEasuTapF(aC, aW, vec2( 1,-1)-pp, dir, len2, lob, clp, cC);
  FsrEasuTapF(aC, aW, vec2(-1, 1)-pp, dir, len2, lob, clp, iC);
  FsrEasuTapF(aC, aW, vec2( 0, 1)-pp, dir, len2, lob, clp, jC);
  FsrEasuTapF(aC, aW, vec2( 0, 0)-pp, dir, len2, lob, clp, fC);
  FsrEasuTapF(aC, aW, vec2(-1, 0)-pp, dir, len2, lob, clp, eC);
  FsrEasuTapF(aC, aW, vec2( 1, 1)-pp, dir, len2, lob, clp, kC);
  FsrEasuTapF(aC, aW, vec2( 2, 1)-pp, dir, len2, lob, clp, lC);
  FsrEasuTapF(aC, aW, vec2( 2, 0)-pp, dir, len2, lob, clp, hC);
  FsrEasuTapF(aC, aW, vec2( 1, 0)-pp, dir, len2, lob, clp, gC);
  FsrEasuTapF(aC, aW, vec2( 1, 2)-pp, dir, len2, lob, clp, oC);
  FsrEasuTapF(aC, aW, vec2( 0, 2)-pp, dir, len2, lob, clp, nC);
  pix = min(max4,max(min4,aC/aW));
}
void main() {
  vec4 con0, con1, con2, con3;
  FsrEasuCon(con0, con1, con2, con3, SourceSize, SourceSize, OutputSize);
  vec3 c;
  FsrEasuF(c, floor(vTex * OutputSize), con0, con1, con2, con3);
  FragColor = vec4(c, 1);
}`;

/** FSR RCAS: contrast-adaptive sharpening of EASU's output, at the same size. */
// provenance: other-MIT libretro glsl-shaders fsr/shaders/fsr-pass1.glsl, AMD FidelityFX ffx_fsr1.h (MIT)
export const RCAS = `
const float FSR_SHARPENING = 0.2; // stops below maximum sharpness
#define FSR_RCAS_LIMIT (0.25-(1.0/16.0))
vec3 load(ivec2 p) { return texelFetch(Source, clamp(p, ivec2(0), ivec2(SourceSize) - 1), 0).rgb; }
void main() {
  float con = exp2(-FSR_SHARPENING);
  ivec2 sp = ivec2(vTex * OutputSize);
  vec3 b = load(sp + ivec2( 0,-1));
  vec3 d = load(sp + ivec2(-1, 0));
  vec3 e = load(sp);
  vec3 f = load(sp + ivec2( 1, 0));
  vec3 h = load(sp + ivec2( 0, 1));
  vec3 mn4 = min(b, min(f, h));
  vec3 mx4 = max(b, max(f, h));
  vec2 peakC = vec2(1., -4.);
  vec3 hitMin = mn4 / (4. * mx4);
  vec3 hitMax = (peakC.x - mx4) / (4.* mn4 + peakC.y);
  vec3 lobeRGB = max(-hitMin, hitMax);
  float lobe = max(-FSR_RCAS_LIMIT, min(max(lobeRGB.r, max(lobeRGB.g, lobeRGB.b)), 0.))*con;
  FragColor = vec4((lobe * (b + d + h + f) + e) / (4. * lobe + 1.), 1);
}`;
