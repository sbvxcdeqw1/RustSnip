use std::cell::RefCell;
use std::collections::{HashMap, VecDeque, hash_map::Entry};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{PCWSTR, w};

use super::{app, capture::Image, display::*};

const CLASS: PCWSTR = w!("RustSnip.Editor");
const PALETTE: [u32; 3] = [0xfff0_5961, 0xff4a_b7ff, 0xff28_ce9c];
const UNDO_DEPTH: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pen,
    Marker,
    Crop,
}

#[derive(Clone, Copy)]
enum Command {
    Tool(Tool),
    Ink(usize),
    Undo,
    Copy,
    Save,
}

type Pixels = HashMap<usize, u32>;

enum Change {
    Stroke(Pixels),
    Crop(RECT),
}

enum Gesture {
    Stroke {
        pixels: Pixels,
        last: POINT,
        ink: u32,
        radius: i32,
        alpha: u32,
    },
    Crop {
        start: POINT,
        end: POINT,
    },
}

struct Document {
    image: Image,
    crop: RECT,
    history: VecDeque<Change>,
    gesture: Option<Gesture>,
    tool: Tool,
    ink: usize,
}

impl Document {
    fn new(image: Image) -> Self {
        let crop = image.bounds();
        Self {
            image,
            crop,
            history: VecDeque::new(),
            gesture: None,
            tool: Tool::Pen,
            ink: 0,
        }
    }

    fn start(&mut self, point: POINT) {
        self.gesture = Some(match self.tool {
            Tool::Crop => Gesture::Crop {
                start: point,
                end: point,
            },
            Tool::Pen | Tool::Marker => {
                let marker = self.tool == Tool::Marker;
                Gesture::Stroke {
                    pixels: HashMap::new(),
                    last: point,
                    ink: if marker {
                        0xffff_e45a
                    } else {
                        PALETTE[self.ink]
                    },
                    radius: if marker { 8 } else { 2 },
                    alpha: if marker { 105 } else { 255 },
                }
            }
        });
        self.update(point);
    }

    fn update(&mut self, point: POINT) {
        match self.gesture.as_mut() {
            Some(Gesture::Crop { end, .. }) => *end = point,
            Some(Gesture::Stroke {
                pixels,
                last,
                ink,
                radius,
                alpha,
            }) => {
                let color = *ink;
                let opacity = *alpha;
                let radius = *radius;
                line(*last, point, |center| {
                    for y in (center.y - radius).max(self.crop.top)
                        ..=(center.y + radius).min(self.crop.bottom - 1)
                    {
                        for x in (center.x - radius).max(self.crop.left)
                            ..=(center.x + radius).min(self.crop.right - 1)
                        {
                            if (x - center.x).pow(2) + (y - center.y).pow(2) > radius.pow(2) {
                                continue;
                            }
                            let index = y as usize * self.image.width as usize + x as usize;
                            if let Entry::Vacant(previous) = pixels.entry(index) {
                                let pixel = &mut self.image.pixels[index];
                                previous.insert(*pixel);
                                *pixel = blend(*pixel, color, opacity);
                            }
                        }
                    }
                });
                *last = point;
            }
            None => {}
        }
    }

    fn finish(&mut self, point: POINT) {
        self.update(point);
        let change = match self.gesture.take() {
            Some(Gesture::Stroke { pixels, .. }) if !pixels.is_empty() => Change::Stroke(pixels),
            Some(Gesture::Crop { start, end }) if start.x != end.x && start.y != end.y => {
                let previous = self.crop;
                self.crop = between(start, end);
                self.tool = Tool::Pen;
                Change::Crop(previous)
            }
            _ => return,
        };
        if self.history.len() >= UNDO_DEPTH {
            self.history.pop_front();
        }
        self.history.push_back(change);
    }

    fn restore(&mut self, pixels: Pixels) {
        for (index, color) in pixels {
            self.image.pixels[index] = color;
        }
    }

    fn cancel(&mut self) {
        if let Some(Gesture::Stroke { pixels, .. }) = self.gesture.take() {
            self.restore(pixels);
        }
    }

    fn undo(&mut self) {
        if self.gesture.is_some() {
            self.cancel();
        } else {
            match self.history.pop_back() {
                Some(Change::Stroke(pixels)) => self.restore(pixels),
                Some(Change::Crop(previous)) => self.crop = previous,
                None => {}
            }
        }
    }
}

thread_local! {
    static DOCUMENTS: RefCell<HashMap<usize, Document>> = RefCell::new(HashMap::new());
}

#[cfg(test)]
pub(super) fn test_window() -> HWND {
    DOCUMENTS.with_borrow(|docs| docs.keys().next().copied().unwrap_or(0) as HWND)
}

fn blend(base: u32, color: u32, alpha: u32) -> u32 {
    let channel = |shift: u32| -> u32 {
        (((base >> shift) & 255) * (255 - alpha) + ((color >> shift) & 255) * alpha + 127) / 255
    };
    0xff00_0000 | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn line(mut point: POINT, end: POINT, mut paint: impl FnMut(POINT)) {
    let dx = (end.x - point.x).abs();
    let dy = -(end.y - point.y).abs();
    let sx = (end.x - point.x).signum();
    let sy = (end.y - point.y).signum();
    let mut error = dx + dy;
    loop {
        paint(point);
        if point.x == end.x && point.y == end.y {
            break;
        }
        let slope = 2 * error;
        if slope >= dy {
            error += dy;
            point.x += sx;
        }
        if slope <= dx {
            error += dx;
            point.y += sy;
        }
    }
}

fn between(start: POINT, end: POINT) -> RECT {
    RECT {
        left: start.x.min(end.x),
        top: start.y.min(end.y),
        right: start.x.max(end.x) + 1,
        bottom: start.y.max(end.y) + 1,
    }
}

pub fn register(instance: HINSTANCE) -> io::Result<()> {
    let result = unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hIcon: app::icon(instance, false),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: CLASS,
            ..Default::default()
        })
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn open(image: Image) -> io::Result<()> {
    let window = unsafe {
        CreateWindowExW(
            0,
            CLASS,
            w!("RustSnip · Редактор"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1000,
            680,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    DOCUMENTS.with_borrow_mut(|documents| documents.insert(window as usize, Document::new(image)));
    unsafe {
        let dark: i32 = 1;
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const dark).cast(),
            size_of_val(&dark) as u32,
        );
        SetWindowPos(
            window,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        SetForegroundWindow(window);
    }
    Ok(())
}

fn client(window: HWND) -> RECT {
    let mut area = RECT::default();
    unsafe {
        GetClientRect(window, &mut area);
    }
    area
}

fn canvas(window: HWND, crop: RECT) -> RECT {
    let dpi = dpi(window);
    let area = client(window);
    fit(
        RECT {
            left: px(dpi, 12),
            right: area.right - px(dpi, 12),
            top: px(dpi, 59),
            bottom: area.bottom - px(dpi, 12),
        },
        crop,
    )
}

fn buttons(window: HWND) -> [(Command, PCWSTR, RECT); 9] {
    let scale = dpi(window);
    let mut left = px(scale, 9);
    [
        (Command::Tool(Tool::Pen), w!("Перо"), 56),
        (Command::Tool(Tool::Marker), w!("Маркер"), 67),
        (Command::Tool(Tool::Crop), w!("Обрезать"), 80),
        (Command::Ink(0), w!("Красный"), 24),
        (Command::Ink(1), w!("Синий"), 24),
        (Command::Ink(2), w!("Зелёный"), 24),
        (Command::Undo, w!("Отменить"), 79),
        (Command::Copy, w!("Копировать"), 91),
        (Command::Save, w!("Сохранить"), 85),
    ]
    .map(|(command, label, size)| {
        let right = left + px(scale, size);
        let rect = RECT {
            left,
            top: px(scale, 9),
            right,
            bottom: px(scale, 40),
        };
        left = right + px(scale, 5);
        (command, label, rect)
    })
}

fn to_image(point: POINT, canvas: RECT, crop: RECT) -> POINT {
    POINT {
        x: crop.left
            + ((i64::from(point.x - canvas.left) * i64::from(width(crop)))
                / i64::from(width(canvas)))
            .clamp(0, i64::from(width(crop) - 1)) as i32,
        y: crop.top
            + ((i64::from(point.y - canvas.top) * i64::from(height(crop)))
                / i64::from(height(canvas)))
            .clamp(0, i64::from(height(crop) - 1)) as i32,
    }
}

fn to_screen(region: RECT, canvas: RECT, crop: RECT) -> RECT {
    let x = |p| {
        canvas.left
            + (i64::from(p - crop.left) * i64::from(width(canvas)) / i64::from(width(crop))) as i32
    };
    let y = |p| {
        canvas.top
            + (i64::from(p - crop.top) * i64::from(height(canvas)) / i64::from(height(crop))) as i32
    };
    RECT {
        left: x(region.left),
        top: y(region.top),
        right: x(region.right),
        bottom: y(region.bottom),
    }
}

fn paint(window: HWND, dc: HDC) {
    DOCUMENTS.with_borrow(|documents| {
        let Some(document) = documents.get(&(window as usize)) else {
            return;
        };
        let area = client(window);
        let scale = dpi(window);
        fill(dc, area, WINDOW);
        fill(
            dc,
            RECT {
                bottom: px(scale, 48),
                ..area
            },
            BAR,
        );
        let canvas = canvas(window, document.crop);
        document.image.paint(dc, canvas, document.crop);
        if let Some(Gesture::Crop { start, end }) = document.gesture {
            frame(
                dc,
                to_screen(between(start, end), canvas, document.crop),
                ACCENT,
            );
        }
        with_font(dc, scale, 14, || {
            for (command, label, rect) in buttons(window) {
                match command {
                    Command::Ink(index) => {
                        let padding = px(scale, 4);
                        let swatch = RECT {
                            left: rect.left + padding,
                            right: rect.right - padding,
                            top: rect.top + 2 * padding,
                            bottom: rect.bottom - 2 * padding,
                        };
                        let color = PALETTE[index];
                        let bgr =
                            ((color >> 16) & 255) | (color & 0x00ff00) | ((color & 255) << 16);
                        fill(dc, swatch, bgr);
                        if document.ink == index && document.tool == Tool::Pen {
                            frame(dc, rect, ACCENT);
                        }
                    }
                    _ => {
                        let active =
                            matches!(command, Command::Tool(tool) if document.tool == tool);
                        fill(dc, rect, BUTTON);
                        if active {
                            frame(dc, rect, ACCENT);
                        }
                        let color =
                            if matches!(command, Command::Undo) && document.history.is_empty() {
                                MUTED
                            } else {
                                INK
                            };
                        text(dc, label, rect, color, DT_CENTER);
                    }
                }
            }
        });
    });
}

fn save_dialog(window: HWND) -> Option<PathBuf> {
    let mut name = vec![0u16; 32768];
    for (slot, unit) in name.iter_mut().zip("Снимок.png".encode_utf16()) {
        *slot = unit;
    }
    let filter: Vec<u16> = "PNG (*.png)\0*.png\0\0".encode_utf16().collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: window,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: name.as_mut_ptr(),
        nMaxFile: name.len() as u32,
        lpstrDefExt: w!("png"),
        lpstrTitle: w!("Сохранить снимок"),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let end = name.iter().position(|&unit| unit == 0)?;
    Some(PathBuf::from(std::ffi::OsString::from_wide(&name[..end])))
}

fn command(window: HWND, action: Command) {
    let path = if matches!(action, Command::Save) {
        let Some(path) = save_dialog(window) else {
            return;
        };
        Some(path)
    } else {
        None
    };
    let result = DOCUMENTS.with_borrow_mut(|documents| {
        let Some(document) = documents.get_mut(&(window as usize)) else {
            return Ok(());
        };
        match action {
            Command::Ink(ink) => {
                document.ink = ink;
                document.tool = Tool::Pen;
            }
            Command::Tool(tool) => document.tool = tool,
            Command::Undo => document.undo(),
            Command::Copy => return document.image.copy(window, document.crop),
            Command::Save => {
                if let Some(path) = path {
                    return document.image.save_png(&path, document.crop);
                }
            }
        }
        Ok(())
    });
    if let Err(problem) = result {
        app::report(&problem);
    }
    unsafe {
        InvalidateRect(window, null(), 0);
    }
}

fn drag(window: HWND, point: POINT, message: u32) {
    let changed = DOCUMENTS.with_borrow_mut(|documents| {
        let Some(document) = documents.get_mut(&(window as usize)) else {
            return false;
        };
        let canvas = canvas(window, document.crop);
        let input = to_image(point, canvas, document.crop);
        match message {
            WM_LBUTTONDOWN if contains(canvas, point) => document.start(input),
            WM_MOUSEMOVE if document.gesture.is_some() => document.update(input),
            WM_LBUTTONUP if document.gesture.is_some() => document.finish(input),
            _ => return false,
        }
        true
    });
    // Undo may already have cancelled a stroke before the mouse was released.
    if message == WM_LBUTTONUP && unsafe { GetCapture() } == window {
        unsafe {
            ReleaseCapture();
        }
    }
    if changed {
        unsafe {
            if message == WM_LBUTTONDOWN {
                SetCapture(window);
            }

            InvalidateRect(window, null(), 0);
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_ERASEBKGND => return 1,
        WM_PAINT => buffered(window, |dc, _| paint(window, dc)),
        WM_GETMINMAXINFO => unsafe {
            let size = &mut *(lp as *mut MINMAXINFO);
            size.ptMinTrackSize.x = px(dpi(window), 615);
            size.ptMinTrackSize.y = px(dpi(window), 280);
        },
        WM_DPICHANGED => unsafe {
            let area = *(lp as *const RECT);
            SetWindowPos(
                window,
                null_mut(),
                area.left,
                area.top,
                width(area),
                height(area),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        },
        WM_SIZE => unsafe {
            InvalidateRect(window, null(), 0);
        },
        WM_LBUTTONDOWN => {
            if let Some((action, _, _)) = buttons(window)
                .into_iter()
                .find(|&(_, _, area)| contains(area, point(lp)))
            {
                command(window, action);
            } else {
                drag(window, point(lp), message);
            }
        }
        WM_MOUSEMOVE | WM_LBUTTONUP => drag(window, point(lp), message),
        WM_KEYDOWN if unsafe { GetAsyncKeyState(VK_CONTROL as i32) } < 0 => match wp as u8 {
            b'Z' => command(window, Command::Undo),
            b'C' => command(window, Command::Copy),
            b'S' => command(window, Command::Save),
            _ => {}
        },
        WM_KEYDOWN if wp == VK_ESCAPE as WPARAM => unsafe {
            if GetCapture() == window {
                ReleaseCapture();
            }
        },
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            DOCUMENTS.with_borrow_mut(|documents| {
                if let Some(document) = documents.get_mut(&(window as usize)) {
                    document.cancel();
                }
            });
            unsafe {
                InvalidateRect(window, null(), 0);
            }
        }
        WM_NCDESTROY => {
            DOCUMENTS.with_borrow_mut(|documents| documents.remove(&(window as usize)));
            return unsafe { DefWindowProcW(window, message, wp, lp) };
        }
        _ => return unsafe { DefWindowProcW(window, message, wp, lp) },
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_crop_and_undo_preserve_original_pixels() {
        let mut document = Document::new(Image {
            width: 32,
            height: 24,
            pixels: vec![0xff12_1212; 768],
        });
        document.start(POINT { x: 4, y: 5 });
        document.finish(POINT { x: 14, y: 5 });
        assert_eq!(document.image.pixels[5 * 32 + 10], PALETTE[0]);
        document.tool = Tool::Crop;
        document.start(POINT { x: 27, y: 17 });
        document.finish(POINT { x: 4, y: 2 });
        assert_eq!(
            (
                document.crop.left,
                document.crop.top,
                width(document.crop),
                height(document.crop)
            ),
            (4, 2, 24, 16)
        );
        document.undo();
        assert_eq!((width(document.crop), height(document.crop)), (32, 24));
        document.undo();
        assert!(
            document
                .image
                .pixels
                .iter()
                .all(|&pixel| pixel == 0xff12_1212)
        );
    }
}
