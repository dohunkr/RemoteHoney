import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { disable as disableAutostart, enable as enableAutostart, isEnabled as isAutostartEnabled } from '@tauri-apps/plugin-autostart';
import { check as checkUpdate } from '@tauri-apps/plugin-updater';

interface HostStatus {
  running: boolean;
  room_id: string;
  signaling_state: string;
  gpu_adapter: string;
}

interface SavedConfig {
  signaling_url: string;
  room_id: string;
  password: string;
  width: number;
  height: number;
  fps: number;
  bitrate_kbps: number;
  codec: 'h264' | 'hevc' | 'av1';
}

export default function App() {
  const [signalingUrl, setSignalingUrl] = useState('wss://remote-honey-signaling.dohunkr.workers.dev');
  const [roomId, setRoomId] = useState('my-pc');
  const [password, setPassword] = useState('');
  const [codec, setCodec] = useState<'h264' | 'hevc' | 'av1'>('h264');
  const [fps, setFps] = useState(120);
  const [bitrateKbps, setBitrateKbps] = useState(25000);
  const [autostart, setAutostart] = useState(false);
  const [updateStatus, setUpdateStatus] = useState<string | null>(null);
  const [status, setStatus] = useState<HostStatus>({
    running: false,
    room_id: 'my-pc',
    signaling_state: 'Idle',
    gpu_adapter: 'Detecting...',
  });
  const [message, setMessage] = useState<string | null>(null);

  useEffect(() => {
    const init = async () => {
      try {
        const saved = await invoke<SavedConfig | null>('get_saved_config');
        if (saved) {
          setSignalingUrl(saved.signaling_url);
          setRoomId(saved.room_id);
          setPassword(saved.password);
          setCodec(saved.codec);
          setFps(saved.fps);
          setBitrateKbps(saved.bitrate_kbps);
        }
        setAutostart(await isAutostartEnabled());
      } catch {
        // Ignore when previewed outside Tauri
      }
    };
    void init();

    const poll = async () => {
      try {
        setStatus(await invoke<HostStatus>('get_host_status'));
      } catch {
        // Ignore
      }
    };
    void poll();
    const id = window.setInterval(poll, 1500);
    return () => window.clearInterval(id);
  }, []);

  const handleToggleAutostart = async () => {
    try {
      if (autostart) {
        await disableAutostart();
        setAutostart(false);
      } else {
        await enableAutostart();
        setAutostart(true);
      }
    } catch (err) {
      setMessage(`자동 시작 설정 실패: ${String(err)}`);
    }
  };

  const handleCheckUpdate = async () => {
    setUpdateStatus('업데이트 확인 중...');
    try {
      const update = await checkUpdate();
      if (update) {
        setUpdateStatus(`새 버전 v${update.version} 다운로드 및 설치 중...`);
        await update.downloadAndInstall();
        setUpdateStatus('설치 완료! 앱을 재시작하면 적용됩니다.');
      } else {
        setUpdateStatus('최신 버전입니다.');
      }
    } catch (err) {
      setUpdateStatus(`업데이트 확인 실패: ${String(err)}`);
    }
  };

  const handleStart = async () => {
    setMessage(null);
    if (!password.trim()) {
      setMessage('접속 비밀번호를 입력하세요.');
      return;
    }
    try {
      await invoke('start_host', {
        req: {
          signaling_url: signalingUrl,
          room_id: roomId,
          password,
          width: 1920,
          height: 1080,
          fps,
          bitrate_kbps: bitrateKbps,
          codec,
        },
      });
      setMessage('호스트 스트리밍 서버가 시작되었습니다.');
    } catch (err) {
      setMessage(String(err));
    }
  };

  const handleStop = async () => {
    try {
      await invoke('stop_host');
      setMessage('호스트가 중지되었습니다.');
    } catch (err) {
      setMessage(String(err));
    }
  };

  return (
    <div className="host-shell">
      <header className="header">
        <h1>RemoteHoney Host</h1>
        <div className="pill">
          <span className={`pill-dot ${status.running ? 'active' : ''}`} />
          <span>{status.signaling_state}</span>
        </div>
      </header>

      <div className="grid">
        <section className="card">
          <div className="field">
            <label>시그널링 서버 URL</label>
            <input
              value={signalingUrl}
              onChange={(e) => setSignalingUrl(e.target.value)}
              disabled={status.running}
            />
          </div>
          <div className="field">
            <label>Room ID</label>
            <input
              value={roomId}
              onChange={(e) => setRoomId(e.target.value)}
              disabled={status.running}
            />
          </div>
          <div className="field">
            <label>접속 비밀번호</label>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="클라이언트 접속 시 검증용"
              disabled={status.running}
            />
          </div>
        </section>

        <section className="card">
          <div className="field">
            <label>하드웨어 인코더 (DXGI + Media Foundation)</label>
            <select
              value={codec}
              onChange={(e) => setCodec(e.target.value as 'h264' | 'hevc' | 'av1')}
              disabled={status.running}
            >
              <option value="h264">H.264 (호환성 최상)</option>
              <option value="hevc">HEVC / H.265 (고화질)</option>
              <option value="av1">AV1 (RTX 4060 Ti 지원)</option>
            </select>
          </div>
          <div className="field">
            <label>목표 FPS</label>
            <select
              value={fps}
              onChange={(e) => setFps(Number(e.target.value))}
              disabled={status.running}
            >
              <option value={60}>60 FPS</option>
              <option value={120}>120 FPS</option>
              <option value={144}>144 FPS</option>
            </select>
          </div>
          <div className="field">
            <label>비트레이트 (kbps)</label>
            <input
              type="number"
              min={2000}
              max={100000}
              step={1000}
              value={bitrateKbps}
              onChange={(e) => setBitrateKbps(Number(e.target.value))}
              disabled={status.running}
            />
          </div>
        </section>

        <section className="card full">
          <div className="meta">
            <div>감지된 GPU: {status.gpu_adapter}</div>
            <div>입력 엔진: Windows SendInput (상대 델타 MOUSEEVENTF_MOVE 전용)</div>
            <div>창을 닫아도 시스템 트레이에서 백그라운드로 계속 실행됩니다.</div>
          </div>
          <div className="actions">
            {!status.running ? (
              <button className="btn btn-primary" onClick={handleStart}>
                호스트 시작
              </button>
            ) : (
              <button className="btn btn-danger" onClick={handleStop}>
                호스트 중지
              </button>
            )}
            <button className="btn" onClick={handleToggleAutostart}>
              {autostart ? '시작 프로그램 등록됨 ✓' : '시작 프로그램 등록'}
            </button>
            <button className="btn" onClick={handleCheckUpdate}>
              업데이트 확인
            </button>
          </div>
          {message && <p className="meta">{message}</p>}
          {updateStatus && <p className="meta">{updateStatus}</p>}
        </section>
      </div>
    </div>
  );
}
