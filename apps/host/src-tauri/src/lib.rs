mod audio;
mod capture;
mod gpu;
mod input;
mod rtc;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, State, WindowEvent,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tokio::sync::{mpsc, watch, Mutex};
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartHostRequest {
    pub signaling_url: String,
    pub room_id: String,
    pub password: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub codec: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStatus {
    pub running: bool,
    pub room_id: String,
    pub signaling_state: String,
    pub gpu_adapter: String,
}

struct SharedHostState {
    running: bool,
    room_id: String,
    signaling_state: String,
    gpu_adapter: String,
    config_path: Option<PathBuf>,
    stop_tx: Option<watch::Sender<bool>>,
}

#[derive(Clone)]
struct AppState(Arc<Mutex<SharedHostState>>);

#[derive(Serialize)]
struct RegisterHostPayload<'a> {
    #[serde(rename = "type")]
    msg_type: &'static str,
    #[serde(rename = "roomId")]
    room_id: &'a str,
    #[serde(rename = "passwordHash")]
    password_hash: &'a str,
    config: StreamConfigPayload<'a>,
}

#[derive(Serialize)]
struct StreamConfigPayload<'a> {
    width: u32,
    height: u32,
    fps: u32,
    #[serde(rename = "bitrateKbps")]
    bitrate_kbps: u32,
    codec: &'a str,
}

#[derive(Deserialize)]
struct IncomingSignaling {
    #[serde(rename = "type")]
    msg_type: String,
    sdp: Option<String>,
    candidate: Option<String>,
    #[serde(rename = "sdpMid")]
    sdp_mid: Option<String>,
    #[serde(rename = "sdpMLineIndex")]
    sdp_mline_index: Option<u16>,
}

fn sha256_room_password(room_id: &str, password: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{room_id}:{password}").as_bytes());
    hex::encode(hasher.finalize())
}

fn save_saved_config(path: &Option<PathBuf>, req: &StartHostRequest) {
    if let Some(p) = path {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(req) {
            let _ = std::fs::write(p, json);
        }
    }
}

fn load_saved_config(path: &Option<PathBuf>) -> Option<StartHostRequest> {
    let p = path.as_ref()?;
    let raw = std::fs::read_to_string(p).ok()?;
    serde_json::from_str(&raw).ok()
}

#[tauri::command]
async fn get_host_status(state: State<'_, AppState>) -> Result<HostStatus, String> {
    let guard = state.0.lock().await;
    Ok(HostStatus {
        running: guard.running,
        room_id: guard.room_id.clone(),
        signaling_state: guard.signaling_state.clone(),
        gpu_adapter: guard.gpu_adapter.clone(),
    })
}

#[tauri::command]
async fn get_saved_config(state: State<'_, AppState>) -> Result<Option<StartHostRequest>, String> {
    let guard = state.0.lock().await;
    Ok(load_saved_config(&guard.config_path))
}

#[tauri::command]
async fn start_host(state: State<'_, AppState>, req: StartHostRequest) -> Result<(), String> {
    start_host_internal(state.0.clone(), req).await
}

async fn start_host_internal(
    shared: Arc<Mutex<SharedHostState>>,
    mut req: StartHostRequest,
) -> Result<(), String> {
    let mut guard = shared.lock().await;
    if guard.running {
        return Err("Host is already running".to_string());
    }

    if req.width == 0 || req.height == 0 {
        let (nw, nh) = capture::detect_primary_resolution();
        req.width = nw;
        req.height = nh;
    }

    save_saved_config(&guard.config_path, &req);

    let (stop_tx, mut stop_rx) = watch::channel(false);
    guard.running = true;
    guard.room_id = req.room_id.clone();
    guard.signaling_state = "Connecting to Signaling...".to_string();
    guard.stop_tx = Some(stop_tx);
    drop(guard);

    tauri::async_runtime::spawn(async move {
        let base = req.signaling_url.trim_end_matches('/');
        let room = req.room_id.trim();
        let ws_url = format!("{base}/ws/{room}");
        let password_hash = sha256_room_password(room, &req.password);

        let mut active_session: Option<Arc<rtc::RtcHostSession>> = None;
        let mut media_stop_tx: Option<watch::Sender<bool>> = None;

        // Auto-reconnect loop: survives Windows boot before network is ready, sleep/wake, and idle WS drops
        loop {
            if *stop_rx.borrow() {
                break;
            }

            {
                let mut g = shared.lock().await;
                g.signaling_state = "Connecting to Signaling...".to_string();
            }

            let ws_res = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                connect_async(&ws_url),
            )
            .await;

            match ws_res {
                Ok(Ok((ws_stream, _))) => {
                    let (mut write, mut read) = ws_stream.split();
                    let payload = RegisterHostPayload {
                        msg_type: "register_host",
                        room_id: room,
                        password_hash: &password_hash,
                        config: StreamConfigPayload {
                            width: req.width,
                            height: req.height,
                            fps: req.fps,
                            bitrate_kbps: req.bitrate_kbps,
                            codec: &req.codec,
                        },
                    };
                    if let Ok(json) = serde_json::to_string(&payload) {
                        let _ = write.send(Message::Text(json.into())).await;
                    }

                    {
                        let mut g = shared.lock().await;
                        g.signaling_state = if active_session.is_some() {
                            "Streaming (P2P Connected)".to_string()
                        } else {
                            "Online (Waiting for Chromebook)".to_string()
                        };
                    }

                    let (ws_out_tx, mut ws_out_rx) = mpsc::unbounded_channel::<String>();
                    let mut ping_interval = tokio::time::interval(std::time::Duration::from_secs(20));
                    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

                    loop {
                        tokio::select! {
                            _ = stop_rx.changed() => {
                                if *stop_rx.borrow() {
                                    let _ = write.close().await;
                                    break;
                                }
                            }
                            _ = ping_interval.tick() => {
                                let ping = serde_json::json!({
                                    "type": "ping",
                                    "ts": 0
                                });
                                if write.send(Message::Text(ping.to_string().into())).await.is_err() {
                                    break;
                                }
                            }
                            Some(out_json) = ws_out_rx.recv() => {
                                if write.send(Message::Text(out_json.into())).await.is_err() {
                                    break;
                                }
                            }
                            msg = read.next() => {
                                match msg {
                                    Some(Ok(Message::Text(text))) => {
                                        let Ok(parsed) = serde_json::from_str::<IncomingSignaling>(&text) else {
                                            continue;
                                        };
                                        match parsed.msg_type.as_str() {
                                            "peer_ready" => {
                                                if let Some(tx) = media_stop_tx.take() {
                                                    let _ = tx.send(true);
                                                }
                                                if let Some(prev) = active_session.take() {
                                                    prev.close().await;
                                                }

                                                match rtc::RtcHostSession::create(&req.signaling_url, ws_out_tx.clone()).await {
                                                    Ok((session, _offer_sdp)) => {
                                                        let (m_tx, m_rx) = watch::channel(false);
                                                        let rt = tokio::runtime::Handle::current();

                                                        let congested = Arc::new(std::sync::atomic::AtomicBool::new(false));
                                                        let (frame_tx, mut frame_rx) = mpsc::unbounded_channel::<capture::EncodedFrame>();
                                                        let s_vid = session.clone();
                                                        let cong_sender = congested.clone();
                                                        rt.spawn(async move {
                                                            loop {
                                                                match tokio::time::timeout(
                                                                    std::time::Duration::from_millis(5),
                                                                    frame_rx.recv(),
                                                                )
                                                                .await
                                                                {
                                                                    Ok(Some(frame)) => {
                                                                        s_vid.send_video_frame(&frame).await;
                                                                    }
                                                                    Ok(None) => break,
                                                                    Err(_) => {}
                                                                }
                                                                cong_sender.store(
                                                                    s_vid.is_video_congested().await,
                                                                    std::sync::atomic::Ordering::Relaxed,
                                                                );
                                                            }
                                                        });

                                                        capture::run_capture_loop(
                                                            req.codec.clone(),
                                                            req.width,
                                                            req.height,
                                                            req.fps,
                                                            req.bitrate_kbps,
                                                            congested,
                                                            m_rx.clone(),
                                                            move |frame| {
                                                                let _ = frame_tx.send(frame);
                                                            },
                                                        );

                                                        let s_aud = session.clone();
                                                        audio::run_audio_loop(m_rx, move |pcm| {
                                                            let s = s_aud.clone();
                                                            let owned = pcm.to_vec();
                                                            rt.spawn(async move {
                                                                s.send_audio_pcm(&owned).await;
                                                            });
                                                        });

                                                        media_stop_tx = Some(m_tx);
                                                        active_session = Some(session);

                                                        let mut g = shared.lock().await;
                                                        g.signaling_state = "Streaming (P2P Connected)".to_string();
                                                    }
                                                    Err(e) => {
                                                        let mut g = shared.lock().await;
                                                        g.signaling_state = format!("WebRTC Error: {e}");
                                                    }
                                                }
                                            }
                                            "sdp_answer" => {
                                                if let (Some(sess), Some(sdp)) = (&active_session, parsed.sdp) {
                                                    if let Err(e) = sess.apply_answer(sdp).await {
                                                        let mut g = shared.lock().await;
                                                        g.signaling_state = format!("Answer Error: {e}");
                                                    }
                                                }
                                            }
                                            "ice_candidate" => {
                                                if let (Some(sess), Some(cand)) = (&active_session, parsed.candidate) {
                                                    if let Err(e) = sess.add_ice(cand, parsed.sdp_mid, parsed.sdp_mline_index).await {
                                                        eprintln!("[WebRTC] add_ice err: {e}");
                                                    }
                                                }
                                            }
                                            "peer_disconnected" => {
                                                // Client closes signaling WS once P2P is established; keep active_session alive.
                                                let mut g = shared.lock().await;
                                                if active_session.is_none() {
                                                    g.signaling_state = "Online (Waiting for Chromebook)".to_string();
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                Ok(Err(err)) => {
                    let mut g = shared.lock().await;
                    g.signaling_state = format!("Reconnecting... ({err})");
                }
                Err(_) => {
                    let mut g = shared.lock().await;
                    g.signaling_state = "Reconnecting... (Timeout)".to_string();
                }
            }

            if *stop_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        break;
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_secs(3)) => {}
            }
        }

        if let Some(tx) = media_stop_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(prev) = active_session.take() {
            prev.close().await;
        }

        let mut g = shared.lock().await;
        g.running = false;
        g.signaling_state = "Idle".to_string();
        g.stop_tx = None;
    });

    Ok(())
}

#[tauri::command]
async fn stop_host(state: State<'_, AppState>) -> Result<(), String> {
    let mut guard = state.0.lock().await;
    if let Some(tx) = guard.stop_tx.take() {
        let _ = tx.send(true);
    }
    guard.running = false;
    guard.signaling_state = "Idle".to_string();
    Ok(())
}

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let gpu_adapter = gpu::detect_primary_gpu();
    let start_minimized = std::env::args().any(|a| a == "--minimized");

    let shared_inner = Arc::new(Mutex::new(SharedHostState {
        running: false,
        room_id: "my-pc".to_string(),
        signaling_state: "Idle".to_string(),
        gpu_adapter,
        config_path: None,
        stop_tx: None,
    }));

    let app_state = AppState(shared_inner.clone());

    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_state)
        .setup(move |app| {
            let config_path = app
                .path()
                .app_config_dir()
                .ok()
                .map(|d| d.join("host-config.json"));

            {
                let mut g = shared_inner.blocking_lock();
                g.config_path = config_path.clone();
            }

            if start_minimized {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.hide();
                }
            }

            // Always register Windows autostart (--minimized) automatically
            let _ = app.autolaunch().enable();

            // Auto-start host stream if saved config exists
            if let Some(saved) = load_saved_config(&config_path) {
                let s = shared_inner.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = start_host_internal(s, saved).await;
                });
            }

            // System Tray setup
            let show_item = MenuItem::with_id(app, "show", "열기 (Show)", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "종료 (Quit)", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("RemoteHoney Host")
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            tray_builder.build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Keep running in background system tray instead of exiting
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_host_status,
            get_saved_config,
            start_host,
            stop_host
        ])
        .run(tauri::generate_context!())
        .expect("error while running RemoteHoney Host");
}
