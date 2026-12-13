use std::time::{Duration, Instant};
use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_ACCESS_LOST,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
};
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_High, ICodecAPI, IMFActivate,
    IMFMediaBuffer, IMFMediaEventGenerator, IMFSample, IMFTransform, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFShutdown, MFStartup, MFTEnumEx, MFVideoFormat_AV1,
    MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NONE, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE,
    MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFMediaType_Video,
    MFSTARTUP_NOSOCKET, METransformHaveOutput, METransformNeedInput, CODECAPI_AVEncCommonMaxBitRate,
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQuality,
    CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVLowLatencyMode,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};

pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub is_keyframe: bool,
    pub timestamp_us: u64,
}

const MFSAMPLE_EXTENSION_CLEAN_POINT: GUID = GUID::from_u128(0x9cdf01d8_a0f0_43ba_b077_eaa06cbd728a);

fn pack_u32_pair(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

/// Fast multi-threaded BGRA -> NV12 conversion across CPU cores.
fn bgra_to_nv12_parallel(
    bgra: &[u8],
    pitch: usize,
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    nv12: &mut [u8],
) {
    let y_plane_len = dst_w * dst_h;
    let (y_plane, uv_plane) = nv12.split_at_mut(y_plane_len);

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().min(8))
        .unwrap_or(4);
    // Keep chunk rows even so UV rows align cleanly
    let rows_per_chunk = ((dst_h / threads).max(2) + 1) & !1;

    let same_size = src_w == dst_w && src_h == dst_h;

    std::thread::scope(|s| {
        let mut y_rem = y_plane;
        let mut uv_rem = uv_plane;
        let mut y_start = 0usize;

        while y_start < dst_h {
            let chunk_h = rows_per_chunk.min(dst_h - y_start);
            let (y_chunk, y_next) = y_rem.split_at_mut(chunk_h * dst_w);
            let uv_rows = (chunk_h + 1) / 2;
            let (uv_chunk, uv_next) = uv_rem.split_at_mut(uv_rows * dst_w);
            y_rem = y_next;
            uv_rem = uv_next;

            let start = y_start;
            s.spawn(move || {
                for local_y in 0..chunk_h {
                    let y = start + local_y;
                    let sy = if same_size { y } else { (y * src_h) / dst_h };
                    let row = &bgra[sy * pitch..];
                    let y_row = &mut y_chunk[local_y * dst_w..(local_y + 1) * dst_w];

                    if same_size {
                        for x in 0..dst_w {
                            let px = x * 4;
                            let b = row[px] as i32;
                            let g = row[px + 1] as i32;
                            let r = row[px + 2] as i32;
                            y_row[x] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(0, 255) as u8;
                        }
                    } else {
                        for x in 0..dst_w {
                            let sx = (x * src_w) / dst_w;
                            let px = sx * 4;
                            let b = row[px] as i32;
                            let g = row[px + 1] as i32;
                            let r = row[px + 2] as i32;
                            y_row[x] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(0, 255) as u8;
                        }
                    }

                    if y % 2 == 0 {
                        let uv_row = &mut uv_chunk[(local_y / 2) * dst_w..((local_y / 2) + 1) * dst_w];
                        for x in (0..dst_w).step_by(2) {
                            let sx = if same_size { x } else { (x * src_w) / dst_w };
                            let px = sx * 4;
                            let b = row[px] as i32;
                            let g = row[px + 1] as i32;
                            let r = row[px + 2] as i32;
                            uv_row[x] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
                            uv_row[x + 1] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
                        }
                    }
                }
            });

            y_start += chunk_h;
        }
    });
}

#[inline]
fn write_nv12_pixel(
    nv12: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    x: usize,
    y: usize,
    r: i32,
    g: i32,
    b: i32,
) {
    let y_len = dst_w * dst_h;
    nv12[y * dst_w + x] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16).clamp(0, 255) as u8;
    if x % 2 == 0 && y % 2 == 0 {
        let uv_idx = y_len + (y / 2) * dst_w + x;
        nv12[uv_idx] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
        nv12[uv_idx + 1] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
    }
}

/// Composites the Windows DXGI hardware cursor onto NV12 when visible (Desktop/Inventory),
/// and leaves the frame untouched when hidden (FPS aiming).
fn overlay_cursor_nv12(
    nv12: &mut [u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    pos_x: i32,
    pos_y: i32,
    shape: &[u8],
    info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
) {
    if shape.is_empty() || info.Width == 0 || info.Height == 0 {
        return;
    }
    let cur_w = info.Width as i32;
    let cur_h = if info.Type == 1 {
        (info.Height / 2) as i32
    } else {
        info.Height as i32
    };
    let pitch = info.Pitch as usize;

    for cy in 0..cur_h {
        let sy = pos_y + cy;
        if sy < 0 || sy >= src_h as i32 {
            continue;
        }
        let dy = ((sy as usize) * dst_h) / src_h;
        if dy >= dst_h {
            continue;
        }

        for cx in 0..cur_w {
            let sx = pos_x + cx;
            if sx < 0 || sx >= src_w as i32 {
                continue;
            }
            let dx = ((sx as usize) * dst_w) / src_w;
            if dx >= dst_w {
                continue;
            }

            if info.Type == 2 {
                // 32bpp BGRA Color cursor
                let idx = (cy as usize) * pitch + (cx as usize) * 4;
                if idx + 3 >= shape.len() {
                    continue;
                }
                let b = shape[idx] as i32;
                let g = shape[idx + 1] as i32;
                let r = shape[idx + 2] as i32;
                let a = shape[idx + 3] as i32;
                if a == 0 {
                    continue;
                }
                if a >= 250 {
                    write_nv12_pixel(nv12, dst_w, dst_h, dx, dy, r, g, b);
                } else {
                    let y_old = nv12[dy * dst_w + dx] as i32;
                    let y_cur = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
                    nv12[dy * dst_w + dx] =
                        ((y_cur * a + y_old * (255 - a)) / 255).clamp(0, 255) as u8;
                }
            } else if info.Type == 1 {
                // Monochrome 1bpp AND/XOR cursor
                let byte_idx = (cy as usize) * pitch + ((cx as usize) / 8);
                let xor_byte_idx = ((cy + cur_h) as usize) * pitch + ((cx as usize) / 8);
                if byte_idx >= shape.len() || xor_byte_idx >= shape.len() {
                    continue;
                }
                let bit = 0x80u8 >> (cx % 8);
                let and_bit = (shape[byte_idx] & bit) != 0;
                let xor_bit = (shape[xor_byte_idx] & bit) != 0;
                if !and_bit && !xor_bit {
                    write_nv12_pixel(nv12, dst_w, dst_h, dx, dy, 0, 0, 0);
                } else if !and_bit && xor_bit {
                    write_nv12_pixel(nv12, dst_w, dst_h, dx, dy, 255, 255, 255);
                } else if and_bit && xor_bit {
                    let cur_y = nv12[dy * dst_w + dx];
                    nv12[dy * dst_w + dx] = 255u8.saturating_sub(cur_y);
                }
            } else if info.Type == 4 {
                // Masked Color 32bpp
                let idx = (cy as usize) * pitch + (cx as usize) * 4;
                if idx + 3 >= shape.len() {
                    continue;
                }
                let b = shape[idx] as i32;
                let g = shape[idx + 1] as i32;
                let r = shape[idx + 2] as i32;
                let mask = shape[idx + 3];
                if mask == 0 {
                    write_nv12_pixel(nv12, dst_w, dst_h, dx, dy, r, g, b);
                }
            }
        }
    }
}

pub struct DxgiCapture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    pub src_w: u32,
    pub src_h: u32,
    pointer_shape: Vec<u8>,
    pointer_info: DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    pointer_visible: bool,
    pointer_x: i32,
    pointer_y: i32,
}

impl DxgiCapture {
    pub unsafe fn new() -> Result<Self, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;

        let device = device.ok_or("No D3D11 device")?;
        let context = context.ok_or("No D3D11 context")?;
        let duplication = Self::create_duplication(&device)?;
        let desc = duplication.GetDesc();

        Ok(Self {
            device,
            context,
            duplication,
            staging: None,
            src_w: desc.ModeDesc.Width,
            src_h: desc.ModeDesc.Height,
            pointer_shape: Vec::new(),
            pointer_info: DXGI_OUTDUPL_POINTER_SHAPE_INFO::default(),
            pointer_visible: false,
            pointer_x: 0,
            pointer_y: 0,
        })
    }

    unsafe fn create_duplication(device: &ID3D11Device) -> Result<IDXGIOutputDuplication, String> {
        let dxgi_device: IDXGIDevice = device.cast().map_err(|e| format!("IDXGIDevice: {e}"))?;
        let adapter = dxgi_device.GetAdapter().map_err(|e| format!("GetAdapter: {e}"))?;
        let output = adapter.EnumOutputs(0).map_err(|e| format!("EnumOutputs(0): {e}"))?;
        let output1: IDXGIOutput1 = output.cast().map_err(|e| format!("IDXGIOutput1: {e}"))?;
        output1
            .DuplicateOutput(device)
            .map_err(|e| format!("DuplicateOutput: {e}"))
    }

    unsafe fn grab_nv12(&mut self, dst_w: usize, dst_h: usize, nv12_out: &mut [u8]) -> Result<bool, String> {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        match self.duplication.AcquireNextFrame(2, &mut frame_info, &mut resource) {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                self.duplication = Self::create_duplication(&self.device)?;
                let desc = self.duplication.GetDesc();
                self.src_w = desc.ModeDesc.Width;
                self.src_h = desc.ModeDesc.Height;
                self.staging = None;
                return Ok(false);
            }
            Err(e) => return Err(format!("AcquireNextFrame: {e}")),
        }

        if frame_info.LastMouseUpdateTime != 0 {
            self.pointer_visible = frame_info.PointerPosition.Visible.as_bool();
            self.pointer_x = frame_info.PointerPosition.Position.x;
            self.pointer_y = frame_info.PointerPosition.Position.y;
        }

        if frame_info.PointerShapeBufferSize > 0 {
            self.pointer_shape.resize(frame_info.PointerShapeBufferSize as usize, 0);
            let mut required = 0u32;
            let _ = self.duplication.GetFramePointerShape(
                frame_info.PointerShapeBufferSize,
                self.pointer_shape.as_mut_ptr() as *mut _,
                &mut required,
                &mut self.pointer_info,
            );
        }

        let res = resource.ok_or("Missing desktop resource")?;
        let tex: ID3D11Texture2D = res.cast().map_err(|e| format!("Texture cast: {e}"))?;

        if self.staging.is_none() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: self.src_w,
                Height: self.src_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging = None;
            self.device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .map_err(|e| format!("CreateTexture2D staging: {e}"))?;
            self.staging = staging;
        }

        let staging = self.staging.as_ref().unwrap();
        self.context.CopyResource(staging, &tex);
        let _ = self.duplication.ReleaseFrame();

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        self.context
            .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .map_err(|e| format!("Map staging: {e}"))?;

        let slice_len = mapped.RowPitch as usize * self.src_h as usize;
        let bgra = std::slice::from_raw_parts(mapped.pData as *const u8, slice_len);
        bgra_to_nv12_parallel(
            bgra,
            mapped.RowPitch as usize,
            self.src_w as usize,
            self.src_h as usize,
            dst_w,
            dst_h,
            nv12_out,
        );
        self.context.Unmap(staging, 0);

        if self.pointer_visible {
            overlay_cursor_nv12(
                nv12_out,
                self.src_w as usize,
                self.src_h as usize,
                dst_w,
                dst_h,
                self.pointer_x,
                self.pointer_y,
                &self.pointer_shape,
                &self.pointer_info,
            );
        }

        Ok(true)
    }
}

pub fn detect_primary_resolution() -> (u32, u32) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let res = DxgiCapture::new()
            .map(|c| (c.src_w, c.src_h))
            .unwrap_or((1920, 1080));
        CoUninitialize();
        res
    }
}

struct MfEncoder {
    mft: IMFTransform,
    ev_gen: Option<IMFMediaEventGenerator>,
    mft_provides_samples: bool,
    output_size: u32,
    fps: u32,
}

impl MfEncoder {
    unsafe fn new(codec: &str, width: u32, height: u32, fps: u32, bitrate_kbps: u32) -> Result<Self, String> {
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(|e| format!("MFStartup: {e}"))?;

        let out_subtype = match codec {
            "hevc" => MFVideoFormat_HEVC,
            "av1" => MFVideoFormat_AV1,
            _ => MFVideoFormat_H264,
        };

        let input_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let output_info = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: out_subtype,
        };

        let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count: u32 = 0;

        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input_info),
            Some(&output_info),
            &mut activates,
            &mut count,
        )
        .map_err(|e| format!("MFTEnumEx HW: {e}"))?;

        if count == 0 {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&input_info),
                Some(&output_info),
                &mut activates,
                &mut count,
            )
            .map_err(|e| format!("MFTEnumEx SW: {e}"))?;
        }

        if count == 0 || activates.is_null() {
            return Err(format!("No Media Foundation encoder found for {codec}"));
        }

        let slice = std::slice::from_raw_parts(activates, count as usize);
        let mft: IMFTransform = slice[0]
            .as_ref()
            .ok_or("Empty MFT activate")?
            .ActivateObject()
            .map_err(|e| format!("ActivateObject: {e}"))?;
        CoTaskMemFree(Some(activates as *const _));

        let mut is_async = false;
        if let Ok(attrs) = mft.GetAttributes() {
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                is_async = true;
                let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
            }
        }

        // Tune NVIDIA/HW encoder via ICodecAPI for ultra-low latency + crisp text quality
        let target_bps = bitrate_kbps.saturating_mul(1000);
        if let Ok(codec_api) = mft.cast::<ICodecAPI>() {
            let _ = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            let _ = codec_api.SetValue(
                &CODECAPI_AVEncCommonRateControlMode,
                &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
            );
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(target_bps));
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(target_bps));
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonQuality, &VARIANT::from(100u32));
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &VARIANT::from(100u32));
            let _ = codec_api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
            let _ = codec_api.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(fps.max(30)));
        }

        let out_type = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType out: {e}"))?;
        out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
        out_type.SetGUID(&MF_MT_SUBTYPE, &out_subtype).map_err(|e| e.to_string())?;
        if codec == "h264" {
            let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32);
        }
        out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_kbps * 1000).map_err(|e| e.to_string())?;
        out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(|e| e.to_string())?;
        out_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height)).map_err(|e| e.to_string())?;
        out_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1)).map_err(|e| e.to_string())?;
        mft.SetOutputType(0, &out_type, 0).map_err(|e| format!("SetOutputType: {e}"))?;

        let in_type = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType in: {e}"))?;
        in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|e| e.to_string())?;
        in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).map_err(|e| e.to_string())?;
        in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(|e| e.to_string())?;
        in_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height)).map_err(|e| e.to_string())?;
        in_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1)).map_err(|e| e.to_string())?;
        mft.SetInputType(0, &in_type, 0).map_err(|e| format!("SetInputType: {e}"))?;

        // Re-apply ICodecAPI after SetOutputType/SetInputType so NVIDIA MFT respects CBR & bitrate
        if let Ok(codec_api) = mft.cast::<ICodecAPI>() {
            let _ = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            let _ = codec_api.SetValue(
                &CODECAPI_AVEncCommonRateControlMode,
                &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
            );
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(target_bps));
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(target_bps));
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonQuality, &VARIANT::from(100u32));
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &VARIANT::from(100u32));
            let _ = codec_api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
            let _ = codec_api.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(fps.max(30)));
        }

        let out_info = mft.GetOutputStreamInfo(0).map_err(|e| format!("GetOutputStreamInfo: {e}"))?;
        let output_size = out_info.cbSize.max(512 * 1024);
        let mft_provides_samples = (out_info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0;

        let ev_gen = if is_async {
            mft.cast::<IMFMediaEventGenerator>().ok()
        } else {
            None
        };

        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
            .map_err(|e| format!("BEGIN_STREAMING: {e}"))?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
            .map_err(|e| format!("START_OF_STREAM: {e}"))?;

        Ok(Self {
            mft,
            ev_gen,
            mft_provides_samples,
            output_size,
            fps,
        })
    }

    unsafe fn pull_one_output(&self, pts_100ns: i64) -> Result<Option<EncodedFrame>, String> {
        let caller_sample = if self.mft_provides_samples {
            None
        } else {
            let out_buf: IMFMediaBuffer =
                MFCreateMemoryBuffer(self.output_size).map_err(|e| format!("OutBuf: {e}"))?;
            let s: IMFSample = MFCreateSample().map_err(|e| format!("OutSample: {e}"))?;
            s.AddBuffer(&out_buf).map_err(|e| format!("AddOutBuf: {e}"))?;
            Some(s)
        };

        let mut out_data = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: std::mem::ManuallyDrop::new(caller_sample),
            dwStatus: 0,
            pEvents: std::mem::ManuallyDrop::new(None),
        }];

        let mut status: u32 = 0;
        match self.mft.ProcessOutput(0, &mut out_data, &mut status) {
            Ok(()) => {
                let sample_opt = std::mem::ManuallyDrop::into_inner(
                    std::ptr::read(&out_data[0].pSample),
                );
                let Some(out_sample) = sample_opt else {
                    return Ok(None);
                };
                let mut len: u32 = 0;
                let mut ptr = std::ptr::null_mut();
                let buf = out_sample.ConvertToContiguousBuffer().map_err(|e| format!("Contiguous: {e}"))?;
                buf.Lock(&mut ptr, None, Some(&mut len)).map_err(|e| format!("OutLock: {e}"))?;
                let data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
                buf.Unlock().map_err(|e| format!("OutUnlock: {e}"))?;

                let is_keyframe = out_sample
                    .GetUINT32(&MFSAMPLE_EXTENSION_CLEAN_POINT)
                    .unwrap_or(0)
                    != 0;
                Ok(Some(EncodedFrame {
                    data,
                    is_keyframe,
                    timestamp_us: (pts_100ns / 10) as u64,
                }))
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => Ok(None),
            Err(e) => Err(format!("ProcessOutput: {e}")),
        }
    }

    unsafe fn encode_nv12(&self, nv12: &[u8], pts_100ns: i64) -> Result<Vec<EncodedFrame>, String> {
        let buffer: IMFMediaBuffer =
            MFCreateMemoryBuffer(nv12.len() as u32).map_err(|e| format!("MFCreateMemoryBuffer: {e}"))?;
        let mut dst_ptr = std::ptr::null_mut();
        buffer.Lock(&mut dst_ptr, None, None).map_err(|e| format!("Lock: {e}"))?;
        std::ptr::copy_nonoverlapping(nv12.as_ptr(), dst_ptr, nv12.len());
        buffer.Unlock().map_err(|e| format!("Unlock: {e}"))?;
        buffer.SetCurrentLength(nv12.len() as u32).map_err(|e| format!("SetCurrentLength: {e}"))?;

        let sample: IMFSample = MFCreateSample().map_err(|e| format!("MFCreateSample: {e}"))?;
        sample.AddBuffer(&buffer).map_err(|e| format!("AddBuffer: {e}"))?;
        sample.SetSampleTime(pts_100ns).map_err(|e| format!("SetSampleTime: {e}"))?;
        sample.SetSampleDuration(10_000_000 / self.fps as i64).map_err(|e| format!("SetSampleDuration: {e}"))?;

        let mut results = Vec::new();
        if let Some(ev_gen) = &self.ev_gen {
            let mut input_sent = false;
            loop {
                let ev = ev_gen.GetEvent(MF_EVENT_FLAG_NONE).map_err(|e| format!("GetEvent: {e}"))?;
                let ev_type = ev.GetType().map_err(|e| format!("GetType: {e}"))?;
                if ev_type == METransformNeedInput.0 as u32 {
                    if !input_sent {
                        self.mft.ProcessInput(0, &sample, 0).map_err(|e| format!("ProcessInput: {e}"))?;
                        input_sent = true;
                    } else {
                        break;
                    }
                } else if ev_type == METransformHaveOutput.0 as u32 {
                    if let Some(frame) = self.pull_one_output(pts_100ns)? {
                        results.push(frame);
                    }
                    if input_sent {
                        break;
                    }
                }
            }
        } else {
            self.mft.ProcessInput(0, &sample, 0).map_err(|e| format!("ProcessInput: {e}"))?;
            while let Some(frame) = self.pull_one_output(pts_100ns)? {
                results.push(frame);
            }
        }
        Ok(results)
    }
}

impl Drop for MfEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

pub fn run_capture_loop(
    codec: String,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
    on_frame: impl Fn(EncodedFrame) + Send + 'static,
) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let mut cap = match DxgiCapture::new() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[Capture] init error: {e}");
                CoUninitialize();
                return;
            }
        };

        let enc = match MfEncoder::new(&codec, width, height, fps, bitrate_kbps) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("[Encoder] init error: {e}");
                CoUninitialize();
                return;
            }
        };

        let nv12_size = (width as usize * height as usize * 3) / 2;
        let mut nv12 = vec![0u8; nv12_size];
        let frame_interval = Duration::from_secs_f64(1.0 / fps.max(1) as f64);
        let start = Instant::now();

        while !*stop_rx.borrow_and_update() {
            let tick = Instant::now();
            if let Ok(true) = cap.grab_nv12(width as usize, height as usize, &mut nv12) {
                let pts_100ns = (start.elapsed().as_nanos() / 100) as i64;
                if let Ok(frames) = enc.encode_nv12(&nv12, pts_100ns) {
                    for f in frames {
                        on_frame(f);
                    }
                }
            }
            let elapsed = tick.elapsed();
            if elapsed < frame_interval {
                std::thread::sleep(frame_interval - elapsed);
            }
        }

        CoUninitialize();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dxgi_and_mf_encoder_smoke() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut cap = DxgiCapture::new().expect("DxgiCapture::new failed");
            let w = cap.src_w;
            let h = cap.src_h;
            let enc = MfEncoder::new("h264", w, h, 120, 50000)
                .expect("MfEncoder::new failed");
            let mut nv12 = vec![0u8; (w as usize * h as usize * 3) / 2];
            let mut count = 0;
            for i in 0..60 {
                if let Ok(true) = cap.grab_nv12(w as usize, h as usize, &mut nv12) {
                    let frames = enc
                        .encode_nv12(&nv12, i * 83_333)
                        .expect("encode_nv12 failed");
                    for f in frames {
                        println!(
                            "Frame #{count}: {}x{} {} bytes, keyframe={}",
                            w, h, f.data.len(), f.is_keyframe
                        );
                        count += 1;
                    }
                    if count >= 5 {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(8));
            }
            CoUninitialize();
            assert!(count > 0, "Did not produce encoded H.264 frames");
        }
    }
}
