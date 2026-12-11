use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SNAPSHOT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::{CANCEL, CAPTURE};

static TARGET: AtomicIsize = AtomicIsize::new(0);
pub static SELECTING: AtomicBool = AtomicBool::new(false);
static EAT_S: AtomicBool = AtomicBool::new(false);
static EAT_PRINT: AtomicBool = AtomicBool::new(false);
static EAT_ESCAPE: AtomicBool = AtomicBool::new(false);

pub struct Listener {
    thread_id: u32,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    pub fn start(window: HWND) -> io::Result<Self> {
        TARGET.store(window as isize, Relaxed);
        let (ready, result) = mpsc::sync_channel(0);
        let thread = std::thread::Builder::new()
            .name("snip-hotkeys".into())
            .spawn(move || unsafe {
                let mut message = MSG::default();
                PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
                let hook = SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(keyboard),
                    GetModuleHandleW(null_mut()),
                    0,
                );
                if hook.is_null() {
                    let _ = ready.send(Err(io::Error::last_os_error()));
                    return;
                }
                if ready.send(Ok(GetCurrentThreadId())).is_ok() {
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        DispatchMessageW(&message);
                    }
                }
                UnhookWindowsHookEx(hook);
            })?;
        let thread_id = result.recv().map_err(io::Error::other)??;
        Ok(Self {
            thread_id,
            thread: Some(thread),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        TARGET.store(0, Relaxed);
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

unsafe extern "system" fn keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    const S: u16 = b'S' as u16;
    if code == HC_ACTION as i32 {
        let key = unsafe { (*(data as *const KBDLLHOOKSTRUCT)).vkCode } as u16;
        let pressed = matches!(message as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let target = TARGET.load(Relaxed) as HWND;
        if !target.is_null() {
            let action = match key {
                S => Some((&EAT_S, CAPTURE, {
                    (down(VK_LWIN) || down(VK_RWIN))
                        && down(VK_SHIFT)
                        && !down(VK_MENU)
                        && !down(VK_CONTROL)
                })),
                VK_SNAPSHOT => Some((&EAT_PRINT, CAPTURE, {
                    ![VK_LWIN, VK_RWIN, VK_MENU, VK_CONTROL, VK_SHIFT]
                        .into_iter()
                        .any(down)
                })),
                VK_ESCAPE => Some((&EAT_ESCAPE, CANCEL, SELECTING.load(Relaxed))),
                _ => None,
            };
            if let Some((consumed, message, enabled)) = action {
                if !pressed && consumed.swap(false, Relaxed) {
                    return 1;
                }
                if pressed && (consumed.load(Relaxed) || enabled) {
                    if !consumed.swap(true, Relaxed) {
                        unsafe { PostMessageW(target, message, 0, 0) };
                    }
                    return 1;
                }
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, message, data) }
}
