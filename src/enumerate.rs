use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_TOOLWINDOW,
};

use crate::display::query_monitor;
use crate::util::from_wide;

#[derive(Clone, Debug)]
pub struct MonitorTarget {
    pub handle: isize,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct WindowTarget {
    pub hwnd: isize,
    pub pid: u32,
    pub label: String,
}

pub fn list_monitors() -> Vec<MonitorTarget> {
    let mut out: Vec<MonitorTarget> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut out as *mut _ as isize),
        );
    }
    out
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<MonitorTarget>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    let _ = GetMonitorInfoW(hmonitor, &mut mi.monitorInfo);
    let info = query_monitor(hmonitor);
    let device = from_wide(&mi.szDevice);
    let hdr = if info.hdr { "HDR" } else { "SDR" };
    let primary = if mi.monitorInfo.dwFlags & 1 != 0 {
        "Primary, "
    } else {
        ""
    };
    list.push(MonitorTarget {
        handle: hmonitor.0 as isize,
        label: format!(
            "{}{} ({}, SDR white {:.0} nits)",
            primary, device, hdr, info.sdr_white_nits
        ),
    });
    TRUE
}

pub fn list_windows() -> Vec<WindowTarget> {
    let mut out: Vec<WindowTarget> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_window_proc), LPARAM(&mut out as *mut _ as isize));
    }
    out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    out
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<WindowTarget>);
    if !IsWindowVisible(hwnd).as_bool() {
        return TRUE;
    }
    if GetWindow(hwnd, GW_OWNER).map(|owner| owner.0 as isize != 0).unwrap_or(false) {
        return TRUE;
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if ex & WS_EX_TOOLWINDOW.0 != 0 {
        return TRUE;
    }
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut _ as *mut _,
        std::mem::size_of::<u32>() as u32,
    );
    if cloaked != 0 {
        return TRUE;
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return TRUE;
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let read = GetWindowTextW(hwnd, &mut buf);
    if read <= 0 {
        return TRUE;
    }
    let title = from_wide(&buf);
    if title == "HDRcord" || title == "HDRcord Stream" {
        return TRUE;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    list.push(WindowTarget {
        hwnd: hwnd.0 as isize,
        pid,
        label: title,
    });
    TRUE
}
