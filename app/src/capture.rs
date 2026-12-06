// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! Windows screen access: grabbing pixels, finding windows, scrolling,
//! and hiding our own window.

use crate::image::{Img, RectI};
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn hwnd(h: isize) -> HWND {
    h as HWND
}

/// Grab a rectangle of the screen (physical pixels, virtual-screen coordinates).
pub fn grab(r: RectI, with_cursor: bool) -> Option<Img> {
    if r.w <= 0 || r.h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, r.w, r.h);
        let old = SelectObject(mem, bmp);
        let ok = BitBlt(mem, 0, 0, r.w, r.h, screen, r.x, r.y, SRCCOPY | CAPTUREBLT) != 0;
        if ok && with_cursor {
            draw_cursor(mem, r.x, r.y);
        }
        SelectObject(mem, old);
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = r.w;
        bi.bmiHeader.biHeight = -r.h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB as _;
        let mut img = Img::new(r.w as usize, r.h as usize);
        let lines = GetDIBits(mem, bmp, 0, r.h as u32, img.px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        if !ok || lines == 0 {
            return None;
        }
        for p in img.px.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        Some(img)
    }
}

unsafe fn draw_cursor(dc: HDC, ox: i32, oy: i32) {
    let mut ci: CURSORINFO = zeroed();
    ci.cbSize = size_of::<CURSORINFO>() as u32;
    if GetCursorInfo(&mut ci) == 0 || ci.flags & CURSOR_SHOWING == 0 {
        return;
    }
    let mut ii: ICONINFO = zeroed();
    let (mut hx, mut hy) = (0, 0);
    if GetIconInfo(ci.hCursor, &mut ii) != 0 {
        hx = ii.xHotspot as i32;
        hy = ii.yHotspot as i32;
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask);
        }
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor);
        }
    }
    DrawIconEx(dc, ci.ptScreenPos.x - hx - ox, ci.ptScreenPos.y - hy - oy, ci.hCursor, 0, 0, 0, null_mut(), DI_NORMAL);
}

pub fn cursor_pos() -> (i32, i32) {
    unsafe {
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        (p.x, p.y)
    }
}

/// The monitor under the mouse pointer.
pub fn monitor_at_cursor() -> RectI {
    unsafe {
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        let hm = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(hm, &mut mi);
        let r = mi.rcMonitor;
        RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
}

/// Visible top-level windows, topmost first, in screen coordinates.
pub fn visible_windows(exclude: isize) -> Vec<RectI> {
    struct Ctx {
        out: Vec<RectI>,
        exclude: isize,
    }
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp as *mut Ctx);
        if h as isize == ctx.exclude || IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
            return 1;
        }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW != 0 || GetWindowTextLengthW(h) == 0 {
            return 1;
        }
        let mut cloaked: u32 = 0;
        DwmGetWindowAttribute(h, DWMWA_CLOAKED as _, &mut cloaked as *mut u32 as *mut _, 4);
        if cloaked != 0 {
            return 1;
        }
        let mut r: RECT = zeroed();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS as _, &mut r as *mut RECT as *mut _, size_of::<RECT>() as u32) != 0 {
            GetWindowRect(h, &mut r);
        }
        let rr = RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        if rr.w > 20 && rr.h > 20 {
            ctx.out.push(rr);
        }
        1
    }
    let mut ctx = Ctx { out: vec![], exclude };
    unsafe {
        EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM);
    }
    ctx.out
}

pub fn window_rect(h: isize) -> RectI {
    unsafe {
        let mut r: RECT = zeroed();
        GetWindowRect(hwnd(h), &mut r);
        RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
}

pub fn hide_window(h: isize) {
    unsafe {
        ShowWindow(hwnd(h), SW_HIDE);
    }
}

pub fn show_window(h: isize) {
    unsafe {
        ShowWindow(hwnd(h), SW_SHOW);
        if IsIconic(hwnd(h)) != 0 {
            ShowWindow(hwnd(h), SW_RESTORE);
        }
        SetForegroundWindow(hwnd(h));
    }
}

pub fn restore_if_minimized(h: isize) {
    unsafe {
        if IsIconic(hwnd(h)) != 0 {
            ShowWindow(hwnd(h), SW_SHOWNOACTIVATE);
        }
    }
}

pub fn place_window(h: isize, r: RectI) {
    unsafe {
        SetWindowPos(hwnd(h), null_mut(), r.x, r.y, r.w, r.h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

pub fn set_topmost(h: isize, on: bool) {
    unsafe {
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        SetWindowPos(hwnd(h), after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Keep our window out of screen grabs (used while the person scrolls by hand).
pub fn exclude_from_capture(h: isize, on: bool) {
    unsafe {
        SetWindowDisplayAffinity(hwnd(h), if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
    }
}

/// Turn the mouse wheel at a screen point; positive notches scroll down.
pub fn wheel_at(x: i32, y: i32, notches: i32) {
    unsafe {
        SetCursorPos(x, y);
        let step = if notches >= 0 { -120 } else { 120 };
        for _ in 0..notches.abs() {
            let mut inp: INPUT = zeroed();
            inp.r#type = INPUT_MOUSE;
            inp.Anonymous.mi = MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: step as _,
                dwFlags: MOUSEEVENTF_WHEEL,
                time: 0,
                dwExtraInfo: 0,
            };
            SendInput(1, &inp, size_of::<INPUT>() as i32);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
}

pub fn set_cursor(x: i32, y: i32) {
    unsafe {
        SetCursorPos(x, y);
    }
}

pub fn key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

pub const KEY_ESC: u16 = VK_ESCAPE;
pub const KEY_ENTER: u16 = VK_RETURN;

/// "JJMMTT_HHMMSS" in local time.
pub fn stamp() -> String {
    unsafe {
        let mut st = zeroed();
        GetLocalTime(&mut st);
        let st: windows_sys::Win32::Foundation::SYSTEMTIME = st;
        format!(
            "{:02}{:02}{:02}_{:02}{:02}{:02}",
            st.wYear % 100,
            st.wMonth,
            st.wDay,
            st.wHour,
            st.wMinute,
            st.wSecond
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn grabs_the_screen_and_lists_windows() {
        let mon = super::monitor_at_cursor();
        assert!(mon.w > 0 && mon.h > 0);
        let img = super::grab(mon, true).expect("grab");
        assert_eq!((img.w as i32, img.h as i32), (mon.w, mon.h));
        let first = &img.px[0..4];
        assert!(img.px.chunks_exact(4).any(|p| p != first), "screen picture is uniform");
        let _ = super::visible_windows(0);
        assert_eq!(super::stamp().len(), 13);
    }
}
