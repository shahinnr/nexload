//! Everything the engine needs from the operating system beyond the standard library.

use std::fs::File;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::{fmt, io};

use tokio::net::TcpSocket;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_network;
#[cfg(windows)]
mod windows_secrets;

#[cfg(windows)]
pub use windows::WindowsPlatform as NativePlatform;

use crate::proxy::SystemProxy;

/// A network adapter that leads to the internet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkInterface {
    /// Stays the same across restarts.
    pub id: String,
    /// The name shown in the system settings.
    pub name: String,
    pub index: u32,
    pub ipv4: Option<Ipv4Addr>,
    pub ipv6: Option<Ipv6Addr>,
    pub kind: InterfaceKind,
    /// The user pays by volume, as far as the system knows.
    pub metered: bool,
}

impl NetworkInterface {
    pub fn has_address(&self, address: IpAddr) -> bool {
        match address {
            IpAddr::V4(a) => self.ipv4 == Some(a),
            IpAddr::V6(a) => self.ipv6 == Some(a),
        }
    }

    /// One of its addresses, to tie connections to it.
    pub(crate) fn address(&self) -> Option<IpAddr> {
        self.ipv4.map(IpAddr::V4).or(self.ipv6.map(IpAddr::V6))
    }

    /// Whether `address` can be reached through this adapter at all.
    pub(crate) fn speaks(&self, address: &IpAddr) -> bool {
        match address {
            IpAddr::V4(_) => self.ipv4.is_some(),
            IpAddr::V6(_) => self.ipv6.is_some(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceKind {
    /// Includes phones connected by USB.
    Ethernet,
    Wifi,
    Mobile,
    Vpn,
    Other,
}

/// A day in the user's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    pub year: u16,
    pub month: u16,
    pub day: u16,
}

/// What the user's clock shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub date: Date,
    pub hour: u16,
    pub minute: u16,
}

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

    /// Asks the system's proxy script, if one is configured, which proxies to use for
    /// `url`. `Ok(None)` means that there is no script; an empty list means no proxy.
    ///
    /// May block for seconds.
    fn scripted_proxy(&self, url: &str) -> io::Result<Option<Vec<String>>>;

    /// Active adapters that lead to the internet, the system's preferred one first.
    fn interfaces(&self) -> io::Result<Vec<NetworkInterface>>;

    /// Makes a new socket send and receive through one adapter only.
    fn bind_to_interface(
        &self,
        socket: &TcpSocket,
        interface: &NetworkInterface,
        v6: bool,
    ) -> io::Result<()>;

    /// Bytes the whole computer received since it started, if known.
    fn received_bytes(&self) -> Option<u64>;

    fn local_time(&self) -> DateTime;

    /// Encrypts data so that only this user of this computer can read it again.
    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>>;

    /// Reverses [`protect`](Self::protect).
    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>>;
}
