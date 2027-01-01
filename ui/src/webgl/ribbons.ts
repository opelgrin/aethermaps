/** Triangles along lines. */
export interface RibbonMesh {
  /** Two vertices per point, one for each side. */
  vertices: Float32Array;
  indices: Uint32Array;
}

/** Ribbons along lines, two vertices for each point. */
export interface RibbonBuffer {
  vao: WebGLVertexArrayObject;
  vbo: WebGLBuffer;
  ibo: WebGLBuffer;
  indexCount: number;
}

export const EMPTY_MESH: RibbonMesh = { vertices: new Float32Array(0), indices: new Uint32Array(0) };

/** Vertices hold a position, a unit normal, and `stride - 4` more floats. */
export function createRibbonBuffer(gl: WebGL2RenderingContext, stride: number): RibbonBuffer {
  const vao = gl.createVertexArray();
  const vbo = gl.createBuffer();
  const ibo = gl.createBuffer();
  if (!vao || !vbo || !ibo) {
    throw new Error("Failed to allocate WebGL2 ribbon VAO/VBO/IBO");
  }
  const strideBytes = stride * 4;
  gl.bindVertexArray(vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ibo);
  for (const [location, size, offset] of [
    [0, 2, 0],
    [1, 2, 2],
    [2, stride - 4, 4],
  ] as const) {
    gl.enableVertexAttribArray(location);
    gl.vertexAttribPointer(location, size, gl.FLOAT, false, strideBytes, offset * 4);
  }
  gl.bindVertexArray(null);
  return { vao, vbo, ibo, indexCount: 0 };
}

export function uploadRibbons(
  gl: WebGL2RenderingContext,
  buf: RibbonBuffer,
  { vertices, indices }: RibbonMesh,
): void {
  gl.bindVertexArray(buf.vao);
  gl.bindBuffer(gl.ARRAY_BUFFER, buf.vbo);
  gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.STATIC_DRAW);
  gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
  gl.bindVertexArray(null);
  buf.indexCount = indices.length;
}

export function deleteRibbonBuffer(gl: WebGL2RenderingContext, buf: RibbonBuffer): void {
  gl.deleteVertexArray(buf.vao);
  gl.deleteBuffer(buf.vbo);
  gl.deleteBuffer(buf.ibo);
}
