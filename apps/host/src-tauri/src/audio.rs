use std::time::Duration;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

pub fn run_audio_loop(
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
    on_pcm_48k_stereo_i16: impl Fn(&[u8]) + Send + 'static,
) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let enumerator: IMMDeviceEnumerator =
            match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                Ok(e) => e,
                Err(_) => {
                    CoUninitialize();
                    return;
                }
            };

        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            CoUninitialize();
            return;
        };

        let Ok(audio_client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            CoUninitialize();
            return;
        };

        let Ok(mix_fmt_ptr) = audio_client.GetMixFormat() else {
            CoUninitialize();
            return;
        };
        let mix_fmt: WAVEFORMATEX = *mix_fmt_ptr;

        let hns_buffer_duration = 200_000; // 20ms
        if audio_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                hns_buffer_duration,
                0,
                mix_fmt_ptr,
                None,
            )
            .is_err()
        {
            CoTaskMemFree(Some(mix_fmt_ptr as *const _));
            CoUninitialize();
            return;
        }
        CoTaskMemFree(Some(mix_fmt_ptr as *const _));

        let Ok(capture_client) = audio_client.GetService::<IAudioCaptureClient>() else {
            CoUninitialize();
            return;
        };

        if audio_client.Start().is_err() {
            CoUninitialize();
            return;
        }

        let channels = mix_fmt.nChannels as usize;
        let bits = mix_fmt.wBitsPerSample;

        while !*stop_rx.borrow_and_update() {
            std::thread::sleep(Duration::from_millis(5));
            loop {
                let Ok(packet_len) = capture_client.GetNextPacketSize() else {
                    break;
                };
                if packet_len == 0 {
                    break;
                }

                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if capture_client
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }

                if num_frames > 0 && !data_ptr.is_null() && channels >= 2 {
                    let mut out_i16 = Vec::with_capacity(num_frames as usize * 4);
                    if bits == 32 {
                        // Standard Windows shared-mode mix format is IEEE float32
                        let floats = std::slice::from_raw_parts(
                            data_ptr as *const f32,
                            num_frames as usize * channels,
                        );
                        for frame in floats.chunks_exact(channels) {
                            let l = (frame[0].clamp(-1.0, 1.0) * 32767.0) as i16;
                            let r = (frame[1].clamp(-1.0, 1.0) * 32767.0) as i16;
                            out_i16.extend_from_slice(&l.to_le_bytes());
                            out_i16.extend_from_slice(&r.to_le_bytes());
                        }
                    } else if bits == 16 {
                        let shorts = std::slice::from_raw_parts(
                            data_ptr as *const i16,
                            num_frames as usize * channels,
                        );
                        for frame in shorts.chunks_exact(channels) {
                            out_i16.extend_from_slice(&frame[0].to_le_bytes());
                            out_i16.extend_from_slice(&frame[1].to_le_bytes());
                        }
                    }
                    if !out_i16.is_empty() {
                        on_pcm_48k_stereo_i16(&out_i16);
                    }
                }

                let _ = capture_client.ReleaseBuffer(num_frames);
            }
        }

        let _ = audio_client.Stop();
        CoUninitialize();
    });
}
