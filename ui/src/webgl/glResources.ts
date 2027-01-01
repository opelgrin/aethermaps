import { floatMipmaps } from "./floatMipmaps";
import type { ClassificationMode } from "./types";

export interface SurfaceSampling {
  supersampling?: number;
  classification?: ClassificationMode;
  interactive?: boolean;
  /** Pixels of the display for each CSS pixel. */
  pixelRatio?: number;
}

export type UniformLocations<Names extends readonly string[]> = Record<
  Names[number],
  WebGLUniformLocation | null
>;

/** Looks up every uniform in `names` once at construction (cached for the program's lifetime). */
export function resolveUniforms<const Names extends readonly string[]>(
  gl: WebGL2RenderingContext,
  prog: WebGLProgram,
  names: Names,
): UniformLocations<Names> {
  return Object.fromEntries(
    names.map((name) => [name, gl.getUniformLocation(prog, name)]),
  ) as UniformLocations<Names>;
}

// Keep the neighborhood classifier out of the default shader. Even an inactive
// uniform branch can cost registers and scratch memory on software renderers.
export function surfacePrograms<const Names extends readonly string[]>(
  gl: WebGL2RenderingContext,
  vertex: string,
  fragment: string,
  names: Names,
) {
  function compile(source: string) {
    const program = compileProgram(gl, vertex, source);
    return { program, locs: resolveUniforms(gl, program, names) };
  }
  const standard = compile(fragment);
  let cartographic: typeof standard | undefined;
  let interactive: typeof standard | undefined;
  function compileCartographic(preview: boolean) {
    const defines = preview ? "#define CARTOGRAPHIC\n#define INTERACTIVE" : "#define CARTOGRAPHIC";
    return compile(fragment.replace("#version 300 es", `$&\n${defines}`));
  }
  return {
    use(mode: number, sampling: SurfaceSampling) {
      let active = standard;
      if (mode === 2 && sampling.classification === "cartographic") {
        if (sampling.interactive) {
          interactive ??= compileCartographic(true);
          active = interactive;
        } else {
          cartographic ??= compileCartographic(false);
          active = cartographic;
        }
      }
      gl.useProgram(active.program);
      return active.locs;
    },
    dispose() {
      gl.deleteProgram(standard.program);
      if (cartographic) gl.deleteProgram(cartographic.program);
      if (interactive) gl.deleteProgram(interactive.program);
    },
  };
}

/**
 * Opens the WebGL2 context that all map renderers draw with.
 *
 * @param preserveDrawingBuffer Keep the back buffer after compositing so `readPixels` works
 *   outside the render task. Costs a copy every frame, so it is only enabled for pixel tests.
 */
export function openContext(
  canvas: HTMLCanvasElement,
  { preserveDrawingBuffer = false } = {},
): WebGL2RenderingContext {
  const gl = canvas.getContext("webgl2", { antialias: true, alpha: false, preserveDrawingBuffer });
  if (!gl) {
    throw new Error("WebGL2 context is not available in this browser");
  }
  return gl;
}

export function compileProgram(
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

export function compileShader(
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

export function createRasterTexture(
  gl: WebGL2RenderingContext,
  wrap: number,
  filter: number,
  minFilter = filter,
): WebGLTexture {
  const tex = gl.createTexture();
  if (!tex) {
    throw new Error("Failed to allocate WebGL2 texture");
  }
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, wrap);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, minFilter);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
  return tex;
}

export function createLutTexture(gl: WebGL2RenderingContext): WebGLTexture {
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

export function uploadR32F(
  gl: WebGL2RenderingContext,
  tex: WebGLTexture,
  data: Float32Array,
  width: number,
  height: number,
  reuseExisting: boolean,
) {
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
  const levels = floatMipmaps({ data, width, height });
  levels.forEach(({ data, width, height }, level) => {
    if (reuseExisting) {
      gl.texSubImage2D(gl.TEXTURE_2D, level, 0, 0, width, height, gl.RED, gl.FLOAT, data);
    } else {
      gl.texImage2D(gl.TEXTURE_2D, level, gl.R32F, width, height, 0, gl.RED, gl.FLOAT, data);
    }
  });
  return levels;
}

export function uploadUint8(
  gl: WebGL2RenderingContext,
  tex: WebGLTexture,
  data: Uint8Array,
  width: number,
  height: number,
  reuseExisting: boolean,
  channels: 1 | 2 = 1,
): void {
  const format = channels === 2 ? gl.RG_INTEGER : gl.RED_INTEGER;
  const internalFormat = channels === 2 ? gl.RG8UI : gl.R8UI;
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  if (reuseExisting) {
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, width, height, format, gl.UNSIGNED_BYTE, data);
  } else {
    gl.texImage2D(gl.TEXTURE_2D, 0, internalFormat, width, height, 0, format, gl.UNSIGNED_BYTE, data);
  }
}

/** Two triangles that cover the whole canvas. */
export function createQuad(gl: WebGL2RenderingContext): {
  vao: WebGLVertexArrayObject;
  vbo: WebGLBuffer;
} {
  const vao = gl.createVertexArray();
  const vbo = gl.createBuffer();
  if (!vao || !vbo) {
    throw new Error("Failed to allocate WebGL2 2D quad buffers");
  }
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
  gl.bufferData(
    gl.ARRAY_BUFFER,
    new Float32Array([-1, -1, 1, -1, -1, 1, 1, -1, 1, 1, -1, 1]),
    gl.STATIC_DRAW,
  );
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  gl.bindVertexArray(null);
  return { vao, vbo };
}
