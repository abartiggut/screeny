// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! Native Windows notification-area controls and the opt-in global Print key.
use crate::worker::{Link, Msg};
use serde_json::json;
use std::{
    fs, io, mem::{size_of, zeroed}, path::PathBuf, ptr::{null, null_mut},
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc}, thread, time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, VK_SNAPSHOT},
         Shell::*, WindowsAndMessaging::*},
};

const CONFIGURE: u32 = WM_APP + 1;
const TRAY_EVENT: u32 = WM_APP + 2;
const KEY_ID: i32 = 1;
const HOTKEY_CHECK_TIMER: usize = 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const OPEN: i32 = 101;
const QUIT: i32 = 102;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub hotkey: bool,
    pub tray: bool,
}
impl Preferences {
    fn path() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Screeny").join("desktop.json"))
    }
    pub fn load() -> Option<Self> {
        let raw = fs::read(Self::path()?).ok()?;
        let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
        Some(Self { hotkey: v["hotkey"].as_bool()?, tray: v["tray"].as_bool()? })
    }
    pub fn save(self) -> io::Result<()> {
        let p = Self::path().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA fehlt"))?;
        fs::create_dir_all(p.parent().expect("settings parent"))?;
        fs::write(p, json!({"hotkey":self.hotkey,"tray":self.tray}).to_string())
    }
}

// Win32 can report success for Print Screen even while Windows assigns it to
// Snipping Tool. Only reserve it if Windows explicitly says that feature is off.
const KEYBOARD_KEY: &str = r"Control Panel\Keyboard";
const SNIPPING_VALUE: &str = "PrintScreenKeyForSnippingEnabled";

pub fn print_screen_available_to_apps() -> bool {
    use windows_sys::Win32::{Foundation::ERROR_SUCCESS, System::Registry::*};
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, wide(KEYBOARD_KEY).as_ptr(),
            wide(SNIPPING_VALUE).as_ptr(), RRF_RT_REG_DWORD,
            null_mut(), (&mut value as *mut u32).cast(), &mut bytes)
    };
    snipping_shortcut_is_off(result == ERROR_SUCCESS && bytes == size_of::<u32>() as u32, value)
}

/// Call only after the user explicitly approves changing this Windows setting.
pub fn disable_windows_snipping_shortcut() -> io::Result<()> {
    use windows_sys::Win32::{Foundation::ERROR_SUCCESS, System::Registry::*};
    let value = 0u32;
    let result = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, wide(KEYBOARD_KEY).as_ptr(),
            wide(SNIPPING_VALUE).as_ptr(), REG_DWORD, (&value as *const u32).cast(),
            size_of::<u32>() as u32)
    };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    unsafe { PostMessageW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, 0); }
    Ok(())
}

pub fn open_windows_keyboard_settings() -> io::Result<()> {
    let result = unsafe {
        ShellExecuteW(null_mut(), wide("open").as_ptr(),
            wide("ms-settings:easeofaccess-keyboard").as_ptr(), null(), null(), SW_SHOWNORMAL)
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!("Windows meldet Fehler {}", result as isize)))
    }
}

fn snipping_shortcut_is_off(read_ok: bool, value: u32) -> bool {
    read_ok && value == 0
}

#[cfg(test)]
#[test]
fn print_screen_requires_windows_snipping_to_be_explicitly_off() {
    assert!(snipping_shortcut_is_off(true, 0));
    assert!(!snipping_shortcut_is_off(true, 1));
    assert!(!snipping_shortcut_is_off(true, 2));
    assert!(!snipping_shortcut_is_off(false, 0));
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Screeny";

pub fn autostart_enabled() -> io::Result<bool> {
    use windows_sys::Win32::{Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS}, System::Registry::*};
    let mut bytes = 0;
    let result = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide(RUN_VALUE).as_ptr(),
            RRF_RT_REG_SZ, null_mut(), null_mut(), &mut bytes)
    };
    match result {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND => Ok(false),
        e => Err(io::Error::from_raw_os_error(e as i32)),
    }
}

fn startup_command(path: &std::path::Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut command = vec![b'"' as u16];
    command.extend(path.as_os_str().encode_wide());
    command.push(b'"' as u16);
    command.extend(" --autostart".encode_utf16());

    if !path.is_absolute() || command.len() > 260 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            "Der vollständige Pfad zur Screeny-EXE ist ungültig oder für den Windows-Autostart zu lang."));
    }
    command.push(0);
    Ok(command)
}

pub fn set_autostart(enabled: bool) -> io::Result<()> {
    use windows_sys::Win32::{Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS}, System::Registry::*};
    let key = wide(RUN_KEY);
    let value = wide(RUN_VALUE);
    let result = if enabled {
        let command = startup_command(&std::env::current_exe()?)?;
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(),
                REG_SZ, command.as_ptr().cast(), (command.len() * size_of::<u16>()) as u32)
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) }
    };
    match result {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND if !enabled => Ok(()),
        e => Err(io::Error::from_raw_os_error(e as i32)),
    }
}

#[cfg(test)]
mod autostart_tests {
    use super::*;

    #[test]
    fn windows_startup_command_quotes_paths_and_ends_with_nul() {
        let exe = std::path::Path::new(r"C:\My Programs\Screeny\screeny.exe");
        let command = startup_command(exe).unwrap();
        assert_eq!(command.last(), Some(&0));
        assert_eq!(String::from_utf16(&command[..command.len() - 1]).unwrap(),
            r#""C:\My Programs\Screeny\screeny.exe" --autostart"#);
        assert!(startup_command(std::path::Path::new("screeny.exe")).is_err());
        let long = format!(r"C:\{}\screeny.exe", "a".repeat(260));
        assert!(startup_command(std::path::Path::new(&long)).is_err());
    }
}

// eframe 0.31 always shows its root viewport after the first redraw. Make
// that frame invisible at the Win32 level until the tray registration replies.
pub fn suppress_initial_window(hwnd: isize) -> Option<isize> {
    unsafe {
        let hwnd = hwnd as HWND;
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
        if SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) != 0 {
            Some(style)
        } else {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
            None
        }
    }
}

pub fn restore_initial_window(hwnd: isize, style: isize) {
    unsafe {
        let hwnd = hwnd as HWND;
        if style & WS_EX_LAYERED as isize != 0 {
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
    }
}

pub struct Desktop {
    hwnd: isize,
}
impl Desktop {
    pub fn start(main: isize, link: Link, hidden: Arc<AtomicBool>) -> Option<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new().name("screeny-desktop".into()).spawn(move || {
            let mut state = Box::new(State { main, link, hidden, prefs: Preferences::default(),
                hotkey: false, tray: false, taskbar_created: 0 });
            // This window stays hidden, but can receive the Explorer restart broadcast.
            unsafe {
                let name = wide("ScreenyDesktopEvents");
                let instance = GetModuleHandleW(null());
                state.taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
                let class = WNDCLASSW {
                    lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: name.as_ptr(),
                    ..zeroed()
                };
                if RegisterClassW(&class) == 0 { let _ = tx.send(0); return; }
                let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, name.as_ptr(), name.as_ptr(), WS_POPUP,
                    0, 0, 0, 0, null_mut(), null_mut(), instance, state.as_mut() as *mut State as _);
                if hwnd.is_null() || tx.send(hwnd as isize).is_err() {
                    if !hwnd.is_null() { DestroyWindow(hwnd); }
                    UnregisterClassW(name.as_ptr(), instance);
                    return;
                }
                let mut msg: MSG = zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if IsWindow(hwnd) != 0 { DestroyWindow(hwnd); }
                UnregisterClassW(name.as_ptr(), instance);
            }
        }).ok()?;
        let hwnd = rx.recv_timeout(Duration::from_secs(2)).ok()?;
        (hwnd != 0).then_some(Self { hwnd })
    }

    pub fn configure(&self, prefs: Preferences) -> bool {
        let bits = usize::from(prefs.hotkey) | (usize::from(prefs.tray) << 1);
        unsafe { PostMessageW(self.hwnd as HWND, CONFIGURE, bits, 0) != 0 }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0); }
    }
}

struct State {
    main: isize,
    link: Link,
    hidden: Arc<AtomicBool>,
    prefs: Preferences,
    hotkey: bool,
    tray: bool,
    taskbar_created: u32,
}
impl State {
    unsafe fn configure(&mut self, hwnd: HWND, prefs: Preferences) {
        self.prefs = prefs;
        if !prefs.hotkey || !print_screen_available_to_apps() {
            self.release_hotkey(hwnd);
        } else if !self.hotkey {
            self.hotkey = RegisterHotKey(hwnd, KEY_ID, MOD_NOREPEAT, VK_SNAPSHOT as u32) != 0;
        }
        if self.hotkey {
            SetTimer(hwnd, HOTKEY_CHECK_TIMER, 1000, None);
        }
        if prefs.tray && !self.tray {
            let mut data = icon_data(hwnd);
            if !data.hIcon.is_null() && Shell_NotifyIconW(NIM_ADD, &data) != 0 {
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &data);
                self.tray = true;
            }
        } else if !prefs.tray && self.tray {
            Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
            self.tray = false;
        }
        self.link.send(Msg::DesktopStatus { hotkey: self.hotkey, tray: self.tray });
    }

    unsafe fn release_hotkey(&mut self, hwnd: HWND) {
        if self.hotkey {
            UnregisterHotKey(hwnd, KEY_ID);
            KillTimer(hwnd, HOTKEY_CHECK_TIMER);
            self.hotkey = false;
        }
    }

    unsafe fn recheck_hotkey(&mut self, hwnd: HWND) {
        if self.hotkey && !print_screen_available_to_apps() {
            self.release_hotkey(hwnd);
            self.link.send(Msg::DesktopStatus { hotkey: false, tray: self.tray });
        }
    }

    fn wake(&self, msg: Msg) {
        if self.hidden.swap(false, Ordering::Relaxed) {
            // Request visibility without blocking the native event thread on winit.
            unsafe { ShowWindowAsync(self.main as HWND, SW_SHOW); }
        }
        self.link.send(msg);
    }
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
unsafe fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = zeroed();
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = TRAY_EVENT;
    data.hIcon = LoadIconW(GetModuleHandleW(null()), 1usize as *const u16);
    let tip = wide("Screeny · Bildschirmaufnahme");
    data.szTip[..tip.len()].copy_from_slice(&tip);
    data
}

unsafe fn popup(hwnd: HWND, x: i32, y: i32) -> i32 {
    let menu = CreatePopupMenu();
    if menu.is_null() { return 0; }
    AppendMenuW(menu, MF_STRING, OPEN as usize, wide("Screeny öffnen").as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, QUIT as usize, wide("Screeny beenden").as_ptr());
    SetForegroundWindow(hwnd);
    let mut pt = POINT { x, y };
    if x == -1 && y == -1 { GetCursorPos(&mut pt); }
    let selection = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, null());
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
    selection
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(l as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return 1;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if ptr.is_null() { return DefWindowProcW(hwnd, msg, w, l); }
    match msg {
        CONFIGURE => (*ptr).configure(hwnd, Preferences { hotkey: w & 1 != 0, tray: w & 2 != 0 }),
        WM_SETTINGCHANGE => (*ptr).recheck_hotkey(hwnd),
        WM_TIMER if w == HOTKEY_CHECK_TIMER => (*ptr).recheck_hotkey(hwnd),
        WM_HOTKEY if w == KEY_ID as usize => {
            (*ptr).recheck_hotkey(hwnd);
            if (*ptr).hotkey { (*ptr).wake(Msg::Hotkey); }
        }
        TRAY_EVENT if (*ptr).tray => match l as u32 & 0xffff {
            WM_CONTEXTMENU | WM_RBUTTONUP => {
                let (x,y) = (w as i16 as i32, (w >> 16) as i16 as i32);
                match popup(hwnd, x, y) {
                    OPEN => (*ptr).wake(Msg::DesktopOpen),
                    QUIT => (*ptr).wake(Msg::DesktopQuit),
                    _ => {}
                }
            }
            NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP => (*ptr).wake(Msg::DesktopOpen),
            _ => {}
        },
        WM_DESTROY => {
            (*ptr).configure(hwnd, Preferences::default());
            PostQuitMessage(0);
        }
        _ if msg != 0 && msg == (*ptr).taskbar_created => {
            (*ptr).tray = false;
            let prefs = (*ptr).prefs;
            (*ptr).configure(hwnd, prefs);
            if prefs.tray && !(*ptr).tray && (*ptr).hidden.load(Ordering::Relaxed) {
                (*ptr).wake(Msg::DesktopOpen);
            }
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}
