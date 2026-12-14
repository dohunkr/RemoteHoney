import { decodeVideoChunk, type VideoCodec } from '@remote-honey/protocol';

export interface VideoStats {
  fps: number;
  decodeMs: number;
  width: number;
  height: number;
}

interface PendingFrame {
  isKeyframe: boolean;
  timestampUs: number;
  chunkCount: number;
  received: number;
  chunks: Array<Uint8Array | null>;
}

const CODEC_CANDIDATES: Record<VideoCodec, string[]> = {
  h264: ['avc1.640032', 'avc1.640028', 'avc1.4D4028', 'avc1.42E01F'],
  hevc: ['hvc1.1.6.L120.90', 'hvc1.1.6.L93.B0', 'hev1.1.6.L120.90'],
  av1: ['av01.0.08M.08', 'av01.0.04M.08'],
};

async function pickSupportedConfig(
  codec: VideoCodec
): Promise<VideoDecoderConfig> {
  const candidates = CODEC_CANDIDATES[codec];
  for (const hw of ['prefer-hardware', 'no-preference'] as const) {
    for (const c of candidates) {
      const cfg: VideoDecoderConfig = {
        codec: c,
        hardwareAcceleration: hw,
        optimizeForLatency: true,
      };
      try {
        const res = await VideoDecoder.isConfigSupported(cfg);
        if (res.supported) return cfg;
      } catch {
        // Try next candidate
      }
    }
  }
  return {
    codec: candidates[candidates.length - 1],
    hardwareAcceleration: 'no-preference',
    optimizeForLatency: true,
  };
}

export class LowLatencyVideoPipeline {
  private canvas: HTMLCanvasElement;
  private gl: WebGL2RenderingContext;
  private texture: WebGLTexture;
  private decoder: VideoDecoder | null = null;
  private pending = new Map<number, PendingFrame>();
  private lastDecodedFrameId = -1;
  private waitingForKeyframe = true;
  private frameCounter = 0;
  private fpsWindowStart = performance.now();
  private lastDecodeMs = 0;
  private onStats: (stats: VideoStats) => void;

  constructor(canvas: HTMLCanvasElement, onStats: (stats: VideoStats) => void) {
    this.canvas = canvas;
    this.onStats = onStats;

    const gl = canvas.getContext('webgl2', {
      alpha: false,
      antialias: false,
      desynchronized: true,
      powerPreference: 'high-performance',
    });
    if (!gl) {
      throw new Error('WebGL2 is required for low-latency rendering');
    }
    this.gl = gl;
    this.texture = this.initWebGL(gl);
  }

  async configure(codec: VideoCodec, width: number, height: number): Promise<void> {
    this.decoder?.close();
    this.decoder = null;
    this.waitingForKeyframe = true;
    this.pending.clear();

    this.canvas.width = width;
    this.canvas.height = height;
    this.gl.viewport(0, 0, width, height);

    const bestConfig = await pickSupportedConfig(codec);

    const decoder = new VideoDecoder({
      output: (frame) => {
        const t0 = performance.now();
        this.renderFrame(frame);
        frame.close();
        this.lastDecodeMs = performance.now() - t0;

        this.frameCounter += 1;
        const now = performance.now();
        if (now - this.fpsWindowStart >= 1000) {
          this.onStats({
            fps: Math.round((this.frameCounter * 1000) / (now - this.fpsWindowStart)),
            decodeMs: Number(this.lastDecodeMs.toFixed(2)),
            width: this.canvas.width,
            height: this.canvas.height,
          });
          this.frameCounter = 0;
          this.fpsWindowStart = now;
        }
      },
      error: (err) => {
        console.error('[VideoDecoder] error:', err);
        this.waitingForKeyframe = true;
      },
    });

    decoder.configure(bestConfig);
    this.decoder = decoder;
  }

  pushPacket(buf: ArrayBuffer): void {
    const chunk = decodeVideoChunk(buf);
    if (!chunk || !this.decoder || this.decoder.state !== 'configured') return;

    if (chunk.frameId <= this.lastDecodedFrameId) return;

    let entry = this.pending.get(chunk.frameId);
    if (!entry) {
      entry = {
        isKeyframe: chunk.isKeyframe,
        timestampUs: chunk.timestampUs,
        chunkCount: chunk.chunkCount,
        received: 0,
        chunks: new Array(chunk.chunkCount).fill(null),
      };
      this.pending.set(chunk.frameId, entry);
    }

    if (chunk.chunkIndex < entry.chunkCount && entry.chunks[chunk.chunkIndex] === null) {
      entry.chunks[chunk.chunkIndex] = chunk.payload;
      entry.received += 1;
    }

    if (entry.received === entry.chunkCount) {
      this.pending.delete(chunk.frameId);
      // Drop stale incomplete frames older than this completed one
      for (const id of this.pending.keys()) {
        if (id < chunk.frameId) this.pending.delete(id);
      }

      if (this.waitingForKeyframe && !entry.isKeyframe) {
        return;
      }
      this.waitingForKeyframe = false;
      this.lastDecodedFrameId = chunk.frameId;

      const totalLen = entry.chunks.reduce((acc, c) => acc + (c?.byteLength ?? 0), 0);
      const assembled = new Uint8Array(totalLen);
      let offset = 0;
      for (const c of entry.chunks) {
        if (c) {
          assembled.set(c, offset);
          offset += c.byteLength;
        }
      }

      this.decoder.decode(
        new EncodedVideoChunk({
          type: entry.isKeyframe ? 'key' : 'delta',
          timestamp: entry.timestampUs,
          data: assembled,
        })
      );
    }
  }

  private renderFrame(frame: VideoFrame): void {
    const gl = this.gl;
    if (
      frame.displayWidth !== this.canvas.width ||
      frame.displayHeight !== this.canvas.height
    ) {
      this.canvas.width = frame.displayWidth;
      this.canvas.height = frame.displayHeight;
      gl.viewport(0, 0, frame.displayWidth, frame.displayHeight);
    }

    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, frame);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  private initWebGL(gl: WebGL2RenderingContext): WebGLTexture {
    const vsSrc = `#version 300 es
      const vec2 pos[4] = vec2[](vec2(-1,-1), vec2(1,-1), vec2(-1,1), vec2(1,1));
      const vec2 uv[4] = vec2[](vec2(0,1), vec2(1,1), vec2(0,0), vec2(1,0));
      out vec2 vUv;
      void main() {
        gl_Position = vec4(pos[gl_VertexID], 0.0, 1.0);
        vUv = uv[gl_VertexID];
      }`;
    const fsSrc = `#version 300 es
      precision mediump float;
      in vec2 vUv;
      uniform sampler2D uTex;
      out vec4 outColor;
      void main() {
        outColor = texture(uTex, vUv);
      }`;

    const compile = (type: number, src: string) => {
      const sh = gl.createShader(type)!;
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      return sh;
    };

    const prog = gl.createProgram()!;
    gl.attachShader(prog, compile(gl.VERTEX_SHADER, vsSrc));
    gl.attachShader(prog, compile(gl.FRAGMENT_SHADER, fsSrc));
    gl.linkProgram(prog);
    gl.useProgram(prog);

    const tex = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    return tex;
  }

  destroy(): void {
    this.decoder?.close();
    this.decoder = null;
    this.pending.clear();
  }
}
