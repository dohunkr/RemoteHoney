use crate::capture::EncodedFrame;
use crate::input;
use bytes::Bytes;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;
use webrtc::api::setting_engine::SettingEngine;
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_init::RTCDataChannelInit;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;

const MAX_CHUNK_PAYLOAD: usize = 32 * 1024;

pub struct RtcHostSession {
    pub pc: Arc<RTCPeerConnection>,
    pub video_dc: Arc<RTCDataChannel>,
    pub audio_dc: Arc<RTCDataChannel>,
    frame_counter: AtomicU32,
}

#[derive(serde::Deserialize)]
struct IceServersResponse {
    #[serde(rename = "iceServers")]
    ice_servers: Vec<IceServerEntry>,
}

#[derive(serde::Deserialize)]
struct IceServerEntry {
    urls: serde_json::Value,
    username: Option<String>,
    credential: Option<String>,
}

async fn fetch_ice_servers(signaling_url: &str) -> Vec<RTCIceServer> {
    let fallback = vec![RTCIceServer {
        urls: vec![
            "stun:stun.cloudflare.com:3478".to_string(),
            "stun:stun.l.google.com:19302".to_string(),
        ],
        ..Default::default()
    }];
    let http_base = signaling_url
        .trim_end_matches('/')
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1);
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
    else {
        return fallback;
    };
    let Ok(resp) = client.get(format!("{http_base}/ice-servers")).send().await else {
        return fallback;
    };
    let Ok(parsed) = resp.json::<IceServersResponse>().await else {
        return fallback;
    };
    let mut out = Vec::new();
    for entry in parsed.ice_servers {
        let urls = match entry.urls {
            serde_json::Value::String(s) => vec![s],
            serde_json::Value::Array(arr) => arr
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        if !urls.is_empty() {
            out.push(RTCIceServer {
                urls,
                username: entry.username.unwrap_or_default(),
                credential: entry.credential.unwrap_or_default(),
                ..Default::default()
            });
        }
    }
    if out.is_empty() {
        fallback
    } else {
        out
    }
}

impl RtcHostSession {
    pub async fn create(
        signaling_url: &str,
        ice_out_tx: mpsc::UnboundedSender<String>,
    ) -> Result<(Arc<Self>, String), String> {
        let mut setting_engine = SettingEngine::default();
        setting_engine.set_include_loopback_candidate(true);
        let api = APIBuilder::new()
            .with_setting_engine(setting_engine)
            .build();
        let ice_servers = fetch_ice_servers(signaling_url).await;
        let config = RTCConfiguration {
            ice_servers,
            ..Default::default()
        };

        let pc = Arc::new(
            api.new_peer_connection(config)
                .await
                .map_err(|e| format!("new_peer_connection: {e}"))?,
        );

        // Video MUST be ordered/reliable for H.264/HEVC/AV1 P-frame reference integrity;
        // backpressure before encoding prevents latency buildup.
        let video_opts = RTCDataChannelInit {
            ordered: Some(true),
            ..Default::default()
        };
        let audio_opts = RTCDataChannelInit {
            ordered: Some(false),
            max_retransmits: Some(0),
            ..Default::default()
        };
        let mouse_opts = RTCDataChannelInit {
            ordered: Some(false),
            max_retransmits: Some(0),
            ..Default::default()
        };

        let video_dc = pc
            .create_data_channel("video", Some(video_opts))
            .await
            .map_err(|e| format!("create video dc: {e}"))?;
        let audio_dc = pc
            .create_data_channel("audio", Some(audio_opts))
            .await
            .map_err(|e| format!("create audio dc: {e}"))?;
        let mouse_dc = pc
            .create_data_channel("mouse", Some(mouse_opts))
            .await
            .map_err(|e| format!("create mouse dc: {e}"))?;
        let input_dc = pc
            .create_data_channel("input", None)
            .await
            .map_err(|e| format!("create input dc: {e}"))?;

        let mouse_dc_clone = mouse_dc.clone();
        mouse_dc.on_message(Box::new(move |msg: DataChannelMessage| {
            let dc = mouse_dc_clone.clone();
            Box::pin(async move {
                handle_input_packet(&msg.data, &dc).await;
            })
        }));

        let input_dc_clone = input_dc.clone();
        input_dc.on_message(Box::new(move |msg: DataChannelMessage| {
            let dc = input_dc_clone.clone();
            Box::pin(async move {
                handle_input_packet(&msg.data, &dc).await;
            })
        }));

        pc.on_ice_connection_state_change(Box::new(|state| {
            Box::pin(async move {
                eprintln!("[WebRTC] ICE connection state: {state}");
                if matches!(
                    state,
                    webrtc::ice_transport::ice_connection_state::RTCIceConnectionState::Disconnected
                        | webrtc::ice_transport::ice_connection_state::RTCIceConnectionState::Failed
                        | webrtc::ice_transport::ice_connection_state::RTCIceConnectionState::Closed
                ) {
                    input::release_all_inputs();
                }
            })
        }));

        let mut gather_complete = pc.gathering_complete_promise().await;

        let offer = pc
            .create_offer(None)
            .await
            .map_err(|e| format!("create_offer: {e}"))?;
        let fallback_sdp = offer.sdp.clone();

        pc.set_local_description(offer)
            .await
            .map_err(|e| format!("set_local_description: {e}"))?;

        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            gather_complete.recv(),
        )
        .await;

        let sdp = pc
            .local_description()
            .await
            .map(|d| d.sdp)
            .unwrap_or(fallback_sdp);

        let offer_msg = serde_json::json!({
            "type": "sdp_offer",
            "sdp": sdp,
        });
        let _ = ice_out_tx.send(offer_msg.to_string());

        let session = Arc::new(Self {
            pc,
            video_dc,
            audio_dc,
            frame_counter: AtomicU32::new(1),
        });
        Ok((session, sdp))
    }

    pub async fn apply_answer(&self, sdp: String) -> Result<(), String> {
        let answer = RTCSessionDescription::answer(sdp).map_err(|e| format!("bad answer: {e}"))?;
        self.pc
            .set_remote_description(answer)
            .await
            .map_err(|e| format!("set_remote_description: {e}"))
    }

    pub async fn add_ice(
        &self,
        candidate: String,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u16>,
    ) -> Result<(), String> {
        self.pc
            .add_ice_candidate(RTCIceCandidateInit {
                candidate,
                sdp_mid,
                sdp_mline_index,
                username_fragment: None,
            })
            .await
            .map_err(|e| format!("add_ice_candidate: {e}"))
    }

    pub async fn is_video_congested(&self) -> bool {
        if self.video_dc.ready_state()
            != webrtc::data_channel::data_channel_state::RTCDataChannelState::Open
        {
            return false;
        }
        self.video_dc.buffered_amount().await > 256 * 1024
    }

    pub async fn send_video_frame(&self, frame: &EncodedFrame) {
        if self.video_dc.ready_state()
            != webrtc::data_channel::data_channel_state::RTCDataChannelState::Open
        {
            return;
        }
        let frame_id = self.frame_counter.fetch_add(1, Ordering::Relaxed);
        let chunks: Vec<&[u8]> = frame.data.chunks(MAX_CHUNK_PAYLOAD).collect();
        let chunk_count = chunks.len().max(1) as u16;
        let flags: u8 = if frame.is_keyframe { 1 } else { 0 };

        for (idx, chunk) in chunks.into_iter().enumerate() {
            let mut pkt = Vec::with_capacity(18 + chunk.len());
            pkt.push(0x01); // PacketType::VideoFrame
            pkt.push(flags);
            pkt.extend_from_slice(&frame_id.to_le_bytes());
            pkt.extend_from_slice(&frame.timestamp_us.to_le_bytes());
            pkt.extend_from_slice(&(idx as u16).to_le_bytes());
            pkt.extend_from_slice(&chunk_count.to_le_bytes());
            pkt.extend_from_slice(chunk);
            let _ = self.video_dc.send(&Bytes::from(pkt)).await;
        }
    }

    pub async fn send_audio_pcm(&self, pcm_bytes: &[u8]) {
        if self.audio_dc.ready_state()
            != webrtc::data_channel::data_channel_state::RTCDataChannelState::Open
        {
            return;
        }
        let mut pkt = Vec::with_capacity(1 + pcm_bytes.len());
        pkt.push(0x02); // PacketType::AudioFrame
        pkt.extend_from_slice(pcm_bytes);
        let _ = self.audio_dc.send(&Bytes::from(pkt)).await;
    }

    pub async fn close(&self) {
        input::release_all_inputs();
        let _ = self.pc.close().await;
    }
}

async fn handle_input_packet(data: &[u8], dc: &RTCDataChannel) {
    if data.is_empty() {
        return;
    }
    match data[0] {
        // MouseDelta: [0x10][dx:i32][dy:i32]
        0x10 if data.len() >= 9 => {
            let dx = i32::from_le_bytes(data[1..5].try_into().unwrap());
            let dy = i32::from_le_bytes(data[5..9].try_into().unwrap());
            input::inject_mouse_delta(dx, dy);
        }
        // MouseButton: [0x11][btn:u8][down:u8]
        0x11 if data.len() >= 3 => {
            input::inject_mouse_button(data[1], data[2] != 0);
        }
        // MouseWheel: [0x12][dx:i32][dy:i32]
        0x12 if data.len() >= 9 => {
            let dy = i32::from_le_bytes(data[5..9].try_into().unwrap());
            input::inject_mouse_wheel(dy);
        }
        // KeyEvent: [0x13][codeHash:u32][down:u8]
        0x13 if data.len() >= 6 => {
            let code_hash = u32::from_le_bytes(data[1..5].try_into().unwrap());
            input::inject_key_hash(code_hash, data[5] != 0);
        }
        // LatencyPing: [0x20][ts:f64] -> LatencyPong: [0x21][ts:f64]
        0x20 if data.len() >= 9 => {
            let mut reply = [0u8; 9];
            reply[0] = 0x21;
            reply[1..9].copy_from_slice(&data[1..9]);
            let _ = dc.send(&Bytes::copy_from_slice(&reply)).await;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_rtc_offer_and_ice_gathering() {
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let (sess, sdp) = RtcHostSession::create("wss://remote-honey-signaling.dohunkr.workers.dev", tx)
            .await
            .expect("create failed");
        println!("=== OFFER SDP ===\n{sdp}");
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await {
                Ok(Some(msg)) => println!("=== SIGNALING OUT === {msg}"),
                _ => break,
            }
        }
        sess.close().await;
    }
}
