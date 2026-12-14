//! Network adapters, traffic counters and proxy scripts on Windows.

#![allow(unsafe_code)]

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::windows::io::AsRawSocket;
use std::ptr;

use tokio::net::TcpSocket;
use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, GlobalFree};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
    GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetBestInterfaceEx, GetIfTable2,
    IP_ADAPTER_ADDRESSES_LH, MIB_IF_TABLE2,
};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_AUTOPROXY_CONFIG_URL, WINHTTP_AUTOPROXY_OPTIONS,
    WINHTTP_PROXY_INFO, WinHttpCloseHandle, WinHttpGetProxyForUrl, WinHttpOpen,
};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, IN_ADDR, IN_ADDR_0, IP_UNICAST_IF, IPPROTO_IP, IPPROTO_IPV6,
    IPV6_UNICAST_IF, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS, setsockopt,
};

use super::{InterfaceKind, NetworkInterface};

const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_PPP: u32 = 23;
const IF_TYPE_LOOPBACK: u32 = 24;
const IF_TYPE_PROP_VIRTUAL: u32 = 53;
const IF_TYPE_WIFI: u32 = 71;
const IF_TYPE_TUNNEL: u32 = 131;
const IF_TYPE_WWANPP: u32 = 243;
const IF_TYPE_WWANPP2: u32 = 244;
const OPER_STATUS_UP: i32 = 1;

/// Active adapters that lead to the internet, the system's preferred one first.
pub(super) fn interfaces() -> io::Result<Vec<NetworkInterface>> {
    let metered = metered_adapters();
    let mut found = Vec::new();
    let buffer = adapter_list()?;
    let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: GetAdaptersAddresses filled the buffer with a linked list whose pointers
    // are null or point into the same buffer, which lives until the end of this function.
    while let Some(adapter) = unsafe { next.as_ref() } {
        next = adapter.Next;
        // SAFETY: as above.
        let (id, name, description) = unsafe {
            (
                narrow_text(adapter.AdapterName),
                wide_text(adapter.FriendlyName),
                wide_text(adapter.Description),
            )
        };
        let kind = classify(adapter.IfType, &description);
        // A VPN often has no gateway, only routes.
        let leads_out = !adapter.FirstGatewayAddress.is_null() || kind == InterfaceKind::Vpn;
        if adapter.OperStatus != OPER_STATUS_UP || adapter.IfType == IF_TYPE_LOOPBACK || !leads_out
        {
            continue;
        }
        let (mut ipv4, mut ipv6) = (None, None);
        let mut unicast = adapter.FirstUnicastAddress;
        // SAFETY: as above.
        while let Some(entry) = unsafe { unicast.as_ref() } {
            unicast = entry.Next;
            // SAFETY: as above.
            match unsafe { read_address(&entry.Address) } {
                Some(IpAddr::V4(a)) if !a.is_link_local() => ipv4 = ipv4.or(Some(a)),
                // Windows lists temporary addresses too; any global one routes correctly.
                Some(IpAddr::V6(a)) if !a.is_unicast_link_local() => ipv6 = ipv6.or(Some(a)),
                _ => {}
            }
        }
        if ipv4.is_none() && ipv6.is_none() {
            continue;
        }
        // SAFETY: this union only offers another view of the same two numbers.
        let index = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
        let is_metered = metered.get(&id.to_ascii_uppercase()).copied();
        found.push((
            adapter.Ipv4Metric,
            NetworkInterface {
                metered: is_metered.unwrap_or(false),
                id,
                name,
                index: if index == 0 {
                    adapter.Ipv6IfIndex
                } else {
                    index
                },
                ipv4,
                ipv6,
                kind,
            },
        ));
    }
    let best = best_interface();
    found.sort_by_key(|(metric, i)| (Some(i.index) != best, *metric));
    Ok(found.into_iter().map(|(_, i)| i).collect())
}

fn classify(kind: u32, description: &str) -> InterfaceKind {
    // Many VPNs present themselves as plain Ethernet cards.
    const VPN_NAMES: [&str; 9] = [
        "vpn",
        "tap-",
        "wintun",
        "wireguard",
        "tunnel",
        "anyconnect",
        "fortinet",
        "tailscale",
        "zerotier",
    ];
    let description = description.to_ascii_lowercase();
    if matches!(kind, IF_TYPE_PPP | IF_TYPE_PROP_VIRTUAL | IF_TYPE_TUNNEL)
        || VPN_NAMES.iter().any(|name| description.contains(name))
    {
        return InterfaceKind::Vpn;
    }
    match kind {
        IF_TYPE_WIFI => InterfaceKind::Wifi,
        IF_TYPE_WWANPP | IF_TYPE_WWANPP2 => InterfaceKind::Mobile,
        IF_TYPE_ETHERNET => InterfaceKind::Ethernet,
        _ => InterfaceKind::Other,
    }
}

/// The raw list, in a buffer aligned for its structures.
fn adapter_list() -> io::Result<Vec<u64>> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    // The list can grow between two calls, so try a few times.
    for _ in 0..4 {
        let mut buffer = vec![0u64; size.div_ceil(8) as usize];
        // SAFETY: `size` is not larger than the buffer, which is writable.
        let status = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                ptr::null(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match status {
            ERROR_SUCCESS => return Ok(buffer),
            ERROR_BUFFER_OVERFLOW => {}
            error => return Err(io::Error::from_raw_os_error(error as i32)),
        }
    }
    Err(io::Error::other(
        "the list of network adapters keeps changing",
    ))
}

/// Interface the system would use for the internet. Only asks the routing table.
fn best_interface() -> Option<u32> {
    let mut target = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes([1, 1, 1, 1]),
            },
        },
        ..SOCKADDR_IN::default()
    };
    let mut index = 0;
    // SAFETY: `target` is a valid IPv4 socket address and `index` a valid output.
    let status = unsafe { GetBestInterfaceEx(ptr::from_mut(&mut target).cast(), &mut index) };
    (status == ERROR_SUCCESS).then_some(index)
}

/// Which adapters Windows considers metered, by upper-case ID.
fn metered_adapters() -> HashMap<String, bool> {
    let read = || -> windows::core::Result<HashMap<String, bool>> {
        let mut result = HashMap::new();
        for profile in NetworkInformation::GetConnectionProfiles()? {
            // Profiles of disconnected networks have no adapter.
            let Ok(adapter) = profile.NetworkAdapter() else {
                continue;
            };
            let id = format!("{{{:?}}}", adapter.NetworkAdapterId()?).to_ascii_uppercase();
            let cost = profile.GetConnectionCost()?.NetworkCostType()?;
            let metered = cost == NetworkCostType::Fixed || cost == NetworkCostType::Variable;
            *result.entry(id).or_default() |= metered;
        }
        Ok(result)
    };
    read().unwrap_or_else(|error| {
        tracing::warn!(%error, "cannot tell which networks are metered");
        HashMap::new()
    })
}

/// Makes a socket use one adapter whatever the routing table prefers.
///
/// Binding the source address alone is not reliable on Windows, which may still pick the
/// route with the lowest metric. `IP_UNICAST_IF` restricts the route lookup itself.
pub(super) fn bind(socket: &TcpSocket, interface: &NetworkInterface, v6: bool) -> io::Result<()> {
    let (level, option, index, local) = if v6 {
        let local = interface.ipv6.map(IpAddr::V6);
        (IPPROTO_IPV6, IPV6_UNICAST_IF, interface.index, local)
    } else {
        // IPv4 wants network byte order here, IPv6 does not.
        let local = interface.ipv4.map(IpAddr::V4);
        (IPPROTO_IP, IP_UNICAST_IF, interface.index.to_be(), local)
    };
    let local = local.ok_or(io::ErrorKind::AddrNotAvailable)?;
    // SAFETY: the socket is open, and the option is a 32 bit number that outlives the call.
    let status = unsafe {
        setsockopt(
            socket.as_raw_socket() as _,
            level as _,
            option,
            ptr::from_ref(&index).cast(),
            size_of::<u32>() as i32,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    socket.bind(SocketAddr::new(local, 0))
}

/// Bytes received so far by all physical adapters together.
pub(super) fn received_bytes() -> Option<u64> {
    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    // SAFETY: on success `table` points to a table that we free below.
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        return None;
    }
    // SAFETY: the table holds `NumEntries` rows after its header. References are made
    // only to those rows and end before the table is freed.
    let sum = unsafe {
        let rows = std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table)
                .cast::<windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        );
        rows.iter()
            // Bit 0: real hardware. Bit 1: a filter driver that repeats its traffic.
            .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01)
            .map(|r| r.InOctets)
            .reduce(u64::wrapping_add)
    };
    // SAFETY: allocated by GetIfTable2 and not used afterwards.
    unsafe { FreeMibTable(table.cast()) };
    sum
}

/// Runs a proxy configuration script. Returns the proxies to try, or `None` for a direct
/// connection. May block for seconds while the script is fetched.
pub(super) fn run_proxy_script(script: &str, url: &str) -> io::Result<Option<String>> {
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (script, url) = (wide(script), wide(url));
    // SAFETY: all strings are null-terminated and outlive the calls. The session handle is
    // closed and the strings in `info` are freed exactly once.
    unsafe {
        let session = WinHttpOpen(
            ptr::null(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        );
        if session.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut options = WINHTTP_AUTOPROXY_OPTIONS {
            dwFlags: WINHTTP_AUTOPROXY_CONFIG_URL,
            lpszAutoConfigUrl: script.as_ptr(),
            // The Windows account is never offered to whoever serves the script.
            fAutoLogonIfChallenged: 0,
            ..std::mem::zeroed()
        };
        let mut info: WINHTTP_PROXY_INFO = std::mem::zeroed();
        let ok = WinHttpGetProxyForUrl(session, url.as_ptr(), &mut options, &mut info);
        let error = io::Error::last_os_error();
        WinHttpCloseHandle(session);
        if ok == 0 {
            return Err(error);
        }
        let proxy = (!info.lpszProxy.is_null()).then(|| wide_text(info.lpszProxy));
        for text in [info.lpszProxy, info.lpszProxyBypass] {
            if !text.is_null() {
                GlobalFree(text.cast());
            }
        }
        Ok(proxy)
    }
}

/// # Safety
/// `address` must describe a valid socket address.
unsafe fn read_address(address: &SOCKET_ADDRESS) -> Option<IpAddr> {
    let pointer = address.lpSockaddr;
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the caller guarantees validity, and the family says which type it is.
    unsafe {
        match (*pointer).sa_family {
            AF_INET => {
                let v4 = &*pointer.cast::<SOCKADDR_IN>();
                Some(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()).into())
            }
            AF_INET6 => {
                let v6 = &*pointer.cast::<SOCKADDR_IN6>();
                Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}

/// # Safety
/// `text` must be null or a null-terminated string.
unsafe fn wide_text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
    }
}

/// # Safety
/// `text` must be null or a null-terminated string.
unsafe fn narrow_text(text: *const u8) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    let text = unsafe { std::ffi::CStr::from_ptr(text.cast()) };
    text.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn adapters_are_usable_ones() {
        // What exists depends on the computer, so only check what must always hold.
        for interface in interfaces().unwrap() {
            assert!(interface.id.starts_with('{'), "{interface:?}");
            assert!(!interface.name.is_empty());
            assert_ne!(interface.index, 0);
            assert!(interface.ipv4.is_some() || interface.ipv6.is_some());
            assert!(!interface.has_address([127, 0, 0, 1].into()));
        }
    }

    #[test]
    fn vpns_are_recognized() {
        use InterfaceKind::{Ethernet, Vpn, Wifi};
        for (kind, description, expected) in [
            (6, "Intel(R) Ethernet Connection", Ethernet),
            (71, "Intel(R) Wi-Fi 6 AX200", Wifi),
            (6, "TAP-Windows Adapter V9", Vpn),
            (53, "WireGuard Tunnel", Vpn),
            (23, "Office", Vpn),
        ] {
            assert_eq!(classify(kind, description), expected, "{description}");
        }
    }

    #[test]
    fn traffic_counter_never_runs_backwards() {
        let (a, b) = (received_bytes(), received_bytes());
        assert!(a <= b, "{a:?} {b:?}");
    }

    #[test]
    fn proxy_scripts_are_followed() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let script = "function FindProxyForURL(url, host) {
                    return host == 'direct.test' ? 'DIRECT' : 'PROXY proxy.test:3128';
                }";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{script}",
                    script.len()
                );
            }
        });
        let script = format!("http://{address}/proxy.pac");
        let proxy = run_proxy_script(&script, "http://other.test/").unwrap();
        assert_eq!(proxy.as_deref(), Some("proxy.test:3128"));
        assert_eq!(
            run_proxy_script(&script, "http://direct.test/").unwrap(),
            None
        );
    }
}
