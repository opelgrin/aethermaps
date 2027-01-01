import { REGION_COVER, RIVER_WIDTH_COEF_M } from "../lib/engine.generated";
import {
  MARSH_RGB,
  OCEAN_FILL_RGB,
  OCEAN_TINT_STOPS,
  PAN_RGB,
  PLATE_SEA_BLEND,
  PLATE_SEA_RGB,
  SEA_ICE_THRESHOLD_C,
  SST_ICE_RGB,
  type Rgb,
  type Stop,
} from "../lib/palette.generated";
import { LINE_KINDS } from "./politicalLines";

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

/** Standing water, for lakes of the world and of regional maps, and the rivers of the latter. */
const FRESHWATER_GLSL = "vec3(0.18, 0.55, 0.82)";
const SALT_LAKE_GLSL = "vec3(0.20, 0.72, 0.67)";

// `FLAT_MAP` is set for regional maps: flat, measured in kilometres, with open edges.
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

#ifdef FLAT_MAP
uniform vec2 u_sizeKm;
uniform float u_cellM;
uniform vec2 u_mapCenterRad;    // longitude and latitude of the middle of the map
uniform float u_graticuleDeg;
uniform float u_contourM;       // height between minor contour lines
uniform float u_markKm;         // ground below one pixel, roughly, for patterns that stay in place

float wrapU(float u) { return clamp(u, 0.0, 0.999999); }
int wrapColumn(int x, int columns) { return clamp(x, 0, columns - 1); }
#else
float wrapU(float u) { return fract(u); }
int wrapColumn(int x, int columns) { return ((x % columns) + columns) % columns; }
#endif

// Manual bilinear sampling on devices without OES_texture_float_linear.
// Each mip has its own longitude wrap and clamped edges elsewhere.
float bilinearLevel(sampler2D tex, vec2 uv, int level) {
  ivec2 size = textureSize(tex, level);
  float uWrapped = wrapU(uv.x);
  float vClamped = clamp(uv.y, 0.0, 1.0);
  float w = float(size.x);
  float h = float(size.y);
  float fx = uWrapped * w - 0.5;
  float fy = clamp(vClamped * h - 0.5, 0.0, h - 1.0);

  int x0 = int(floor(fx));
  int y0 = int(floor(fy));
  float tx = fx - float(x0);
  float ty = fy - float(y0);

  int wx0 = wrapColumn(x0, size.x);
  int wx1 = wrapColumn(x0 + 1, size.x);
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
  int x = wrapColumn(int(floor(wrapU(uv.x) * float(size.x))), size.x);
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

#ifdef FLAT_MAP
// Cell size at which regional shading matches that of the world map.
const float WORLD_CELL_M = 39000.0;

// What covers the ground, with smooth edges: the kind that takes up most of the surrounding cells.
uint coverAt(vec2 uv) {
  vec2 grid = uv * vec2(u_lakeSize) - 0.5;
  ivec2 corner = ivec2(floor(grid));
  vec2 f = grid - vec2(corner);
  uint ids[4];
  float weights[4];
  for (int i = 0; i < 4; ++i) {
    ivec2 offset = ivec2(i & 1, i >> 1);
    ids[i] = texelFetch(u_lakeTex, clamp(corner + offset, ivec2(0), u_lakeSize - 1), 0).r;
    weights[i] = (offset.x == 1 ? f.x : 1.0 - f.x) * (offset.y == 1 ? f.y : 1.0 - f.y);
  }
  uint best = 0u;
  float most = 0.0;
  for (int i = 0; i < 4; ++i) {
    float share = 0.0;
    for (int k = 0; k < 4; ++k) share += ids[k] == ids[i] ? weights[k] : 0.0;
    if (share > most) {
      most = share;
      best = ids[i];
    }
  }
  return best;
}

// Rows of short dashes, as on topographic maps. Only whole dashes are drawn: pieces of them along
// a river would look like thorns.
bool marshMark(vec2 uv) {
  vec2 p = uv * u_sizeKm / u_markKm;
  float row = floor(p.y / 5.0);
  float shift = 6.0 * mod(row, 2.0);
  float along = (p.x + shift) / 12.0;
  if (fract(p.y / 5.0) >= 0.3 || fract(along) >= 0.5) return false;
  vec2 start = vec2(12.0 * floor(along) - shift, 5.0 * row + 0.75);
  for (int i = 0; i < 3; ++i) {
    vec2 at = (start + vec2(3.0 * float(i), 0.0)) * u_markKm / u_sizeKm;
    if (coverAt(at) != ${REGION_COVER.marsh}u) return false;
  }
  return true;
}

// Longitude from the middle of the map, and latitude (deg): the inverse of the map projection.
vec2 lonLatDeg(vec2 uv) {
  vec2 p = vec2(uv.x - 0.5, 0.5 - uv.y) * u_sizeKm * 1000.0 / EARTH_RADIUS_M;
  float r2 = dot(p, p);
  float up = 1.0 - 0.5 * r2;
  float along = sqrt(max(0.0, 1.0 - 0.25 * r2));
  float s = sin(u_mapCenterRad.y);
  float c = cos(u_mapCenterRad.y);
  float z = up * s + along * p.y * c;
  float outward = up * c - along * p.y * s;
  return degrees(vec2(atan(along * p.x, outward), asin(clamp(z, -1.0, 1.0))));
}
#endif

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

#ifdef FLAT_MAP
  float stepM = u_cellM * exp2(lod);
  float dxM = 2.0 * stepM;
  float dyM = 2.0 * stepM;
  // Slopes steepen as cells shrink, so finer maps need less exaggeration.
  float exag = (elevM >= 0.0 ? 30.0 : 10.0) * pow(stepM / WORLD_CELL_M, 0.45);
#else
  float latRad = (0.5 - clamp(uv.y, 0.002, 0.998)) * PI;
  float cosLat = max(cos(latRad), 0.14);
  float dxM = 2.0 * EARTH_RADIUS_M * cosLat * (2.0 * PI * delta.x);
  float dyM = 2.0 * EARTH_RADIUS_M * (PI * delta.y);

  // Subtle vertical exaggeration tuned for global planetary relief legibility
  float exag = elevM >= 0.0 ? 22.0 : 9.0;
#endif
  float dzdx = ((eE - eW) / max(dxM, 1.0)) * exag;
  float dzdy = ((eN - eS) / max(dyM, 1.0)) * exag;

  vec3 normal = normalize(vec3(-dzdx, -dzdy, 1.0));
  vec3 sunDir = normalize(vec3(-0.62, 0.58, 0.52));
  float ndl = dot(normal, sunDir);
#ifdef FLAT_MAP
  // A region may be a single biome, so its relief has to carry the picture.
  float strength = (u_layerMode == 0) ? 0.62 : 0.50;
  return clamp(1.0 + (ndl - 0.52) * strength * 1.45, 0.40, 1.40);
#else
  float strength = (u_layerMode == 0) ? 0.42 : 0.24;
  return clamp(1.0 + (ndl - 0.52) * strength * 1.45, 0.62, 1.32);
#endif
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
  int x = wrapColumn(center.x + stepDir.x, u_dataSize.x);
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
  vec2 grid = vec2(wrapU(uv.x), clamp(uv.y, 0.0, 1.0)) * vec2(u_dataSize);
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
      int col = wrapColumn(center.x + x - 1, u_dataSize.x);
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
#ifdef FLAT_MAP
    uint cover = coverAt(uv);
    if (cover == ${REGION_COVER.lake}u) {
      lakeId = 1u;
      color = ${FRESHWATER_GLSL};
    } else if (cover == ${REGION_COVER.closed_lake}u) {
      lakeId = 2u;
      color = ${SALT_LAKE_GLSL};
    } else if (cover == ${REGION_COVER.pan}u) {
      color = ${glslRgb(PAN_RGB)};
    } else if (marshMark(uv)) {
      color = ${glslRgb(MARSH_RGB)};
    }
#else
    lakeId = sampleR8UINearest(u_lakeTex, uv, u_lakeSize);
    if (lakeId == 1u) {
      color = ${FRESHWATER_GLSL}; // Freshwater exorheic lake
    } else if (lakeId == 2u) {
      color = ${SALT_LAKE_GLSL}; // Endorheic salt/inland lake
    }
#endif
  }

  // GPU hillshading from R32F elevation gradient (skip standing lake water surface)
  if (u_showHillshade == 1 && lakeId == 0u) {
    color *= computeHillshade(uv, elevM, elevLod);
  }

  // Elevation isolines over land (world: minor 500 m, major 1500 m), screen-space anti-aliased
#ifdef FLAT_MAP
  float minorM = u_contourM;
  float majorM = 5.0 * u_contourM;
  float lowestM = 0.25 * u_contourM;
  float finestM = 0.05;
#else
  float minorM = 500.0;
  float majorM = 1500.0;
  float lowestM = 25.0;
  float finestM = 1.0;
#endif
  if (u_showIsolines == 1 && isLand && elevM > lowestM && lakeId == 0u) {
    float fwElev = max(fwidth(elevM) * u_supersampling, finestM);
    float dMinor = abs(fract(elevM / minorM + 0.5) - 0.5) * minorM;
    float dMajor = abs(fract(elevM / majorM + 0.5) - 0.5) * majorM;
    float minorLine = 1.0 - smoothstep(0.0, 1.15 * fwElev, dMinor);
    float majorLine = 1.0 - smoothstep(0.0, 1.45 * fwElev, dMajor);
    color = mix(color, vec3(0.08, 0.09, 0.11), minorLine * 0.24 + majorLine * 0.34);
  }

  // One-pixel antialiased stroke, independent of elevation gradient magnitude.
  if (u_showCoastlines == 1) {
    float coast = 1.0 - smoothstep(0.0, 1.0, shorePx);
    color = mix(color, vec3(0.06, 0.11, 0.17), coast * 0.85);
  }

#ifdef FLAT_MAP
  if (u_showGraticule == 1) {
    vec2 lonLat = lonLatDeg(uv);
    // A whole number of lines away from the middle of the map keeps the numbers small.
    vec2 fromLine = vec2(lonLat.x + degrees(u_mapCenterRad.x), lonLat.y) / u_graticuleDeg;
    vec2 lineDeg = abs(fract(fromLine + 0.5) - 0.5) * u_graticuleDeg;
    vec2 width = max(fwidth(lonLat) * u_supersampling, vec2(1e-6));
    vec2 line = 1.0 - smoothstep(vec2(0.0), 1.1 * width, lineDeg);
    color = mix(color, vec3(0.78, 0.88, 0.96), max(line.x, line.y) * 0.24);
  }
#else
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
#endif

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

/** Surface of a regional map. */
export const REGION_FRAG = /* glsl */ `#version 300 es
#define FLAT_MAP
${SHARED_SURFACE_GLSL}

uniform vec2 u_viewCenterKm;   // east and north of the middle of the map
uniform vec2 u_viewHalfKm;
uniform vec3 u_backdropColor;
uniform vec3 u_frameBorderColor;

in vec2 v_ndc;
out vec4 fragColor;

void main() {
  vec2 atKm = u_viewCenterKm + v_ndc * u_viewHalfKm;
  vec2 uv = vec2(atKm.x / u_sizeKm.x + 0.5, 0.5 - atKm.y / u_sizeKm.y);
  vec2 dx = dFdx(uv);
  vec2 dy = dFdy(uv);

  vec2 beyondKm = abs(atKm) - 0.5 * u_sizeKm;
  float outsideKm = max(beyondKm.x, beyondKm.y);
  float pixelKm = max(abs(dx.x) * u_sizeKm.x, 1e-9) * u_supersampling;
  if (outsideKm > 0.0) {
    float border = 1.0 - smoothstep(0.8, 1.8, outsideKm / pixelKm);
    fragColor = vec4(mix(u_backdropColor, u_frameBorderColor, border), 1.0);
    return;
  }
  fragColor = vec4(evaluateSurface(uv, dx, dy), 1.0);
}
`;

/**
 * Shared sizing, fade, and anti-aliasing math for river ribbons on regional and world maps.
 * Rivers draw at physical width where resolved, never thinner than a readable pixel stroke, and
 * fade out below `u_faintestM3ps`.
 */
const RIVER_RIBBON_GLSL = /* glsl */ `
uniform float u_kmPerPx;
uniform float u_faintestM3ps;

out float v_acrossPx;
out float v_halfWidthPx;
out float v_alpha;

// Width of a river in metres for a discharge of 1 m³/s; it grows with the square root.
const float WIDTH_M = ${glslFloat(RIVER_WIDTH_COEF_M)};
const float EARTH_RADIUS_KM = 6371.0;
const float KM_PER_DEG = EARTH_RADIUS_KM * 0.01745329252;

float riverBankOffsetPx(float dischargeM3ps, float bank) {
  float strength = log(max(dischargeM3ps, 1e-3) / u_faintestM3ps) / log(10.0);
  v_alpha = smoothstep(-0.12, 0.12, strength);
  float groundPx = WIDTH_M * 0.001 * sqrt(max(dischargeM3ps, 0.0)) / u_kmPerPx;
  v_halfWidthPx = 0.5 * max(groundPx, 0.9 + 0.7 * clamp(strength, 0.0, 3.0));
  float reachPx = v_alpha > 0.0 ? v_halfWidthPx + 0.75 : 0.0;
  v_acrossPx = bank * reachPx;
  return bank * reachPx;
}
`;

export const REGION_RIVER_VERT = /* glsl */ `#version 300 es
layout(location = 0) in vec2 a_atKm;
layout(location = 1) in vec2 a_across;      // unit vector to one bank
layout(location = 2) in float a_dischargeM3ps;

uniform vec2 u_viewCenterKm;
uniform vec2 u_viewHalfKm;
${RIVER_RIBBON_GLSL}

void main() {
  float bank = gl_VertexID % 2 == 0 ? 1.0 : -1.0;
  float offsetPx = riverBankOffsetPx(a_dischargeM3ps, bank);
  vec2 atKm = a_atKm + a_across * offsetPx * u_kmPerPx;
  gl_Position = vec4((atKm - u_viewCenterKm) / u_viewHalfKm, 0.0, 1.0);
}
`;

export const WORLD_RIVER_2D_VERT = /* glsl */ `#version 300 es
layout(location = 0) in vec2 a_lonLat;      // (lonDeg, latDeg)
layout(location = 1) in vec2 a_perpDeg;     // unit ground-space bank normal in degrees
layout(location = 2) in float a_dischargeM3ps;

uniform vec2 u_centerDeg;
uniform vec2 u_halfSpanDeg;
uniform float u_lonShift;
${RIVER_RIBBON_GLSL}

void main() {
  float bank = gl_VertexID % 2 == 0 ? 1.0 : -1.0;
  float offsetPx = riverBankOffsetPx(a_dischargeM3ps, bank);
  // Convert the spherical bank normal into a uniform equirectangular degree-space normal so
  // high-latitude north-south rivers do not flare wider on screen.
  float cosLat = max(cos(radians(a_lonLat.y)), 0.25);
  vec2 eqPerp = normalize(vec2(a_perpDeg.x * cosLat, a_perpDeg.y / cosLat));
  float offsetDeg = offsetPx * u_kmPerPx / KM_PER_DEG;
  vec2 shifted = vec2(a_lonLat.x + u_lonShift, a_lonLat.y) + eqPerp * offsetDeg;
  gl_Position = vec4((shifted - u_centerDeg) / u_halfSpanDeg, 0.0, 1.0);
}
`;

/**
 * Places lines right on the globe, where they meet what the surface shows also when seen from the
 * side, but with the depth of a shell of `u_radius` above it, so that the ground never hides them.
 */
const GROUND_LINE_GLSL = /* glsl */ `
uniform mat4 u_viewProj;
uniform float u_radius;

vec4 groundLinePosition(vec2 lonLat) {
  float lon = radians(lonLat.x);
  float lat = radians(clamp(lonLat.y, -89.5, 89.5));
  vec3 ground = vec3(cos(lat) * sin(lon), sin(lat), cos(lat) * cos(lon));
  vec4 at = u_viewProj * vec4(ground, 1.0);
  vec4 above = u_viewProj * vec4(u_radius * ground, 1.0);
  return vec4(at.xy, above.z / above.w * at.w, at.w);
}
`;

export const WORLD_RIVER_3D_VERT = /* glsl */ `#version 300 es
layout(location = 0) in vec2 a_lonLat;      // (lonDeg, latDeg)
layout(location = 1) in vec2 a_perpDeg;     // unit ground-space bank normal in degrees
layout(location = 2) in float a_dischargeM3ps;

${GROUND_LINE_GLSL}
${RIVER_RIBBON_GLSL}

void main() {
  float bank = gl_VertexID % 2 == 0 ? 1.0 : -1.0;
  float offsetPx = riverBankOffsetPx(a_dischargeM3ps, bank);
  float offsetDeg = offsetPx * u_kmPerPx / KM_PER_DEG;
  vec2 p = a_lonLat + a_perpDeg * offsetDeg;
  gl_Position = groundLinePosition(p);
}
`;

/** Shared by the lines of the political map in 2D, on the globe, and on regional maps. */
const POLITICAL_LINE_GLSL = /* glsl */ `
#define LINE_KINDS ${LINE_KINDS.length}
layout(location = 0) in vec2 a_at;          // east and north (deg, or km on a regional map)
layout(location = 1) in vec2 a_across;      // unit ground-space normal in the same unit
layout(location = 2) in vec2 a_lengthKind;  // way from the start (km), position in LINE_KINDS

uniform float u_kmPerPx;
uniform vec4 u_colors[LINE_KINDS];
uniform vec2 u_shapes[LINE_KINDS];          // half-width (px), length of a dash with its gap (km)

out vec2 v_uv;                              // place on the surface textures
out float v_acrossPx;
out float v_alongKm;
flat out float v_halfWidthPx;
flat out float v_dashKm;
flat out vec4 v_color;

const float KM_PER_DEG = 111.195;

// Distance (km) of this vertex from the middle of the line.
float lineOffsetKm() {
  int kind = int(a_lengthKind.y + 0.5);
  v_color = u_colors[kind];
  v_halfWidthPx = u_shapes[kind].x;
  v_dashKm = u_shapes[kind].y;
  v_alongKm = a_lengthKind.x;
  // Room for the soft edge.
  v_acrossPx = (gl_VertexID % 2 == 0 ? 1.0 : -1.0) * (v_halfWidthPx + 0.75);
  return v_acrossPx * u_kmPerPx;
}

vec2 lonLatUv(vec2 lonLat) {
  return vec2(lonLat.x / 360.0 + 0.5, 0.5 - lonLat.y / 180.0);
}
`;

export const POLITICAL_LINE_2D_VERT = /* glsl */ `#version 300 es
${POLITICAL_LINE_GLSL}
uniform vec2 u_centerDeg;
uniform vec2 u_halfSpanDeg;
uniform float u_lonShift;

void main() {
  float offsetDeg = lineOffsetKm() / KM_PER_DEG;
  v_uv = lonLatUv(a_at);
  // The normal on the map, where degrees of longitude are as long as those of latitude.
  float cosLat = max(cos(radians(a_at.y)), 0.25);
  vec2 perp = normalize(vec2(a_across.x * cosLat, a_across.y / cosLat));
  vec2 at = vec2(a_at.x + u_lonShift, a_at.y) + perp * offsetDeg;
  gl_Position = vec4((at - u_centerDeg) / u_halfSpanDeg, 0.0, 1.0);
}
`;

export const POLITICAL_LINE_3D_VERT = /* glsl */ `#version 300 es
${GROUND_LINE_GLSL}
${POLITICAL_LINE_GLSL}
void main() {
  v_uv = lonLatUv(a_at);
  gl_Position = groundLinePosition(a_at + a_across * lineOffsetKm() / KM_PER_DEG);
}
`;

export const POLITICAL_LINE_REGION_VERT = /* glsl */ `#version 300 es
${POLITICAL_LINE_GLSL}
uniform vec2 u_viewCenterKm;
uniform vec2 u_viewHalfKm;
uniform vec2 u_sizeKm;

void main() {
  // Regional maps do not repeat, so the very edge belongs to the last cell.
  v_uv = clamp(vec2(0.5, 0.5) + vec2(a_at.x, -a_at.y) / u_sizeKm, 0.0, 0.99999);
  vec2 atKm = a_at + a_across * lineOffsetKm();
  gl_Position = vec4((atKm - u_viewCenterKm) / u_viewHalfKm, 0.0, 1.0);
}
`;

export const POLITICAL_LINE_FRAG = /* glsl */ `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2D;

uniform float u_kmPerPx;
uniform int u_landOnly;                     // hide lines on the sea and on lakes
uniform sampler2D u_elevTex;
uniform usampler2D u_lakeTex;
uniform int u_hasLakes;

in vec2 v_uv;
in float v_acrossPx;
in float v_alongKm;
flat in float v_halfWidthPx;
flat in float v_dashKm;
flat in vec4 v_color;
out vec4 fragColor;

bool isWater() {
  vec2 uv = vec2(fract(v_uv.x), clamp(v_uv.y, 0.0, 1.0));
  if (textureLod(u_elevTex, uv, 0.0).r < 0.0) return true;
  if (u_hasLakes == 0) return false;
  ivec2 size = textureSize(u_lakeTex, 0);
  uint cover = texelFetch(u_lakeTex, min(ivec2(uv * vec2(size)), size - 1), 0).r;
  // Dry and wet ground, which only regional maps have, is land.
  return cover != 0u && cover != ${REGION_COVER.pan}u && cover != ${REGION_COVER.marsh}u;
}

void main() {
  if (u_landOnly == 1 && isWater()) discard;
  float coverage = clamp(v_halfWidthPx + 0.5 - abs(v_acrossPx), 0.0, 1.0);
  if (v_dashKm > 0.0) {
    // Distance from the middle of the closest dash, which takes up 60% of its length.
    float fromDashPx = abs(fract(v_alongKm / v_dashKm) - 0.5) * v_dashKm / u_kmPerPx;
    coverage *= clamp(0.3 * v_dashKm / u_kmPerPx + 0.5 - fromDashPx, 0.0, 1.0);
  }
  fragColor = vec4(v_color.rgb, v_color.a * coverage);
}
`;

export const REGION_RIVER_FRAG = /* glsl */ `#version 300 es
precision highp float;

in float v_acrossPx;
in float v_halfWidthPx;
in float v_alpha;
out vec4 fragColor;

void main() {
  float coverage = clamp(v_halfWidthPx + 0.5 - abs(v_acrossPx), 0.0, 1.0);
  fragColor = vec4(${FRESHWATER_GLSL}, coverage * v_alpha);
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
