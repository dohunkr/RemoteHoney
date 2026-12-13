import { useEffect, useRef, useState } from 'react';
import { LowLatencyAudioPipeline } from './lib/audioPipeline';
import { FpsInputController } from './lib/inputCapture';
import { LowLatencyVideoPipeline, type VideoStats } from './lib/videoPipeline';
import { RemoteHoneyPeer } from './lib/webrtcClient';

const DEFAULT_SIGNALING_URL =
  import.meta.env.VITE_SIGNALING_URL ?? 'wss://remote-honey-signaling.dohunkr.workers.dev';

export default function App() {
  const [signalingUrl, setSignalingUrl] = useState(DEFAULT_SIGNALING_URL);
  const [roomId, setRoomId] = useState('my-pc');
  const [password, setPassword] = useState('');
  const [connected, setConnected] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [status, setStatus] = useState('대기 중');
  const [error, setError] = useState<string | null>(null);
  const [pointerLocked, setPointerLocked] = useState(false);
  const [rttMs, setRttMs] = useState<number | null>(null);
  const [stats, setStats] = useState<VideoStats>({ fps: 0, decodeMs: 0, width: 1920, height: 1080 });

  const stageRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const peerRef = useRef<RemoteHoneyPeer | null>(null);
  const pipelineRef = useRef<LowLatencyVideoPipeline | null>(null);
  const audioRef = useRef<LowLatencyAudioPipeline | null>(null);
  const inputRef = useRef<FpsInputController | null>(null);

  useEffect(() => {
    return () => {
      inputRef.current?.destroy();
      pipelineRef.current?.destroy();
      audioRef.current?.destroy();
      peerRef.current?.disconnect();
    };
  }, []);

  const handleConnect = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    setConnecting(true);
    setConnected(true);

    // Wait one frame for stage/canvas mount
    requestAnimationFrame(async () => {
      if (!canvasRef.current || !stageRef.current) return;

      const pipeline = new LowLatencyVideoPipeline(canvasRef.current, setStats);
      pipelineRef.current = pipeline;

      const audio = new LowLatencyAudioPipeline();
      audioRef.current = audio;
      await audio.init();

      const peer = new RemoteHoneyPeer({
        signalingUrl,
        roomId,
        password,
        onConfig: (cfg) => {
          pipeline.configure(cfg.codec, cfg.width, cfg.height);
        },
        onVideoPacket: (buf) => {
          pipeline.pushPacket(buf);
        },
        onAudioPacket: (buf) => {
          audio.pushPacket(buf);
        },
        onRttMs: setRttMs,
        onStatus: (s) => {
          setStatus(s);
          if (s === 'P2P 연결됨') setConnecting(false);
        },
        onError: (msg) => {
          setError(msg);
          setConnecting(false);
        },
      });
      peerRef.current = peer;

      const input = new FpsInputController({
        target: stageRef.current,
        sendPacket: (buf) => peer.sendInput(buf),
        onLockChange: setPointerLocked,
      });
      inputRef.current = input;

      await peer.connect();
    });
  };

  const handleDisconnect = () => {
    inputRef.current?.destroy();
    inputRef.current = null;
    pipelineRef.current?.destroy();
    pipelineRef.current = null;
    audioRef.current?.destroy();
    audioRef.current = null;
    peerRef.current?.disconnect();
    peerRef.current = null;
    setConnected(false);
    setConnecting(false);
    setPointerLocked(false);
    setStatus('대기 중');
  };

  if (!connected) {
    return (
      <main className="login-shell">
        <form className="login-card" onSubmit={handleConnect}>
          <div className="brand">
            <div className="brand-badge">RH</div>
            <h1>RemoteHoney</h1>
          </div>
          <p className="subtitle">
            Chromebook 초저지연 게임 스트리밍 · WebCodecs + P2P
          </p>

          <div className="field">
            <label htmlFor="signaling">시그널링 서버 (Cloudflare Worker)</label>
            <input
              id="signaling"
              value={signalingUrl}
              onChange={(e) => setSignalingUrl(e.target.value)}
              placeholder="wss://remote-honey-signaling.xxx.workers.dev"
              required
            />
          </div>

          <div className="field">
            <label htmlFor="roomId">호스트 Room ID</label>
            <input
              id="roomId"
              value={roomId}
              onChange={(e) => setRoomId(e.target.value)}
              required
            />
          </div>

          <div className="field">
            <label htmlFor="password">접속 비밀번호</label>
            <input
              id="password"
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="호스트 PC에 설정한 비밀번호"
              required
            />
          </div>

          <button className="btn-primary" type="submit" disabled={connecting}>
            {connecting ? '연결 중...' : '호스트 접속하기'}
          </button>

          {error && <div className="error-box">{error}</div>}
        </form>
      </main>
    );
  }

  return (
    <div
      ref={stageRef}
      className={`stream-stage ${pointerLocked ? 'locked' : ''}`}
      onClick={() => {
        void audioRef.current?.resume();
        if (!pointerLocked) void inputRef.current?.enterFpsMode();
      }}
    >
      <canvas ref={canvasRef} className="stream-canvas" />

      <div className="hud-bar" onClick={(e) => e.stopPropagation()}>
        <span className={`dot ${status === 'P2P 연결됨' ? 'ok' : 'warn'}`} />
        <span>{status}</span>
        <span>· {stats.fps} FPS</span>
        <span>· Decode {stats.decodeMs}ms</span>
        {rttMs !== null && <span>· RTT {rttMs}ms</span>}
        <button
          type="button"
          className="hud-btn"
          onClick={() => void inputRef.current?.enterFpsMode()}
        >
          {pointerLocked ? 'FPS 락 활성 (Ctrl+Shift+M 해제)' : 'FPS 마우스 락 진입'}
        </button>
        <button type="button" className="hud-btn" onClick={handleDisconnect}>
          연결 종료
        </button>
      </div>

      {!pointerLocked && (
        <div className="lock-banner">
          화면을 클릭하면 전체화면 + FPS 마우스 잠금(커서 숨김)으로 전환됩니다.
        </div>
      )}
    </div>
  );
}
