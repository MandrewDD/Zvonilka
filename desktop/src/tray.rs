//! Use the existing eframe message pump. All shell calls execute on the
//! window thread. No references to the Rust App cross the Win32 boundary.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::{
    Foundation::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};
const TRAY: u32 = WM_APP + 183;
const BACKGROUND: usize = 0x5A56;
static RESTART: AtomicU32 = AtomicU32::new(0);
// egui-winit emits Paste only when there is text. Preserve the image-only
// shortcut for one frame, scoped to our main window, never a global hook.
static PASTE: AtomicU32 = AtomicU32::new(0);
pub fn take_paste() -> Option<u32> {
    let seq = PASTE.swap(0, Ordering::Relaxed);
    (seq != 0).then_some(seq)
}
fn paste_key(key: usize, flags: isize, ctrl: bool, shift: bool, alt: bool) -> bool {
    !alt && flags & (1 << 30) == 0
        && ((key == 0x56 && ctrl && !shift) || (key == 0x2d && shift && !ctrl))
}
#[test]
fn image_paste_is_explicit_and_not_repeated() {
    assert!(paste_key(0x56, 0, true, false, false));
    assert!(paste_key(0x2d, 0, false, true, false));
    assert!(!paste_key(0x56, 0, false, false, false));
    assert!(!paste_key(0x56, 1 << 30, true, false, false));
    assert!(!paste_key(0x56, 0, true, true, false));
    assert!(!paste_key(0x56, 0, true, false, true));
}
fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW::default();
    d.cbSize = std::mem::size_of_val(&d) as _;
    d.hWnd = hwnd;
    d.uID = 1;
    d
}
fn wide(buf: &mut [u16], s: &str) {
    for (c, d) in s.encode_utf16().zip(buf.iter_mut()) {
        *d = c;
    }
    *buf.last_mut().unwrap() = 0;
}
fn install(hwnd: HWND) -> bool {
    unsafe {
        let mut d = data(hwnd);
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        d.uCallbackMessage = TRAY;
        d.hIcon = SendMessageW(hwnd, WM_GETICON, ICON_SMALL as usize, 0) as _;
        if d.hIcon.is_null() {
            d.hIcon = SendMessageW(hwnd, WM_GETICON, ICON_BIG as usize, 0) as _;
        }
        if d.hIcon.is_null() {
            d.hIcon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        }
        wide(&mut d.szTip, "Звонилка");
        Shell_NotifyIconW(NIM_ADD, &d) != 0
    }
}
fn restore(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
}
unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    _: usize,
) -> isize {
    unsafe {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
        };
        if msg == WM_KEYDOWN
            && paste_key(
                w,
                l,
                GetKeyState(VK_CONTROL as i32) < 0,
                GetKeyState(VK_SHIFT as i32) < 0,
                GetKeyState(VK_MENU as i32) < 0,
            )
        {
            PASTE.store(
                clipboard_win::seq_num().map_or(0, |n| n.get()),
                Ordering::Relaxed,
            );
        }
        // Hidden windows do not get the WM_PAINT normally scheduled by
        // winit. Drive the existing eframe update on the window thread.
        if msg == WM_TIMER && w == BACKGROUND {
            if IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 {
                KillTimer(hwnd, BACKGROUND);
            } else {
                PostMessageW(hwnd, WM_PAINT, 0, 0);
            }
            return 0;
        }
        if msg == WM_SIZE && w == SIZE_MINIMIZED as usize {
            SetTimer(hwnd, BACKGROUND, 150, None);
        }
        if msg == TRAY {
            match l as u32 {
                WM_LBUTTONUP => {
                    restore(hwnd);
                }
                WM_RBUTTONUP => {
                    let m = CreatePopupMenu();
                    if !m.is_null() {
                        AppendMenuW(m, MF_STRING, 1, windows_sys::w!("Открыть"));
                        AppendMenuW(m, MF_STRING, 2, windows_sys::w!("Выйти из приложения"));
                        let mut p = POINT::default();
                        GetCursorPos(&mut p);
                        SetForegroundWindow(hwnd);
                        let cmd = TrackPopupMenu(
                            m,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            p.x,
                            p.y,
                            0,
                            hwnd,
                            std::ptr::null(),
                        );
                        DestroyMenu(m);
                        if cmd == 1 {
                            restore(hwnd)
                        }
                        if cmd == 2 {
                            PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        }
                    }
                }
                _ => {}
            }
            return 0;
        }
        if msg == WM_NCDESTROY {
            KillTimer(hwnd, BACKGROUND);
            Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
            RemoveWindowSubclass(hwnd, Some(callback), id);
        } else if msg != 0 && msg == RESTART.load(Ordering::Relaxed) && !install(hwnd) {
            restore(hwnd);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}
#[derive(Default)]
pub struct Tray {
    hwnd: isize,
    installed: bool,
    interval: u32,
}
impl Tray {
    // Keep push-to-talk responsive during calls and reduce work while idle.
    pub fn background_rate(&mut self, in_call: bool) {
        let hwnd = self.hwnd as HWND;
        if hwnd.is_null() {
            return;
        }
        unsafe {
            if IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 {
                self.interval = 0;
                return;
            }
            let ms = if in_call { 16 } else { 200 };
            if self.interval != ms && SetTimer(hwnd, BACKGROUND, ms, None) != 0 {
                self.interval = ms;
            }
        }
    }
    pub fn init(&mut self, cc: &eframe::CreationContext<'_>) {
        let Ok(handle) = cc.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win) = handle.as_raw() else {
            return;
        };
        let hwnd = win.hwnd.get() as HWND;
        unsafe {
            RESTART.store(
                RegisterWindowMessageW(windows_sys::w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            self.hwnd = hwnd as _;
            self.installed = SetWindowSubclass(hwnd, Some(callback), 1, 0) != 0 && install(hwnd);
        }
    }
    #[cfg(test)]
    pub fn test_hide_restore(&self) {
        assert!(self.hide());
        unsafe {
            assert_eq!(IsWindowVisible(self.hwnd as HWND), 0);
            SendMessageW(self.hwnd as HWND, TRAY, 1, WM_LBUTTONUP as isize);
            assert_ne!(IsWindowVisible(self.hwnd as HWND), 0);
        }
    }
    pub fn hide(&self) -> bool {
        if !self.installed {
            return false;
        }
        unsafe {
            let mut d = data(self.hwnd as HWND);
            d.uFlags = NIF_TIP;
            wide(&mut d.szTip, "Звонилка");
            if Shell_NotifyIconW(NIM_MODIFY, &d) == 0 {
                return false;
            }
            if SetTimer(self.hwnd as HWND, BACKGROUND, 150, None) == 0 {
                return false;
            }
            ShowWindow(self.hwnd as HWND, SW_HIDE);
        }
        true
    }
    pub fn show(&self) {
        if self.hwnd != 0 {
            restore(self.hwnd as HWND)
        }
    }
    pub fn focused(&self, ctx: &eframe::egui::Context) -> bool {
        ctx.input(|i| i.focused)
            && (self.hwnd == 0
                || unsafe {
                    let hwnd = self.hwnd as HWND;
                    IsWindowVisible(hwnd) != 0
                        && IsIconic(hwnd) == 0
                        && GetForegroundWindow() == hwnd
                })
    }
}
