use windows::Win32::Foundation::{BOOL, LUID, POINT};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1,     IDXGIOutput6,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    QDC_ONLY_ACTIVE_PATHS,
};
use windows::core::Interface;
use windows::Win32::Foundation::HWND;

use crate::util::from_wide;
use hdrcord::tonemap::{sdr_white_level_to_nits, DEFAULT_SOURCE_PEAK_NITS};

#[derive(Clone, Debug)]
pub struct DisplayInfo {
    pub hdr: bool,
    pub sdr_white_nits: f32,
    pub max_luminance: f32,
    pub name: String,
}

impl Default for DisplayInfo {
    fn default() -> Self {
        Self {
            hdr: false,
            sdr_white_nits: 80.0,
            max_luminance: DEFAULT_SOURCE_PEAK_NITS,
            name: "Display".into(),
        }
    }
}

pub fn primary_monitor() -> windows::Win32::Graphics::Gdi::HMONITOR {
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

pub fn monitor_from_window(hwnd: HWND) -> windows::Win32::Graphics::Gdi::HMONITOR {
    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
}

pub fn query_monitor(hmonitor: windows::Win32::Graphics::Gdi::HMONITOR) -> DisplayInfo {
    let mut info = DisplayInfo::default();
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &mut mi.monitorInfo as *mut _ as *mut _).as_bool() {
            info.name = from_wide(&mi.szDevice);
        }
    }

    if let Some((hdr, white)) = query_sdr_white(hmonitor) {
        info.hdr = hdr;
        if white > 1.0 {
            info.sdr_white_nits = white;
        }
    }

    if let Some(max_lum) = query_max_luminance(hmonitor) {
        if max_lum > 80.0 {
            info.max_luminance = max_lum;
        }
    } else if info.hdr {
        info.max_luminance = DEFAULT_SOURCE_PEAK_NITS.max(info.sdr_white_nits);
    } else {
        info.max_luminance = info.sdr_white_nits.max(80.0);
    }

    info
}

fn query_sdr_white(
    hmonitor: windows::Win32::Graphics::Gdi::HMONITOR,
) -> Option<(bool, f32)> {
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmonitor, &mut mi.monitorInfo as *mut _ as *mut _).as_bool() {
            return None;
        }

        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count).0 != 0 {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        ).0 != 0
        {
            return None;
        }

        for path in paths.iter().take(path_count as usize) {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }
            if source.viewGdiDeviceName != mi.szDevice {
                continue;
            }

            let hdr = query_advanced_color(path.targetInfo.adapterId, path.targetInfo.id);
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                SDRWhiteLevel: 0,
            };
            let nits = if DisplayConfigGetDeviceInfo(&mut white.header) == 0 {
                sdr_white_level_to_nits(white.SDRWhiteLevel)
            } else {
                80.0
            };
            return Some((hdr, nits));
        }
        None
    }
}

fn query_advanced_color(adapter: LUID, id: u32) -> bool {
    #[repr(C)]
    struct AdvancedColorInfo {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        value: u32,
        color_encoding: u32,
        bits_per_color_channel: u32,
    }

    unsafe {
        let mut info = AdvancedColorInfo {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: std::mem::size_of::<AdvancedColorInfo>() as u32,
                adapterId: adapter,
                id,
            },
            value: 0,
            color_encoding: 0,
            bits_per_color_channel: 0,
        };
        if DisplayConfigGetDeviceInfo(&mut info.header) != 0 {
            return false;
        }
        // Bit 1 is advancedColorEnabled.
        (info.value & 0b10) != 0
    }
}

fn query_max_luminance(hmonitor: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<f32> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut adapter_index = 0;
        loop {
            let adapter = match factory.EnumAdapters1(adapter_index) {
                Ok(a) => a,
                Err(_) => break,
            };
            adapter_index += 1;
            let mut output_index = 0;
            loop {
                let output = match adapter.EnumOutputs(output_index) {
                    Ok(o) => o,
                    Err(_) => break,
                };
                output_index += 1;
                let desc = output.GetDesc().ok()?;
                if desc.Monitor != hmonitor {
                    continue;
                }
                if let Ok(output6) = output.cast::<IDXGIOutput6>() {
                    if let Ok(desc1) = output6.GetDesc1() {
                        if desc1.MaxLuminance > 1.0 {
                            return Some(desc1.MaxLuminance);
                        }
                    }
                }
            }
        }
        None
    }
}

#[allow(dead_code)]
fn _keep_bool(_: BOOL) {}
