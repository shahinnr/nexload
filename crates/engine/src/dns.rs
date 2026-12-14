//! Finding server addresses: the system's resolver or encrypted DNS (RFC 8484).

use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::BoxFuture;
use http_body_util::{BodyExt, Limited};
use hyper::header::{self, HeaderMap, HeaderValue};

use crate::http::{Fetch, HttpClient, Route, parse_url};
use crate::{Error, ErrorKind, Result};

/// Well-known encrypted DNS services. They are addressed by IP, so that finding them does
/// not depend on the DNS they replace.
pub const DNS_PROVIDERS: &[(&str, &str)] = &[
    ("Cloudflare", "https://1.1.1.1/dns-query"),
    ("Google", "https://8.8.8.8/dns-query"),
    ("Quad9", "https://9.9.9.9/dns-query"),
];

/// Addresses of a host and how long they may be reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Addresses {
    pub addresses: Vec<IpAddr>,
    pub valid_for: Duration,
}

/// Turns host names into addresses.
pub trait Resolve: Send + Sync + fmt::Debug {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<Addresses>>;
}

#[derive(Debug, Clone, Default)]
pub enum DnsSetting {
    /// Use the operating system.
    #[default]
    System,
    /// Use the DNS-over-HTTPS service at this URL, see [`DNS_PROVIDERS`].
    Https(String),
    Custom(Arc<dyn Resolve>),
}

#[derive(Debug)]
pub(crate) struct SystemResolver;

impl Resolve for SystemResolver {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<Addresses>> {
        Box::pin(async move {
            let found = tokio::net::lookup_host((host, 0))
                .await
                .map_err(|e| Error::network(&format!("cannot find {host}"), &e))?;
            Ok(Addresses {
                addresses: found.map(|a| a.ip()).collect(),
                // The system does not tell, and has its own cache anyway.
                valid_for: Duration::from_secs(30),
            })
        })
    }
}

/// Remembers answers for as long as they are valid.
#[derive(Debug)]
pub(crate) struct CachedResolver {
    inner: Arc<dyn Resolve>,
    known: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
}

impl CachedResolver {
    const MAX_ENTRIES: usize = 1000;

    pub fn new(inner: Arc<dyn Resolve>) -> Self {
        Self {
            inner,
            known: Mutex::default(),
        }
    }

    pub async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>> {
        if let Ok(address) = host.parse() {
            return Ok(vec![address]);
        }
        let now = Instant::now();
        if let Some((addresses, until)) = self.lock().get(host)
            && *until > now
        {
            return Ok(addresses.clone());
        }
        let answer = self.inner.resolve(host).await?;
        let mut addresses = answer.addresses;
        let mut seen = std::collections::HashSet::new();
        addresses.retain(|a| seen.insert(*a));
        if addresses.is_empty() {
            return Err(Error::new(
                ErrorKind::Network,
                format!("{host} has no address"),
            ));
        }
        let valid_for = answer
            .valid_for
            .clamp(Duration::from_secs(5), Duration::from_secs(3600));
        let mut known = self.lock();
        if known.len() >= Self::MAX_ENTRIES {
            known.retain(|_, (_, until)| *until > now);
        }
        known.insert(host.to_owned(), (addresses.clone(), now + valid_for));
        Ok(addresses)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Vec<IpAddr>, Instant)>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// DNS over HTTPS. Never falls back to the system's DNS, because whoever turns this on
/// does not trust it.
#[derive(Debug)]
pub(crate) struct HttpsResolver {
    http: HttpClient,
    service: String,
}

impl HttpsResolver {
    pub fn new(http: HttpClient, service: &str) -> Result<Self> {
        let url = parse_url(service)?;
        if url.scheme() != "https" {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the encrypted DNS service needs an https address",
            ));
        }
        Ok(Self {
            http,
            service: service.trim().to_owned(),
        })
    }

    async fn ask(&self, host: &str, kind: RecordKind) -> Result<Addresses> {
        let mut url = parse_url(&self.service)?;
        url.query_pairs_mut()
            .append_pair("dns", &URL_SAFE_NO_PAD.encode(query(host, kind)?));
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("application/dns-message"),
        );
        let fetch = Fetch {
            url: &url,
            credentials_for: &url,
            headers: &headers,
            range: None,
            if_range: None,
            route: &Route::default(),
        };
        let failed = |why: String| Error::new(ErrorKind::Network, format!("encrypted DNS: {why}"));
        let work = async {
            let response = self
                .http
                .fetch(&fetch, None)
                .await
                .map_err(|e| failed(e.message))?;
            if response.head.status != 200 {
                return Err(failed(format!("status {}", response.head.status)));
            }
            let body = Limited::new(response.body, 64 * 1024)
                .collect()
                .await
                .map_err(|e| failed(e.to_string()))?;
            answer(&body.to_bytes(), kind).map_err(|why| failed(format!("{host}: {why}")))
        };
        tokio::time::timeout(Duration::from_secs(10), work)
            .await
            .map_err(|_| failed("no answer".into()))?
    }
}

impl Resolve for HttpsResolver {
    fn resolve<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<Addresses>> {
        Box::pin(async move {
            let (v4, v6) = tokio::join!(
                self.ask(host, RecordKind::V4),
                self.ask(host, RecordKind::V6)
            );
            match (v4, v6) {
                (Ok(v4), Ok(v6)) => {
                    let valid_for = match (v4.addresses.is_empty(), v6.addresses.is_empty()) {
                        (false, true) => v4.valid_for,
                        (true, false) => v6.valid_for,
                        _ => v4.valid_for.min(v6.valid_for),
                    };
                    let mut addresses = v4.addresses;
                    addresses.extend(v6.addresses);
                    Ok(Addresses {
                        addresses,
                        valid_for,
                    })
                }
                (Ok(one), Err(_)) | (Err(_), Ok(one)) if !one.addresses.is_empty() => Ok(one),
                (Err(error), _) | (_, Err(error)) => Err(error),
            }
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordKind {
    V4 = 1,
    V6 = 28,
}

/// Builds a DNS question (RFC 1035).
fn query(host: &str, kind: RecordKind) -> Result<Vec<u8>> {
    let mut message = vec![
        0, 0, // ID, zero as RFC 8484 recommends
        1, 0, // recursion desired
        0, 1, 0, 0, 0, 0, 0, 0, // one question
    ];
    let host = host.trim_end_matches('.');
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 || host.len() > 253 {
            return Err(Error::new(
                ErrorKind::InvalidUrl,
                format!("invalid host name {host:?}"),
            ));
        }
        message.push(label.len() as u8);
        message.extend_from_slice(label.as_bytes());
    }
    message.extend_from_slice(&[0, 0, kind as u8, 0, 1]);
    Ok(message)
}

/// Reads the addresses out of a DNS answer.
fn answer(message: &[u8], kind: RecordKind) -> Result<Addresses, String> {
    let mut reader = Reader { message, at: 0 };
    let malformed = || "malformed answer".to_owned();
    let mut header = [0u16; 6];
    for field in &mut header {
        *field = reader.u16().ok_or_else(malformed)?;
    }
    let [_, flags, questions, answers, ..] = header;
    match flags & 0xF {
        0 => {}
        3 => return Err("the name does not exist".into()),
        code => return Err(format!("the service reported error {code}")),
    }
    for _ in 0..questions {
        reader.skip_name().ok_or_else(malformed)?;
        reader.take(4).ok_or_else(malformed)?;
    }
    let mut addresses = Vec::new();
    let mut valid_for = u32::MAX;
    for _ in 0..answers {
        let mut record = || {
            reader.skip_name()?;
            let record_kind = reader.u16()?;
            let _class = reader.u16()?;
            let ttl = (u32::from(reader.u16()?) << 16) | u32::from(reader.u16()?);
            let length = reader.u16()?;
            Some((record_kind, ttl, reader.take(length.into())?))
        };
        let (record_kind, ttl, data) = record().ok_or_else(malformed)?;
        // Aliases (CNAME) appear before the addresses and limit the lifetime too.
        valid_for = valid_for.min(ttl);
        if record_kind != kind as u16 {
            continue;
        }
        if let Ok(bytes) = <[u8; 4]>::try_from(data) {
            addresses.push(Ipv4Addr::from(bytes).into());
        } else if let Ok(bytes) = <[u8; 16]>::try_from(data) {
            addresses.push(Ipv6Addr::from(bytes).into());
        } else {
            return Err(malformed());
        }
    }
    Ok(Addresses {
        addresses,
        valid_for: Duration::from_secs(valid_for.into()),
    })
}

struct Reader<'a> {
    message: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let bytes = self.message.get(self.at..self.at + n)?;
        self.at += n;
        Some(bytes)
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes = self.take(2)?;
        Some(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// Names end with an empty label or with a pointer to an earlier name.
    fn skip_name(&mut self) -> Option<()> {
        loop {
            let length = self.take(1)?[0];
            match length {
                0 => return Some(()),
                1..=63 => {
                    self.take(length.into())?;
                }
                0xC0.. => {
                    self.take(1)?;
                    return Some(());
                }
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn question_has_the_standard_form() {
        // The example from RFC 8484, section 4.1.1.
        let message = query("www.example.com", RecordKind::V4).unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.encode(message),
            "AAABAAABAAAAAAAAA3d3dwdleGFtcGxlA2NvbQAAAQAB"
        );
        assert!(query("a..b", RecordKind::V4).is_err());
        assert!(query(&"a".repeat(64), RecordKind::V4).is_err());
    }

    #[test]
    fn answer_with_alias_and_addresses() {
        let mut message = query("a.bc", RecordKind::V4).unwrap();
        message[2..8].copy_from_slice(&[0x81, 0x80, 0, 1, 0, 3]);
        // a.bc is an alias with a lifetime of 60 s...
        message.extend_from_slice(&[0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 3, 1, b'x', 0]);
        // ...for a host with two addresses, valid for 300 s.
        for last in [1, 2] {
            message.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 1, 44, 0, 4, 10, 0, 0, last]);
        }
        let found = answer(&message, RecordKind::V4).unwrap();
        assert_eq!(found.valid_for, Duration::from_secs(60));
        let expected: Vec<IpAddr> = vec!["10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap()];
        assert_eq!(found.addresses, expected);
    }

    #[test]
    fn missing_names_are_reported() {
        let mut message = query("a.bc", RecordKind::V4).unwrap();
        message[3] = 0x83;
        let error = answer(&message, RecordKind::V4).unwrap_err();
        assert!(error.contains("does not exist"));
    }

    proptest! {
        #[test]
        fn garbage_is_rejected_without_panicking(bytes in any::<Vec<u8>>()) {
            let _ = answer(&bytes, RecordKind::V6);
        }
    }

    #[derive(Debug, Default)]
    struct Counting(std::sync::atomic::AtomicU32);

    impl Resolve for Counting {
        fn resolve<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Addresses>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async {
                Ok(Addresses {
                    addresses: vec!["10.0.0.1".parse().unwrap(); 2],
                    valid_for: Duration::from_secs(60),
                })
            })
        }
    }

    #[tokio::test]
    async fn answers_are_cached_and_literals_need_no_lookup() {
        let inner = Arc::new(Counting::default());
        let cache = CachedResolver::new(inner.clone());
        for _ in 0..3 {
            assert_eq!(cache.resolve("host").await.unwrap().len(), 1);
        }
        assert_eq!(cache.resolve("::1").await.unwrap().len(), 1);
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
