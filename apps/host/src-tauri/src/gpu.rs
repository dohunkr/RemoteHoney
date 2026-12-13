use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

pub fn detect_primary_gpu() -> String {
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return "Unknown DXGI Adapter".to_string();
        };
        let Ok(adapter) = factory.EnumAdapters1(0) else {
            return "No DXGI Adapter Found".to_string();
        };
        let Ok(desc) = adapter.GetDesc1() else {
            return "Unknown GPU".to_string();
        };
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        String::from_utf16_lossy(&desc.Description[..end])
    }
}
