import {
  encodeLatencyPing,
  PacketType,
  sha256Hex,
  type SignalingClientMessage,
  type SignalingServerMessage,
  type StreamConfig,
} from '@remote-honey/protocol';

export interface ConnectOptions {
  signalingUrl: string;
  roomId: string;
  password: string;
  onConfig: (config: StreamConfig) => void;
  onVideoPacket: (buf: ArrayBuffer) => void;
  onAudioPacket: (buf: ArrayBuffer) => void;
  onRttMs: (rttMs: number) => void;
  onStatus: (status: string) => void;
  onError: (msg: string) => void;
}

export class RemoteHoneyPeer {
  private ws: WebSocket | null = null;
  private pc: RTCPeerConnection | null = null;
  private inputChannel: RTCDataChannel | null = null;
  private mouseChannel: RTCDataChannel | null = null;
  private pingTimer: number | null = null;
  private remoteDescSet = false;
  private pendingIce: RTCIceCandidateInit[] = [];
  private sigChain: Promise<void> = Promise.resolve();
  private opts: ConnectOptions;

  constructor(opts: ConnectOptions) {
    this.opts = opts;
  }

  async connect(): Promise<void> {
    const passwordHash = await sha256Hex(`${this.opts.roomId}:${this.opts.password}`);
    const base = this.opts.signalingUrl.replace(/\/+$/, '');
    const wsUrl = `${base}/ws/${encodeURIComponent(this.opts.roomId)}`;

    this.opts.onStatus('시그널링 서버 연결 중...');
    const ws = new WebSocket(wsUrl);
    this.ws = ws;

    ws.onopen = () => {
      this.opts.onStatus('인증 확인 중...');
      const joinMsg: SignalingClientMessage = {
        type: 'join_client',
        roomId: this.opts.roomId,
        passwordHash,
      };
      ws.send(JSON.stringify(joinMsg));
    };

    ws.onmessage = (event) => {
      this.sigChain = this.sigChain.then(async () => {
        const msg = JSON.parse(String(event.data)) as SignalingServerMessage;
        if (msg.type === 'error') {
          this.opts.onError(`${msg.code}: ${msg.message}`);
          this.disconnect();
          return;
        }

        if (msg.type === 'client_joined') {
          this.opts.onConfig(msg.config);
          this.opts.onStatus('P2P 연결 협상 중...');
          await this.setupPeerConnection();
          return;
        }

        if (msg.type === 'sdp_offer' && this.pc) {
          await this.pc.setRemoteDescription({ type: 'offer', sdp: msg.sdp });
          this.remoteDescSet = true;
          for (const cand of this.pendingIce) {
            await this.pc.addIceCandidate(cand);
          }
          this.pendingIce = [];
          const answer = await this.pc.createAnswer();
          await this.pc.setLocalDescription(answer);
          this.sendSignaling({ type: 'sdp_answer', sdp: answer.sdp ?? '' });
          return;
        }

        if (msg.type === 'ice_candidate' && this.pc) {
          const cand: RTCIceCandidateInit = {
            candidate: msg.candidate,
            sdpMid: msg.sdpMid || undefined,
            sdpMLineIndex: msg.sdpMLineIndex ?? undefined,
          };
          if (!this.remoteDescSet) {
            this.pendingIce.push(cand);
          } else {
            await this.pc.addIceCandidate(cand);
          }
          return;
        }

        if (msg.type === 'peer_disconnected') {
          this.opts.onError('호스트 연결이 종료되었습니다.');
        }
      });
    };

    ws.onerror = () => {
      this.opts.onError('시그널링 서버에 연결할 수 없습니다.');
    };
  }

  private async setupPeerConnection(): Promise<void> {
    let iceServers: RTCIceServer[] = [
      { urls: 'stun:stun.cloudflare.com:3478' },
      { urls: 'stun:stun.l.google.com:19302' },
    ];
    try {
      const httpBase = this.opts.signalingUrl
        .replace(/\/+$/, '')
        .replace(/^wss:/, 'https:')
        .replace(/^ws:/, 'http:');
      const res = await fetch(`${httpBase}/ice-servers`, {
        signal: AbortSignal.timeout(2000),
      });
      if (res.ok) {
        const data = (await res.json()) as { iceServers?: RTCIceServer[] };
        if (Array.isArray(data.iceServers) && data.iceServers.length > 0) {
          iceServers = data.iceServers;
        }
      }
    } catch {
      // Fallback to STUN
    }

    const pc = new RTCPeerConnection({ iceServers });
    this.pc = pc;

    pc.onicecandidate = (e) => {
      if (e.candidate && e.candidate.candidate) {
        this.sendSignaling({
          type: 'ice_candidate',
          candidate: e.candidate.candidate,
          sdpMid: e.candidate.sdpMid,
          sdpMLineIndex: e.candidate.sdpMLineIndex,
        });
      }
    };

    pc.onconnectionstatechange = () => {
      if (pc.connectionState === 'connected') {
        this.opts.onStatus('P2P 연결됨');
        // Close signaling socket once P2P is established to save Worker/DO quota
        this.ws?.close(1000, 'P2P established');
        this.ws = null;
      } else if (pc.connectionState === 'failed') {
        this.opts.onError(
          `P2P 연결 실패 (ice: ${pc.iceConnectionState}, conn: ${pc.connectionState})`
        );
      }
    };

    pc.ondatachannel = (e) => {
      const ch = e.channel;
      ch.binaryType = 'arraybuffer';

      if (ch.label === 'video') {
        ch.onmessage = (ev) => {
          if (ev.data instanceof ArrayBuffer) {
            this.opts.onVideoPacket(ev.data);
          }
        };
      } else if (ch.label === 'audio') {
        ch.onmessage = (ev) => {
          if (ev.data instanceof ArrayBuffer) {
            this.opts.onAudioPacket(ev.data);
          }
        };
      } else if (ch.label === 'mouse') {
        this.mouseChannel = ch;
      } else if (ch.label === 'input') {
        this.inputChannel = ch;
        ch.onopen = () => {
          this.startLatencyPing();
        };
        ch.onmessage = (ev) => {
          if (ev.data instanceof ArrayBuffer && ev.data.byteLength >= 9) {
            const view = new DataView(ev.data);
            if (view.getUint8(0) === PacketType.LatencyPong) {
              const sentTs = view.getFloat64(1, true);
              this.opts.onRttMs(Math.round(performance.now() - sentTs));
            }
          }
        };
      }
    };
  }

  sendInput(buf: ArrayBuffer): void {
    if (this.inputChannel?.readyState === 'open') {
      this.inputChannel.send(buf);
    }
  }

  sendMouse(buf: ArrayBuffer): void {
    if (this.mouseChannel?.readyState === 'open') {
      this.mouseChannel.send(buf);
    } else if (this.inputChannel?.readyState === 'open') {
      this.inputChannel.send(buf);
    }
  }

  private startLatencyPing(): void {
    if (this.pingTimer !== null) window.clearInterval(this.pingTimer);
    this.pingTimer = window.setInterval(() => {
      this.sendInput(encodeLatencyPing(performance.now()));
    }, 1000);
  }

  private sendSignaling(msg: SignalingClientMessage): void {
    if (this.ws?.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(msg));
    }
  }

  disconnect(): void {
    if (this.pingTimer !== null) {
      window.clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
    this.inputChannel?.close();
    this.inputChannel = null;
    this.mouseChannel?.close();
    this.mouseChannel = null;
    this.pc?.close();
    this.pc = null;
    this.remoteDescSet = false;
    this.pendingIce = [];
    this.ws?.close();
    this.ws = null;
  }
}
