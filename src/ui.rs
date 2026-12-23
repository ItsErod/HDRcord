use std::sync::atomic::Ordering;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, GetStockObject, SetBkColor, SetTextColor, UpdateWindow,
    DEFAULT_GUI_FONT, HBRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, ICC_BAR_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    TBS_AUTOTICKS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL,
};

const TBM_GETPOS: u32 = 0x0400;
const TBM_SETPOS: u32 = 0x0405;
const TBM_SETRANGE: u32 = 0x0406;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetDlgItem, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, PostQuitMessage, RegisterClassW, SendMessageW, SetWindowDisplayAffinity,
        SetTimer, SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, BN_CLICKED, BS_AUTOCHECKBOX,
    BS_AUTORADIOBUTTON, BS_PUSHBUTTON, CBS_DROPDOWNLIST, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
    GWLP_USERDATA, HMENU, IDC_ARROW, MSG, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WM_CLOSE, WM_COMMAND,
    WM_CREATE, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY,
    WM_HSCROLL, WM_RBUTTONUP, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW,
    WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_OVERLAPPEDWINDOW,
    WDA_EXCLUDEFROMCAPTURE,
};

use crate::audio::{restore_journal, start_audio, AudioHandle, AudioMode};
use crate::capture::{start_capture, CaptureConfig, CaptureHandle, CaptureTarget};
use crate::display::{monitor_from_window, primary_monitor, query_monitor};
use crate::enumerate::{list_monitors, list_windows, MonitorTarget, WindowTarget};
use crate::tray::{Tray, ID_TRAY_EXIT, ID_TRAY_SHOW, ID_TRAY_STARTSTOP, WM_TRAY};
use crate::util::{pcwstr, wide};
use hdrcord::tonemap::ToneMapMode;

const CLASS_MAIN: &str = "HDRcordMain";
const CLASS_STREAM: &str = "HDRcordStream";

const IDC_MONITOR: i32 = 101;
const IDC_WINDOW: i32 = 102;
const IDC_SOURCE: i32 = 103;
const IDC_REFRESH: i32 = 104;
const IDC_AUDIO_TARGET: i32 = 105;
const IDC_AUDIO_SYSTEM: i32 = 106;
const IDC_AUDIO_OFF: i32 = 107;
const IDC_PRESET: i32 = 108;
const IDC_EXPOSURE: i32 = 109;
const IDC_SATURATION: i32 = 110;
const IDC_FPS: i32 = 111;
const IDC_CURSOR: i32 = 112;
const IDC_START: i32 = 113;
const IDC_STATUS: i32 = 114;
const IDC_READOUT: i32 = 115;

struct AppState {
    hwnd: HWND,
    stream: HWND,
    tray: Option<Tray>,
    monitors: Vec<MonitorTarget>,
    windows: Vec<WindowTarget>,
    capture: Option<CaptureHandle>,
    audio: Option<AudioHandle>,
    running: bool,
    brush: HBRUSH,
}

pub fn run() -> windows::core::Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_BAR_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
        restore_journal();

        let instance = GetModuleHandleW(None)?;
        let class_main = wide(CLASS_MAIN);
        let class_stream = wide(CLASS_STREAM);
        let bg = CreateSolidBrush(COLORREF(0x00201c1a));

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(main_wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: bg,
            lpszClassName: pcwstr(&class_main),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let wc_stream = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(stream_wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: CreateSolidBrush(COLORREF(0x00000000)),
            lpszClassName: pcwstr(&class_stream),
            ..Default::default()
        };
        RegisterClassW(&wc_stream);

        let title = wide("HDRcord");
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            pcwstr(&class_main),
            pcwstr(&title),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            520,
            700,
            None,
            None,
            instance,
            None,
        )?;

        apply_dark_chrome(hwnd);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        restore_journal();
        Ok(())
    }
}

unsafe extern "system" fn main_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let state = Box::new(AppState {
                hwnd,
                stream: HWND::default(),
                tray: Some(Tray::add(hwnd)),
                monitors: Vec::new(),
                windows: Vec::new(),
                capture: None,
                audio: None,
                running: false,
                brush: CreateSolidBrush(COLORREF(0x00201c1a)),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            create_controls(hwnd);
            let _ = SetTimer(hwnd, 1, 400, None);
            if let Some(state) = state_mut(hwnd) {
                refresh_sources(state);
                update_readout(state);
                set_status(
                    hwnd,
                    "Pick a monitor or window, choose audio, then Start. Share the HDRcord Stream window in Discord.",
                );
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            if let Some(state) = state_mut(hwnd) {
                let id = (wparam.0 as u32 & 0xffff) as i32;
                let code = (wparam.0 as u32 >> 16) as u16;
                match id {
                    IDC_MONITOR | IDC_WINDOW | IDC_REFRESH if code == BN_CLICKED as u16 || id == IDC_REFRESH => {
                        refresh_sources(state);
                        update_readout(state);
                    }
                    IDC_SOURCE if code == 1 => update_readout(state),
                    IDC_START if code == BN_CLICKED as u16 => toggle_stream(state),
                    x if x == ID_TRAY_SHOW as i32 => {
                        let _ = ShowWindow(hwnd, SW_SHOW);
                    }
                    x if x == ID_TRAY_STARTSTOP as i32 => toggle_stream(state),
                    x if x == ID_TRAY_EXIT as i32 => {
                        stop_stream(state);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if let Some(state) = state_mut(hwnd) {
                poll_runtime_errors(state);
            }
            LRESULT(0)
        }
        WM_HSCROLL => {
            if let Some(state) = state_mut(hwnd) {
                push_live_params(state);
            }
            LRESULT(0)
        }
        WM_TRAY => {
            if let Some(state) = state_mut(hwnd) {
                let mouse = lparam.0 as u32;
                if mouse == WM_RBUTTONUP || mouse == 0x0202 {
                    Tray::show_menu(hwnd, state.running);
                } else if mouse == 0x0203 {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
            }
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            if let Some(state) = state_mut(hwnd) {
                let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
                SetTextColor(hdc, COLORREF(0x00f2f2f2));
                SetBkColor(hdc, COLORREF(0x00201c1a));
                return LRESULT(state.brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(ptr) = take_state(hwnd) {
                let mut state = Box::from_raw(ptr);
                stop_stream(&mut state);
                if let Some(tray) = state.tray.take() {
                    tray.remove();
                }
                if state.stream.0 != std::ptr::null_mut() {
                    let _ = DestroyWindow(state.stream);
                }
                let _ = DeleteObject(state.brush);
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn stream_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => LRESULT(0),
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn create_controls(hwnd: HWND) {
    let instance = GetModuleHandleW(None).unwrap();
    let mut y = 16;
    label(hwnd, instance, "HDRcord keeps Windows HDR on and shares a clean SDR window to Discord.", 16, y, 480, 22);
    y += 36;
    label(hwnd, instance, "1. Capture source", 16, y, 200, 20);
    y += 24;
    radio(hwnd, instance, IDC_MONITOR, "Monitor", 16, y, 120, true);
    radio(hwnd, instance, IDC_WINDOW, "Window", 150, y, 120, false);
    button(hwnd, instance, IDC_REFRESH, "Refresh", 380, y - 2, 110, 26);
    y += 32;
    combo(hwnd, instance, IDC_SOURCE, 16, y, 474, 240);
    y += 40;
    label(hwnd, instance, "2. Audio for Discord", 16, y, 240, 20);
    y += 24;
    radio(hwnd, instance, IDC_AUDIO_TARGET, "Target App", 16, y, 140, true);
    radio(hwnd, instance, IDC_AUDIO_SYSTEM, "System minus Discord", 160, y, 200, false);
    radio(hwnd, instance, IDC_AUDIO_OFF, "Off", 370, y, 80, false);
    y += 40;
    label(hwnd, instance, "Tone mapping", 16, y, 160, 20);
    y += 22;
    combo(hwnd, instance, IDC_PRESET, 16, y, 220, 120);
    add_combo(hwnd, IDC_PRESET, "BT.2390 (default)");
    add_combo(hwnd, IDC_PRESET, "ACES");
    add_combo(hwnd, IDC_PRESET, "Reinhard");
    set_combo(hwnd, IDC_PRESET, 0);
    y += 40;
    label(hwnd, instance, "Exposure", 16, y, 100, 20);
    trackbar(hwnd, instance, IDC_EXPOSURE, 120, y, 250, 50, 200, 100);
    label(hwnd, instance, "Saturation", 16, y + 32, 100, 20);
    trackbar(hwnd, instance, IDC_SATURATION, 120, y + 32, 250, 0, 200, 100);
    y += 72;
    label(hwnd, instance, "FPS cap", 16, y, 80, 20);
    combo(hwnd, instance, IDC_FPS, 100, y - 2, 80, 120);
    add_combo(hwnd, IDC_FPS, "30");
    add_combo(hwnd, IDC_FPS, "60");
    add_combo(hwnd, IDC_FPS, "120");
    set_combo(hwnd, IDC_FPS, 1);
    checkbox(hwnd, instance, IDC_CURSOR, "Capture cursor", 200, y, 160, true);
    y += 40;
    create_static(hwnd, instance, IDC_READOUT, 16, y, 474, 40, "HDR readout");
    y += 48;
    button(hwnd, instance, IDC_START, "Start", 16, y, 474, 36);
    y += 48;
    create_static(hwnd, instance, IDC_STATUS, 16, y, 474, 80, "");

    let font = GetStockObject(DEFAULT_GUI_FONT);
    enum_children_set_font(hwnd, font);
}

unsafe fn toggle_stream(state: &mut AppState) {
    if state.running {
        stop_stream(state);
        set_button_text(state.hwnd, IDC_START, "Start");
        set_status(
            state.hwnd,
            "Stopped. Windows HDR is unchanged. Start again whenever you want to share.",
        );
    } else if let Err(err) = start_stream(state) {
        stop_stream(state);
        set_status(state.hwnd, &format!("Could not start: {err}"));
    }
}

unsafe fn start_stream(state: &mut AppState) -> Result<(), String> {
    let use_window = is_checked(state.hwnd, IDC_WINDOW);
    let index = combo_index(state.hwnd, IDC_SOURCE);
    let (target, pid, monitor) = if use_window {
        let win = state
            .windows
            .get(index)
            .ok_or_else(|| "Select a window to capture.".to_string())?;
        let hwnd = HWND(win.hwnd as *mut _);
        (
            CaptureTarget::Window(win.hwnd),
            Some(win.pid),
            monitor_from_window(hwnd),
        )
    } else {
        let mon = state
            .monitors
            .get(index)
            .ok_or_else(|| "Select a monitor to capture.".to_string())?;
        (
            CaptureTarget::Monitor(mon.handle),
            None,
            windows::Win32::Graphics::Gdi::HMONITOR(mon.handle as *mut _),
        )
    };

    let display = query_monitor(monitor);
    ensure_stream_window(state)?;

    let fps = match combo_index(state.hwnd, IDC_FPS) {
        0 => 30,
        2 => 120,
        _ => 60,
    };
    let mode = ToneMapMode::from_index(combo_index(state.hwnd, IDC_PRESET) as i32);
    let exposure = track_value(state.hwnd, IDC_EXPOSURE) as f32 / 100.0;
    let saturation = track_value(state.hwnd, IDC_SATURATION) as f32 / 100.0;
    let cursor = is_checked(state.hwnd, IDC_CURSOR);

    let config = CaptureConfig {
        target,
        fps,
        cursor,
        mode,
        exposure: exposure.max(0.5),
        saturation,
    };
    state.capture = Some(start_capture(state.stream.0 as isize, config, display.clone()));

    let audio_mode = if is_checked(state.hwnd, IDC_AUDIO_OFF) {
        AudioMode::Off
    } else if is_checked(state.hwnd, IDC_AUDIO_SYSTEM) {
        AudioMode::SystemMinusDiscord
    } else {
        AudioMode::TargetApp
    };
    if audio_mode == AudioMode::TargetApp && pid.is_none() {
        state.audio = start_audio(AudioMode::SystemMinusDiscord, None);
        set_status(
            state.hwnd,
            "Streaming. Target App audio needs a window, so HDRcord is using System minus Discord. In Discord Screen Share, select HDRcord Stream.",
        );
    } else {
        state.audio = start_audio(audio_mode, pid);
        set_status(
            state.hwnd,
            "Streaming. In Discord, open Screen Share and select the window named HDRcord Stream. Keep HDRcord unmuted in Volume Mixer so Discord can hear it.",
        );
    }

    state.running = true;
    set_button_text(state.hwnd, IDC_START, "Stop");
    update_readout(state);
    Ok(())
}

unsafe fn stop_stream(state: &mut AppState) {
    if let Some(mut audio) = state.audio.take() {
        audio.stop();
    }
    if let Some(mut capture) = state.capture.take() {
        capture.stop();
    }
    if state.stream.0 != std::ptr::null_mut() {
        let _ = ShowWindow(state.stream, SW_HIDE);
    }
    state.running = false;
}

unsafe fn ensure_stream_window(state: &mut AppState) -> Result<(), String> {
    if state.stream.0 != std::ptr::null_mut() {
        let _ = ShowWindow(state.stream, SW_SHOW);
        return Ok(());
    }
    let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
    let class = wide(CLASS_STREAM);
    let title = wide("HDRcord Stream");
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        pcwstr(&class),
        pcwstr(&title),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        1280,
        720,
        None,
        None,
        instance,
        None,
    )
    .map_err(|e| e.to_string())?;
    apply_dark_chrome(hwnd);
    let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    state.stream = hwnd;
    Ok(())
}

unsafe fn refresh_sources(state: &mut AppState) {
    let combo = dlg(state.hwnd, IDC_SOURCE);
    let _ = SendMessageW(combo, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
    if is_checked(state.hwnd, IDC_WINDOW) {
        state.windows = list_windows();
        for win in &state.windows {
            add_combo_hwnd(combo, &win.label);
        }
    } else {
        state.monitors = list_monitors();
        for mon in &state.monitors {
            add_combo_hwnd(combo, &mon.label);
        }
    }
    set_combo(state.hwnd, IDC_SOURCE, 0);
}

unsafe fn poll_runtime_errors(state: &mut AppState) {
    if !state.running {
        return;
    }
    let mut message = None;
    if let Some(capture) = &state.capture {
        if let Ok(slot) = capture.error.lock() {
            if let Some(err) = slot.as_ref() {
                message = Some(format!("Capture stopped: {err}"));
            }
        }
    }
    if message.is_none() {
        if let Some(audio) = &state.audio {
            if let Ok(slot) = audio.error.lock() {
                if let Some(err) = slot.as_ref() {
                    message = Some(format!("Audio issue: {err}"));
                }
            }
        }
    }
    if let Some(text) = message {
        set_status(state.hwnd, &text);
    }
}

unsafe fn update_readout(state: &mut AppState) {
    let monitor = if is_checked(state.hwnd, IDC_WINDOW) {
        let index = combo_index(state.hwnd, IDC_SOURCE);
        state
            .windows
            .get(index)
            .map(|w| monitor_from_window(HWND(w.hwnd as *mut _)))
            .unwrap_or_else(primary_monitor)
    } else {
        let index = combo_index(state.hwnd, IDC_SOURCE);
        state
            .monitors
            .get(index)
            .map(|m| windows::Win32::Graphics::Gdi::HMONITOR(m.handle as *mut _))
            .unwrap_or_else(primary_monitor)
    };
    let info = query_monitor(monitor);
    let hdr = if info.hdr { "On" } else { "Off" };
    let text = format!(
        "HDR: {hdr}    SDR white: {:.0} nits    Peak: {:.0} nits    {}",
        info.sdr_white_nits, info.max_luminance, info.name
    );
    set_control_text(state.hwnd, IDC_READOUT, &text);
}

unsafe fn push_live_params(state: &mut AppState) {
    if let Some(capture) = &state.capture {
        capture
            .live
            .mode
            .store(combo_index(state.hwnd, IDC_PRESET) as i32, Ordering::Relaxed);
        capture.live.exposure_milli.store(
            (track_value(state.hwnd, IDC_EXPOSURE) as u32) * 10,
            Ordering::Relaxed,
        );
        capture.live.saturation_milli.store(
            (track_value(state.hwnd, IDC_SATURATION) as u32) * 10,
            Ordering::Relaxed,
        );
        let fps = match combo_index(state.hwnd, IDC_FPS) {
            0 => 30,
            2 => 120,
            _ => 60,
        };
        capture.live.fps.store(fps, Ordering::Relaxed);
        capture
            .live
            .cursor
            .store(is_checked(state.hwnd, IDC_CURSOR), Ordering::Relaxed);
    }
}

unsafe fn apply_dark_chrome(hwnd: HWND) {
    let dark: i32 = 1;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &dark as *const _ as *const _,
        std::mem::size_of::<i32>() as u32,
    );
    let corner = DWMWCP_ROUND;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &corner as *const _ as *const _,
        std::mem::size_of_val(&corner) as u32,
    );
}

unsafe fn state_mut(hwnd: HWND) -> Option<&'static mut AppState> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
}

unsafe fn take_state(hwnd: HWND) -> Option<*mut AppState> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    if ptr.is_null() {
        None
    } else {
        Some(ptr)
    }
}

unsafe fn label(parent: HWND, instance: windows::Win32::Foundation::HMODULE, text: &str, x: i32, y: i32, w: i32, h: i32) {
    create_static(parent, instance, 0, x, y, w, h, text);
}

unsafe fn create_static(
    parent: HWND,
    instance: windows::Win32::Foundation::HMODULE,
    id: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    text: &str,
) {
    let class = wide("STATIC");
    let text = wide(text);
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        pcwstr(&class),
        pcwstr(&text),
        WS_CHILD | WS_VISIBLE,
        x,
        y,
        w,
        h,
        parent,
        HMENU(id as isize as *mut _),
        instance,
        None,
    );
}

unsafe fn radio(parent: HWND, instance: windows::Win32::Foundation::HMODULE, id: i32, text: &str, x: i32, y: i32, w: i32, checked: bool) {
    let class = wide("BUTTON");
    let text = wide(text);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        pcwstr(&class),
        pcwstr(&text),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTORADIOBUTTON as u32),
        x,
        y,
        w,
        22,
        parent,
        HMENU(id as isize as *mut _),
        instance,
        None,
    )
    .unwrap_or_default();
    if checked {
        let _ = SendMessageW(hwnd, BM_SETCHECK, WPARAM(BST_CHECKED.0 as usize), LPARAM(0));
    }
}

unsafe fn checkbox(parent: HWND, instance: windows::Win32::Foundation::HMODULE, id: i32, text: &str, x: i32, y: i32, w: i32, checked: bool) {
    let class = wide("BUTTON");
    let text = wide(text);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        pcwstr(&class),
        pcwstr(&text),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
        x,
        y,
        w,
        22,
        parent,
        HMENU(id as isize as *mut _),
        instance,
        None,
    )
    .unwrap_or_default();
    if checked {
        let _ = SendMessageW(hwnd, BM_SETCHECK, WPARAM(BST_CHECKED.0 as usize), LPARAM(0));
    }
}

unsafe fn button(parent: HWND, instance: windows::Win32::Foundation::HMODULE, id: i32, text: &str, x: i32, y: i32, w: i32, h: i32) {
    let class = wide("BUTTON");
    let text = wide(text);
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        pcwstr(&class),
        pcwstr(&text),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
        x,
        y,
        w,
        h,
        parent,
        HMENU(id as isize as *mut _),
        instance,
        None,
    );
}

unsafe fn combo(parent: HWND, instance: windows::Win32::Foundation::HMODULE, id: i32, x: i32, y: i32, w: i32, drop_h: i32) {
    let class = wide("COMBOBOX");
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        pcwstr(&class),
        PCWSTR::null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_OVERLAPPED | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
        x,
        y,
        w,
        drop_h,
        parent,
        HMENU(id as isize as *mut _),
        instance,
        None,
    );
}

unsafe fn trackbar(parent: HWND, instance: windows::Win32::Foundation::HMODULE, id: i32, x: i32, y: i32, w: i32, min: i32, max: i32, pos: i32) {
    let class = wide("msctls_trackbar32");
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        pcwstr(&class),
        PCWSTR::null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(TBS_AUTOTICKS as u32),
        x,
        y,
        w,
        28,
        parent,
        HMENU(id as isize as *mut _),
        instance,
        None,
    )
    .unwrap_or_default();
    let _ = SendMessageW(hwnd, TBM_SETRANGE, WPARAM(1), LPARAM(((max as isize) << 16) | (min as isize)));
    let _ = SendMessageW(hwnd, TBM_SETPOS, WPARAM(1), LPARAM(pos as isize));
}

unsafe fn dlg(parent: HWND, id: i32) -> HWND {
    GetDlgItem(parent, id).unwrap_or_default()
}

unsafe fn add_combo(parent: HWND, id: i32, text: &str) {
    add_combo_hwnd(dlg(parent, id), text);
}

unsafe fn add_combo_hwnd(combo: HWND, text: &str) {
    let text = wide(text);
    let _ = SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(text.as_ptr() as isize));
}

unsafe fn set_combo(parent: HWND, id: i32, index: usize) {
    let _ = SendMessageW(dlg(parent, id), CB_SETCURSEL, WPARAM(index), LPARAM(0));
}

unsafe fn combo_index(parent: HWND, id: i32) -> usize {
    let value = SendMessageW(dlg(parent, id), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
    if value < 0 {
        0
    } else {
        value as usize
    }
}

unsafe fn is_checked(parent: HWND, id: i32) -> bool {
    SendMessageW(
        dlg(parent, id),
        BM_GETCHECK,
        WPARAM(0),
        LPARAM(0),
    )
    .0 == BST_CHECKED.0 as isize
}

unsafe fn track_value(parent: HWND, id: i32) -> i32 {
    SendMessageW(dlg(parent, id), TBM_GETPOS, WPARAM(0), LPARAM(0)).0 as i32
}

unsafe fn set_status(hwnd: HWND, text: &str) {
    set_control_text(hwnd, IDC_STATUS, text);
}

unsafe fn set_button_text(hwnd: HWND, id: i32, text: &str) {
    set_control_text_hwnd(dlg(hwnd, id), text);
}

unsafe fn set_control_text(hwnd: HWND, id: i32, text: &str) {
    set_control_text_hwnd(dlg(hwnd, id), text);
}

unsafe fn set_control_text_hwnd(ctrl: HWND, text: &str) {
    let text = wide(text);
    let _ = SetWindowTextW(ctrl, pcwstr(&text));
}

unsafe fn enum_children_set_font(parent: HWND, font: windows::Win32::Graphics::Gdi::HGDIOBJ) {
    let _ = windows::Win32::UI::WindowsAndMessaging::EnumChildWindows(
        parent,
        Some(set_font_proc),
        LPARAM(font.0 as isize),
    );
}

unsafe extern "system" fn set_font_proc(hwnd: HWND, lparam: LPARAM) -> windows::Win32::Foundation::BOOL {
    let _ = SendMessageW(
        hwnd,
        windows::Win32::UI::WindowsAndMessaging::WM_SETFONT,
        WPARAM(lparam.0 as usize),
        LPARAM(1),
    );
    windows::Win32::Foundation::TRUE
}

#[allow(dead_code)]
fn _keep_rect(_: RECT) {}
