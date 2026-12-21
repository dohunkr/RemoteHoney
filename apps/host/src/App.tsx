import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { check as checkUpdate } from '@tauri-apps/plugin-updater';

const DEFAULT_SIGNALING_URL = 'wss://remote-honey-signaling.dohunkr.workers.dev';
const WEB_CLIENT_BASE = 'https://remote-honey-web.dohunkr.workers.dev';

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
  const [roomId, setRoomId] = useState('my-pc');
  const [password, setPassword] = useState('');
  const [codec, setCodec] = useState<'h264' | 'hevc' | 'av1'>('h264');
  const [resolution, setResolution] = useState<'native' | '1080p'>('1080p');
  const [fps, setFps] = useState(60);
  const [bitrateKbps, setBitrateKbps] = useState(25000);
  const [updateStatus, setUpdateStatus] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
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
          setRoomId(saved.room_id);
          setPassword(saved.password);
          setCodec(saved.codec);
          setResolution(saved.width === 1920 && saved.height === 1080 ? '1080p' : 'native');
          setFps(saved.fps);
          setBitrateKbps(saved.bitrate_kbps);
        }
      } catch {
        // Ignore outside Tauri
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

  const handleCopyLink = async () => {
    const url = `${WEB_CLIENT_BASE}/?room=${encodeURIComponent(roomId.trim() || 'my-pc')}`;
    await navigator.clipboard.writeText(url);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  const handleSaveAndConnect = async () => {
    setMessage(null);
    if (!password.trim()) {
      setMessage('계정 비밀번호를 입력하세요.');
      return;
    }
    try {
      if (status.running) {
        await invoke('stop_host');
      }
      await invoke('start_host', {
        req: {
          signaling_url: DEFAULT_SIGNALING_URL,
          room_id: roomId.trim() || 'my-pc',
          password,
          width: resolution === '1080p' ? 1920 : 0,
          height: resolution === '1080p' ? 1080 : 0,
          fps,
          bitrate_kbps: bitrateKbps,
          codec,
        },
      });
      setMessage('저장 완료! 이제 PC가 켜질 때마다 자동으로 접속 대기합니다.');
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
            <label>계정 ID (내 PC 이름)</label>
            <input
              value={roomId}
              onChange={(e) => setRoomId(e.target.value)}
              placeholder="my-pc"
            />
          </div>
          <div className="field">
            <label>계정 비밀번호</label>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="크롬북에서 로그인할 비밀번호"
            />
          </div>
          <button type="button" className="btn" onClick={handleCopyLink}>
            {copied ? '접속 링크 복사됨 ✓' : '크롬북 접속 링크 복사'}
          </button>
        </section>

        <section className="card">
          <div className="field">
            <label>해상도</label>
            <select
              value={resolution}
              onChange={(e) => setResolution(e.target.value as 'native' | '1080p')}
            >
              <option value="1080p">1920x1080 (게임 60+ FPS 안정화 권장)</option>
              <option value="native">모니터 네이티브 (2560x1440)</option>
            </select>
          </div>
          <div className="field">
            <label>하드웨어 인코더 (NVENC)</label>
            <select
              value={codec}
              onChange={(e) => setCodec(e.target.value as 'h264' | 'hevc' | 'av1')}
            >
              <option value="h264">H.264 (초저지연 기본값)</option>
              <option value="hevc">HEVC / H.265 (고화질)</option>
              <option value="av1">AV1 (RTX 4060 Ti 지원)</option>
            </select>
          </div>
          <div className="field">
            <label>목표 FPS</label>
            <select
              value={fps}
              onChange={(e) => setFps(Number(e.target.value))}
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
            />
          </div>
        </section>

        <section className="card full">
          <div className="meta">
            <div>감지된 GPU: {status.gpu_adapter}</div>
            <div>시작 프로그램 자동 실행 및 트레이 백그라운드 대기가 기본 활성화되어 있습니다.</div>
          </div>
          <div className="actions">
            <button className="btn btn-primary" onClick={handleSaveAndConnect}>
              {status.running ? '설정 저장 및 재연결' : '계정 저장 및 온라인 대기'}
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
