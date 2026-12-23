// Braid's map renderer (ADR-006): every region is one instanced quad.
// Rounded corners, hairline outlines, selection rings and the authorship
// patterns are computed in the fragment shader, in CSS pixels, so they stay
// crisp at any zoom.

import type { Palette } from './palette.ts';

/** Floats per instance: rect (4), fill (4), style (4). */
export const STRIDE = 12;

export const Pattern = { solid: 0, hatch: 1, dots: 2, hollow: 3 } as const;
export const Outline = { none: 0, line: 1, strong: 2 } as const;
export const Ring = { none: 0, selected: 1, hover: 2, warn: 3, crit: 4 } as const;

const VERT = `#version 300 es
layout(location = 0) in vec2 a_corner;
layout(location = 1) in vec4 a_rect;
layout(location = 2) in vec4 a_fill;
layout(location = 3) in vec4 a_style;
uniform vec2 u_offset;
uniform float u_scale;
uniform vec2 u_viewport;
out vec2 v_local;
out vec2 v_half;
flat out vec4 v_fill;
flat out vec4 v_style;
void main() {
  vec2 size = a_rect.zw * u_scale;
  // Too small to see: collapse, so it costs no fragments.
  if (size.x < 0.75 || size.y < 0.75) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  vec2 pos = (a_rect.xy - u_offset) * u_scale + a_corner * size;
  v_half = size * 0.5;
  v_local = (a_corner - 0.5) * size;
  v_fill = a_fill;
  v_style = a_style;
  vec2 clip = pos / u_viewport * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
}`;

const FRAG = `#version 300 es
precision highp float;
in vec2 v_local;
in vec2 v_half;
flat in vec4 v_fill;
flat in vec4 v_style;
uniform float u_dpr;
uniform vec4 u_line;
uniform vec4 u_line_strong;
uniform vec4 u_accent;
uniform vec4 u_warn;
uniform vec4 u_crit;
uniform vec4 u_raised;
out vec4 out_color;

float box(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + r;
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
  float side = 2.0 * min(v_half.x, v_half.y);
  float radius = side >= 16.0 ? 4.0 : (side >= 6.0 ? 2.0 : 0.0);
  float d = box(v_local, v_half, radius);
  float px = 1.0 / u_dpr;
  float coverage = clamp(0.5 - d / px, 0.0, 1.0);
  if (coverage <= 0.0) discard;

  vec4 color = v_fill;
  vec2 frag = gl_FragCoord.xy / u_dpr;
  int pattern = int(v_style.x + 0.5);
  if (pattern == 1) {
    // AI: diagonal hatch, 1.5 px lines every 5 px.
    if (mod(frag.x + frag.y, 5.0) < 1.5) color = u_raised;
  } else if (pattern == 2) {
    // Mixed: dots on a 5 px grid.
    if (length(mod(frag, 5.0) - 2.5) < 1.1) color = u_raised;
  } else if (pattern == 3) {
    // Unknown: hollow, outline only.
    color = d > -1.5 ? v_fill : vec4(0.0);
  }

  int outline = int(v_style.y + 0.5);
  if (outline > 0 && side >= 6.0 && d > -1.0) {
    // Hairlines at far zoom; a firm edge once a file is big enough to read.
    color = (outline == 2 || side >= 24.0) ? u_line_strong : u_line;
  }
  int ring = int(v_style.z + 0.5);
  if (ring == 1 && d > -2.0) color = u_accent;
  // A raised line inside the accent keeps selection visible on lens-5 fills.
  else if (ring == 1 && d > -3.0) color = u_raised;
  else if (ring == 2 && side >= 4.0 && d > -1.5) color = u_line_strong;
  // Overlaps: the raised line keeps them clear of the selection around them.
  else if (ring >= 3 && side >= 6.0 && d > -2.0) color = ring == 4 ? u_crit : u_warn;
  else if (ring >= 3 && side >= 6.0 && d > -3.0) color = u_raised;

  float a = color.a * coverage;
  out_color = vec4(color.rgb * a, a);
}`;

export class Renderer {
  private gl: WebGL2RenderingContext;
  private program!: WebGLProgram;
  private vao!: WebGLVertexArrayObject;
  private instances!: WebGLBuffer;
  private capacity = 0;
  private count = 0;
  private uniforms = new Map<string, WebGLUniformLocation | null>();
  private last: Float32Array | null = null;

  constructor(private readonly canvas: HTMLCanvasElement) {
    const gl = canvas.getContext('webgl2', { antialias: false, alpha: false, premultipliedAlpha: true });
    if (!gl) throw new Error('This browser has no WebGL2, which the map needs.');
    this.gl = gl;
    this.init();
    canvas.addEventListener('webglcontextlost', (e) => e.preventDefault());
    canvas.addEventListener('webglcontextrestored', () => {
      this.init();
      if (this.last) this.upload(this.last, this.count);
    });
  }

  private init(): void {
    const gl = this.gl;
    const program = gl.createProgram();
    if (!program) throw new Error('Can’t create the map shader.');
    for (const [type, src] of [
      [gl.VERTEX_SHADER, VERT],
      [gl.FRAGMENT_SHADER, FRAG],
    ] as const) {
      const shader = gl.createShader(type);
      if (!shader) throw new Error('Can’t create the map shader.');
      gl.shaderSource(shader, src);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
        throw new Error(`Map shader: ${gl.getShaderInfoLog(shader) ?? 'compile failed'}`);
      }
      gl.attachShader(program, shader);
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      throw new Error(`Map shader: ${gl.getProgramInfoLog(program) ?? 'link failed'}`);
    }
    this.program = program;
    this.uniforms.clear();
    // Asked of the shader itself, so none can be left out of a list here.
    const uniforms = gl.getProgramParameter(program, gl.ACTIVE_UNIFORMS) as number;
    for (let i = 0; i < uniforms; i++) {
      const name = gl.getActiveUniform(program, i)?.name;
      if (name) this.uniforms.set(name, gl.getUniformLocation(program, name));
    }

    const vao = gl.createVertexArray();
    const quad = gl.createBuffer();
    const instances = gl.createBuffer();
    if (!vao || !quad || !instances) throw new Error('Can’t create map buffers.');
    this.vao = vao;
    this.instances = instances;
    this.capacity = 0;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, quad);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    gl.bindBuffer(gl.ARRAY_BUFFER, instances);
    const bytes = STRIDE * 4;
    for (let i = 0; i < 3; i++) {
      gl.enableVertexAttribArray(1 + i);
      gl.vertexAttribPointer(1 + i, 4, gl.FLOAT, false, bytes, i * 16);
      gl.vertexAttribDivisor(1 + i, 1);
    }
    gl.bindVertexArray(null);
  }

  upload(data: Float32Array, count: number): void {
    const gl = this.gl;
    this.last = data;
    this.count = count;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.instances);
    if (data.length > this.capacity) {
      this.capacity = Math.max(data.length, this.capacity * 2);
      gl.bufferData(gl.ARRAY_BUFFER, this.capacity * 4, gl.DYNAMIC_DRAW);
    }
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, data, 0, count * STRIDE);
  }

  /** `offset` is the camera origin relative to the instance origin, in world units. */
  draw(offset: [number, number], scale: number, width: number, height: number, dpr: number, p: Palette): void {
    const gl = this.gl;
    const w = Math.max(1, Math.round(width * dpr));
    const h = Math.max(1, Math.round(height * dpr));
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    gl.viewport(0, 0, w, h);
    gl.clearColor(p.surface[0], p.surface[1], p.surface[2], 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    if (!this.count) return;
    gl.useProgram(this.program);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    const u = (n: string) => this.uniforms.get(n) ?? null;
    gl.uniform2f(u('u_offset'), offset[0], offset[1]);
    gl.uniform1f(u('u_scale'), scale);
    gl.uniform2f(u('u_viewport'), width, height);
    gl.uniform1f(u('u_dpr'), dpr);
    gl.uniform4fv(u('u_line'), p.line);
    gl.uniform4fv(u('u_line_strong'), p.lineStrong);
    gl.uniform4fv(u('u_accent'), p.accent);
    gl.uniform4fv(u('u_warn'), p.warn);
    gl.uniform4fv(u('u_crit'), p.crit);
    gl.uniform4fv(u('u_raised'), p.raised);
    gl.bindVertexArray(this.vao);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, this.count);
    gl.bindVertexArray(null);
  }
}
