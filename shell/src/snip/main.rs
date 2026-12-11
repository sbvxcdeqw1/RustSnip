#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod display;
#[cfg(windows)]
mod editor;
#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod preview;

#[cfg(windows)]
mod app {
    use std::io;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
        WPARAM,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    use windows_sys::core::{PCWSTR, w};

    use super::{CANCEL, CAPTURE, editor, keys, overlay, preview};

    const CLASS: PCWSTR = w!("RustSnip.Controller");
    const TRAY: u32 = WM_APP + 3;
    static TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    pub(super) fn icon(instance: HINSTANCE, small: bool) -> HICON {
        unsafe {
            let (width, height, flags) = if small {
                (
                    GetSystemMetrics(SM_CXSMICON),
                    GetSystemMetrics(SM_CYSMICON),
                    LR_SHARED,
                )
            } else {
                (0, 0, LR_SHARED | LR_DEFAULTSIZE)
            };
            let icon = LoadImageW(
                instance,
                102usize as PCWSTR,
                IMAGE_ICON,
                width,
                height,
                flags,
            );
            if icon.is_null() {
                LoadIconW(null_mut(), IDI_APPLICATION)
            } else {
                icon as HICON
            }
        }
    }

    pub fn run() -> io::Result<()> {
        let argument = std::env::args_os().nth(1);
        let stop = argument.as_deref().is_some_and(|arg| arg == "--quit");
        let background = argument.as_deref().is_some_and(|arg| arg == "--background");
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let mutex = CreateMutexW(null(), 0, w!("Local\\RustSnip.Controller.1"));
            if mutex.is_null() {
                return Err(io::Error::last_os_error());
            }
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            if existed || stop {
                let mut existing = FindWindowW(CLASS, null());
                if existed {
                    for _ in 0..30 {
                        if !existing.is_null() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(15));
                        existing = FindWindowW(CLASS, null());
                    }
                }
                if !existing.is_null() && (stop || !background) {
                    PostMessageW(existing, if stop { WM_CLOSE } else { CAPTURE }, 0, 0);
                }
                CloseHandle(mutex);
                return Ok(());
            }
            let result = run_windows(background);
            CloseHandle(mutex);
            result
        }
    }

    fn run_windows(background: bool) -> io::Result<()> {
        unsafe {
            let instance = GetModuleHandleW(null());
            if RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(controller),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            }) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                w!("RustSnip"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            overlay::create(instance)?;
            editor::register(instance)?;
            preview::create(instance)?;
            let _hotkeys = keys::Listener::start(window)?;
            TASKBAR_CREATED.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                std::sync::atomic::Ordering::Relaxed,
            );
            tray(window, NIM_ADD);
            if !background {
                PostMessageW(window, CAPTURE, 0, 0);
            }
            let mut message = MSG::default();
            loop {
                let status = GetMessageW(&mut message, null_mut(), 0, 0);
                if status < 0 {
                    return Err(io::Error::last_os_error());
                }
                if status == 0 {
                    return Ok(());
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn tray(window: HWND, operation: u32) {
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: TRAY,
            hIcon: icon(unsafe { GetModuleHandleW(null()) }, true),
            ..Default::default()
        };
        for (destination, source) in icon
            .szTip
            .iter_mut()
            .zip("RustSnip · Win+Shift+S / Print Screen".encode_utf16())
        {
            *destination = source;
        }
        unsafe {
            Shell_NotifyIconW(operation, &icon);
        }
    }

    unsafe extern "system" fn controller(
        window: HWND,
        message: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> LRESULT {
        match message {
            CAPTURE => {
                if let Err(problem) = overlay::open(window) {
                    report(&problem);
                }
            }
            CANCEL | WM_DISPLAYCHANGE => overlay::cancel(),
            TRAY if lp as u32 == WM_LBUTTONUP => unsafe {
                PostMessageW(window, CAPTURE, 0, 0);
            },
            TRAY if lp as u32 == WM_RBUTTONUP => unsafe {
                let menu = CreatePopupMenu();
                if !menu.is_null() {
                    let mut cursor = POINT::default();
                    GetCursorPos(&mut cursor);
                    AppendMenuW(menu, MF_STRING, 1, w!("Сделать снимок"));
                    AppendMenuW(menu, MF_STRING, 2, w!("Выход"));
                    SetForegroundWindow(window);
                    let request = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_NONOTIFY,
                        cursor.x,
                        cursor.y,
                        0,
                        window,
                        null(),
                    );
                    DestroyMenu(menu);
                    PostMessageW(window, WM_NULL, 0, 0);
                    if request == 1 {
                        PostMessageW(window, CAPTURE, 0, 0);
                    }
                    if request == 2 {
                        PostMessageW(window, WM_CLOSE, 0, 0);
                    }
                }
            },
            WM_DESTROY => unsafe {
                overlay::cancel();
                preview::hide();
                tray(window, NIM_DELETE);
                PostQuitMessage(0);
            },
            other
                if other != 0
                    && other == TASKBAR_CREATED.load(std::sync::atomic::Ordering::Relaxed) =>
            {
                tray(window, NIM_ADD)
            }
            _ => return unsafe { DefWindowProcW(window, message, wp, lp) },
        }
        0
    }

    pub fn report(problem: &io::Error) {
        let message: Vec<u16> = problem.to_string().encode_utf16().chain([0]).collect();
        unsafe {
            MessageBoxW(null_mut(), message.as_ptr(), w!("RustSnip"), MB_ICONERROR);
        }
    }
}

#[cfg(windows)]
const CAPTURE: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 1;
#[cfg(windows)]
const CANCEL: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 2;

#[cfg(windows)]
fn main() {
    use windows_sys::Win32::UI::Controls::{BufferedPaintInit, BufferedPaintUnInit};
    let paint = unsafe { BufferedPaintInit() } >= 0;
    let result = app::run();
    if paint {
        unsafe {
            BufferedPaintUnInit();
        }
    }
    if let Err(problem) = result {
        app::report(&problem);
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("RustSnip requires Windows.");
}
