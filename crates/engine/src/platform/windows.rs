#![allow(unsafe_code)]
// Windows constants used in patterns keep their official names.
#![allow(non_upper_case_globals)]

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::FileExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, absolute};
use std::ptr;

use tokio::net::TcpSocket;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, SYSTEMTIME};
use windows_sys::Win32::NetworkManagement::IpHelper::GetNetworkConnectivityHint;
use windows_sys::Win32::Networking::WinSock::{
    NL_NETWORK_CONNECTIVITY_HINT, NetworkConnectivityLevelHintLocalAccess,
    NetworkConnectivityLevelHintNone,
};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, MoveFileExW};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use super::{Date, DateTime, NetworkInterface, Platform, windows_network, windows_secrets};
use crate::proxy::SystemProxy;

#[derive(Debug, Default)]
pub struct WindowsPlatform;

impl Platform for WindowsPlatform {
    fn allocate(&self, file: &File, len: u64) -> io::Result<()> {
        // Without the sparse flag, the first write near the end of the file makes NTFS
        // zero-fill everything before it. See docs/ARCHITECTURE.md for measurements.
        let mut returned = 0;
        // SAFETY: the handle is valid for the duration of the call, and this control
        // code takes no buffers.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                ptr::null(),
                0,
                ptr::null_mut(),
                0,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            // FAT and exFAT have no sparse files. Downloads still work, only slower.
            tracing::debug!(error = %io::Error::last_os_error(), "file system has no sparse files");
        }
        file.set_len(len)
    }

    fn free_space(&self, directory: &Path) -> io::Result<u64> {
        let path = wide(absolute(directory)?.as_os_str());
        let mut available = 0;
        // SAFETY: `path` is null-terminated and `available` outlives the call.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut available,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(available)
    }

    fn write_at(&self, file: &File, mut data: &[u8], mut offset: u64) -> io::Result<()> {
        while !data.is_empty() {
            let n = file.seek_write(data, offset)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[n..];
            offset += n as u64;
        }
        Ok(())
    }

    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()> {
        let (from, to) = (long_path(from)?, long_path(to)?);
        // `std::fs::rename` would replace an existing file.
        // SAFETY: both strings are null-terminated and outlive the call.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        windows_secrets::protect(data)
    }

    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        windows_secrets::unprotect(data)
    }

    fn mark_from_internet(&self, file: &Path) -> io::Result<()> {
        // Zone 3 is "Internet". The address is left out on purpose: it can hold secrets.
        let mut stream = file.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
    }

    fn is_online(&self) -> bool {
        let mut hint = NL_NETWORK_CONNECTIVITY_HINT::default();
        // SAFETY: `hint` is a valid output buffer.
        let status = unsafe { GetNetworkConnectivityHint(&mut hint) };
        // When in doubt, assume we are online: retries are then limited as usual.
        status != 0
            || !matches!(
                hint.ConnectivityLevel,
                NetworkConnectivityLevelHintNone | NetworkConnectivityLevelHintLocalAccess
            )
    }

    fn system_proxy(&self) -> Option<SystemProxy> {
        if registry_number("ProxyEnable")? == 0 {
            return None;
        }
        let servers = registry_text("ProxyServer")?;
        let bypass = registry_text("ProxyOverride").unwrap_or_default();
        SystemProxy::parse(&servers, &bypass)
    }

    fn scripted_proxy(&self, url: &str) -> io::Result<Option<Vec<String>>> {
        let Some(script) = registry_text("AutoConfigURL").filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };
        let proxies = windows_network::run_proxy_script(script.trim(), url)?.unwrap_or_default();
        Ok(Some(
            proxies
                .split([';', ' '])
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
        ))
    }

    fn interfaces(&self) -> io::Result<Vec<NetworkInterface>> {
        windows_network::interfaces()
    }

    fn bind_to_interface(
        &self,
        socket: &TcpSocket,
        interface: &NetworkInterface,
        v6: bool,
    ) -> io::Result<()> {
        windows_network::bind(socket, interface, v6)
    }

    fn received_bytes(&self) -> Option<u64> {
        windows_network::received_bytes()
    }

    fn local_time(&self) -> DateTime {
        let mut now = SYSTEMTIME::default();
        // SAFETY: `now` is a valid output buffer.
        unsafe { GetLocalTime(&mut now) };
        DateTime {
            date: Date {
                year: now.wYear,
                month: now.wMonth,
                day: now.wDay,
            },
            hour: now.wHour,
            minute: now.wMinute,
        }
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Adds the prefix that lifts the 260 character limit.
fn long_path(path: &Path) -> io::Result<Vec<u16>> {
    let path = absolute(path)?;
    let text = path.as_os_str();
    let Some(plain) = text.to_str().filter(|t| !t.starts_with(r"\\?\")) else {
        return Ok(wide(text));
    };
    let prefixed = match plain.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}"),
        None => format!(r"\\?\{plain}"),
    };
    Ok(wide(OsStr::new(&prefixed)))
}

const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

fn registry_number(name: &str) -> Option<u32> {
    let (key, name) = (wide(OsStr::new(INTERNET_SETTINGS)), wide(OsStr::new(name)));
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: strings are null-terminated; `size` describes the output buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            ptr::from_mut(&mut value).cast(),
            &mut size,
        )
    };
    (status == ERROR_SUCCESS).then_some(value)
}

fn registry_text(name: &str) -> Option<String> {
    let (key, name) = (wide(OsStr::new(INTERNET_SETTINGS)), wide(OsStr::new(name)));
    // Proxy settings are short; anything longer than this is not worth supporting.
    let mut buffer = vec![0u16; 16 * 1024];
    let mut size = (buffer.len() * size_of::<u16>()) as u32;
    // SAFETY: strings are null-terminated; `size` describes the output buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0)?;
    String::from_utf16(&buffer[..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn writes_at_offsets_in_an_allocated_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let file = File::create(&path).unwrap();
        WindowsPlatform.allocate(&file, 10).unwrap();
        WindowsPlatform.write_at(&file, b"xyz", 7).unwrap();
        WindowsPlatform.write_at(&file, b"ab", 0).unwrap();
        drop(file);
        assert_eq!(fs::read(&path).unwrap(), b"ab\0\0\0\0\0xyz");
    }

    #[test]
    fn rename_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let error = WindowsPlatform.rename_new(&a, &b).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"b");
        WindowsPlatform
            .rename_new(&a, &dir.path().join("سلام.txt"))
            .unwrap();
        assert!(!a.exists());
    }

    #[test]
    fn renames_files_that_a_player_has_open() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let name = |name: &str| dir.path().join(name);
        fs::write(name("a.mp4.nexload"), "film").unwrap();
        fs::hard_link(name("a.mp4.nexload"), name("second.mp4")).unwrap();
        // Many programs let others read and write, but not delete.
        let player = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(name("second.mp4"))
            .unwrap();
        WindowsPlatform
            .rename_new(&name("a.mp4.nexload"), &name("a.mp4"))
            .unwrap();
        drop(player);
        fs::remove_file(name("second.mp4")).unwrap();
        assert_eq!(fs::read(name("a.mp4")).unwrap(), b"film");
    }

    #[test]
    fn internet_mark_survives_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.exe"), dir.path().join("b.exe"));
        fs::write(&a, "a").unwrap();
        WindowsPlatform.mark_from_internet(&a).unwrap();
        WindowsPlatform.rename_new(&a, &b).unwrap();
        let mut stream = b.into_os_string();
        stream.push(":Zone.Identifier");
        assert!(fs::read_to_string(stream).unwrap().contains("ZoneId=3"));
    }

    #[test]
    fn reports_free_space() {
        let dir = tempfile::tempdir().unwrap();
        assert!(WindowsPlatform.free_space(dir.path()).unwrap() > 0);
        assert!(
            WindowsPlatform
                .free_space(&dir.path().join("missing"))
                .is_err()
        );
    }
}
