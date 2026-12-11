use std::io::{self, Write};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Foundation::{HANDLE, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_DIB;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct Snapshot {
    pub bounds: RECT,
    pub dc: HDC,
    pixels: *const u32,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Snapshot {
    pub fn capture() -> io::Result<Self> {
        unsafe {
            let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if width <= 0 || height <= 0 {
                return Err(io::Error::other("Windows не вернула размеры экранов."));
            }
            let screen = GetDC(null_mut());
            if screen.is_null() {
                return Err(io::Error::last_os_error());
            }
            let captured = Self::from_screen(screen, left, top, width, height);
            ReleaseDC(null_mut(), screen);
            captured
        }
    }

    fn from_screen(screen: HDC, left: i32, top: i32, width: i32, height: i32) -> io::Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: header(width, -height),
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(screen);
            if dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut pixels = null_mut();
            let bitmap =
                CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bitmap.is_null() || pixels.is_null() {
                let error = io::Error::last_os_error();
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return Err(error);
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() || previous as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return Err(io::Error::other("Не удалось подготовить буфер снимка."));
            }
            let snapshot = Self {
                bounds: RECT {
                    left,
                    top,
                    right: left + width,
                    bottom: top + height,
                },
                dc,
                bitmap,
                pixels: pixels.cast(),
                previous,
            };
            if BitBlt(
                dc,
                0,
                0,
                width,
                height,
                screen,
                left,
                top,
                SRCCOPY | CAPTUREBLT,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            GdiFlush();
            Ok(snapshot)
        }
    }

    pub fn image(&self, selection: RECT) -> Image {
        let source_width = (self.bounds.right - self.bounds.left) as usize;
        let source_height = (self.bounds.bottom - self.bounds.top) as usize;
        let source =
            unsafe { std::slice::from_raw_parts(self.pixels, source_width * source_height) };
        let width = selection.right - selection.left;
        let height = selection.bottom - selection.top;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for y in selection.top..selection.bottom {
            let start = y as usize * source_width + selection.left as usize;
            pixels.extend_from_slice(&source[start..start + width as usize]);
        }
        Image {
            width,
            height,
            pixels,
        }
    }
}

pub struct Image {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u32>,
}

impl Image {
    pub fn bounds(&self) -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: self.width,
            bottom: self.height,
        }
    }

    pub fn paint(&self, dc: HDC, area: RECT, selection: RECT) {
        let rows = &self.pixels[selection.top as usize * self.width as usize..];
        let rows_height = selection.bottom - selection.top;
        let info = BITMAPINFO {
            bmiHeader: header(self.width, -rows_height),
            ..Default::default()
        };
        unsafe {
            SetStretchBltMode(dc, COLORONCOLOR);
            StretchDIBits(
                dc,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                selection.left,
                0,
                selection.right - selection.left,
                rows_height,
                rows.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }

    pub fn save_png(&self, path: &Path, selection: RECT) -> io::Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temporary = path.with_extension(format!(
            "rustsnip-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        let result = self
            .encode_png(file, selection)
            .and_then(|()| std::fs::rename(&temporary, path));
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }

    fn encode_png(&self, output: impl Write, selection: RECT) -> io::Result<()> {
        let width = (selection.right - selection.left) as usize;
        let height = (selection.bottom - selection.top) as u32;
        let mut encoder = png::Encoder::new(output, width as u32, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(io::Error::other)?;
        let mut row = vec![0; width * 3];
        {
            let mut stream = writer.stream_writer().map_err(io::Error::other)?;
            for y in selection.top..selection.bottom {
                let offset = y as usize * self.width as usize + selection.left as usize;
                for (rgb, &pixel) in row
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(&self.pixels[offset..offset + width])
                {
                    rgb.copy_from_slice(&[(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8]);
                }
                stream.write_all(&row)?;
            }
            stream.finish().map_err(io::Error::other)?;
        }
        writer.finish().map_err(io::Error::other)
    }

    pub fn copy(&self, owner: HWND, selection: RECT) -> io::Result<()> {
        let width = (selection.right - selection.left) as usize;
        let height = (selection.bottom - selection.top) as usize;
        let size = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(size_of::<u32>()))
            .and_then(|bytes| bytes.checked_add(size_of::<BITMAPINFOHEADER>()))
            .ok_or_else(|| io::Error::other("Снимок слишком большой для буфера обмена."))?;
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, size);
            if memory.is_null() {
                return Err(io::Error::last_os_error());
            }
            let block = GlobalLock(memory).cast::<BITMAPINFOHEADER>();
            if block.is_null() {
                let error = io::Error::last_os_error();
                GlobalFree(memory);
                return Err(error);
            }
            block.write(header(width as i32, height as i32));
            let target = std::slice::from_raw_parts_mut(block.add(1).cast::<u32>(), width * height);
            copy_pixels(&self.pixels, self.width as usize, selection, target);
            GlobalUnlock(memory);
            let result = publish(owner, memory);
            if result.is_err() {
                GlobalFree(memory);
            }
            result
        }
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn header(width: i32, height: i32) -> BITMAPINFOHEADER {
    BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..Default::default()
    }
}

fn copy_pixels(source: &[u32], stride: usize, region: RECT, target: &mut [u32]) {
    let width = (region.right - region.left) as usize;
    for (row, y) in target
        .chunks_exact_mut(width)
        .zip((region.top..region.bottom).rev())
    {
        let start = y as usize * stride + region.left as usize;
        for (destination, &pixel) in row.iter_mut().zip(&source[start..start + width]) {
            *destination = pixel | 0xff00_0000;
        }
    }
}

fn publish(owner: HWND, memory: HANDLE) -> io::Result<()> {
    for attempt in 0..8 {
        unsafe {
            if OpenClipboard(owner) != 0 {
                let result = if EmptyClipboard() != 0
                    && !SetClipboardData(u32::from(CF_DIB), memory).is_null()
                {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                };
                CloseClipboard();
                return result;
            }
        }
        if attempt != 7 {
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
    }
    Err(io::Error::other("Буфер обмена занят. Повтори захват."))
}

pub fn shade(destination: HDC, rect: RECT) {
    unsafe {
        let black = CreateCompatibleDC(destination);
        if black.is_null() {
            return;
        }
        let pixel = CreateCompatibleBitmap(destination, 1, 1);
        if !pixel.is_null() {
            let previous = SelectObject(black, pixel);
            PatBlt(black, 0, 0, 1, 1, BLACKNESS);
            GdiAlphaBlend(
                destination,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                black,
                0,
                0,
                1,
                1,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 118,
                    AlphaFormat: 0,
                },
            );
            SelectObject(black, previous);
            DeleteObject(pixel);
        }
        DeleteDC(black);
    }
}

#[cfg(test)]
pub fn assert_private_station() {
    use windows_sys::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_NAME,
    };
    unsafe {
        let mut station = [0u16; 128];
        let mut required = 0;
        assert_ne!(
            GetUserObjectInformationW(
                GetProcessWindowStation(),
                UOI_NAME,
                station.as_mut_ptr().cast(),
                size_of_val(&station) as u32,
                &mut required,
            ),
            0
        );
        assert!(String::from_utf16_lossy(&station).starts_with("RustSnipTest-"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_rows_are_bottom_up_and_have_opaque_pixels() {
        let source = [1, 2, 3, 4, 5, 6, 7, 8, 9];
        let mut target = [0; 4];
        copy_pixels(
            &source,
            3,
            RECT {
                left: 1,
                top: 0,
                right: 3,
                bottom: 2,
            },
            &mut target,
        );
        assert_eq!(target, [0xff00_0005, 0xff00_0006, 0xff00_0002, 0xff00_0003]);
    }

    #[test]
    fn png_export_preserves_crop_and_rgb_order() {
        let image = Image {
            width: 3,
            height: 2,
            pixels: vec![0x123456, 0xff0000, 0x00ff00, 0x654321, 0x0000ff, 0xffffff],
        };
        let crop = RECT {
            left: 1,
            top: 0,
            right: 3,
            bottom: 2,
        };
        let mut png = Vec::new();
        image.encode_png(&mut png, crop).unwrap();
        let mut reader = png::Decoder::new(io::Cursor::new(png)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let output = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((output.width, output.height), (2, 2));
        assert_eq!(pixels, [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    }

    #[test]
    fn preview_paints_the_selected_rows_in_top_down_order() {
        let image = Image {
            width: 1,
            height: 3,
            pixels: vec![0x00ff0000, 0x0000ff00, 0x000000ff],
        };
        let area = RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 2,
        };
        let crop = RECT {
            top: 1,
            bottom: 3,
            ..area
        };
        let info = BITMAPINFO {
            bmiHeader: header(1, -2),
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null());
            let previous = SelectObject(dc, bitmap);
            image.paint(dc, area, crop);
            assert_eq!(GetPixel(dc, 0, 0), 0x0000ff00);
            assert_eq!(GetPixel(dc, 0, 1), 0x00ff0000);
            SelectObject(dc, previous);
            DeleteObject(bitmap);
            DeleteDC(dc);
        }
    }

    #[test]
    #[ignore = "requires a private Windows window station"]
    fn clipboard_round_trip_on_private_station() {
        use std::ptr::null;
        use windows_sys::core::w;

        assert_private_station();
        unsafe {
            let owner = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("RustSnip clipboard test"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!owner.is_null());
            let source = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0x00ff_ffff];
            let snapshot = Snapshot {
                bounds: RECT {
                    left: 0,
                    top: 0,
                    right: 2,
                    bottom: 2,
                },
                dc: null_mut(),
                bitmap: null_mut(),
                previous: null_mut(),
                pixels: source.as_ptr(),
            };
            snapshot
                .image(snapshot.bounds)
                .copy(owner, snapshot.bounds)
                .unwrap();
            assert_ne!(OpenClipboard(owner), 0);
            let memory = GetClipboardData(u32::from(CF_DIB));
            assert!(!memory.is_null());
            let block = GlobalLock(memory).cast::<BITMAPINFOHEADER>();
            assert!(!block.is_null());
            assert_eq!(((*block).biWidth, (*block).biHeight), (2, 2));
            let pixels = std::slice::from_raw_parts(block.add(1).cast::<u32>(), 4);
            assert_eq!(pixels, [0xff00_00ff, 0xffff_ffff, 0xffff_0000, 0xff00_ff00]);
            GlobalUnlock(memory);
            CloseClipboard();
            DestroyWindow(owner);
            std::mem::forget(snapshot);
        }
    }
}
