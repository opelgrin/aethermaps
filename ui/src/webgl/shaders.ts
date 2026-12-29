import {
  OCEAN_FILL_RGB,
  OCEAN_TINT_STOPS,
  PLATE_SEA_BLEND,
  PLATE_SEA_RGB,
  SEA_ICE_THRESHOLD_C,
  SST_ICE_RGB,
  type Rgb,
  type Stop,
} from "../lib/palette.generated";

// Shared GLSL ES 3.00 surface compositor reused identically by the 2D equirectangular canvas
// and the 3D WebGL globe preview, reading the exact same R32F / R8UI / LUT GPU textures.

function glslFloat(n: number): string {
  return Number.isInteger(n) ? `${n}.0` : `${n}`;
}

function glslRgb(rgb: Rgb): string {
  return `vec3(${(rgb[0] / 255).toFixed(6)}, ${(rgb[1] / 255).toFixed(6)}, ${(rgb[2] / 255).toFixed(6)})`;
}

/** Generates a GLSL piecewise-linear ramp function matching `aether_engine::palette::sample_ramp`. */
function buildRampGlsl(fnName: string, paramName: string, stops: readonly Stop[]): string {
  const first = stops[0];
  const last = stops[stops.length - 1];
  if (!first || !last) {
    return `vec3 ${fnName}(float ${paramName}) { return ${glslRgb(OCEAN_FILL_RGB)}; }`;
  }
  const lines = [
    `vec3 ${fnName}(float ${paramName}) {`,
    `  if (${paramName} <= ${glslFloat(first[0])}) return ${glslRgb(first[1])};`,
  ];
  for (let i = 0; i < stops.length - 1; i++) {
    const a = stops[i];
    const b = stops[i + 1];
    if (!a || !b) continue;
    const span = Math.max(b[0] - a[0], 1e-6);
    const tExpr = `clamp((${paramName} - (${glslFloat(a[0])})) / ${glslFloat(span)}, 0.0, 1.0)`;
    lines.push(
      `  if (${paramName} <= ${glslFloat(b[0])}) return mix(${glslRgb(a[1])}, ${glslRgb(b[1])}, ${tExpr});`,
    );
  }
  lines.push(`  return ${glslRgb(last[1])};`, `}`);
  return lines.join("\n");
}

const BATHYMETRY_TINT_GLSL = buildRampGlsl("bathymetryTint", "elevM", OCEAN_TINT_STOPS);
const SEA_ICE_THRESHOLD_GLSL = glslFloat(SEA_ICE_THRESHOLD_C);
const SST_ICE_RGB_GLSL = glslRgb(SST_ICE_RGB);
const PLATE_SEA_RGB_GLSL = glslRgb(PLATE_SEA_RGB);
const PLATE_SEA_BLEND_GLSL = glslFloat(PLATE_SEA_BLEND);

const SHARED_SURFACE_GLSL = /* glsl */ `
precision highp float;
precision highp int;
precision highp usampler2D;

uniform sampler2D u_elevTex;
uniform ivec2 u_elevSize;

uniform sampler2D u_dataFloatTex;
uniform usampler2D u_dataUintTex;
uniform ivec2 u_dataSize;

uniform usampler2D u_lakeTex;
uniform ivec2 u_lakeSize;
uniform int u_hasLakes;

uniform sampler2D u_lutTex;

uniform int u_layerMode;       // 0 = elevation split LUT, 1 = continuous f32, 2 = categorical u8
uniform float u_minVal;
uniform float u_maxVal;
uniform int u_logScale;
uniform int u_maskOcean;
uniform int u_maskLand;
uniform int u_seaIceHighlight;

uniform int u_showHillshade;
uniform int u_showCoastlines;
uniform int u_showIsolines;
uniform int u_showLakes;
uniform int u_showGraticule;
uniform int u_floatLinear;
uniform float u_supersampling;

const float PI = 3.14159265359;
const float EARTH_RADIUS_M = 6371000.0;

// Manual bilinear sampling on devices without OES_texture_float_linear.
// Each mip has its own longitude wrap and clamped north/south edges.
float bilinearLevel(sampler2D tex, vec2 uv, int level) {
  ivec2 size = textureSize(tex, level);
  float uWrapped = fract(uv.x);
  float vClamped = clamp(uv.y, 0.0, 1.0);
  float w = float(size.x);
  float h = float(size.y);
  float fx = uWrapped * w - 0.5;
  float fy = clamp(vClamped * h - 0.5, 0.0, h - 1.0);

  int x0 = int(floor(fx));
  int y0 = int(floor(fy));
  float tx = fx - float(x0);
  float ty = fy - float(y0);

  int wx0 = ((x0 % size.x) + size.x) % size.x;
  int wx1 = (wx0 + 1) % size.x;
  int cy0 = clamp(y0, 0, size.y - 1);
  int cy1 = clamp(y0 + 1, 0, size.y - 1);

  float v00 = texelFetch(tex, ivec2(wx0, cy0), level).r;
  float v10 = texelFetch(tex, ivec2(wx1, cy0), level).r;
  float v01 = texelFetch(tex, ivec2(wx0, cy1), level).r;
  float v11 = texelFetch(tex, ivec2(wx1, cy1), level).r;

  return mix(mix(v00, v10, tx), mix(v01, v11, tx), ty);
}

float filteredFloat(sampler2D tex, vec2 uv, float lod) {
  if (u_floatLinear == 1) return textureLod(tex, uv, lod).r;
  int level = int(floor(lod));
  float a = bilinearLevel(tex, uv, level);
  if (fract(lod) == 0.0) return a;
  return mix(a, bilinearLevel(tex, uv, level + 1), fract(lod));
}

// Convert a framebuffer pixel footprint in UV space to a fractional mip level.
// Compute before wrapping longitude or branching on land, lakes or layer masks.
float rasterLod(vec2 footprint, ivec2 size) {
  vec2 span = footprint * vec2(size);
  float last = floor(log2(float(max(size.x, size.y))));
  return clamp(log2(max(1.0, max(span.x, span.y))), 0.0, last);
}

uint sampleR8UINearest(usampler2D tex, vec2 uv, ivec2 size) {
  int x = int(floor(fract(uv.x) * float(size.x))) % size.x;
  int y = clamp(int(floor(clamp(uv.y, 0.0, 0.999999) * float(size.y))), 0, size.y - 1);
  return texelFetch(tex, ivec2(x, y), 0).r;
}

${BATHYMETRY_TINT_GLSL}

vec3 sampleElevationLut(float elevM) {
  if (elevM < 0.0) {
    float t = clamp((elevM + 6000.0) / 6000.0, 0.0, 1.0);
    float u = (0.5 + t * 127.0) / 256.0;
    return textureLod(u_lutTex, vec2(u, 0.5), 0.0).rgb;
  }
  float t = clamp(elevM / 6500.0, 0.0, 1.0);
  float u = (128.5 + t * 127.0) / 256.0;
  return textureLod(u_lutTex, vec2(u, 0.5), 0.0).rgb;
}

float computeHillshade(vec2 uv, float elevM, float lod) {
  // Difference over one visible texel on either side. Increase the physical
  // baseline at the same rate so a broad planar slope keeps its brightness.
  vec2 delta = exp2(lod) / vec2(u_elevSize);
  vec2 east = vec2(delta.x, 0.0);
  vec2 south = vec2(0.0, delta.y);
  float eW = filteredFloat(u_elevTex, uv - east, lod);
  float eE = filteredFloat(u_elevTex, uv + east, lod);
  float eN = filteredFloat(u_elevTex, uv - south, lod);
  float eS = filteredFloat(u_elevTex, uv + south, lod);

  float latRad = (0.5 - clamp(uv.y, 0.002, 0.998)) * PI;
  float cosLat = max(cos(latRad), 0.14);
  float dxM = 2.0 * EARTH_RADIUS_M * cosLat * (2.0 * PI * delta.x);
  float dyM = 2.0 * EARTH_RADIUS_M * (PI * delta.y);

  // Subtle vertical exaggeration tuned for global planetary relief legibility
  float exag = elevM >= 0.0 ? 22.0 : 9.0;
  float dzdx = ((eE - eW) / max(dxM, 1.0)) * exag;
  float dzdy = ((eN - eS) / max(dyM, 1.0)) * exag;

  vec3 normal = normalize(vec3(-dzdx, -dzdy, 1.0));
  vec3 sunDir = normalize(vec3(-0.62, 0.58, 0.52));
  float ndl = dot(normal, sunDir);
  float strength = (u_layerMode == 0) ? 0.42 : 0.24;
  return clamp(1.0 + (ndl - 0.52) * strength * 1.45, 0.62, 1.32);
}

// A steep slope alone is not a coastline. Search one framebuffer pixel in
// each direction and keep the nearest bracket of the zero-elevation contour.
float elevationAt(vec2 uv) {
  return filteredFloat(u_elevTex, uv, 0.0);
}

float shoreDistance(vec2 uv, vec2 dx, vec2 dy, float centerM, out vec2 acrossUv, out float acrossM) {
  vec2 offsets[4] = vec2[4](dx, -dx, dy, -dy);
  bool land = centerM >= 0.0;
  acrossUv = uv;
  acrossM = centerM;
  float nearest = 1.0;
  for (int i = 0; i < 4; ++i) {
    vec2 otherUv = uv + offsets[i];
    float otherM = elevationAt(otherUv);
    if ((otherM >= 0.0) == land) continue;

    // Refine only crossing pixels. A shallow shelf next to a cliff can
    // otherwise pull the interpolated shoreline almost a full pixel inland.
    vec2 midUv = uv + 0.5 * offsets[i];
    float midM = elevationAt(midUv);
    bool inner = (midM >= 0.0) != land;
    float a = inner ? centerM : midM;
    float b = inner ? midM : otherM;
    float distancePx = 0.5 * (inner ? 0.0 : 1.0) + 0.5 * a / (a - b);
    if (distancePx < nearest) {
      nearest = distancePx;
      acrossUv = inner ? midUv : otherUv;
      acrossM = b;
    }
  }
  return nearest;
}

// The nearest categorical cell can be ocean even where interpolated
// elevation is land. Use the nearest nonzero class in the same footprint.
uint landClass(vec2 uv) {
  uint id = sampleR8UINearest(u_dataUintTex, uv, u_dataSize);
  if (id != 0u) return id;
  vec2 size = vec2(u_dataSize);
  vec2 delta = (step(vec2(0.5), fract(uv * size)) * 2.0 - 1.0) / size;
  bool xFirst = abs(fract(uv.x * size.x) - 0.5) > abs(fract(uv.y * size.y) - 0.5);
  vec2 first = xFirst ? vec2(delta.x, 0.0) : vec2(0.0, delta.y);
  id = sampleR8UINearest(u_dataUintTex, uv + first, u_dataSize);
  if (id == 0u) id = sampleR8UINearest(u_dataUintTex, uv + delta - first, u_dataSize);
  if (id == 0u) id = sampleR8UINearest(u_dataUintTex, uv + delta, u_dataSize);
  return id;
}

vec3 classColor(uint id) {
  return texelFetch(u_lutTex, ivec2(int(id), 0), 0).rgb;
}

#ifdef CARTOGRAPHIC
#ifdef INTERACTIVE
// Four bilinear taps during motion. Sum coverage for equal IDs before
// sharpening the boundary, with no dynamic indexing or per-class search.
vec3 previewColor(ivec2 center, vec2 offset, uint id, float elevM, float span) {
  ivec2 stepDir = ivec2(sign(offset));
  int x = (center.x + stepDir.x + u_dataSize.x) % u_dataSize.x;
  int y = clamp(center.y + stepDir.y, 0, u_dataSize.y - 1);
  uvec4 ids = uvec4(id,
    texelFetch(u_dataUintTex, ivec2(x, center.y), 0).r,
    texelFetch(u_dataUintTex, ivec2(center.x, y), 0).r,
    texelFetch(u_dataUintTex, ivec2(x, y), 0).r);
  vec2 f = abs(offset);
  vec4 w = vec4(1.0 - f.x, f.x, 1.0 - f.x, f.x)
         * vec4(1.0 - f.y, 1.0 - f.y, f.y, f.y);
  w *= vec4(notEqual(ids, uvec4(0u)));
  float total = dot(w, vec4(1.0));
  if (total == 0.0) return bathymetryTint(elevM);
  vec4 coverage = vec4(dot(w, vec4(equal(ids, ids.xxxx))),
                       dot(w, vec4(equal(ids, ids.yyyy))),
                       dot(w, vec4(equal(ids, ids.zzzz))),
                       dot(w, vec4(equal(ids, ids.wwww))));
  float best = max(max(coverage.x, coverage.y), max(coverage.z, coverage.w));
  w *= smoothstep(best - clamp(span, 0.06, 1.0) * total, best, coverage);
  return (classColor(ids.x) * w.x + classColor(ids.y) * w.y
        + classColor(ids.z) * w.z + classColor(ids.w) * w.w) / dot(w, vec4(1.0));
}
#else
// Quadratic B-spline weights for cell centers one step left, at and
// one step right of the nearest cell. The center retains at least half
// the weight on each axis, keeping even isolated classes visible.
vec3 classWeights(float offset) {
  vec2 sides = vec2(0.5 - offset, 0.5 + offset);
  sides *= 0.5 * sides;
  return vec3(sides.x, 1.0 - sides.x - sides.y, sides.y);
}

#endif

// Estimate coverage per class, never interpolate numeric IDs. Count all
// cells of the same class together before deciding where two regions meet.
vec3 cartographicColor(vec2 uv, float elevM, float span) {
  vec2 grid = vec2(fract(uv.x), clamp(uv.y, 0.0, 1.0)) * vec2(u_dataSize);
  ivec2 center = min(ivec2(floor(grid)), u_dataSize - 1);
  uvec2 cell = texelFetch(u_dataUintTex, center, 0).rg;
  if (cell.g != 0u) return classColor(cell.r);
  vec2 offset = grid - vec2(center) - 0.5;
#ifdef INTERACTIVE
  return previewColor(center, offset, cell.r, elevM, span);
#else
  vec3 wx = classWeights(offset.x);
  vec3 wy = classWeights(offset.y);
  uint ids[9];
  float weights[9];
  int count = 0;
  float total = 0.0;
  float best = 0.0;
  for (int y = 0; y < 3; ++y) {
    int row = clamp(center.y + y - 1, 0, u_dataSize.y - 1);
    for (int x = 0; x < 3; ++x) {
      int col = (center.x + x - 1 + u_dataSize.x) % u_dataSize.x;
      uint id = x == 1 && y == 1 ? cell.r : texelFetch(u_dataUintTex, ivec2(col, row), 0).r;
      // Ocean coverage is already handled by the elevation contour.
      if (id == 0u) continue;
      float w = wx[x] * wy[y];
      total += w;
      int k = 0;
      while (k < count && ids[k] != id) ++k;
      if (k == count) {
        ids[k] = id;
        weights[k] = 0.0;
        ++count;
      }
      weights[k] += w;
      best = max(best, weights[k]);
    }
  }
  if (total == 0.0) return bathymetryTint(elevM);
  if (count == 1) return classColor(ids[0]);

  // Blend only near ties at close zoom. Broaden the transition toward
  // area-weighted colors when a pixel spans several cells.
  float band = clamp(span, 0.06, 1.0) * total;
  vec3 color = vec3(0.0);
  float sum = 0.0;
  for (int k = 0; k < count; ++k) {
    float w = weights[k] * smoothstep(best - band, best, weights[k]);
    if (w > 0.0) color += classColor(ids[k]) * w;
    sum += w;
  }
  return color / sum;
#endif
}

#endif

vec3 layerColor(vec2 uv, float elevM, vec2 footprint) {
  bool isLand = elevM >= 0.0;
  vec3 color;
  if (u_layerMode == 0) {
    color = sampleElevationLut(elevM);
  } else if (u_layerMode == 2) {
    if (!isLand && u_maskOcean == 1) return bathymetryTint(elevM);
#ifdef CARTOGRAPHIC
    vec2 span = footprint * vec2(u_dataSize);
    color = cartographicColor(uv, elevM, max(span.x, span.y));
#else
    uint classId = landClass(uv);
    color = classId == 0u ? bathymetryTint(elevM) : classColor(classId);
#endif
    // Classes that go on under water (plates) are darkened there, so that land stays readable.
    if (!isLand) color = mix(color, ${PLATE_SEA_RGB_GLSL}, ${PLATE_SEA_BLEND_GLSL});
  } else {
    float val = filteredFloat(u_dataFloatTex, uv, rasterLod(footprint, u_dataSize));
    if (u_maskOcean == 1 && !isLand) {
      color = bathymetryTint(elevM);
    } else if (u_maskLand == 1 && isLand) {
      color = mix(vec3(0.14, 0.17, 0.21), vec3(0.24, 0.27, 0.31), clamp(elevM / 4500.0, 0.0, 1.0));
    } else if (u_seaIceHighlight == 1 && val <= ${SEA_ICE_THRESHOLD_GLSL}) {
      color = ${SST_ICE_RGB_GLSL};
    } else {
      float mapped = u_logScale == 1 ? log(max(val, 1.0)) / log(10.0) : val;
      float t = clamp((mapped - u_minVal) / max(u_maxVal - u_minVal, 1e-6), 0.0, 1.0);
      float lutU = (0.5 + t * 255.0) / 256.0;
      color = textureLod(u_lutTex, vec2(lutU, 0.5), 0.0).rgb;
      if (!isLand && u_maskLand == 0) {
        // Blend subtle bathymetric depth cue into global continuous fields over ocean
        color = mix(color, bathymetryTint(elevM), 0.16);
      }
    }
  }

  return color;
}

vec3 evaluateSurface(vec2 uv, vec2 dx, vec2 dy) {
  vec2 footprint = sqrt(dx * dx + dy * dy);
  float elevLod = rasterLod(footprint, u_elevSize);
  float elevM = elevationAt(uv);
  bool isLand = elevM >= 0.0;
  vec2 acrossUv;
  float acrossM;
  // Stroke widths are in display pixels. The fill and texture footprint still
  // use the finer framebuffer samples so downscaling improves edge coverage.
  float shorePx = shoreDistance(uv, dx * u_supersampling, dy * u_supersampling,
                                elevM, acrossUv, acrossM);
  float shoreSamples = shorePx * u_supersampling;
  // Only low-pass the display height. Never let a mixed land/ocean
  // average erase an island or invent a coastline in a shallow bay.
  float displayM = elevLod > 0.0 ? filteredFloat(u_elevTex, uv, elevLod) : elevM;
  if ((displayM >= 0.0) != isLand) displayM = elevM;
  vec3 color = layerColor(uv, displayM, footprint);
  // Approximate pixel coverage independently of the optional ink overlay.
  if (shoreSamples < 0.5) {
    color = mix(color, layerColor(acrossUv, acrossM, footprint), 0.5 - shoreSamples);
  }

  // Emergent freshwater & endorheic lake overlay from R8UI lake mask texture
  uint lakeId = 0u;
  if (u_showLakes == 1 && u_hasLakes == 1 && isLand) {
    lakeId = sampleR8UINearest(u_lakeTex, uv, u_lakeSize);
    if (lakeId == 1u) {
      color = vec3(0.18, 0.55, 0.82); // Freshwater exorheic lake
    } else if (lakeId == 2u) {
      color = vec3(0.20, 0.72, 0.67); // Endorheic salt/inland lake
    }
  }

  // GPU hillshading from R32F elevation gradient (skip standing lake water surface)
  if (u_showHillshade == 1 && lakeId == 0u) {
    color *= computeHillshade(uv, elevM, elevLod);
  }

  // Elevation isolines over land (minor 500 m, major 1500 m), screen-space anti-aliased
  if (u_showIsolines == 1 && isLand && elevM > 25.0 && lakeId == 0u) {
    float fwElev = max(fwidth(elevM) * u_supersampling, 1.0);
    float dMinor = abs(fract(elevM / 500.0 + 0.5) - 0.5) * 500.0;
    float dMajor = abs(fract(elevM / 1500.0 + 0.5) - 0.5) * 1500.0;
    float minorLine = 1.0 - smoothstep(0.0, 1.15 * fwElev, dMinor);
    float majorLine = 1.0 - smoothstep(0.0, 1.45 * fwElev, dMajor);
    color = mix(color, vec3(0.08, 0.09, 0.11), minorLine * 0.24 + majorLine * 0.34);
  }

  // One-pixel antialiased stroke, independent of elevation gradient magnitude.
  if (u_showCoastlines == 1) {
    float coast = 1.0 - smoothstep(0.0, 1.0, shorePx);
    color = mix(color, vec3(0.06, 0.11, 0.17), coast * 0.85);
  }

  // Subtle 30-degree geographic graticule (lon/lat gridlines)
  if (u_showGraticule == 1) {
    float lonDeg = fract(uv.x) * 360.0 - 180.0;
    float latDeg = 90.0 - clamp(uv.y, 0.0, 1.0) * 180.0;
    float fwLon = max(fwidth(uv.x) * 360.0 * u_supersampling, 0.01);
    float fwLat = max(fwidth(latDeg) * u_supersampling, 0.01);

    float dLon30 = abs(fract(lonDeg / 30.0 + 0.5) - 0.5) * 30.0;
    float dLat30 = abs(fract(latDeg / 30.0 + 0.5) - 0.5) * 30.0;
    float gLon = 1.0 - smoothstep(0.0, 1.1 * fwLon, dLon30);
    float gLat = 1.0 - smoothstep(0.0, 1.1 * fwLat, dLat30);

    float eqLine = 1.0 - smoothstep(0.0, 1.3 * fwLat, abs(latDeg));
    float grat = max(gLon, gLat) * 0.13 + eqLine * 0.12;
    color = mix(color, vec3(0.78, 0.88, 0.96), clamp(grat, 0.0, 0.28));
  }

  return clamp(color, 0.0, 1.0);
}
`;

export const SURFACE_2D_VERT = /* glsl */ `#version 300 es
layout(location = 0) in vec2 a_pos;
out vec2 v_ndc;

void main() {
  v_ndc = a_pos;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

export const SURFACE_2D_FRAG = /* glsl */ `#version 300 es
${SHARED_SURFACE_GLSL}

uniform vec2 u_centerDeg;   // (centerLon, centerLat)
uniform vec2 u_halfSpanDeg; // (halfLonDeg, halfLatDeg)
uniform vec3 u_backdropColor;
uniform vec3 u_frameBorderColor;

in vec2 v_ndc;
out vec4 fragColor;

void main() {
  float lonDeg = u_centerDeg.x + v_ndc.x * u_halfSpanDeg.x;
  float latDeg = u_centerDeg.y + v_ndc.y * u_halfSpanDeg.y;

  // Take derivatives before any fragments leave at the polar frame.
  vec2 uv = vec2((lonDeg + 180.0) / 360.0, (90.0 - latDeg) / 180.0);
  vec2 dx = dFdx(uv);
  vec2 dy = dFdy(uv);

  if (latDeg > 90.0 || latDeg < -90.0) {
    // Polar outer frame border & theme-matched canvas backdrop
    float dist = max(latDeg - 90.0, -90.0 - latDeg);
    float border = 1.0 - smoothstep(0.0, max(fwidth(latDeg) * 1.6 * u_supersampling, 0.15), dist);
    fragColor = vec4(mix(u_backdropColor, u_frameBorderColor, border * 0.7), 1.0);
    return;
  }

  vec3 color = evaluateSurface(uv, dx, dy);
  fragColor = vec4(color, 1.0);
}
`;

export const GLOBE_3D_VERT = /* glsl */ `#version 300 es
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec2 a_uv;

uniform mat4 u_viewProj;
uniform vec3 u_cameraPos;

out vec2 v_uv;
out vec3 v_normal;
out vec3 v_viewDir;

void main() {
  v_uv = a_uv;
  v_normal = normalize(a_pos);
  v_viewDir = normalize(u_cameraPos - a_pos);
  gl_Position = u_viewProj * vec4(a_pos, 1.0);
}
`;

export const GLOBE_3D_FRAG = /* glsl */ `#version 300 es
${SHARED_SURFACE_GLSL}

uniform float u_isLightTheme;

in vec2 v_uv;
in vec3 v_normal;
in vec3 v_viewDir;

out vec4 fragColor;

void main() {
  vec3 base = evaluateSurface(v_uv, dFdx(v_uv), dFdy(v_uv));
  vec3 N = normalize(v_normal);
  vec3 V = normalize(v_viewDir);

  // Soft orbital lighting (high ambient so all longitudes stay crisp for inspection)
  vec3 lightDir = normalize(V * 0.75 + vec3(-0.45, 0.45, 0.25));
  float ndl = max(dot(N, lightDir), 0.0);
  float diffuse = u_isLightTheme > 0.5 ? (0.78 + 0.26 * ndl) : (0.74 + 0.32 * ndl);

  // Dark theme uses an atmospheric orbital rim glow; light theme uses a subtle engraved limb tint
  // so the globe separates cleanly against the Atlas Plate rag-paper backdrop.
  float fresnel = pow(1.0 - max(dot(N, V), 0.0), 3.4);
  vec3 lit = base * diffuse;
  vec3 shaded = u_isLightTheme > 0.5
    ? mix(lit, vec3(0.45, 0.48, 0.50), fresnel * 0.38)
    : (lit + vec3(0.32, 0.66, 0.98) * fresnel * 0.55);

  fragColor = vec4(clamp(shaded, 0.0, 1.0), 1.0);
}
`;

// 2D GPU ribbon overlay shader (rivers, winds, ocean currents) with seamless horizontal wrap offset.
export const OVERLAY_2D_VERT = /* glsl */ `#version 300 es
layout(location = 0) in vec2 a_lonLat;     // (lonDeg, latDeg)
layout(location = 1) in vec2 a_perpDeg;    // perpendicular offset in degrees at zoom=1
layout(location = 2) in vec4 a_color;      // RGBA

uniform vec2 u_centerDeg;
uniform vec2 u_halfSpanDeg;
uniform float u_lonShift;                  // -360, 0, or +360 for seamless wrap-around
uniform float u_widthScale;                // scales ribbon width cleanly with zoom

out vec4 v_color;

void main() {
  vec2 shifted = vec2(a_lonLat.x + u_lonShift, a_lonLat.y) + a_perpDeg * u_widthScale;
  vec2 ndc = (shifted - u_centerDeg) / u_halfSpanDeg;
  v_color = a_color;
  gl_Position = vec4(ndc, 0.0, 1.0);
}
`;

export const OVERLAY_3D_VERT = /* glsl */ `#version 300 es
layout(location = 0) in vec2 a_lonLat;     // (lonDeg, latDeg)
layout(location = 1) in vec2 a_perpDeg;    // perpendicular tangent offset in degrees
layout(location = 2) in vec4 a_color;

uniform mat4 u_viewProj;
uniform float u_radius;
uniform float u_widthScale;

out vec4 v_color;

const float DEG_TO_RAD = 0.01745329252;

vec3 spherePos(vec2 lonLat, float r) {
  float lon = lonLat.x * DEG_TO_RAD;
  float lat = clamp(lonLat.y, -89.5, 89.5) * DEG_TO_RAD;
  float c = cos(lat);
  return vec3(r * c * sin(lon), r * sin(lat), r * c * cos(lon));
}

void main() {
  vec2 p = a_lonLat + a_perpDeg * u_widthScale;
  vec3 worldPos = spherePos(p, u_radius);
  v_color = a_color;
  gl_Position = u_viewProj * vec4(worldPos, 1.0);
}
`;

export const OVERLAY_FRAG = /* glsl */ `#version 300 es
precision highp float;

in vec4 v_color;
out vec4 fragColor;

void main() {
  fragColor = v_color;
}
`;
