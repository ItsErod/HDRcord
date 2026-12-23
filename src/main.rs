#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("HDRcord is a Windows 11 application.");
    std::process::exit(1);
}

#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod display;
#[cfg(windows)]
mod enumerate;
#[cfg(windows)]
mod gfx;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod util;

#[cfg(windows)]
fn main() {
    if let Err(err) = ui::run() {
        util::message_box("HDRcord", &format!("HDRcord failed to start.\n\n{err}"));
        std::process::exit(1);
    }
}
