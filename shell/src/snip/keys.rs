use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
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
const MOSTDESK_INPUT: usize = 0x4d44_4b42;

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

fn from_mostdesk(event: &KBDLLHOOKSTRUCT) -> bool {
    event.flags & LLKHF_INJECTED != 0 && event.dwExtraInfo == MOSTDESK_INPUT
}

fn mostdesk_image(path: &[u16]) -> bool {
    let name = path
        .rsplit(|&unit| unit == u16::from(b'\\') || unit == u16::from(b'/'))
        .next()
        .unwrap_or_default();
    let name = String::from_utf16_lossy(name).to_ascii_lowercase();
    matches!(name.as_str(), "mostdesk.exe" | "mostdesk-windows.exe")
        || (name.starts_with("mostdesk-windows-") && name.ends_with(".exe"))
}

fn mostdesk_foreground() -> bool {
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        if window.is_null() || GetWindowThreadProcessId(window, &mut pid) == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut path = [0u16; 1024];
        let mut count = path.len() as u32;
        let found = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut count) != 0;
        CloseHandle(process);
        found && mostdesk_image(&path[..count as usize])
    }
}

unsafe extern "system" fn keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    const S: u16 = b'S' as u16;
    if code == HC_ACTION as i32 && data != 0 {
        let event = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        if from_mostdesk(event) {
            return unsafe { CallNextHookEx(null_mut(), code, message, data) };
        }
        let key = event.vkCode as u16;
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
                if pressed && consumed.load(Relaxed) {
                    return 1;
                }
                if pressed && enabled && (message != CAPTURE || !mostdesk_foreground()) {
                    consumed.store(true, Relaxed);
                    unsafe { PostMessageW(target, message, 0, 0) };
                    return 1;
                }
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, message, data) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_mostdesk_windows_executables() {
        for path in [
            r"C:\Tools\MostDesk.exe",
            r"C:\Downloads\MostDesk-Windows.exe",
            r"C:\Downloads\MOSTDESK-Windows-0.3.32.exe",
            r"C:\Downloads\MostDesk-Windows-Internet.exe",
        ] {
            assert!(mostdesk_image(&path.encode_utf16().collect::<Vec<_>>()));
        }
        assert!(!mostdesk_image(
            &r"C:\MostDesk\example.exe"
                .encode_utf16()
                .collect::<Vec<_>>()
        ));
    }

    #[test]
    fn marker_only_counts_on_injected_input() {
        let mut event = KBDLLHOOKSTRUCT {
            dwExtraInfo: MOSTDESK_INPUT,
            ..Default::default()
        };
        assert!(!from_mostdesk(&event));
        event.flags = LLKHF_INJECTED;
        assert!(from_mostdesk(&event));
        event.dwExtraInfo = 0;
        assert!(!from_mostdesk(&event));
    }
}
