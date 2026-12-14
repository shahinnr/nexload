//! Proxy settings: what the user chose and how the system describes its own.

use url::{Host, Url};

use crate::{Error, ErrorKind, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks5,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    /// User name and password.
    pub credentials: Option<(String, String)>,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("has_credentials", &self.credentials.is_some())
            .finish()
    }
}

impl Proxy {
    /// Reads `http://[user:password@]host[:port]` or `socks5://...`.
    pub fn parse(text: &str) -> Result<Self> {
        let invalid = |why: &str| Error::new(ErrorKind::Proxy, format!("invalid proxy: {why}"));
        let url = Url::parse(text).map_err(|e| invalid(&e.to_string()))?;
        let (kind, default_port) = match url.scheme() {
            "http" => (ProxyKind::Http, 80),
            "socks5" | "socks5h" | "socks" => (ProxyKind::Socks5, 1080),
            other => return Err(invalid(&format!("unsupported type {other:?}"))),
        };
        let host = url.host_str().ok_or_else(|| invalid("no host"))?;
        let decode = |s: &str| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .into_owned()
        };
        Ok(Self {
            kind,
            host: host.trim_matches(['[', ']']).to_owned(),
            port: url.port().unwrap_or(default_port),
            credentials: (!url.username().is_empty()).then(|| {
                (
                    decode(url.username()),
                    decode(url.password().unwrap_or_default()),
                )
            }),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub enum ProxySetting {
    /// Follow the operating system.
    #[default]
    System,
    Direct,
    Manual(Proxy),
}

/// The static proxy configuration of the system.
///
/// Automatic configuration scripts (PAC) are not supported yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemProxy {
    http: Option<Proxy>,
    https: Option<Proxy>,
    socks: Option<Proxy>,
    bypass: Vec<String>,
}

impl SystemProxy {
    /// Reads the format Windows uses: either `host:port` for everything, or
    /// `http=host:port;https=host:port;socks=host:port`. `bypass` is a list of host
    /// patterns separated by semicolons, where `<local>` means names without dots.
    pub fn parse(servers: &str, bypass: &str) -> Option<Self> {
        let mut result = Self {
            http: None,
            https: None,
            socks: None,
            bypass: bypass
                .split(';')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
        };
        let parse = |address: &str, scheme: &str| {
            let full = if address.contains("://") {
                address.to_owned()
            } else {
                format!("{scheme}://{address}")
            };
            Proxy::parse(&full)
                .inspect_err(|error| tracing::warn!(%error, "ignoring system proxy entry"))
                .ok()
        };
        for entry in servers.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            match entry.split_once('=') {
                None => {
                    result.http = parse(entry, "http");
                    result.https = result.http.clone();
                }
                Some(("http", address)) => result.http = parse(address, "http"),
                Some(("https", address)) => result.https = parse(address, "http"),
                Some(("socks", address)) => result.socks = parse(address, "socks5"),
                Some(_) => {}
            }
        }
        (result.http.is_some() || result.https.is_some() || result.socks.is_some())
            .then_some(result)
    }

    pub fn proxy_for(&self, url: &Url) -> Option<Proxy> {
        if self.bypasses(url) {
            return None;
        }
        let specific = match url.scheme() {
            "https" => &self.https,
            _ => &self.http,
        };
        specific.as_ref().or(self.socks.as_ref()).cloned()
    }

    fn bypasses(&self, url: &Url) -> bool {
        // Windows never sends loopback traffic through a proxy.
        let loopback = match url.host() {
            Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => true,
        };
        let host = url.host_str().unwrap_or_default();
        loopback
            || self.bypass.iter().any(|pattern| match pattern.as_str() {
                "<local>" => !host.contains('.') && !host.contains(':'),
                pattern => {
                    let pattern = pattern.split_once("://").map_or(pattern, |(_, rest)| rest);
                    matches_wildcard(pattern, host)
                }
            })
    }
}

/// Matches a pattern in which `*` stands for any text.
fn matches_wildcard(pattern: &str, text: &str) -> bool {
    let Some((prefix, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(text) = text.strip_prefix(prefix) else {
        return false;
    };
    (0..=text.len())
        .filter(|&i| text.is_char_boundary(i))
        .any(|i| matches_wildcard(rest, &text[i..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn parses_proxy_urls() {
        let proxy = Proxy::parse("http://me:p%40ss@proxy.example:3128").unwrap();
        assert_eq!(proxy.kind, ProxyKind::Http);
        assert_eq!((proxy.host.as_str(), proxy.port), ("proxy.example", 3128));
        assert_eq!(proxy.credentials, Some(("me".into(), "p@ss".into())));
        assert!(!format!("{proxy:?}").contains("p@ss"));

        assert_eq!(Proxy::parse("socks5://10.0.0.1").unwrap().port, 1080);
        assert!(Proxy::parse("ftp://host").is_err());
        assert!(Proxy::parse("nonsense").is_err());
    }

    #[test]
    fn one_system_proxy_for_everything() {
        let system = SystemProxy::parse("10.0.0.1:8080", "").unwrap();
        for target in ["http://a.com/", "https://a.com/"] {
            assert_eq!(system.proxy_for(&url(target)).unwrap().port, 8080);
        }
        assert_eq!(SystemProxy::parse("", ""), None);
    }

    #[test]
    fn separate_system_proxies() {
        let system = SystemProxy::parse("http=a:1;socks=c:3;ftp=d:4", "").unwrap();
        assert_eq!(system.proxy_for(&url("http://x.com")).unwrap().host, "a");
        let fallback = system.proxy_for(&url("https://x.com")).unwrap();
        assert_eq!(
            (fallback.kind, fallback.host.as_str()),
            (ProxyKind::Socks5, "c")
        );
    }

    #[test]
    fn bypass_list_is_respected() {
        let system =
            SystemProxy::parse("p:1", "*.corp.example; 192.168.*;exact.com;<local>").unwrap();
        for direct in [
            "http://a.corp.example/",
            "http://192.168.1.7/",
            "http://exact.com/",
            "http://intranet/",
            "http://127.0.0.1:9/",
            "http://localhost/",
            "http://[::1]/",
        ] {
            assert_eq!(system.proxy_for(&url(direct)), None, "{direct}");
        }
        for proxied in ["http://notexact.com/", "http://10.192.168.1/"] {
            assert!(system.proxy_for(&url(proxied)).is_some(), "{proxied}");
        }
    }
}
