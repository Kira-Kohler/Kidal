use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::time::Duration;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, RemoveWindowSubclass,
    SetWindowSubclass, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

const INSTANCE: PCWSTR = w!("Local\\Kidal.19482KiraKohler.Desktop");
const MARKER: PCWSTR = w!("Kidal.19482KiraKohler.MainWindow");
const ICON_EVENT: u32 = WM_APP + 0x425;
const OPEN_WINDOW: u32 = WM_APP + 0x426;
const TRAY_TIMER: usize = 0x4b44;
const RETRY_TIMER: usize = 0x4b45;
const ICON_ID: u32 = 1;
const OPEN: usize = 1;
const EXIT: usize = 2;

thread_local! {
    static HIDDEN: Cell<bool> = const { Cell::new(false) };
    static EXIT_REQUESTED: Cell<bool> = const { Cell::new(false) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    static ICON_PRESENT: Cell<bool> = const { Cell::new(false) };
    static ICON_VERSION_4: Cell<bool> = const { Cell::new(false) };
    static ICON_RETRIES: Cell<u8> = const { Cell::new(0) };
    static STATUS: Cell<&'static str> = const { Cell::new("Kidal") };
}

pub struct Instance(HANDLE);

impl Instance {
    pub fn acquire(background: bool) -> Option<Self> {
        unsafe {
            let Ok(handle) = CreateMutexW(None, false, INSTANCE) else {
                return Some(Self(HANDLE::default()));
            };
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let instance = Self(handle);
            if !exists {
                return Some(instance);
            }
            if !background {
                for _ in 0..50 {
                    if EnumWindows(Some(activate_existing), LPARAM(0)).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            None
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

unsafe extern "system" fn activate_existing(hwnd: HWND, _: LPARAM) -> BOOL {
    unsafe {
        if !GetPropW(hwnd, MARKER).is_invalid() {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            if PostMessageW(Some(hwnd), OPEN_WINDOW, WPARAM(0), LPARAM(0)).is_ok() {
                return BOOL(0);
            }
        }
    }
    BOOL(1)
}

pub struct Tray {
    hwnd: HWND,
}

impl Tray {
    pub fn install(window: &impl HasWindowHandle, background: bool) -> Result<Self, String> {
        let RawWindowHandle::Win32(handle) =
            window.window_handle().map_err(|e| e.to_string())?.as_raw()
        else {
            return Err("No Windows desktop window available.".into());
        };
        let hwnd = HWND(handle.hwnd.get() as _);
        unsafe {
            TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
            if !SetWindowSubclass(hwnd, Some(window_proc), ICON_ID as usize, 0).as_bool() {
                return Err("Unable to connect to the Windows taskbar.".into());
            }
            SetPropW(hwnd, MARKER, Some(HANDLE(1usize as _))).map_err(|e| e.to_string())?;
        }
        let tray = Self { hwnd };
        if background {
            tray.hide();
        }
        connect_icon(hwnd);
        Ok(tray)
    }

    pub fn available(&self) -> bool {
        ICON_PRESENT.get()
    }

    pub fn hidden(&self) -> bool {
        HIDDEN.get()
    }

    pub fn take_exit(&self) -> bool {
        EXIT_REQUESTED.replace(false)
    }

    pub fn hide(&self) {
        if !HIDDEN.replace(true) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                SetTimer(Some(self.hwnd), TRAY_TIMER, 800, None);
            }
        }
    }

    pub fn show(&self) {
        show(self.hwnd);
    }

    pub fn update_status(&self, status: &'static str) {
        if STATUS.replace(status) != status && self.available() {
            let data = icon_data(self.hwnd, status);
            if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
                connect_icon(self.hwnd);
            }
        }
    }
}

fn icon_data(hwnd: HWND, status: &str) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_TIP | NIF_SHOWTIP,
        ..Default::default()
    };
    for (out, ch) in data.szTip.iter_mut().zip(status.encode_utf16().take(127)) {
        *out = ch;
    }
    data
}

fn connect_icon(hwnd: HWND) {
    let present = add_icon(hwnd);
    ICON_PRESENT.set(present);
    unsafe {
        if !present && ICON_RETRIES.get() < 12 && SetTimer(Some(hwnd), RETRY_TIMER, 1000, None) != 0
        {
            ICON_RETRIES.set(ICON_RETRIES.get() + 1);
            return;
        }
        let _ = KillTimer(Some(hwnd), RETRY_TIMER);
    }
    ICON_RETRIES.set(0);
    if !present && HIDDEN.get() {
        show(hwnd);
    }
}

fn add_icon(hwnd: HWND) -> bool {
    let mut data = icon_data(hwnd, STATUS.get());
    data.uFlags |= NIF_ICON | NIF_MESSAGE;
    data.uCallbackMessage = ICON_EVENT;
    unsafe {
        let icon = GetModuleHandleW(None)
            .and_then(|module| LoadIconW(Some(module.into()), PCWSTR(1usize as _)));
        let Ok(icon) = icon else { return false };
        data.hIcon = icon;
        let present = Shell_NotifyIconW(NIM_ADD, &data).as_bool()
            || Shell_NotifyIconW(NIM_MODIFY, &data).as_bool();
        if present {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            ICON_VERSION_4.set(Shell_NotifyIconW(NIM_SETVERSION, &data).as_bool());
        }
        present
    }
}

fn show(hwnd: HWND) {
    HIDDEN.set(false);
    unsafe {
        let _ = KillTimer(Some(hwnd), TRAY_TIMER);
        let _ = ShowWindow(
            hwnd,
            if IsIconic(hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = PostMessageW(Some(hwnd), WM_PAINT, WPARAM(0), LPARAM(0));
    }
}

fn menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open Kidal"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, EXIT, w!("Exit Kidal"));
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        match choice.0 as usize {
            OPEN => show(hwnd),
            EXIT => {
                EXIT_REQUESTED.set(true);
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                let _ = PostMessageW(Some(hwnd), WM_PAINT, WPARAM(0), LPARAM(0));
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match msg {
            ICON_EVENT => {
                match lp.0 as u32 & 0xffff {
                    WM_LBUTTONUP if !ICON_VERSION_4.get() => show(hwnd),
                    NIN_SELECT => show(hwnd),
                    key if key == NIN_SELECT | 1 => show(hwnd),
                    WM_RBUTTONUP if !ICON_VERSION_4.get() => menu(hwnd),
                    WM_CONTEXTMENU => menu(hwnd),
                    _ => {}
                }
                return LRESULT(0);
            }
            OPEN_WINDOW => {
                show(hwnd);
                return LRESULT(0);
            }
            WM_WINDOWPOSCHANGING if HIDDEN.get() && lp.0 != 0 => {
                let position = &mut *(lp.0 as *mut WINDOWPOS);
                position.flags &= !SWP_SHOWWINDOW;
                position.flags |= SWP_NOACTIVATE;
            }
            WM_STYLECHANGING if HIDDEN.get() && wp.0 as i32 == GWL_STYLE.0 && lp.0 != 0 => {
                let style = &mut *(lp.0 as *mut STYLESTRUCT);
                style.styleNew &= !WS_VISIBLE.0;
            }
            WM_WINDOWPOSCHANGED if HIDDEN.get() && IsWindowVisible(hwnd).as_bool() => {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            WM_TIMER if wp.0 == RETRY_TIMER => {
                connect_icon(hwnd);
                return LRESULT(0);
            }
            WM_TIMER if wp.0 == TRAY_TIMER && HIDDEN.get() => {
                let _ = PostMessageW(Some(hwnd), WM_PAINT, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let _ = RemovePropW(hwnd, MARKER);
                let _ = RemoveWindowSubclass(hwnd, Some(window_proc), id);
                if ICON_PRESENT.replace(false) {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd, ""));
                }
            }
            event if event != 0 && event == TASKBAR_CREATED.get() => {
                connect_icon(hwnd);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
