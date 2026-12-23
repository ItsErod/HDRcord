use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, SetForegroundWindow,
    TrackPopupMenu, HICON, IDI_APPLICATION, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP,
};

use crate::util::wide;

pub const WM_TRAY: u32 = WM_APP + 1;
pub const ID_TRAY_SHOW: usize = 4001;
pub const ID_TRAY_STARTSTOP: usize = 4002;
pub const ID_TRAY_EXIT: usize = 4003;

pub struct Tray {
    data: NOTIFYICONDATAW,
}

impl Tray {
    pub fn add(hwnd: HWND) -> Self {
        unsafe {
            let mut data = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: WM_TRAY,
                hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or(HICON::default()),
                ..Default::default()
            };
            let tip = wide("HDRcord");
            for (i, ch) in tip.iter().take(data.szTip.len() - 1).enumerate() {
                data.szTip[i] = *ch;
            }
            let _ = Shell_NotifyIconW(NIM_ADD, &data);
            Self { data }
        }
    }

    pub fn remove(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
        }
    }

    pub fn show_menu(hwnd: HWND, running: bool) {
        unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            let show = wide("Show HDRcord");
            let toggle = wide(if running { "Stop stream" } else { "Start stream" });
            let exit = wide("Exit");
            let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_SHOW, windows::core::PCWSTR(show.as_ptr()));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                ID_TRAY_STARTSTOP,
                windows::core::PCWSTR(toggle.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, windows::core::PCWSTR(exit.as_ptr()));
            let mut pt = windows::Win32::Foundation::POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
        }
    }
}

#[allow(dead_code)]
fn _keep(w: WPARAM, l: LPARAM) {
    let _ = (w, l);
}
