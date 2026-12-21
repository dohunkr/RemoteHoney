import { useEffect, useRef, useState } from 'react';
import { LowLatencyAudioPipeline } from './lib/audioPipeline';
import { FpsInputController } from './lib/inputCapture';
import { LowLatencyVideoPipeline, type VideoStats } from './lib/videoPipeline';
import { RemoteHoneyPeer } from './lib/webrtcClient';

const SIGNALING_URL =
  import.meta.env.VITE_SIGNALING_URL ?? 'wss://remote-honey-signaling.dohunkr.workers.dev';

function getInitialRoomId(): string {
  const params = new URLSearchParams(window.location.search);
  const fromQuery = params.get('room')?.trim();
  if (fromQuery) return fromQuery;
  return localStorage.getItem('rh_room_id') || 'my-pc';
}

export default function App() {
  const [roomId, setRoomId] = useState(getInitialRoomId);
  const [password, setPassword] = useState(() => localStorage.getItem('rh_password') || '');
  const [loggedIn, setLoggedIn] = useState(() => Boolean(localStorage.getItem('rh_password')));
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

  const cleanupSession = () => {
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

  const connectToPc = async () => {
    setError(null);
    setConnecting(true);
    setConnected(true);
    localStorage.setItem('rh_room_id', roomId.trim());
    localStorage.setItem('rh_password', password);
    setLoggedIn(true);

    requestAnimationFrame(async () => {
      if (!canvasRef.current || !stageRef.current) return;

      const pipeline = new LowLatencyVideoPipeline(canvasRef.current, setStats);
      pipelineRef.current = pipeline;

      const audio = new LowLatencyAudioPipeline();
      audioRef.current = audio;
      await audio.init();

      const peer = new RemoteHoneyPeer({
        signalingUrl: SIGNALING_URL,
        roomId: roomId.trim(),
        password,
        onConfig: (cfg) => {
          void pipeline.configure(cfg.codec, cfg.width, cfg.height);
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
          cleanupSession();
          setError(msg);
        },
      });
      peerRef.current = peer;

      const input = new FpsInputController({
        target: stageRef.current,
        sendPacket: (buf) => peer.sendInput(buf),
        sendMousePacket: (buf) => peer.sendMouse(buf),
        onLockChange: setPointerLocked,
      });
      inputRef.current = input;

      await peer.connect();
    });
  };

  const handleLoginSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    await connectToPc();
  };

  const handleLogout = () => {
    localStorage.removeItem('rh_password');
    setPassword('');
    setLoggedIn(false);
    setError(null);
  };

  if (!connected && loggedIn) {
    return (
      <main className="login-shell">
        <div className="login-card">
          <div className="brand">
            <div className="brand-badge">RH</div>
            <h1>RemoteHoney</h1>
          </div>
          <p className="subtitle">내 PC에 바로 접속할 수 있습니다.</p>

          <div className="field">
            <label>등록된 내 PC</label>
            <div style={{ padding: '12px', borderRadius: 10, background: '#0d1018', border: '1px solid #232a3b' }}>
              <div style={{ fontWeight: 700, fontSize: 15 }}>{roomId}</div>
              <div style={{ fontSize: 12, color: '#8b95b0', marginTop: 4 }}>
                WebCodecs + P2P 초저지연 스트리밍
              </div>
            </div>
          </div>

          <button className="btn-primary" type="button" onClick={connectToPc} disabled={connecting}>
            {connecting ? '연결 중...' : '내 PC 바로 접속하기'}
          </button>

          <button
            type="button"
            className="hud-btn"
            style={{ width: '100%', marginTop: 10, padding: '9px' }}
            onClick={handleLogout}
          >
            다른 계정으로 로그인
          </button>

          {error && <div className="error-box">{error}</div>}
        </div>
      </main>
    );
  }

  if (!connected) {
    return (
      <main className="login-shell">
        <form className="login-card" onSubmit={handleLoginSubmit}>
          <div className="brand">
            <div className="brand-badge">RH</div>
            <h1>RemoteHoney</h1>
          </div>
          <p className="subtitle">
            계정 로그인 한 번으로 내 PC에 원클릭 접속
          </p>

          <div className="field">
            <label htmlFor="roomId">계정 ID (PC 이름)</label>
            <input
              id="roomId"
              value={roomId}
              onChange={(e) => setRoomId(e.target.value)}
              placeholder="예: my-pc"
              required
            />
          </div>

          <div className="field">
            <label htmlFor="password">계정 비밀번호</label>
            <input
              id="password"
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="호스트 PC에 설정한 비밀번호"
              autoFocus
              required
            />
          </div>

          <button className="btn-primary" type="submit" disabled={connecting}>
            {connecting ? '연결 중...' : '로그인 및 접속'}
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
        <button type="button" className="hud-btn" onClick={cleanupSession}>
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
