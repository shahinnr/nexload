//! Windows features that Tauri does not cover. The only place with unsafe code.
#![allow(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, LRESULT, LUID, RECT, WPARAM,
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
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
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RRF_RT_REG_BINARY,
    RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW, RegDeleteTreeW, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW, RegSetKeyValueW,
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
    DefSubclassProc, FO_DELETE, FOF_ALLOWUNDO, FOF_NO_UI, FOF_WANTNUKEWARNING,
    RemoveWindowSubclass, SHFILEOPSTRUCTW, SHFileOperationW, SetWindowSubclass,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect, GetParent,
    GetWindowLongPtrW, HTMAXBUTTON, HWND_TOP, IsZoomed, LWA_ALPHA, MB_ICONERROR, MB_OK,
    MessageBoxW, PostMessageW, RegisterClassW, SC_MAXIMIZE, SC_RESTORE, SW_HIDE, SW_SHOWNA,
    SWP_NOACTIVATE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_NCACTIVATE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
    WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SYSCOMMAND, WNDCLASSW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Whether windows can show what is behind them, which begins with Windows 11.
pub fn has_backdrops() -> bool {
    // `GetVersionEx` lies to programs without a matching manifest; the registry does not.
    let key = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let build = text_in(HKEY_LOCAL_MACHINE, key, "CurrentBuildNumber");
    build.is_some_and(|build| build.parse::<u32>().is_ok_and(|build| build >= 22_000))
}

/// Keeps glass transparent while another window is in front; Windows would make it grey.
/// Only for the thread that the window belongs to.
pub fn keep_glass(window: isize, keep: bool) -> io::Result<()> {
    let window = window as HWND;
    // SAFETY: the procedure has the right type and lives as long as the program. Removing
    // one that is not there does no harm, and neither does adding it twice.
    let done = unsafe {
        match keep {
            true => SetWindowSubclass(window, Some(always_active), GLASS, 0),
            false => {
                RemoveWindowSubclass(window, Some(always_active), GLASS);
                1
            }
        }
    };
    match done {
        0 => Err(io::Error::other("the window does not accept it")),
        _ => Ok(()),
    }
}

/// Tells our own addition to a window from those of others.
const GLASS: usize = 1;

unsafe extern "system" fn always_active(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let wparam = match message {
        // Only about the looks of the frame. Who gets the keyboard is another message.
        WM_NCACTIVATE => 1,
        _ => wparam,
    };
    // SAFETY: Windows calls this with a window of the current thread.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(window, Some(always_active), GLASS);
        }
        DefSubclassProc(window, message, wparam, lparam)
    }
}

/// The language in which Windows itself is shown, as a primary language identifier.
pub fn system_language() -> u16 {
    // SAFETY: no requirements.
    let language = unsafe { GetUserDefaultUILanguage() };
    // The lower ten bits are the language, the others the country.
    language & 0x3ff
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
    let key = format!("Software\\Classes\\AppUserModelId\\{app_id}");
    set_registry_text(&key, Some("DisplayName"), name)
}

/// Sets the unnamed value of a key of the current user.
pub fn set_registry_default(key: &str, value: &str) -> io::Result<()> {
    set_registry_text(key, None, value)
}

/// Sets a value of a key of the current user. `None` is the unnamed one.
pub fn set_registry_text(key: &str, name: Option<&str>, value: &str) -> io::Result<()> {
    let key = wide(key);
    let name = name.map(wide);
    let value = wide(value);
    // SAFETY: the length covers the string including its final zero.
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ref().map_or(null(), |name| name.as_ptr()),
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

/// A text of the current user. Longer ones than paths are not expected.
pub fn registry_text(key: &str, name: &str) -> Option<String> {
    text_in(HKEY_CURRENT_USER, key, name)
}

fn text_in(root: HKEY, key: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 1024];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: the buffer is as long as `bytes` says.
    let result = unsafe {
        RegGetValueW(
            root,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let length = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    (result == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text[..length]))
}

/// The first byte of a binary value of the current user.
pub fn registry_first_byte(key: &str, name: &str) -> Option<u8> {
    let mut data = [0u8; 64];
    let mut bytes = data.len() as u32;
    // SAFETY: the buffer is as long as `bytes` says.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_BINARY,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (result == ERROR_SUCCESS && bytes > 0).then_some(data[0])
}

/// Deletes one value of a key of the current user, if it exists.
pub fn delete_registry_value(key: &str, name: &str) -> io::Result<()> {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: the names end with a zero.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// Deletes a key of the current user with all that is in it, if it exists.
pub fn delete_registry_key(key: &str) -> io::Result<()> {
    let key = wide(key);
    // SAFETY: the name ends with a zero.
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// Where a program is that has introduced itself to Windows, such as `chrome.exe`.
pub fn installed_program(program: &str) -> Option<PathBuf> {
    const PATHS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths";
    const BROWSERS: &str = "Software\\Clients\\StartMenuInternet";
    let key = format!("{PATHS}\\{program}");
    let roots = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE];
    let listed = roots.into_iter().filter_map(|root| text_in(root, &key, ""));
    // Not all browsers are in the first list.
    let started = roots.into_iter().flat_map(|root| {
        let names = keys_in(root, BROWSERS).into_iter();
        names.filter_map(move |name| {
            text_in(
                root,
                &format!("{BROWSERS}\\{name}\\shell\\open\\command"),
                "",
            )
        })
    });
    listed
        .chain(started)
        .map(|path| PathBuf::from(path.trim_matches('"')))
        .find(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| name.eq_ignore_ascii_case(program)) && path.is_file()
        })
}

/// The names of the keys in another one.
fn keys_in(root: HKEY, key: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut opened = null_mut();
    // SAFETY: the name ends with a zero, and `opened` is closed below.
    if unsafe { RegOpenKeyExW(root, wide(key).as_ptr(), 0, KEY_READ, &mut opened) } != 0 {
        return names;
    }
    for index in 0.. {
        // Windows allows no longer names.
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: the buffer is as long as `length` says. Everything else may be missing.
        let result = unsafe {
            RegEnumKeyExW(
                opened,
                index,
                name.as_mut_ptr(),
                &mut length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if result != ERROR_SUCCESS {
            break;
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    // SAFETY: it was opened above.
    unsafe { RegCloseKey(opened) };
    names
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
        let class = wide("NexloadMaximizeButton");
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
    #[ignore = "leaves a file in the user's recycle bin"]
    fn recycling_removes_the_file() {
        let file = std::env::temp_dir().join(format!("nexload-recycle-{}.txt", std::process::id()));
        std::fs::write(&file, "test").unwrap();
        recycle(&file).unwrap();
        assert!(!file.exists());
        assert!(recycle(&file).is_err(), "there is nothing left to recycle");
    }
}
