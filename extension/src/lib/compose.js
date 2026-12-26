// Puts the camera on the screen picture, and a screen picture of another shape into the recording's frame.

/**
 * Where the camera is and what it shows. x and y are its middle and `size` is its height, as shares of the picture. zoom, panX and panY (-1 to 1)
 * choose the part of the camera's picture. mode: 'bubble', 'full' (the camera fills the picture) or 'hidden'.
 */
export const LAYOUT = { x: 0.89, y: 0.81, size: 0.26, shape: 'circle', mirror: true, zoom: 1, panX: 0, panY: 0, edge: 'none', mode: 'bubble' };
const ASPECT = { wide: 16 / 9 };
export const EDGES = { light: [0.95, 0.94, 0.91], dark: [0.08, 0.09, 0.11] };
const between = (v, least, most) => Math.min(Math.max(v, least), most);

/** The box of the camera in pixels, moved so that it stays inside the picture; null when it is hidden. */
export function place(layout, w, h) {
  if (layout.mode === 'hidden') return null;
  if (layout.mode === 'full') return { x: 0, y: 0, w, h, radius: 0 };
  const aspect = ASPECT[layout.shape] ?? 1, H = Math.round(Math.min(between(layout.size, 0.08, 0.9) * h, w / aspect)), W = Math.round(H * aspect);
  return { x: Math.round(between(layout.x * w - W / 2, 0, w - W)), y: Math.round(between(layout.y * h - H / 2, 0, h - H)), w: W, h: H, radius: layout.shape === 'circle' ? H / 2 : H * 0.12 };
}

/** The box on its way from `a` to `b`; t is 0 to 1. */
export function glide(a, b, t) {
  const s = t * t * (3 - 2 * t);
  return Object.fromEntries(Object.keys(b).map(k => [k, k === 'radius' ? a[k] + (b[k] - a[k]) * s : Math.round(a[k] + (b[k] - a[k]) * s)]));
}

/** The part of a camera picture of cw x ch that fills a box of w x h: [x, y, width, height], as shares. */
export function crop(layout, cw, ch, w, h) {
  const W = Math.min(cw, ch * w / h) / between(layout.zoom ?? 1, 1, 4), H = W * h / w;
  return [(cw - W) / 2 * (1 + (layout.panX ?? 0)) / cw, (ch - H) / 2 * (1 + (layout.panY ?? 0)) / ch, W / cw, H / ch];
}
/** Width of the line around the camera, in pixels. */
const line = (layout, box) => EDGES[layout.edge] && box.radius ? Math.max(2, box.h * 0.02) : 0;

/** Where a screen picture of sw x sh goes in a frame of w x h. */
export function fit(sw, sh, w, h) {
  // A little smaller, as when a bar of the browser opens: pixel by pixel. Stretched by a few percent, text gets soft, and scrolling costs
  // several times the bytes, because the encoder no longer finds whole-pixel movement.
  const most = Math.min(w / sw, h / sh), k = Math.abs(sw - w) < 2 && Math.abs(sh - h) < 2 || most >= 1 && most < 1.25 ? 1 : most;
  return { x: Math.round(Math.max(0, w - sw * k) / 2), y: k === 1 ? 0 : Math.round((h - sh * k) / 2), w: sw * k, h: sh * k };
}

const sizeOf = f => [f.displayWidth ?? f.width, f.displayHeight ?? f.height];

const QUAD = `#version 300 es
uniform vec4 box; // where: x, y, width, height in clip space
out vec2 p;
void main() { p = vec2(gl_VertexID & 1, gl_VertexID >> 1); gl_Position = vec4(box.xy + p * box.zw, 0, 1); }`;

const COPY = `#version 300 es
precision highp float;
uniform sampler2D picture;
in vec2 p; out vec4 o;
void main() { o = vec4(texture(picture, p).rgb, 1); }`;

// Sensor noise is new in every picture and would cost as many bytes as the screen itself. Where a small neighbourhood has not changed on
// average, the picture stays mostly what it was; where it has, somebody moved, and the new picture is taken as it is.
const CALM = `#version 300 es
precision highp float;
uniform sampler2D camera, before;
uniform vec4 crop; uniform vec2 pixel; uniform float keep;
in vec2 p; out vec4 o;
vec3 now(vec2 q) { return texture(camera, crop.xy + crop.zw * q).rgb; }
void main() {
  vec3 c = vec3(0), d = vec3(0);
  for (int y = 0; y < 4; y++) for (int x = 0; x < 4; x++) c += now(p + (vec2(x, y) - 1.5) * 0.25 * pixel);
  c /= 16.0;
  for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) { vec2 q = clamp(p + vec2(x, y) * 1.5 * pixel, 0.0, 1.0); d += now(q) - texture(before, q).rgb; }
  float moved = max(abs(d.g), max(abs(d.r), abs(d.b)) * 0.6) / 9.0;
  o = vec4(mix(c, texture(before, p).rgb, keep * (1.0 - smoothstep(0.012, 0.045, moved))), 1);
}`;

const BUBBLE = `#version 300 es
precision highp float;
uniform sampler2D picture; uniform float radius, mirror, line; uniform vec2 size; uniform vec3 ink;
in vec2 p; out vec4 o;
void main() {
  vec2 q = abs(p - 0.5) * size - (size * 0.5 - radius);
  float edge = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
  vec3 c = texture(picture, vec2(mirror > 0.5 ? 1.0 - p.x : p.x, p.y)).rgb;
  o = vec4(mix(c, ink, line > 0.0 ? clamp(edge + line + 0.5, 0.0, 1.0) : 0.0), radius > 0.0 ? clamp(0.5 - edge, 0.0, 1.0) : 1.0);
}`;

/** Blends on the graphics card. */
class Card {
  constructor(canvas) {
    const g = this.g = canvas.getContext('webgl2', { alpha: false, antialias: false, depth: false, powerPreference: 'low-power', preserveDrawingBuffer: false,
      failIfMajorPerformanceCaveat: true }); // emulated by the processor it takes 700 ms for a camera that fills the picture, plain drawing 40
    if (!g) throw new Error('no WebGL');
    canvas.addEventListener('webglcontextlost', () => { this.lost = true; });
    this.canvas = canvas;
    this.half = !!g.getExtension('EXT_color_buffer_float') || !!g.getExtension('EXT_color_buffer_half_float');
    const shader = (type, text) => { const s = g.createShader(type); g.shaderSource(s, text); g.compileShader(s); return s; };
    const program = text => {
      const p = g.createProgram(), at = {};
      g.attachShader(p, shader(g.VERTEX_SHADER, QUAD));
      g.attachShader(p, shader(g.FRAGMENT_SHADER, text));
      g.linkProgram(p);
      if (!g.getProgramParameter(p, g.LINK_STATUS)) throw new Error(g.getProgramInfoLog(p) ?? 'no shader');
      for (let i = g.getProgramParameter(p, g.ACTIVE_UNIFORMS) - 1; i >= 0; i--) { const { name } = g.getActiveUniform(p, i); at[name] = g.getUniformLocation(p, name); }
      return { p, at };
    };
    [this.copy, this.calm, this.bubble] = [COPY, CALM, BUBBLE].map(program);
    [this.screen, this.camera, this.before, this.after] = [0, 0, 0, 0].map(() => this.texture());
    this.target = g.createFramebuffer();
    g.bindVertexArray(g.createVertexArray());
  }

  texture() {
    const g = this.g, t = g.createTexture();
    g.bindTexture(g.TEXTURE_2D, t);
    for (const [k, v] of [[g.TEXTURE_MIN_FILTER, g.LINEAR], [g.TEXTURE_MAG_FILTER, g.LINEAR], [g.TEXTURE_WRAP_S, g.CLAMP_TO_EDGE], [g.TEXTURE_WRAP_T, g.CLAMP_TO_EDGE]]) g.texParameteri(g.TEXTURE_2D, k, v);
    return t;
  }

  load(texture, frame) {
    const g = this.g;
    g.activeTexture(g.TEXTURE0);
    g.bindTexture(g.TEXTURE_2D, texture);
    g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, g.RGBA, g.UNSIGNED_BYTE, frame);
  }

  quad({ p, at }, box, textures, numbers = {}) {
    const g = this.g;
    g.useProgram(p);
    g.uniform4f(at.box, ...box);
    Object.entries(textures).forEach(([name, t], i) => { g.activeTexture(g.TEXTURE0 + i); g.bindTexture(g.TEXTURE_2D, t); g.uniform1i(at[name], i); });
    for (const [name, v] of Object.entries(numbers)) if (Array.isArray(v)) g['uniform' + v.length + 'f'](at[name], ...v); else g.uniform1f(at[name], v);
    g.drawArrays(g.TRIANGLE_STRIP, 0, 4);
  }

  /** A box in pixels, from the top left, as clip space. */
  box(x, y, w, h) { const { width: W, height: H } = this.canvas; return [x / W * 2 - 1, 1 - y / H * 2, w / W * 2, -h / H * 2]; }

  draw(screen, camera, box, layout, fresh) {
    const g = this.g, { width: w, height: h } = this.canvas;
    if (camera && box) {
      const part = crop(layout, ...sizeOf(camera), box.w, box.h), shown = [box.w, box.h, ...part].join();
      if (this.shown !== shown) {
        for (const t of [this.before, this.after]) {
          g.bindTexture(g.TEXTURE_2D, t);
          g.texImage2D(g.TEXTURE_2D, 0, this.half ? g.RGBA16F : g.RGBA8, box.w, box.h, 0, g.RGBA, this.half ? g.HALF_FLOAT : g.UNSIGNED_BYTE, null);
        }
        this.shown = shown;
        this.known = false;
        fresh = true;
      }
      if (fresh) {
        this.load(this.camera, camera);
        g.bindFramebuffer(g.FRAMEBUFFER, this.target);
        g.framebufferTexture2D(g.FRAMEBUFFER, g.COLOR_ATTACHMENT0, g.TEXTURE_2D, this.after, 0);
        g.viewport(0, 0, box.w, box.h);
        this.quad(this.calm, [-1, -1, 2, 2], { camera: this.camera, before: this.before }, { crop: part, pixel: [1 / box.w, 1 / box.h], keep: this.known ? 0.9 : 0 });
        g.bindFramebuffer(g.FRAMEBUFFER, null);
        [this.before, this.after] = [this.after, this.before];
        this.known = true;
      }
    } else this.known = false;
    g.viewport(0, 0, w, h);
    const [sw, sh] = sizeOf(screen), at = fit(sw, sh, w, h);
    if (at.w < w || at.h < h) { g.clearColor(0, 0, 0, 1); g.clear(g.COLOR_BUFFER_BIT); }
    this.load(this.screen, screen);
    this.quad(this.copy, this.box(at.x, at.y, at.w, at.h), { picture: this.screen });
    if (camera && box) {
      g.enable(g.BLEND);
      g.blendFunc(g.SRC_ALPHA, g.ONE_MINUS_SRC_ALPHA);
      this.quad(this.bubble, this.box(box.x, box.y, box.w, box.h), { picture: this.before }, { size: [box.w, box.h], radius: box.radius, mirror: layout.mirror ? 1 : 0, line: line(layout, box), ink: EDGES[layout.edge] ?? [0, 0, 0] });
      g.disable(g.BLEND);
    }
    if (this.lost) throw new Error('the graphics card was lost');
    return this.canvas;
  }
}

/** Blends with the browser's own drawing, where there is no WebGL. The noise of the camera stays in. */
class Plain {
  constructor(canvas) {
    this.canvas = canvas;
    this.context = canvas.getContext('2d', { alpha: false });
    this.context.imageSmoothingQuality = 'high';
  }

  draw(screen, camera, box, layout) {
    const c = this.context, { width: w, height: h } = this.canvas, [sw, sh] = sizeOf(screen), at = fit(sw, sh, w, h);
    if (at.w < w || at.h < h) { c.fillStyle = '#000'; c.fillRect(0, 0, w, h); }
    c.drawImage(screen, at.x, at.y, at.w, at.h);
    if (camera && box) {
      const { x, y } = box, [cw, ch] = sizeOf(camera), [px, py, pw, ph] = crop(layout, cw, ch, box.w, box.h), edge = line(layout, box);
      c.save();
      c.beginPath();
      c.roundRect(x, y, box.w, box.h, box.radius);
      c.clip();
      if (layout.mirror) { c.translate(2 * x + box.w, 0); c.scale(-1, 1); }
      c.drawImage(camera, px * cw, py * ch, pw * cw, ph * ch, x, y, box.w, box.h);
      if (edge) { c.lineWidth = 2 * edge; c.strokeStyle = 'rgb(' + EDGES[layout.edge].map(v => v * 255) + ')'; c.beginPath(); c.roundRect(x, y, box.w, box.h, box.radius); c.stroke(); }
      c.restore();
    }
    return this.canvas;
  }
}

export class Composer {
  constructor(w, h) { this.size = [w, h]; }

  /** `camera` and its `box` may be null; `fresh` says whether its picture is a new one. */
  draw(screen, camera, box, layout, fresh = true) {
    try { return (this.way ??= new Card(new OffscreenCanvas(...this.size))).draw(screen, camera, box, layout, fresh); } catch (e) {
      if (this.way instanceof Plain) throw e;
      console.warn('blending without WebGL: ' + e);
      this.way = new Plain(new OffscreenCanvas(...this.size));
      return this.way.draw(screen, camera, box, layout);
    }
  }
}
