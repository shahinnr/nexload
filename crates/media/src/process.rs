//! Starts other programs so that they never outlive us.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Stdio;

use tokio::process::{Child, Command};

/// A program without a window, whose output can be read.
pub(crate) fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}

/// A running program together with everything that it starts itself. All of them end when
/// this is dropped.
pub(crate) struct Family {
    pub child: Child,
    #[cfg(windows)]
    _job: job::Job,
}

impl Family {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        #[cfg(windows)]
        let job = job::Job::new()?;
        let child = command.spawn()?;
        #[cfg(windows)]
        job.add(&child)?;
        Ok(Self {
            child,
            #[cfg(windows)]
            _job: job,
        })
    }
}

#[cfg(windows)]
mod job {
    #![allow(unsafe_code)]

    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null;

    use tokio::process::Child;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// Windows ends all processes of a job when its last handle is closed, which also
    /// happens when our program crashes.
    pub struct Job(OwnedHandle);

    impl Job {
        pub fn new() -> io::Result<Self> {
            // SAFETY: both pointers may be null, for default security and no name.
            let handle = unsafe { CreateJobObjectW(null(), null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the handle was just created and nobody else has it.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the pointer and the size describe `limits`, which outlives the call.
            let done = unsafe {
                SetInformationJobObject(
                    job.0.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )
            };
            if done == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn add(&self, child: &Child) -> io::Result<()> {
            let Some(process) = child.raw_handle() else {
                // It has ended already.
                return Ok(());
            };
            // SAFETY: both handles are open.
            if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }
}

/// The last lines of what a program complained about.
pub(crate) fn last_words(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

/// Joins a name and a value, for arguments like `deno:C:\deno.exe`.
pub(crate) fn joined(prefix: &str, value: impl AsRef<OsStr>) -> std::ffi::OsString {
    let mut text = std::ffi::OsString::from(prefix);
    text.push(value);
    text
}
