//! The named pipe between the native host and the app.
//!
//! Cookies go through it, so only the user's own programs may take part: the app gives
//! nobody else access, and the host makes sure that the pipe really belongs to the user,
//! because any program can create a pipe with a name that is still free.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_PIPE_BUSY, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::DATA_DIR;

/// Lets the server know who we are, but not act in our name.
const SECURITY_IDENTIFICATION: u32 = 1 << 16;
/// How long to wait while other hosts keep the app busy.
const PATIENCE: Duration = Duration::from_secs(2);

/// The user that this program runs as.
struct User {
    /// Holds a `TOKEN_USER` and the SID that it points to. `u64` for its alignment.
    data: Vec<u64>,
}

impl User {
    fn current() -> io::Result<Self> {
        let mut token: HANDLE = null_mut();
        // SAFETY: the pseudo handle of this process is always valid.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // More than a `TOKEN_USER` with the longest possible SID needs.
        let mut data = vec![0_u64; 32];
        let size = size_of_val(data.as_slice()) as u32;
        let mut used = 0;
        // SAFETY: `token` is open, and `data` has `size` writable bytes.
        let result = unsafe {
            let ok =
                GetTokenInformation(token, TokenUser, data.as_mut_ptr().cast(), size, &mut used);
            let error = io::Error::last_os_error();
            CloseHandle(token);
            if ok == 0 { Err(error) } else { Ok(()) }
        };
        result.map(|()| Self { data })
    }

    fn sid(&self) -> PSID {
        // SAFETY: `current` has filled `data` with this structure.
        unsafe { (*self.data.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn text(&self) -> io::Result<String> {
        let mut text = null_mut();
        // SAFETY: the SID is valid as long as `self`. The system allocates the text, which
        // ends with a zero, and we free it.
        unsafe {
            if ConvertSidToStringSidW(self.sid(), &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let length = (0..).take_while(|&i| *text.add(i) != 0).count();
            let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Ok(result)
        }
    }
}

/// One pipe per user, and another one for every copy with its own data.
pub fn name() -> io::Result<String> {
    let mut name = format!(r"\\.\pipe\nexload-{}", User::current()?.text()?);
    if let Some(folder) = std::env::var_os(DATA_DIR) {
        let mut hasher = DefaultHasher::new();
        folder.hash(&mut hasher);
        name += &format!("-{:016x}", hasher.finish());
    }
    Ok(name)
}

/// Access for the current user and nobody else, for creating the pipe.
pub struct OnlyThisUser {
    descriptor: PSECURITY_DESCRIPTOR,
}

// SAFETY: the descriptor is never changed after it was made.
unsafe impl Send for OnlyThisUser {}
// SAFETY: as above.
unsafe impl Sync for OnlyThisUser {}

impl OnlyThisUser {
    pub fn new() -> io::Result<Self> {
        let user = User::current()?.text()?;
        // Owned by the user, and a protected list with one entry: the user may do anything.
        let text = format!("O:{user}D:P(A;;GA;;;{user})");
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        // SAFETY: `text` ends with a zero. `drop` frees the result.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        match ok {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(Self { descriptor }),
        }
    }

    /// Calls `create` with a pointer to `SECURITY_ATTRIBUTES`, valid during the call.
    pub fn with<T>(&self, create: impl FnOnce(*mut c_void) -> T) -> T {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor,
            bInheritHandle: 0,
        };
        create((&raw mut attributes).cast())
    }
}

impl Drop for OnlyThisUser {
    fn drop(&mut self) {
        // SAFETY: allocated by the system in `new`, and freed once.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// Connects to the app. `NotFound` means that it is not running.
pub fn connect(name: &str) -> io::Result<File> {
    let started = Instant::now();
    let pipe = loop {
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        options.security_qos_flags(SECURITY_IDENTIFICATION);
        match options.open(name) {
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && started.elapsed() < PATIENCE =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => break result?,
        }
    };
    if !is_ours(&pipe)? {
        let why = "the pipe belongs to another user";
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    let mut app = 0;
    // SAFETY: the handle is open. This is only a favour: without it, the app's window may
    // open behind the browser.
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut app) != 0 {
            AllowSetForegroundWindow(app);
        }
    }
    Ok(pipe)
}

fn is_ours(pipe: &File) -> io::Result<bool> {
    let user = User::current()?;
    let (mut owner, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: the handle is open. `owner` points into `descriptor`, which we free at last.
    unsafe {
        let error = GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let ours = !owner.is_null() && EqualSid(owner, user.sid()) != 0;
        LocalFree(descriptor);
        Ok(ours)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_contains_the_user() {
        let name = name().unwrap();
        assert!(name.starts_with(r"\\.\pipe\nexload-S-1-"), "{name}");
        OnlyThisUser::new().unwrap().with(|p| assert!(!p.is_null()));
    }

    #[test]
    fn nobody_is_there() {
        let error = connect(r"\\.\pipe\nexload-nobody").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
