import type { LayerId, RiverNetwork } from "../bridge";
import { buildViewProjMatrix3D, cameraPosition3D, worldHalfSpan2D } from "./camera";
import { buildGlobeSphereMesh } from "./globeMesh";
import { buildLayerLut, LUT_WIDTH } from "./luts";
import type { LayerShaderParams } from "./luts";
import {
  GLOBE_3D_FRAG,
  GLOBE_3D_VERT,
  OVERLAY_2D_VERT,
  OVERLAY_3D_VERT,
  OVERLAY_FRAG,
  SURFACE_2D_FRAG,
  SURFACE_2D_VERT,
} from "./shaders";
import {
  buildRiverRibbonGeometry,
  buildStreamlineGeometry,
  OVERLAY_VERTEX_STRIDE,
} from "./streamlines";
import type { Camera2D, Camera3D, OverlayOptions, ViewMode } from "./types";

interface OverlayBuffer {
  vao: WebGLVertexArrayObject;
  vbo: WebGLBuffer;
  vertexCount: number;
}

/**
 * Single-context WebGL2 renderer powering both the seamless-wrap 2D equirectangular editor
 * canvas and the read-only 3D WebGL Globe preview using the exact same GPU textures.
 */
export class MapRenderer {
  private readonly gl: WebGL2RenderingContext;

  private readonly surface2DProg: WebGLProgram;
  private readonly globe3DProg: WebGLProgram;
  private readonly overlay2DProg: WebGLProgram;
  private readonly overlay3DProg: WebGLProgram;

  private readonly quadVao: WebGLVertexArrayObject;
  private readonly quadVbo: WebGLBuffer;

  private readonly globeVao: WebGLVertexArrayObject;
  private readonly globeVbo: WebGLBuffer;
  private readonly globeIbo: WebGLBuffer;
  private readonly globeIndexCount: number;

  private readonly elevTex: WebGLTexture;
  private readonly dataFloatTex: WebGLTexture;
  private readonly dataUintTex: WebGLTexture;
  private readonly lakeTex: WebGLTexture;
  private readonly lutTex: WebGLTexture;

  private readonly riverBuf: OverlayBuffer;
  private readonly windBuf: OverlayBuffer;
  private readonly oceanBuf: OverlayBuffer;

  private elevSize: [number, number] = [1, 1];
  private dataSize: [number, number] = [1, 1];
  private hasElevation = false;
  private hasLakes = false;
  private layerParams: LayerShaderParams;

  constructor(canvas: HTMLCanvasElement) {
    const gl = canvas.getContext("webgl2", {
      antialias: true,
      alpha: false,
      preserveDrawingBuffer: true,
    });
    if (!gl) {
      throw new Error("WebGL2 context is not available in this browser");
    }
    this.gl = gl;

    this.surface2DProg = compileProgram(gl, SURFACE_2D_VERT, SURFACE_2D_FRAG);
    this.globe3DProg = compileProgram(gl, GLOBE_3D_VERT, GLOBE_3D_FRAG);
    this.overlay2DProg = compileProgram(gl, OVERLAY_2D_VERT, OVERLAY_FRAG);
    this.overlay3DProg = compileProgram(gl, OVERLAY_3D_VERT, OVERLAY_FRAG);

    // Full-screen quad for 2D equirectangular view
    const quadVao = gl.createVertexArray();
    const quadVbo = gl.createBuffer();
    if (!quadVao || !quadVbo) {
      throw new Error("Failed to allocate WebGL2 2D quad buffers");
    }
    this.quadVao = quadVao;
    this.quadVbo = quadVbo;
    gl.bindVertexArray(this.quadVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.quadVbo);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, 1, -1, 1, 1, -1, 1]),
      gl.STATIC_DRAW,
    );
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    // High-res UV sphere for 3D globe preview
    const mesh = buildGlobeSphereMesh(128, 64);
    const globeVao = gl.createVertexArray();
    const globeVbo = gl.createBuffer();
    const globeIbo = gl.createBuffer();
    if (!globeVao || !globeVbo || !globeIbo) {
      throw new Error("Failed to allocate WebGL2 3D globe buffers");
    }
    this.globeVao = globeVao;
    this.globeVbo = globeVbo;
    this.globeIbo = globeIbo;
    this.globeIndexCount = mesh.indices.length;

    gl.bindVertexArray(this.globeVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.globeVbo);
    gl.bufferData(gl.ARRAY_BUFFER, mesh.vertices, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 5 * 4, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 5 * 4, 3 * 4);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, this.globeIbo);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, mesh.indices, gl.STATIC_DRAW);
    gl.bindVertexArray(null);

    // Allocate shared GPU textures (initialized with 1x1 dummy texels until data arrives)
    this.elevTex = createNearestTexture(gl);
    this.dataFloatTex = createNearestTexture(gl);
    this.dataUintTex = createNearestTexture(gl);
    this.lakeTex = createNearestTexture(gl);
    this.lutTex = createLutTexture(gl);

    uploadR32F(gl, this.elevTex, new Float32Array([0]), 1, 1);
    uploadR32F(gl, this.dataFloatTex, new Float32Array([0]), 1, 1);
    uploadR8UI(gl, this.dataUintTex, new Uint8Array([0]), 1, 1);
    uploadR8UI(gl, this.lakeTex, new Uint8Array([0]), 1, 1);

    this.layerParams = buildLayerLut("elevation", false);
    this.uploadLut(this.layerParams);

    this.riverBuf = createOverlayBuffer(gl);
    this.windBuf = createOverlayBuffer(gl);
    this.oceanBuf = createOverlayBuffer(gl);
  }

  setElevation(buffer: ArrayBuffer, width: number, height: number): void {
    const data = new Float32Array(buffer);
    uploadR32F(this.gl, this.elevTex, data, width, height);
    this.elevSize = [width, height];
    this.hasElevation = true;
  }

  updateElevationRect(
    x: number,
    y: number,
    width: number,
    height: number,
    subData: Float32Array,
  ): void {
    if (!this.hasElevation || width <= 0 || height <= 0) return;
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.elevTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, width, height, gl.RED, gl.FLOAT, subData);
  }

  setDataLayer(
    layer: LayerId,
    buffer: ArrayBuffer,
    width: number,
    height: number,
    isMonthly: boolean,
  ): LayerShaderParams {
    const params = buildLayerLut(layer, isMonthly);
    this.layerParams = params;
    this.uploadLut(params);
    this.dataSize = [width, height];

    if (params.mode === 0) {
      this.setElevation(buffer, width, height);
    } else if (params.mode === 2) {
      uploadR8UI(this.gl, this.dataUintTex, new Uint8Array(buffer), width, height);
    } else {
      uploadR32F(this.gl, this.dataFloatTex, new Float32Array(buffer), width, height);
    }
    return params;
  }

  setLakeMask(buffer: ArrayBuffer | null, width: number, height: number): void {
    if (!buffer || width <= 0 || height <= 0) {
      this.hasLakes = false;
      return;
    }
    uploadR8UI(this.gl, this.lakeTex, new Uint8Array(buffer), width, height);
    this.hasLakes = true;
  }

  setRivers(network: RiverNetwork | null): void {
    if (!network || network.polylines.length === 0) {
      uploadOverlayVertices(this.gl, this.riverBuf, new Float32Array(0));
      return;
    }
    const verts = buildRiverRibbonGeometry(network);
    uploadOverlayVertices(this.gl, this.riverBuf, verts);
  }

  setWindField(
    uBuffer: ArrayBuffer | null,
    vBuffer: ArrayBuffer | null,
    width: number,
    height: number,
  ): void {
    if (!uBuffer || !vBuffer) {
      uploadOverlayVertices(this.gl, this.windBuf, new Float32Array(0));
      return;
    }
    const verts = buildStreamlineGeometry(
      new Float32Array(uBuffer),
      new Float32Array(vBuffer),
      width,
      height,
      { kind: "wind" },
    );
    uploadOverlayVertices(this.gl, this.windBuf, verts);
  }

  setOceanCurrentField(
    uBuffer: ArrayBuffer | null,
    vBuffer: ArrayBuffer | null,
    width: number,
    height: number,
  ): void {
    if (!uBuffer || !vBuffer) {
      uploadOverlayVertices(this.gl, this.oceanBuf, new Float32Array(0));
      return;
    }
    const verts = buildStreamlineGeometry(
      new Float32Array(uBuffer),
      new Float32Array(vBuffer),
      width,
      height,
      { kind: "ocean" },
    );
    uploadOverlayVertices(this.gl, this.oceanBuf, verts);
  }

  render(
    mode: ViewMode,
    viewportWidth: number,
    viewportHeight: number,
    cam2d: Camera2D,
    cam3d: Camera3D,
    overlays: OverlayOptions,
  ): void {
    const gl = this.gl;
    if (viewportWidth <= 0 || viewportHeight <= 0) {
      return;
    }

    gl.viewport(0, 0, viewportWidth, viewportHeight);
    gl.clearColor(0.024, 0.036, 0.062, 1.0);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    if (!this.hasElevation) {
      return;
    }

    const aspect = viewportWidth / viewportHeight;
    this.bindSharedTextures();

    if (mode === "2d") {
      this.render2D(aspect, cam2d, overlays);
    } else {
      this.render3D(aspect, cam3d, overlays);
    }
  }

  dispose(): void {
    const gl = this.gl;
    gl.deleteProgram(this.surface2DProg);
    gl.deleteProgram(this.globe3DProg);
    gl.deleteProgram(this.overlay2DProg);
    gl.deleteProgram(this.overlay3DProg);

    gl.deleteVertexArray(this.quadVao);
    gl.deleteBuffer(this.quadVbo);
    gl.deleteVertexArray(this.globeVao);
    gl.deleteBuffer(this.globeVbo);
    gl.deleteBuffer(this.globeIbo);

    gl.deleteTexture(this.elevTex);
    gl.deleteTexture(this.dataFloatTex);
    gl.deleteTexture(this.dataUintTex);
    gl.deleteTexture(this.lakeTex);
    gl.deleteTexture(this.lutTex);

    deleteOverlayBuffer(gl, this.riverBuf);
    deleteOverlayBuffer(gl, this.windBuf);
    deleteOverlayBuffer(gl, this.oceanBuf);
  }

  private render2D(aspect: number, cam: Camera2D, overlays: OverlayOptions): void {
    const gl = this.gl;
    const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, cam.zoom);

    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);

    gl.useProgram(this.surface2DProg);
    this.bindSharedSurfaceUniforms(this.surface2DProg, overlays);
    gl.uniform2f(gl.getUniformLocation(this.surface2DProg, "u_centerDeg"), cam.centerLon, cam.centerLat);
    gl.uniform2f(gl.getUniformLocation(this.surface2DProg, "u_halfSpanDeg"), halfLonDeg, halfLatDeg);

    gl.bindVertexArray(this.quadVao);
    gl.drawArrays(gl.TRIANGLES, 0, 6);

    // Vector/GPU overlays rendered across horizontal wrap copies (-360, 0, +360)
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.useProgram(this.overlay2DProg);
    gl.uniform2f(gl.getUniformLocation(this.overlay2DProg, "u_centerDeg"), cam.centerLon, cam.centerLat);
    gl.uniform2f(gl.getUniformLocation(this.overlay2DProg, "u_halfSpanDeg"), halfLonDeg, halfLatDeg);
    const lonShiftLoc = gl.getUniformLocation(this.overlay2DProg, "u_lonShift");
    const widthScaleLoc = gl.getUniformLocation(this.overlay2DProg, "u_widthScale");

    // Gently narrow degree-space ribbons as user zooms in so lines stay crisp
    const ribbonScale = Math.pow(1 / Math.max(cam.zoom, 0.5), 0.55);

    const drawWrapped = (buf: OverlayBuffer, scaleFactor: number) => {
      if (buf.vertexCount === 0) return;
      gl.uniform1f(widthScaleLoc, ribbonScale * scaleFactor);
      gl.bindVertexArray(buf.vao);
      for (const shift of [-360, 0, 360]) {
        gl.uniform1f(lonShiftLoc, shift);
        gl.drawArrays(gl.TRIANGLES, 0, buf.vertexCount);
      }
    };

    if (overlays.rivers) drawWrapped(this.riverBuf, 1.0);
    if (overlays.oceanCurrents) drawWrapped(this.oceanBuf, 1.15);
    if (overlays.winds) drawWrapped(this.windBuf, 1.0);

    gl.bindVertexArray(null);
    gl.disable(gl.BLEND);
  }

  private render3D(aspect: number, cam: Camera3D, overlays: OverlayOptions): void {
    const gl = this.gl;
    const viewProj = buildViewProjMatrix3D(aspect, cam);
    const eye = cameraPosition3D(cam);

    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(true);
    gl.enable(gl.CULL_FACE);
    gl.cullFace(gl.BACK);
    gl.disable(gl.BLEND);

    gl.useProgram(this.globe3DProg);
    this.bindSharedSurfaceUniforms(this.globe3DProg, overlays);
    gl.uniformMatrix4fv(gl.getUniformLocation(this.globe3DProg, "u_viewProj"), false, viewProj);
    gl.uniform3f(gl.getUniformLocation(this.globe3DProg, "u_cameraPos"), eye[0], eye[1], eye[2]);

    gl.bindVertexArray(this.globeVao);
    gl.drawElements(gl.TRIANGLES, this.globeIndexCount, gl.UNSIGNED_INT, 0);

    // 3D GPU overlays lifted cleanly onto concentric shells above the globe surface
    gl.disable(gl.CULL_FACE);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false);

    gl.useProgram(this.overlay3DProg);
    gl.uniformMatrix4fv(gl.getUniformLocation(this.overlay3DProg, "u_viewProj"), false, viewProj);
    const radiusLoc = gl.getUniformLocation(this.overlay3DProg, "u_radius");
    const widthScaleLoc = gl.getUniformLocation(this.overlay3DProg, "u_widthScale");
    const distScale = Math.max(0.55, Math.min(1.3, cam.distance / 2.5));

    const drawShell = (buf: OverlayBuffer, radius: number, scale: number) => {
      if (buf.vertexCount === 0) return;
      gl.uniform1f(radiusLoc, radius);
      gl.uniform1f(widthScaleLoc, distScale * scale);
      gl.bindVertexArray(buf.vao);
      gl.drawArrays(gl.TRIANGLES, 0, buf.vertexCount);
    };

    if (overlays.rivers) drawShell(this.riverBuf, 1.003, 0.95);
    if (overlays.oceanCurrents) drawShell(this.oceanBuf, 1.005, 1.15);
    if (overlays.winds) drawShell(this.windBuf, 1.008, 1.0);

    gl.bindVertexArray(null);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.DEPTH_TEST);
  }

  private bindSharedTextures(): void {
    const gl = this.gl;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.elevTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.dataFloatTex);
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, this.dataUintTex);
    gl.activeTexture(gl.TEXTURE3);
    gl.bindTexture(gl.TEXTURE_2D, this.lakeTex);
    gl.activeTexture(gl.TEXTURE4);
    gl.bindTexture(gl.TEXTURE_2D, this.lutTex);
  }

  private bindSharedSurfaceUniforms(prog: WebGLProgram, overlays: OverlayOptions): void {
    const gl = this.gl;
    gl.uniform1i(gl.getUniformLocation(prog, "u_elevTex"), 0);
    gl.uniform2i(gl.getUniformLocation(prog, "u_elevSize"), this.elevSize[0], this.elevSize[1]);
    gl.uniform1i(gl.getUniformLocation(prog, "u_dataFloatTex"), 1);
    gl.uniform1i(gl.getUniformLocation(prog, "u_dataUintTex"), 2);
    gl.uniform2i(gl.getUniformLocation(prog, "u_dataSize"), this.dataSize[0], this.dataSize[1]);
    gl.uniform1i(gl.getUniformLocation(prog, "u_lakeTex"), 3);
    gl.uniform1i(gl.getUniformLocation(prog, "u_hasLakes"), this.hasLakes ? 1 : 0);
    gl.uniform1i(gl.getUniformLocation(prog, "u_lutTex"), 4);

    gl.uniform1i(gl.getUniformLocation(prog, "u_layerMode"), this.layerParams.mode);
    gl.uniform1f(gl.getUniformLocation(prog, "u_minVal"), this.layerParams.minVal);
    gl.uniform1f(gl.getUniformLocation(prog, "u_maxVal"), this.layerParams.maxVal);
    gl.uniform1i(gl.getUniformLocation(prog, "u_logScale"), this.layerParams.logScale ? 1 : 0);
    gl.uniform1i(gl.getUniformLocation(prog, "u_maskOcean"), this.layerParams.maskOcean ? 1 : 0);
    gl.uniform1i(gl.getUniformLocation(prog, "u_maskLand"), this.layerParams.maskLand ? 1 : 0);
    gl.uniform1i(
      gl.getUniformLocation(prog, "u_seaIceHighlight"),
      this.layerParams.seaIceHighlight ? 1 : 0,
    );

    gl.uniform1i(gl.getUniformLocation(prog, "u_showHillshade"), overlays.hillshade ? 1 : 0);
    gl.uniform1i(gl.getUniformLocation(prog, "u_showCoastlines"), overlays.coastlines ? 1 : 0);
    gl.uniform1i(gl.getUniformLocation(prog, "u_showIsolines"), overlays.isolines ? 1 : 0);
    gl.uniform1i(gl.getUniformLocation(prog, "u_showLakes"), overlays.lakes ? 1 : 0);
    gl.uniform1i(gl.getUniformLocation(prog, "u_showGraticule"), overlays.graticule ? 1 : 0);
  }

  private uploadLut(params: LayerShaderParams): void {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.lutTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    const filter = params.mode === 2 ? gl.NEAREST : gl.LINEAR;
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      gl.RGBA8,
      LUT_WIDTH,
      1,
      0,
      gl.RGBA,
      gl.UNSIGNED_BYTE,
      params.lutRgba,
    );
  }
}

function compileProgram(
  gl: WebGL2RenderingContext,
  vertSource: string,
  fragSource: string,
): WebGLProgram {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSource);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSource);
  const prog = gl.createProgram();
  if (!prog) {
    throw new Error("Failed to allocate WebGL2 shader program");
  }
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(prog) ?? "unknown link error";
    gl.deleteProgram(prog);
    throw new Error(`WebGL2 program link error: ${log}`);
  }
  return prog;
}

function compileShader(
  gl: WebGL2RenderingContext,
  type: number,
  source: string,
): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) {
    throw new Error("Failed to create WebGL2 shader");
  }
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown compile error";
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile error: ${log}`);
  }
  return shader;
}

function createNearestTexture(gl: WebGL2RenderingContext): WebGLTexture {
  const tex = gl.createTexture();
  if (!tex) {
    throw new Error("Failed to allocate WebGL2 texture");
  }
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
  return tex;
}

function createLutTexture(gl: WebGL2RenderingContext): WebGLTexture {
  const tex = gl.createTexture();
  if (!tex) {
    throw new Error("Failed to allocate WebGL2 LUT texture");
  }
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  return tex;
}

function uploadR32F(
  gl: WebGL2RenderingContext,
  tex: WebGLTexture,
  data: Float32Array,
  width: number,
  height: number,
): void {
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R32F, width, height, 0, gl.RED, gl.FLOAT, data);
}

function uploadR8UI(
  gl: WebGL2RenderingContext,
  tex: WebGLTexture,
  data: Uint8Array,
  width: number,
  height: number,
): void {
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8UI, width, height, 0, gl.RED_INTEGER, gl.UNSIGNED_BYTE, data);
}

function createOverlayBuffer(gl: WebGL2RenderingContext): OverlayBuffer {
  const vao = gl.createVertexArray();
  const vbo = gl.createBuffer();
  if (!vao || !vbo) {
    throw new Error("Failed to allocate WebGL2 overlay VAO/VBO");
  }
  const strideBytes = OVERLAY_VERTEX_STRIDE * 4;
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, strideBytes, 0);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 2, gl.FLOAT, false, strideBytes, 2 * 4);
  gl.enableVertexAttribArray(2);
  gl.vertexAttribPointer(2, 4, gl.FLOAT, false, strideBytes, 4 * 4);
  gl.bindVertexArray(null);
  return { vao, vbo, vertexCount: 0 };
}

function uploadOverlayVertices(
  gl: WebGL2RenderingContext,
  buf: OverlayBuffer,
  vertices: Float32Array,
): void {
  gl.bindBuffer(gl.ARRAY_BUFFER, buf.vbo);
  gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
  buf.vertexCount = Math.floor(vertices.length / OVERLAY_VERTEX_STRIDE);
}

function deleteOverlayBuffer(gl: WebGL2RenderingContext, buf: OverlayBuffer): void {
  gl.deleteVertexArray(buf.vao);
  gl.deleteBuffer(buf.vbo);
}
