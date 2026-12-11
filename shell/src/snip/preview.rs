use std::cell::{Cell, RefCell};
use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::{app, capture::Image, display::*, editor};

const LIFETIME: u32 = 8_000;

thread_local! {
    static WINDOW_HANDLE: Cell<HWND> = const { Cell::new(null_mut()) };
    static THUMBNAIL: RefCell<Option<Image>> = const { RefCell::new(None) };
    static HOVER: Cell<bool> = const { Cell::new(false) };
}

pub fn create(instance: HINSTANCE) -> io::Result<()> {
    unsafe {
        let class = w!("RustSnip.Preview");
        if RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_HAND),
            lpszClassName: class,
            ..Default::default()
        }) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("RustSnip · Превью"),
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
        WINDOW_HANDLE.set(window);
    }
    Ok(())
}

pub fn show(image: Image) {
    hide();
    unsafe {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return;
        }
        place(image, info.rcWork);
    }
}

fn place(image: Image, area: RECT) {
    let window = WINDOW_HANDLE.get();
    if window.is_null() {
        return;
    }
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            area.left,
            area.top,
            1,
            1,
            SWP_NOACTIVATE,
        );
        let scale = dpi(window);
        let width = px(scale, 288).min(width(area));
        let height = px(scale, 196).min(height(area));
        let gap = px(scale, 14);
        THUMBNAIL.with_borrow_mut(|slot| *slot = Some(image));
        SetWindowPos(
            window,
            HWND_TOPMOST,
            (area.right - width - gap).max(area.left),
            (area.bottom - height - gap).max(area.top),
            width,
            height,
            SWP_NOACTIVATE,
        );
        ShowWindow(window, SW_SHOWNOACTIVATE);
        SetTimer(window, 1, LIFETIME, None);
        InvalidateRect(window, null(), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Controls::{BufferedPaintInit, BufferedPaintUnInit};

    #[test]
    #[ignore = "opens a native preview and editor window"]
    fn preview_click_opens_a_real_editor() {
        unsafe {
            assert!(BufferedPaintInit() >= 0);
            let instance = GetModuleHandleW(null());
            editor::register(instance).unwrap();
            create(instance).unwrap();
            let image = Image {
                width: 40,
                height: 24,
                pixels: vec![0x00b8_7766; 40 * 24],
            };
            place(
                image,
                RECT {
                    left: 0,
                    top: 0,
                    right: 800,
                    bottom: 600,
                },
            );
            let preview = WINDOW_HANDLE.get();
            assert_ne!(IsWindowVisible(preview), 0);
            UpdateWindow(preview);
            SendMessageW(preview, WM_LBUTTONUP, 0, 20 | (20 << 16));
            assert_eq!(IsWindowVisible(preview), 0);
            let editor = FindWindowW(w!("RustSnip.Editor"), null());
            assert!(!editor.is_null());
            assert_ne!(IsWindowVisible(editor), 0);
            UpdateWindow(editor);
            DestroyWindow(editor);
            DestroyWindow(preview);
            BufferedPaintUnInit();
        }
    }
}

pub fn hide() {
    take();
}

pub fn hide_for_capture() {
    let window = WINDOW_HANDLE.get();
    if !window.is_null() && unsafe { IsWindowVisible(window) } != 0 {
        hide();
        unsafe {
            DwmFlush();
        }
    }
}

fn take() -> Option<Image> {
    let window = WINDOW_HANDLE.get();
    HOVER.set(false);
    if !window.is_null() {
        unsafe {
            KillTimer(window, 1);
            ShowWindow(window, SW_HIDE);
        }
    }
    THUMBNAIL.with_borrow_mut(Option::take)
}

fn layout(window: HWND) -> (RECT, RECT, RECT, RECT) {
    let scale = dpi(window);
    let mut bounds = RECT::default();
    unsafe {
        GetClientRect(window, &mut bounds);
    }
    let top = bounds.bottom - px(scale, 36);
    let margin = px(scale, 6);
    let image = RECT {
        left: margin,
        top: margin,
        right: bounds.right - margin,
        bottom: top,
    };
    let caption = RECT {
        left: px(scale, 13),
        top,
        right: bounds.right - px(scale, 36),
        bottom: bounds.bottom,
    };
    let close = RECT {
        left: caption.right,
        top,
        ..bounds
    };
    (bounds, image, caption, close)
}

fn paint(window: HWND, dc: HDC) {
    let (bounds, picture, caption, close) = layout(window);
    fill(dc, bounds, if HOVER.get() { BUTTON } else { BAR });
    fill(dc, picture, WINDOW);
    THUMBNAIL.with_borrow(|slot| {
        if let Some(image) = slot {
            image.paint(dc, fit(picture, image.bounds()), image.bounds());
        }
    });
    with_font(dc, dpi(window), 14, || {
        text(dc, w!("Открыть редактор"), caption, INK, DT_LEFT);
        text(dc, w!("×"), close, MUTED, DT_CENTER);
    });
    frame(dc, bounds, BUTTON);
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_ERASEBKGND => return 1,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_PAINT => buffered(window, |dc, _| paint(window, dc)),
        WM_LBUTTONUP => {
            if contains(layout(window).3, point(lp)) {
                hide();
            } else if let Some(image) = take()
                && let Err(problem) = editor::open(image)
            {
                app::report(&problem);
            }
        }
        WM_MOUSEMOVE if !HOVER.get() => unsafe {
            let mut leave = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            if TrackMouseEvent(&mut leave) != 0 {
                HOVER.set(true);
                KillTimer(window, 1);
                InvalidateRect(window, null(), 0);
            }
        },
        WM_MOUSELEAVE => unsafe {
            HOVER.set(false);
            if IsWindowVisible(window) != 0 {
                SetTimer(window, 1, LIFETIME, None);
                InvalidateRect(window, null(), 0);
            }
        },
        WM_TIMER if !HOVER.get() => hide(),
        WM_CLOSE | WM_RBUTTONUP => hide(),
        _ => return unsafe { DefWindowProcW(window, message, wp, lp) },
    }
    0
}
