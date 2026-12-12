use std::cell::{Cell, RefCell};
use std::io;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering::Relaxed;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::{
    app,
    capture::{Snapshot, shade},
    display::buffered_regions,
    keys::SELECTING,
    preview,
};

const BAR: u32 = 0x0024_1c17;
const BUTTON: u32 = 0x0038_3328;
const INK: u32 = 0x00f6_ede7;
const ACCENT: u32 = 0x00c5_df65;

struct Session {
    owner: HWND,
    snapshot: Snapshot,
    bar: RECT,
    dpi: i32,
    anchor: Option<POINT>,
    selection: Option<RECT>,
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(null_mut()) };
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

pub fn create(instance: HINSTANCE) -> io::Result<()> {
    unsafe {
        let class = w!("RustSnip.Overlay");
        if RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            lpszClassName: class,
            ..Default::default()
        }) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("RustSnip · Область снимка"),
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
        WINDOW.set(window);
        Ok(())
    }
}

fn pixels(dpi: i32, dip: i32) -> i32 {
    (dpi * dip + 48) / 96
}

pub fn open(owner: HWND) -> io::Result<()> {
    if SELECTING.load(Relaxed) {
        return Ok(());
    }
    preview::hide_for_capture();
    let snapshot = Snapshot::capture()?;
    let desktop = snapshot.bounds;
    let window = WINDOW.get();
    unsafe {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = if GetMonitorInfoW(monitor, &mut info) != 0 {
            info.rcMonitor
        } else {
            desktop
        };
        SetWindowPos(
            window,
            HWND_TOPMOST,
            monitor.left,
            monitor.top,
            1,
            1,
            SWP_NOACTIVATE,
        );
        let dpi = GetDpiForWindow(window).max(96) as i32;
        let width = pixels(dpi, 384).min(monitor.right - monitor.left);
        let left = monitor.left - desktop.left + (monitor.right - monitor.left - width) / 2;
        let top = monitor.top - desktop.top + pixels(dpi, 14);
        let bar = RECT {
            left,
            top,
            right: left + width,
            bottom: top + pixels(dpi, 40),
        };
        SESSION.with_borrow_mut(|state| {
            *state = Some(Session {
                snapshot,
                owner,
                dpi,
                bar,
                anchor: None,
                selection: None,
            })
        });
        SELECTING.store(true, Relaxed);
        if SetWindowPos(
            window,
            HWND_TOPMOST,
            desktop.left,
            desktop.top,
            desktop.right - desktop.left,
            desktop.bottom - desktop.top,
            SWP_SHOWWINDOW,
        ) == 0
        {
            let error = io::Error::last_os_error();
            cancel();
            return Err(error);
        }
        SetForegroundWindow(window);
        SetFocus(window);
        InvalidateRect(window, null(), 0);
        UpdateWindow(window);
    }
    Ok(())
}

fn close() -> Option<Session> {
    SELECTING.store(false, Relaxed);
    let state = SESSION.with_borrow_mut(Option::take);
    if state.is_some() {
        let window = WINDOW.get();
        unsafe {
            if GetCapture() == window {
                ReleaseCapture();
            }
            ShowWindow(window, SW_HIDE);
        }
    }
    state
}

pub fn cancel() {
    close();
}

fn finish(selection: RECT) {
    if let Some(state) = close()
        && selection.right > selection.left
        && selection.bottom > selection.top
    {
        let image = state.snapshot.image(selection);
        let owner = state.owner;
        drop(state);
        let copied = image.copy(owner, image.bounds());
        preview::show(image);
        if let Err(problem) = copied {
            app::report(&problem);
        }
    }
}

fn full_screen() {
    let region = SESSION.with_borrow(|state| {
        state.as_ref().map(|state| RECT {
            left: 0,
            top: 0,
            right: state.snapshot.bounds.right - state.snapshot.bounds.left,
            bottom: state.snapshot.bounds.bottom - state.snapshot.bounds.top,
        })
    });
    if let Some(region) = region {
        finish(region);
    }
}

fn point(lparam: LPARAM) -> POINT {
    POINT {
        x: lparam as i16 as i32,
        y: (lparam >> 16) as i16 as i32,
    }
}

fn selection(a: POINT, b: POINT, width: i32, height: i32) -> RECT {
    RECT {
        left: a.x.min(b.x).clamp(0, width),
        top: a.y.min(b.y).clamp(0, height),
        right: a.x.max(b.x).clamp(0, width),
        bottom: a.y.max(b.y).clamp(0, height),
    }
}

fn fill(dc: HDC, area: RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &area, brush);
        DeleteObject(brush);
    }
}

fn labels(bar: RECT, dpi: i32) -> (RECT, RECT, RECT) {
    let close_at = bar.right - pixels(dpi, 38);
    let full_at = close_at - pixels(dpi, 104);
    (
        RECT {
            left: bar.left + pixels(dpi, 11),
            right: full_at,
            ..bar
        },
        RECT {
            left: full_at,
            right: close_at,
            ..bar
        },
        RECT {
            left: close_at,
            ..bar
        },
    )
}

fn toolbar(dc: HDC, bar: RECT, dpi: i32) {
    let (hint, full, close) = labels(bar, dpi);
    fill(dc, bar, BAR);
    fill(dc, full, BUTTON);
    unsafe {
        let font = CreateFontW(
            -pixels(dpi, 14),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            DEFAULT_QUALITY as u32,
            0,
            w!("Segoe UI"),
        );
        let previous = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, INK);
        let mut hint = hint;
        let mut full = full;
        let mut close = close;
        let flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
        DrawTextW(
            dc,
            w!("Выдели область экрана"),
            -1,
            &mut hint,
            flags | DT_END_ELLIPSIS,
        );
        DrawTextW(dc, w!("Весь экран"), -1, &mut full, flags | DT_CENTER);
        DrawTextW(dc, w!("×"), -1, &mut close, flags | DT_CENTER);
        if !font.is_null() {
            SelectObject(dc, previous);
            DeleteObject(font);
        }
    }
}

fn paint(dc: HDC, damage: RECT) {
    SESSION.with_borrow(|state| {
        let Some(state) = state.as_ref() else { return };
        unsafe {
            BitBlt(
                dc,
                damage.left,
                damage.top,
                damage.right - damage.left,
                damage.bottom - damage.top,
                state.snapshot.dc,
                damage.left,
                damage.top,
                SRCCOPY,
            );
        }
        if let Some(region) = state.selection {
            unsafe {
                let save = SaveDC(dc);
                if save != 0 {
                    ExcludeClipRect(dc, region.left, region.top, region.right, region.bottom);
                    shade(dc, damage);
                    RestoreDC(dc, save);
                }
                SetDCBrushColor(dc, ACCENT);
                FrameRect(dc, &region, GetStockObject(DC_BRUSH));
            }
        } else {
            shade(dc, damage);
        }
        if state.selection.is_none() && state.anchor.is_none() {
            toolbar(dc, state.bar, state.dpi);
        }
    });
}

fn hit(rect: RECT, point: POINT) -> bool {
    (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
}

fn start_drag(window: HWND, p: POINT) {
    let action = SESSION.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        if hit(state.bar, p) {
            let (_, full, close) = labels(state.bar, state.dpi);
            return if hit(full, p) {
                Some(1)
            } else if hit(close, p) {
                Some(2)
            } else {
                None
            };
        }
        state.anchor = Some(p);
        Some(0)
    });
    match action {
        Some(1) => full_screen(),
        Some(2) => cancel(),
        Some(0) => unsafe {
            SetCapture(window);
            SESSION.with_borrow(|state| {
                if let Some(state) = state.as_ref() {
                    InvalidateRect(window, &state.bar, 0);
                }
            });
        },
        _ => {}
    }
}

fn damage_strips(old: RECT, next: RECT) -> [RECT; 4] {
    let vertical = |a: i32, b: i32| RECT {
        left: a.min(b) - 1,
        right: a.max(b) + 1,
        top: old.top.min(next.top),
        bottom: old.bottom.max(next.bottom),
    };
    let horizontal = |a: i32, b: i32| RECT {
        left: old.left.min(next.left),
        right: old.right.max(next.right),
        top: a.min(b) - 1,
        bottom: a.max(b) + 1,
    };
    let strip = |a, b, area| if a == b { RECT::default() } else { area };
    [
        strip(old.left, next.left, vertical(old.left, next.left)),
        strip(old.right, next.right, vertical(old.right, next.right)),
        strip(old.top, next.top, horizontal(old.top, next.top)),
        strip(old.bottom, next.bottom, horizontal(old.bottom, next.bottom)),
    ]
}

fn track(window: HWND, p: POINT) -> Option<RECT> {
    SESSION.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        let next = selection(
            state.anchor?,
            p,
            state.snapshot.bounds.right - state.snapshot.bounds.left,
            state.snapshot.bounds.bottom - state.snapshot.bounds.top,
        );
        if let Some(previous) = state.selection
            && previous.left == next.left
            && previous.top == next.top
            && previous.right == next.right
            && previous.bottom == next.bottom
        {
            return Some(next);
        }
        unsafe {
            if let Some(previous) = state.selection {
                for area in damage_strips(previous, next) {
                    if area.right > area.left && area.bottom > area.top {
                        InvalidateRect(window, &area, 0);
                    }
                }
            } else {
                InvalidateRect(window, &next, 0);
            }
        }
        state.selection = Some(next);
        Some(next)
    })
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_ERASEBKGND => return 1,
        WM_PAINT => buffered_regions(window, paint),
        WM_LBUTTONDOWN => start_drag(window, point(lp)),
        WM_MOUSEMOVE => {
            track(window, point(lp));
        }
        WM_LBUTTONUP => {
            if let Some(region) = track(window, point(lp)) {
                finish(region);
            }
        }
        WM_KEYDOWN if wp == VK_RETURN as WPARAM => full_screen(),
        WM_KEYDOWN if wp == VK_ESCAPE as WPARAM => cancel(),
        WM_CANCELMODE | WM_CAPTURECHANGED | WM_RBUTTONUP | WM_CLOSE => cancel(),
        _ => return unsafe { DefWindowProcW(window, message, wp, lp) },
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damage_covers_changed_fill_and_border_in_every_direction() {
        let anchor = POINT { x: 5, y: 5 };
        let rect = |x, y| selection(anchor, POINT { x, y }, 12, 12);
        let shade = |r: RECT, p: POINT| {
            if !hit(r, p) {
                0
            } else if p.x == r.left || p.x == r.right - 1 || p.y == r.top || p.y == r.bottom - 1 {
                1
            } else {
                2
            }
        };
        for old in [rect(1, 1), rect(11, 11), rect(5, 5), rect(4, 8)] {
            for next in [rect(1, 10), rect(5, 5), rect(8, 3), rect(11, 10)] {
                let areas = damage_strips(old, next);
                for x in 0..12 {
                    for y in 0..12 {
                        let p = POINT { x, y };
                        if shade(old, p) != shade(next, p) {
                            assert!(areas.iter().any(|&a| hit(a, p)));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn backwards_drag_is_normalized_and_clipped() {
        let rect = selection(POINT { x: 875, y: 495 }, POINT { x: -40, y: 100 }, 800, 600);
        assert_eq!(
            (rect.left, rect.top, rect.right, rect.bottom),
            (0, 100, 800, 495)
        );
    }
}
