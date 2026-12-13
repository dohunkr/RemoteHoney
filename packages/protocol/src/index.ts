export type Role = 'host' | 'client';

export type VideoCodec = 'h264' | 'hevc' | 'av1';

export interface StreamConfig {
  width: number;
  height: number;
  fps: number;
  bitrateKbps: number;
  codec: VideoCodec;
}

export type SignalingClientMessage =
  | {
      type: 'register_host';
      roomId: string;
      passwordHash: string;
      config: StreamConfig;
    }
  | {
      type: 'join_client';
      roomId: string;
      passwordHash: string;
    }
  | {
      type: 'sdp_offer';
      sdp: string;
    }
  | {
      type: 'sdp_answer';
      sdp: string;
    }
  | {
      type: 'ice_candidate';
      candidate: string;
      sdpMid?: string | null;
      sdpMLineIndex?: number | null;
    }
  | {
      type: 'ping';
      ts: number;
    };

export type SignalingServerMessage =
  | {
      type: 'host_registered';
      roomId: string;
    }
  | {
      type: 'client_joined';
      config: StreamConfig;
    }
  | {
      type: 'peer_ready';
      role: Role;
    }
  | {
      type: 'sdp_offer';
      sdp: string;
    }
  | {
      type: 'sdp_answer';
      sdp: string;
    }
  | {
      type: 'ice_candidate';
      candidate: string;
      sdpMid?: string | null;
      sdpMLineIndex?: number | null;
    }
  | {
      type: 'peer_disconnected';
      role: Role;
    }
  | {
      type: 'error';
      code: string;
      message: string;
    }
  | {
      type: 'pong';
      ts: number;
    };

// Binary packet types for DataChannel (zero-allocation friendly)
export const enum PacketType {
  VideoFrame = 0x01,
  AudioFrame = 0x02,
  MouseDelta = 0x10,
  MouseButton = 0x11,
  MouseWheel = 0x12,
  KeyEvent = 0x13,
  LatencyPing = 0x20,
  LatencyPong = 0x21,
}

export const VIDEO_HEADER_BYTES = 18;
// [0] PacketType (1B)
// [1] Flags (1B: bit0 = keyframe)
// [2..5] FrameId (u32 LE)
// [6..13] TimestampUs (u64 LE -> f64/2x u32)
// [14..15] ChunkIndex (u16 LE)
// [16..17] ChunkCount (u16 LE)

export interface DecodedVideoChunkHeader {
  isKeyframe: boolean;
  frameId: number;
  timestampUs: number;
  chunkIndex: number;
  chunkCount: number;
  payload: Uint8Array;
}

export function decodeVideoChunk(buf: ArrayBuffer): DecodedVideoChunkHeader | null {
  if (buf.byteLength < VIDEO_HEADER_BYTES) return null;
  const view = new DataView(buf);
  if (view.getUint8(0) !== PacketType.VideoFrame) return null;
  const flags = view.getUint8(1);
  const frameId = view.getUint32(2, true);
  const low = view.getUint32(6, true);
  const high = view.getUint32(10, true);
  const timestampUs = high * 0x100000000 + low;
  const chunkIndex = view.getUint16(14, true);
  const chunkCount = view.getUint16(16, true);
  return {
    isKeyframe: (flags & 1) !== 0,
    frameId,
    timestampUs,
    chunkIndex,
    chunkCount,
    payload: new Uint8Array(buf, VIDEO_HEADER_BYTES),
  };
}

export function encodeMouseDelta(dx: number, dy: number): ArrayBuffer {
  const buf = new ArrayBuffer(9);
  const view = new DataView(buf);
  view.setUint8(0, PacketType.MouseDelta);
  view.setInt32(1, dx | 0, true);
  view.setInt32(5, dy | 0, true);
  return buf;
}

export function encodeMouseButton(button: number, down: boolean): ArrayBuffer {
  const buf = new ArrayBuffer(3);
  const view = new DataView(buf);
  view.setUint8(0, PacketType.MouseButton);
  view.setUint8(1, button & 0xff);
  view.setUint8(2, down ? 1 : 0);
  return buf;
}

export function encodeMouseWheel(dx: number, dy: number): ArrayBuffer {
  const buf = new ArrayBuffer(9);
  const view = new DataView(buf);
  view.setUint8(0, PacketType.MouseWheel);
  view.setInt32(1, dx | 0, true);
  view.setInt32(5, dy | 0, true);
  return buf;
}

export function encodeKeyEvent(codeHash: number, down: boolean): ArrayBuffer {
  const buf = new ArrayBuffer(6);
  const view = new DataView(buf);
  view.setUint8(0, PacketType.KeyEvent);
  view.setUint32(1, codeHash >>> 0, true);
  view.setUint8(5, down ? 1 : 0);
  return buf;
}

export function encodeLatencyPing(tsMs: number): ArrayBuffer {
  const buf = new ArrayBuffer(9);
  const view = new DataView(buf);
  view.setUint8(0, PacketType.LatencyPing);
  view.setFloat64(1, tsMs, true);
  return buf;
}

export async function sha256Hex(input: string): Promise<string> {
  const data = new TextEncoder().encode(input);
  const hash = await crypto.subtle.digest('SHA-256', data);
  return Array.from(new Uint8Array(hash))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}
