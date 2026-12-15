//! Starting the app so that it outlives this program and the browser.
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, DETACHED_PROCESS};

pub fn app(program: &Path) -> io::Result<()> {
    for handle in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle()] {
        // If the app inherited the browser's pipes, the browser would wait for it to end.
        // SAFETY: both handles stay open for as long as this program runs.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
    let start = |flags| {
        Command::new(program)
            .arg(nexload_ipc::HIDDEN)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | flags)
            .spawn()
    };
    // Browsers end everything that belongs to the host's job. Where leaving the job is not
    // allowed, an app that ends with the browser is still better than none.
    start(CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| start(0))
        .map(drop)
        .map_err(|e| io::Error::other(format!("cannot start {}: {e}", program.display())))
}
