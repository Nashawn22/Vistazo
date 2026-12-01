// Vistazo: Space over a file in Explorer or on the desktop previews it.
// One process: this thread owns the preview; a second one listens to the keyboard.
#![windows_subsystem = "windows"]

mod agent;
mod archive;
mod art;
mod decoding;
mod document;
mod docview;
#[cfg(feature = "dump")]
#[path = "../tools/dump.rs"]
mod dump;
mod load;
mod markdown;
mod media;
mod mpv;
mod numbers;
mod package;
mod pdf;
mod shell;
mod simple;
mod tables;
mod tableview;
mod ui;
mod view;

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, TranslateMessage, MSG};

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn main() {
    #[cfg(feature = "dump")]
    if std::env::args().nth(1).as_deref() == Some("--dump") {
        return dump::run();
    }
    unsafe {
        // Two of them would both answer Space.
        let _mutex = CreateMutexW(None, true, w!("Local\\Vistazo.Agent"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if view::create().is_err() {
            return;
        }
        if !std::env::args().any(|a| a == "--no-keyboard") {
            std::thread::spawn(agent::run);
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        std::process::exit(0);
    }
}
