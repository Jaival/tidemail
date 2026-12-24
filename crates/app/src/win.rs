//! Win32 glue GPUI does not offer on Windows: hide/show of the main window,
//! DWM cloaking for the first-frame reveal, native popup menus, the error box
//! of a failed start, and the process start time.

use gpui_kit::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::core::w;
use windows_sys::Win32::{
    Foundation::{FILETIME, HWND, POINT},
    Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK},
    System::{
        SystemInformation::GetSystemTimePreciseAsFileTime,
        Threading::{GetCurrentProcess, GetProcessTimes},
    },
    UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, MessageBoxW, ShowWindow,
        TrackPopupMenuEx, MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MF_SEPARATOR, MF_STRING, SW_HIDE,
        SW_SHOWNA, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    },
};

pub fn hwnd(window: &Window) -> HWND {
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as HWND,
        _ => std::ptr::null_mut(),
    }
}

/// A cloaked window is "shown" to the compositor (so GPUI renders frames)
/// but not drawn on screen.
pub fn set_cloaked(hwnd: HWND, cloaked: bool) {
    let value: i32 = cloaked.into();
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK as u32,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        );
    }
}

/// Show without activating; used together with [`set_cloaked`] before the first frame.
pub fn show_no_activate(hwnd: HWND) {
    unsafe { ShowWindow(hwnd, SW_SHOWNA) };
}

pub fn hide(hwnd: HWND) {
    unsafe { ShowWindow(hwnd, SW_HIDE) };
}

/// Show (also from hidden or minimized) and bring to the front.
pub fn show(window: &Window) {
    show_no_activate(hwnd(window));
    window.activate_window();
}

/// A native menu at the mouse (screen position, so no scaling maths); it
/// draws above the reader's webview. `items`: text ("Copy\tCtrl+C") and id, 0
/// for a separator. Returns the id picked. Blocks in a nested message loop
/// until it closes; call it outside any GPUI update.
pub fn context_menu(owner: HWND, items: &[(&str, u32)]) -> Option<u32> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for (text, id) in items {
            let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let kind = if *id == 0 { MF_SEPARATOR } else { MF_STRING };
            AppendMenuW(menu, kind, *id as usize, wide.as_ptr());
        }
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        let picked = TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        (picked != 0).then_some(picked as u32)
    }
}

/// An error before there is a window. Returns when the user closes the box. It
/// has its own thread, because it runs a message loop: on GPUI's thread that
/// would call into GPUI in the middle of an update.
pub fn error_box(text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let style = MB_OK | MB_ICONERROR | MB_SETFOREGROUND;
    let shown = std::thread::spawn(move || unsafe {
        MessageBoxW(std::ptr::null_mut(), wide.as_ptr(), w!("Tidemail"), style);
    });
    let _ = shown.join();
}

fn filetime_ms(t: FILETIME) -> f64 {
    let ticks = (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    ticks as f64 / 10_000.0
}

/// Milliseconds since the OS created this process.
pub fn ms_since_process_start() -> f64 {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user, mut now) = (zero, zero, zero, zero, zero);
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        );
        GetSystemTimePreciseAsFileTime(&mut now);
    }
    filetime_ms(now) - filetime_ms(created)
}
