use std::ptr::null;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::{
    BPBF_COMPATIBLEBITMAP, BeginBufferedPaint, EndBufferedPaint,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::core::PCWSTR;

pub const WINDOW: u32 = 0x001d_1713;
pub const BAR: u32 = 0x0024_1c17;
pub const BUTTON: u32 = 0x0038_3328;
pub const INK: u32 = 0x00f6_ede7;
pub const ACCENT: u32 = 0x00c5_df65;
pub const MUTED: u32 = 0x00bf_af9d;

pub fn dpi(window: HWND) -> i32 {
    unsafe { GetDpiForWindow(window).max(96) as i32 }
}

pub fn px(dpi: i32, dip: i32) -> i32 {
    (dpi * dip + 48) / 96
}

pub fn width(rect: RECT) -> i32 {
    rect.right - rect.left
}
pub fn height(rect: RECT) -> i32 {
    rect.bottom - rect.top
}

pub fn contains(rect: RECT, point: POINT) -> bool {
    (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
}

pub fn point(message: isize) -> POINT {
    POINT {
        x: message as i16 as i32,
        y: (message >> 16) as i16 as i32,
    }
}

pub fn fit(bounds: RECT, image: RECT) -> RECT {
    let (w, h) = (width(bounds).max(1), height(bounds).max(1));
    let (source_w, source_h) = (i64::from(width(image)), i64::from(height(image)));
    let (w, h) = if i64::from(w) * source_h <= i64::from(h) * source_w {
        (w, ((i64::from(w) * source_h / source_w) as i32).max(1))
    } else {
        (((i64::from(h) * source_w / source_h) as i32).max(1), h)
    };
    let left = bounds.left + (width(bounds) - w) / 2;
    let top = bounds.top + (height(bounds) - h) / 2;
    RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

pub fn fill(dc: HDC, area: RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &area, brush);
        DeleteObject(brush);
    }
}

pub fn frame(dc: HDC, area: RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FrameRect(dc, &area, brush);
        DeleteObject(brush);
    }
}

pub fn text(dc: HDC, label: PCWSTR, mut area: RECT, color: u32, alignment: u32) {
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            label,
            -1,
            &mut area,
            DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | alignment,
        );
    }
}

pub fn with_font(dc: HDC, dpi: i32, size: i32, draw: impl FnOnce()) {
    unsafe {
        let font = CreateFontW(
            -px(dpi, size),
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
            windows_sys::core::w!("Segoe UI"),
        );
        if font.is_null() {
            draw();
            return;
        }
        let previous = SelectObject(dc, font);
        draw();
        SelectObject(dc, previous);
        DeleteObject(font);
    }
}

pub fn buffered(window: HWND, draw: impl FnOnce(HDC, RECT)) {
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut paint);
        buffered_rect(dc, paint.rcPaint, draw);
        EndPaint(window, &paint);
    }
}

// A diagonal drag normally invalidates an L shape. Buffering its bounding
// box would allocate and shade nearly the whole screen on every mouse move.
pub fn buffered_regions(window: HWND, draw: impl Fn(HDC, RECT)) {
    #[repr(C)]
    #[derive(Default)]
    struct Bands {
        header: RGNDATAHEADER,
        rects: [RECT; 16],
    }
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        let mut bands = Bands::default();
        let split = !region.is_null()
            && GetUpdateRgn(window, region, 0) == COMPLEXREGION
            && GetRegionData(region, size_of::<Bands>() as u32, (&raw mut bands).cast()) != 0
            && (1..=bands.rects.len()).contains(&(bands.header.nCount as usize));
        DeleteObject(region);
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut paint);
        if split {
            for &area in &bands.rects[..bands.header.nCount as usize] {
                buffered_rect(dc, area, &draw);
            }
        } else {
            buffered_rect(dc, paint.rcPaint, draw);
        }
        EndPaint(window, &paint);
    }
}

fn buffered_rect(dc: HDC, area: RECT, draw: impl FnOnce(HDC, RECT)) {
    unsafe {
        if !dc.is_null() && width(area) > 0 && height(area) > 0 {
            let mut offscreen = std::ptr::null_mut();
            let buffer =
                BeginBufferedPaint(dc, &area, BPBF_COMPATIBLEBITMAP, null(), &mut offscreen);
            if buffer != 0 && !offscreen.is_null() {
                draw(offscreen, area);
                EndBufferedPaint(buffer, 1);
            } else {
                draw(dc, area);
                if buffer != 0 {
                    EndBufferedPaint(buffer, 0);
                }
            }
        }
    }
}
