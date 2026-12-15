//! Encryption with a key that belongs to the Windows user.
#![allow(unsafe_code)]

use std::{io, ptr};

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    }
}

pub(super) fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = blob(&[]);
    // SAFETY: the input is only read; the output is allocated by the system.
    let ok = unsafe {
        CryptProtectData(
            &blob(data),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    take(ok, output)
}

pub(super) fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = blob(&[]);
    // SAFETY: as in `protect`.
    let ok = unsafe {
        CryptUnprotectData(
            &blob(data),
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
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
}
