//! Windows features that Tauri does not cover. The only place with unsafe code.
#![allow(unsafe_code)]

use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, HWND, LPARAM, LRESULT, LUID, LocalFree, RECT, WPARAM,
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::{
    IsPwrHibernateAllowed, IsPwrSuspendAllowed, SetSuspendState,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Shutdown::{
    EWX_POWEROFF, ExitWindowsEx, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_APPLICATION,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NO_UI, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect, GetParent,
    GetWindowLongPtrW, HTMAXBUTTON, HWND_TOP, IsZoomed, LWA_ALPHA, MB_ICONERROR, MB_OK,
    MessageBoxW, PostMessageW, RegisterClassW, SC_MAXIMIZE, SC_RESTORE, SW_HIDE, SW_SHOWNA,
    SWP_NOACTIVATE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
    WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SYSCOMMAND, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS,
    WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Whether the window background can be Mica, which begins with Windows 11.
pub fn has_mica() -> bool {
    let mut text = [0u16; 16];
    let mut bytes = size_of_val(&text) as u32;
    // `GetVersionEx` lies to programs without a matching manifest; the registry does not.
    // SAFETY: the buffer is as long as `bytes` says.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion").as_ptr(),
            wide("CurrentBuildNumber").as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let length = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    let build = String::from_utf16_lossy(&text[..length]).parse::<u32>();
    result == 0 && build.is_ok_and(|build| build >= 22_000)
}

/// Whether Windows itself is shown in Persian.
pub fn system_is_persian() -> bool {
    const PERSIAN: u16 = 0x29;
    // SAFETY: no requirements.
    let language = unsafe { GetUserDefaultUILanguage() };
    // The lower ten bits are the language, the others the country.
    language & 0x3ff == PERSIAN
}

/// Changes whenever somebody copies something.
pub fn clipboard_version() -> u32 {
    // SAFETY: no requirements.
    unsafe { GetClipboardSequenceNumber() }
}

/// Whether this computer can sleep and hibernate.
pub fn can_suspend() -> (bool, bool) {
    // SAFETY: no requirements.
    unsafe { (IsPwrSuspendAllowed() != 0, IsPwrHibernateAllowed() != 0) }
}

/// Lets the computer sleep or hibernate. Returns once it is awake again.
pub fn suspend(hibernate: bool) -> io::Result<()> {
    allow_shutdown()?;
    // SAFETY: no requirements.
    if unsafe { SetSuspendState(hibernate.into(), 0, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Turns the computer off. Programs with unsaved work can still object.
pub fn shut_down() -> io::Result<()> {
    allow_shutdown()?;
    let reason = SHTDN_REASON_MAJOR_APPLICATION | SHTDN_REASON_FLAG_PLANNED;
    // SAFETY: no requirements.
    if unsafe { ExitWindowsEx(EWX_POWEROFF, reason) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Every user may shut the computer down, but a program must say that it wants to.
fn allow_shutdown() -> io::Result<()> {
    let mut token = null_mut();
    let mut luid = LUID::default();
    let access = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
    // SAFETY: all pointers are valid for the calls, and the token is closed below.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), access, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let found = LookupPrivilegeValueW(null(), SE_SHUTDOWN_NAME, &mut luid);
        let wanted = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let done =
            found != 0 && AdjustTokenPrivileges(token, 0, &wanted, 0, null_mut(), null_mut()) != 0;
        // Also set when the call succeeds, if the user lacks the privilege.
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if done && error.raw_os_error() == Some(0) {
            Ok(())
        } else {
            Err(error)
        }
    }
}

/// Shows an error when there is no window to show it in.
pub fn error_box(title: &str, message: &str) {
    // SAFETY: both strings end with a zero.
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            wide(title).as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

/// Windows shows notifications only from registered programs. The installer's shortcut
/// would do as well, but a portable copy has none.
pub fn register_notifications(app_id: &str, name: &str) -> io::Result<()> {
    let key = wide(&format!("Software\\Classes\\AppUserModelId\\{app_id}"));
    let value = wide(name);
    // SAFETY: the length covers the string including its final zero.
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            wide("DisplayName").as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            size_of_val(value.as_slice()) as u32,
        )
    };
    match result {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// Moves a file to the recycle bin. Where there is none, such as on a network drive,
/// Windows asks before deleting it for good.
pub fn recycle(path: &Path) -> io::Result<()> {
    let text = path
        .to_str()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    // The list of files ends with a second zero.
    let mut from = wide(text);
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        fFlags: (FOF_ALLOWUNDO | FOF_NO_UI | FOF_WANTNUKEWARNING) as u16,
        // SAFETY: all zeros is valid for the remaining fields.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: `from` lives until the call returns.
    let result = unsafe { SHFileOperationW(&mut operation) };
    match result {
        0 if operation.fAnyOperationsAborted == 0 => Ok(()),
        0 => Err(io::Error::from(io::ErrorKind::Interrupted)),
        // Mostly, but not always, a system error code.
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    }
}

/// Encrypts data so that only this Windows user can read it again.
pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = blob(&[]);
    // SAFETY: the input is only read; the output is allocated by the system.
    let ok = unsafe {
        CryptProtectData(
            &blob(data),
            null(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    take(ok, output)
}

pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = blob(&[]);
    // SAFETY: as in `protect`.
    let ok = unsafe {
        CryptUnprotectData(
            &blob(data),
            null_mut(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    take(ok, output)
}

fn take(ok: i32, output: CRYPT_INTEGER_BLOB) -> io::Result<Vec<u8>> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: after success the system owns `cbData` bytes there, until we free them.
    unsafe {
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}

/// What the mouse does over the maximize button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pointer {
    Over,
    Down,
    Away,
}

/// An invisible window above our own maximize button.
///
/// Windows 11 offers its snap layouts when the mouse is over something that calls itself a
/// maximize button. A web page cannot do that, so this window does, and reports what the
/// mouse does for the page to draw. Windows Terminal uses the same method.
#[derive(Debug, Clone, Copy)]
pub struct MaximizeButton(isize);

/// Position in physical pixels, measured from the right edge, which stays correct while
/// the window is being resized.
#[derive(Debug, Clone, Copy)]
pub struct ButtonPlace {
    pub right: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

struct ButtonState {
    report: Box<dyn Fn(Pointer)>,
    last: Pointer,
}

impl ButtonState {
    fn set(&mut self, now: Pointer) {
        if self.last != now {
            self.last = now;
            (self.report)(now);
        }
    }
}

impl MaximizeButton {
    /// Must be called on the thread that owns `parent`.
    pub fn create(parent: isize, report: impl Fn(Pointer) + 'static) -> io::Result<Self> {
        let class = wide("VelaMaximizeButton");
        let state = Box::new(ButtonState {
            report: Box::new(report),
            last: Pointer::Away,
        });
        // SAFETY: the window procedure takes over the state in WM_NCCREATE and frees it in
        // WM_NCDESTROY. Registering the class twice fails harmlessly.
        unsafe {
            let instance = GetModuleHandleW(null());
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(button_procedure),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            });
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP,
                class.as_ptr(),
                null(),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                parent as HWND,
                null_mut(),
                instance,
                Box::into_raw(state).cast(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            // Without this, a layered window does not receive the mouse.
            SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA);
            Ok(Self(window as isize))
        }
    }

    /// Must be called on the thread that owns the window.
    pub fn place(self, place: ButtonPlace) {
        let window = self.0 as HWND;
        // SAFETY: all calls tolerate a window that does not exist any more.
        unsafe {
            let mut area = RECT::default();
            GetClientRect(GetParent(window), &mut area);
            SetWindowPos(
                window,
                HWND_TOP,
                area.right - place.right - place.width,
                place.top,
                place.width,
                place.height,
                SWP_NOACTIVATE,
            );
            let visible = place.width > 0 && place.height > 0;
            ShowWindow(window, if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }
}

unsafe extern "system" fn button_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the pointer is set in WM_NCCREATE, which comes first, and cleared when the
    // state is freed. All messages arrive on one thread, and nothing called here sends
    // another message to this window while the reference is in use.
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
            return DefWindowProcW(window, message, wparam, lparam);
        }
        let state = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut ButtonState;
        let Some(state) = state.as_mut() else {
            return DefWindowProcW(window, message, wparam, lparam);
        };
        match message {
            WM_NCHITTEST => HTMAXBUTTON as LRESULT,
            WM_NCMOUSEMOVE => {
                if state.last == Pointer::Away {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    });
                    state.set(Pointer::Over);
                }
                // The default handling shows the snap layouts.
                DefWindowProcW(window, message, wparam, lparam)
            }
            WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
                state.set(Pointer::Away);
                DefWindowProcW(window, message, wparam, lparam)
            }
            // The default handling would wait in a loop of its own for the button to go up.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                state.set(Pointer::Down);
                0
            }
            WM_NCLBUTTONUP => {
                if state.last == Pointer::Down {
                    state.set(Pointer::Over);
                    let parent = GetParent(window);
                    let zoomed = IsZoomed(parent) != 0;
                    let command = if zoomed { SC_RESTORE } else { SC_MAXIMIZE };
                    PostMessageW(parent, WM_SYSCOMMAND, command as WPARAM, 0);
                }
                0
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(window, GWLP_USERDATA, 0);
                drop(Box::from_raw(std::ptr::from_mut(state)));
                DefWindowProcW(window, message, wparam, lparam)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_data_comes_back() {
        let secret = "socks5://user:پسورد@host".as_bytes();
        let hidden = protect(secret).unwrap();
        assert!(!hidden.windows(4).any(|w| w == b"user"));
        assert_eq!(unprotect(&hidden).unwrap(), secret);
        assert!(unprotect(b"something else").is_err());
    }

    #[test]
    #[ignore = "leaves a file in the user's recycle bin"]
    fn recycling_removes_the_file() {
        let file = std::env::temp_dir().join(format!("vela-recycle-{}.txt", std::process::id()));
        std::fs::write(&file, "test").unwrap();
        recycle(&file).unwrap();
        assert!(!file.exists());
        assert!(recycle(&file).is_err(), "there is nothing left to recycle");
    }
}
