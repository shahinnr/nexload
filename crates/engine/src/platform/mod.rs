//! Everything the engine needs from the operating system beyond the standard library.

use std::fs::File;
use std::path::Path;
use std::{fmt, io};

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::WindowsPlatform as NativePlatform;

use crate::proxy::SystemProxy;

/// Operating system services. A trait so that other systems can be added, and so that
/// tests can simulate a full disk or a lost network.
pub trait Platform: Send + Sync + fmt::Debug {
    /// Sets the length of a new file so that segments can be written in any order.
    fn allocate(&self, file: &File, len: u64) -> io::Result<()>;

    /// Bytes the current user can still write in `directory`.
    fn free_space(&self, directory: &Path) -> io::Result<u64>;

    /// Writes all of `data` at `offset`.
    fn write_at(&self, file: &File, data: &[u8], offset: u64) -> io::Result<()>;

    /// Renames a file, failing with `AlreadyExists` instead of replacing the target.
    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()>;

    /// Marks a file as coming from the internet, like browsers do.
    fn mark_from_internet(&self, file: &Path) -> io::Result<()>;

    /// False when the computer knows it has no internet connection.
    fn is_online(&self) -> bool;

    /// The proxy configured in the system settings.
    fn system_proxy(&self) -> Option<SystemProxy>;
}
