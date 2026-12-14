//! HTTP over connections we own.
//!
//! One [`Connection`] is exactly one TCP connection speaking HTTP/1.1, so running
//! several of them gives real parallelism. A pooling client would hide that.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::http::response::Parts;
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls_platform_verifier::Verifier;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use url::Url;

use crate::platform::Platform;
use crate::proxy::{Proxy, ProxyKind, ProxySetting};
use crate::{Error, ErrorKind, Result};

const MAX_REDIRECTS: usize = 10;

/// Delay before also trying the next address of a host (RFC 8305).
const ADDRESS_STAGGER: Duration = Duration::from_millis(250);

/// Parses a download address, accepting only what the engine can fetch.
pub(crate) fn parse_url(text: &str) -> Result<Url> {
    let invalid = |why: String| Error::new(ErrorKind::InvalidUrl, why);
    let url = Url::parse(text.trim()).map_err(|e| invalid(format!("invalid URL: {e}")))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => Err(invalid(format!("unsupported URL type {other:?}"))),
    }
}

/// A URL that is safe to log: queries and credentials often hold secrets.
pub(crate) fn redact(url: &Url) -> String {
    format!(
        "{}://{}{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}

/// Checks extra request headers and drops those the engine must control itself.
pub(crate) fn parse_headers(headers: &[(String, String)]) -> Result<HeaderMap> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let invalid = || Error::new(ErrorKind::InvalidInput, format!("invalid header {name:?}"));
        let name = HeaderName::try_from(name.as_str()).map_err(|_| invalid())?;
        let value = HeaderValue::from_str(value)
            .or_else(|_| HeaderValue::from_bytes(value.as_bytes()))
            .map_err(|_| invalid())?;
        let ours = [
            header::HOST,
            header::RANGE,
            header::IF_RANGE,
            header::CONNECTION,
            header::ACCEPT_ENCODING,
            header::CONTENT_LENGTH,
            header::TRANSFER_ENCODING,
            header::TE,
            header::UPGRADE,
            header::PROXY_AUTHORIZATION,
        ];
        if !ours.contains(&name) {
            map.append(name, value);
        }
    }
    Ok(map)
}

/// What to ask for.
#[derive(Debug, Clone)]
pub(crate) struct Fetch<'a> {
    pub url: &'a Url,
    /// The address the user gave. Cookies and passwords belong to this one only.
    pub credentials_for: &'a Url,
    pub headers: &'a HeaderMap,
    /// Half-open byte range.
    pub range: Option<(u64, u64)>,
    pub if_range: Option<&'a str>,
}

/// A response whose body has not been read yet.
pub(crate) struct Response {
    pub url: Url,
    pub head: Parts,
    pub body: Incoming,
    pub connection: Connection,
}

pub(crate) struct Connection {
    origin: (String, String, u16),
    sender: SendRequest<Empty<Bytes>>,
    /// Set when requests must name the full URL and authenticate to a proxy.
    plain_proxy: Option<Proxy>,
    _driver: AbortOnDrop,
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

#[derive(Debug)]
pub(crate) struct HttpClient {
    tls: Arc<ClientConfig>,
    proxy: ProxySetting,
    platform: Arc<dyn Platform>,
    user_agent: HeaderValue,
    connect_timeout: Duration,
    response_timeout: Duration,
}

impl HttpClient {
    pub fn new(
        proxy: ProxySetting,
        platform: Arc<dyn Platform>,
        user_agent: &str,
        connect_timeout: Duration,
        response_timeout: Duration,
        extra_roots: Vec<CertificateDer<'static>>,
    ) -> Result<Self> {
        let tls_error = |e: rustls::Error| {
            Error::new(ErrorKind::Certificate, format!("cannot set up TLS: {e}"))
        };
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        // Uses the certificate store of the operating system, so certificates installed
        // by companies or antivirus software work as they do in a browser.
        let verifier = if extra_roots.is_empty() {
            Verifier::new(provider.clone())
        } else {
            Verifier::new_with_extra_roots(extra_roots, provider.clone())
        }
        .map_err(tls_error)?;
        let mut tls = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(tls_error)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        // HTTP/2 would put parallel ranges on one TCP connection.
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            tls: Arc::new(tls),
            proxy,
            platform,
            user_agent: HeaderValue::from_str(user_agent)
                .map_err(|_| Error::new(ErrorKind::InvalidInput, "invalid user agent"))?,
            connect_timeout,
            response_timeout,
        })
    }

    /// Sends a GET request and follows redirects. `connection` is reused if it fits.
    pub async fn fetch(
        &self,
        fetch: &Fetch<'_>,
        mut connection: Option<Connection>,
    ) -> Result<Response> {
        let mut url = fetch.url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let (head, body, used) = self.send(&url, fetch, connection.take()).await?;
            let location = match head.status.as_u16() {
                301 | 302 | 303 | 307 | 308 => head.headers.get(header::LOCATION),
                _ => None,
            };
            let Some(location) = location else {
                return Ok(Response {
                    url,
                    head,
                    body,
                    connection: used,
                });
            };
            let location = String::from_utf8_lossy(location.as_bytes());
            let next = url
                .join(&location)
                .map_err(|e| Error::new(ErrorKind::Protocol, format!("bad redirect: {e}")))?;
            url = parse_url(next.as_str())?;
            tracing::debug!(to = redact(&url), "following redirect");
        }
        // Retrying a redirect loop is pointless, so this is not a `Protocol` error.
        Err(Error::new(ErrorKind::HttpStatus, "too many redirects"))
    }

    async fn send(
        &self,
        url: &Url,
        fetch: &Fetch<'_>,
        connection: Option<Connection>,
    ) -> Result<(Parts, Incoming, Connection)> {
        if let Some(mut connection) = connection.filter(|c| c.origin == origin(url))
            && connection.sender.ready().await.is_ok()
        {
            let request = self.request(url, fetch, &connection)?;
            match self.exchange(&mut connection, request).await {
                Ok((head, body)) => return Ok((head, body, connection)),
                // The server may have closed an idle connection just as we used it.
                Err(error) => tracing::debug!(%error, "reused connection failed"),
            }
        }
        let mut connection = self.connect(url).await?;
        let request = self.request(url, fetch, &connection)?;
        let (head, body) = self.exchange(&mut connection, request).await?;
        Ok((head, body, connection))
    }

    async fn exchange(
        &self,
        connection: &mut Connection,
        request: Request<Empty<Bytes>>,
    ) -> Result<(Parts, Incoming)> {
        let response = timeout(
            self.response_timeout,
            connection.sender.send_request(request),
        )
        .await
        .map_err(|_| Error::new(ErrorKind::Timeout, "the server did not answer in time"))?
        .map_err(|e| Error::network("request failed", &e))?;
        Ok(response.into_parts())
    }

    fn request(
        &self,
        url: &Url,
        fetch: &Fetch<'_>,
        connection: &Connection,
    ) -> Result<Request<Empty<Bytes>>> {
        let target = if connection.plain_proxy.is_some() {
            let mut absolute = url.clone();
            absolute.set_fragment(None);
            let _ = absolute.set_username("");
            let _ = absolute.set_password(None);
            absolute.to_string()
        } else {
            match url.query() {
                Some(query) => format!("{}?{query}", url.path()),
                None => url.path().to_owned(),
            }
        };
        let mut headers = HeaderMap::new();
        headers.insert(header::USER_AGENT, self.user_agent.clone());
        headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));

        let trusted = may_receive_credentials(fetch.credentials_for, url);
        if trusted && let Some(login) = url_credentials(fetch.credentials_for) {
            headers.insert(header::AUTHORIZATION, login);
        }
        for name in fetch.headers.keys() {
            let secret = [header::COOKIE, header::AUTHORIZATION].contains(name);
            if secret && !trusted {
                continue;
            }
            headers.remove(name);
            for value in fetch.headers.get_all(name) {
                headers.append(name.clone(), value.clone());
            }
        }

        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let value = |text: &str| {
            HeaderValue::from_str(text)
                .map_err(|_| Error::new(ErrorKind::Protocol, "unusable header value"))
        };
        headers.insert(header::HOST, value(&host)?);
        // Compressed transfer would make byte offsets meaningless.
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        if let Some((start, end)) = fetch.range {
            debug_assert!(start < end);
            headers.insert(header::RANGE, value(&format!("bytes={start}-{}", end - 1))?);
            if let Some(condition) = fetch.if_range {
                headers.insert(header::IF_RANGE, value(condition)?);
            }
        }
        if let Some(login) = connection
            .plain_proxy
            .as_ref()
            .and_then(|p| p.credentials.as_ref())
        {
            headers.insert(header::PROXY_AUTHORIZATION, value(&basic(login))?);
        }

        let mut request = Request::get(target)
            .body(Empty::new())
            .map_err(|e| Error::new(ErrorKind::InvalidUrl, format!("unusable URL: {e}")))?;
        *request.headers_mut() = headers;
        Ok(request)
    }

    async fn connect(&self, url: &Url) -> Result<Connection> {
        timeout(self.connect_timeout, self.connect_inner(url))
            .await
            .map_err(|_| Error::new(ErrorKind::Timeout, "connecting took too long"))?
    }

    async fn connect_inner(&self, url: &Url) -> Result<Connection> {
        let origin = origin(url);
        let (scheme, host, port) = (&origin.0, origin.1.as_str(), origin.2);
        let secure = scheme == "https";
        let proxy = match &self.proxy {
            ProxySetting::Direct => None,
            ProxySetting::Manual(proxy) => Some(proxy.clone()),
            ProxySetting::System => self.platform.system_proxy().and_then(|p| p.proxy_for(url)),
        };

        let mut plain_proxy = None;
        let stream: Box<dyn Stream> = match proxy {
            None => Box::new(connect_tcp(host, port).await?),
            Some(proxy) => {
                let mut tcp = connect_tcp(&proxy.host, proxy.port)
                    .await
                    .map_err(|e| Error::new(ErrorKind::Proxy, format!("proxy: {e}")))?;
                match proxy.kind {
                    ProxyKind::Http if secure => {
                        open_tunnel(&mut tcp, host, port, proxy.credentials.as_ref()).await?;
                        Box::new(tcp)
                    }
                    ProxyKind::Http => {
                        plain_proxy = Some(proxy);
                        Box::new(tcp)
                    }
                    ProxyKind::Socks5 => {
                        use tokio_socks::tcp::Socks5Stream;
                        let target = (host, port);
                        let stream = match &proxy.credentials {
                            Some((user, password)) => {
                                Socks5Stream::connect_with_password_and_socket(
                                    tcp, target, user, password,
                                )
                                .await
                            }
                            None => Socks5Stream::connect_with_socket(tcp, target).await,
                        };
                        Box::new(stream.map_err(|e| {
                            Error::new(ErrorKind::Proxy, format!("SOCKS5 proxy: {e}"))
                        })?)
                    }
                }
            }
        };

        let stream: Box<dyn Stream> = if secure {
            let name = ServerName::try_from(host.to_owned())
                .map_err(|e| Error::new(ErrorKind::InvalidUrl, format!("invalid host: {e}")))?;
            let stream = TlsConnector::from(self.tls.clone())
                .connect(name, stream)
                .await
                .map_err(|e| Error::network("secure connection failed", &e))?;
            Box::new(stream)
        } else {
            stream
        };

        let (sender, driver) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| Error::network("handshake failed", &e))?;
        // Failures also surface on the request or the body, which is where we report them.
        let driver = AbortOnDrop(tokio::spawn(async move {
            if let Err(error) = driver.await {
                tracing::trace!(%error, "connection ended");
            }
        }));
        Ok(Connection {
            origin,
            sender,
            plain_proxy,
            _driver: driver,
        })
    }
}

/// Scheme, host without brackets, and port.
fn origin(url: &Url) -> (String, String, u16) {
    (
        url.scheme().to_owned(),
        url.host_str()
            .unwrap_or_default()
            .trim_matches(['[', ']'])
            .to_owned(),
        url.port_or_known_default().unwrap_or(80),
    )
}

/// Whether secrets meant for `from` may be sent to `to`, as after a redirect.
///
/// The host must match and encryption must not be lost. Moving from HTTP to HTTPS on the
/// default ports is common and safe.
fn may_receive_credentials(from: &Url, to: &Url) -> bool {
    let (from, to) = (origin(from), origin(to));
    from == to
        || (from.1 == to.1 && (from.0 == "http" && from.2 == 80) && to.0 == "https" && to.2 == 443)
}

fn basic((user, password): &(String, String)) -> String {
    format!("Basic {}", BASE64.encode(format!("{user}:{password}")))
}

/// Login given inside the address, as in `https://user:password@host/`.
fn url_credentials(url: &Url) -> Option<HeaderValue> {
    if url.username().is_empty() && url.password().is_none() {
        return None;
    }
    let decode = |s: &str| {
        percent_encoding::percent_decode_str(s)
            .decode_utf8_lossy()
            .into_owned()
    };
    let login = (
        decode(url.username()),
        decode(url.password().unwrap_or_default()),
    );
    HeaderValue::from_str(&basic(&login)).ok()
}

/// Connects to the first address that answers, giving each a short head start.
async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream> {
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| Error::network(&format!("cannot find {host}"), &e))?
        .collect();
    let mut attempts: FuturesUnordered<_> = alternate_families(addresses)
        .into_iter()
        .enumerate()
        .map(|(i, address)| async move {
            tokio::time::sleep(ADDRESS_STAGGER * i as u32).await;
            TcpStream::connect(address).await
        })
        .collect();
    let mut failure = None;
    while let Some(result) = attempts.next().await {
        match result {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => failure = Some(error),
        }
    }
    Err(match failure {
        Some(error) => Error::network(&format!("cannot connect to {host}"), &error),
        None => Error::new(ErrorKind::Network, format!("{host} has no address")),
    })
}

/// Interleaves IPv6 and IPv4, so a broken family costs one short delay at most.
fn alternate_families(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first_is_v6 = addresses.first().is_some_and(SocketAddr::is_ipv6);
    let (first, second): (Vec<_>, Vec<_>) = addresses
        .into_iter()
        .partition(|a| a.is_ipv6() == first_is_v6);
    let mut second = second.into_iter();
    let mut result = Vec::new();
    for address in first {
        result.push(address);
        result.extend(second.next());
    }
    result.extend(second);
    result
}

/// Asks an HTTP proxy for a raw connection to `host`.
async fn open_tunnel(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    credentials: Option<&(String, String)>,
) -> Result<()> {
    let failed = |why: String| Error::new(ErrorKind::Proxy, format!("proxy: {why}"));
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(credentials) = credentials {
        request += &format!("Proxy-Authorization: {}\r\n", basic(credentials));
    }
    request += "\r\n";
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| failed(e.to_string()))?;

    // Read byte by byte: anything after the empty line already belongs to the tunnel.
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n\r\n") {
        if reply.len() > 16 * 1024 {
            return Err(failed("reply is too long".into()));
        }
        reply.push(stream.read_u8().await.map_err(|e| failed(e.to_string()))?);
    }
    let status = String::from_utf8_lossy(&reply);
    let status = status.split_whitespace().nth(1).unwrap_or_default();
    if status.starts_with('2') {
        Ok(())
    } else {
        Err(failed(format!("refused with status {status:?}")))
    }
}

/// What the server says about a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Validators {
    fn from_headers(headers: &HeaderMap) -> Self {
        let text = |name| Some(headers.get(name)?.to_str().ok()?.to_owned());
        Self {
            etag: text(header::ETAG),
            last_modified: text(header::LAST_MODIFIED),
        }
    }

    /// The value to use in `If-Range`, which does not allow weak ETags.
    pub fn if_range(&self) -> Option<&str> {
        self.etag
            .as_deref()
            .filter(|tag| !tag.starts_with("W/"))
            .or(self.last_modified.as_deref())
    }

    /// False if the two definitely describe different files. The ETag decides when both
    /// have one; a missing value proves nothing.
    pub fn compatible(&self, other: &Self) -> bool {
        match (&self.etag, &other.etag) {
            (Some(a), Some(b)) => a.trim_start_matches("W/") == b.trim_start_matches("W/"),
            _ => match (&self.last_modified, &other.last_modified) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            },
        }
    }
}

/// Facts about the remote file, learned before downloading it.
#[derive(Debug, Clone)]
pub(crate) struct RemoteFile {
    /// Address after redirects.
    pub url: Url,
    pub total: Option<u64>,
    /// The server delivers arbitrary parts of the file.
    pub ranges: bool,
    pub validators: Validators,
    pub disposition: Option<Vec<u8>>,
    pub content_type: Option<String>,
}

pub(crate) struct Probe {
    pub file: RemoteFile,
    /// The full body, already on its way, if the server ignored the range. Using it
    /// matters for links that work only once.
    pub whole: Option<Response>,
    /// A connection that can be reused.
    pub connection: Option<Connection>,
}

impl HttpClient {
    /// Asks for the first byte to learn the size and whether ranges work.
    pub async fn probe(&self, url: &Url, headers: &HeaderMap) -> Result<Probe> {
        let mut fetch = Fetch {
            url,
            credentials_for: url,
            headers,
            range: Some((0, 1)),
            if_range: None,
        };
        let mut response = self.fetch(&fetch, None).await?;
        let mut empty = false;
        if response.head.status == StatusCode::RANGE_NOT_SATISFIABLE {
            // An empty file has no first byte. Any other file does, so then the server is
            // confused about ranges and we ask without one.
            empty = content_range(&response.head.headers) == Some((None, Some(0)));
            if !empty {
                fetch.range = None;
                response = self.fetch(&fetch, None).await?;
            }
        }
        let headers = &response.head.headers;
        let mut file = RemoteFile {
            url: response.url.clone(),
            total: None,
            ranges: false,
            validators: Validators::from_headers(headers),
            disposition: headers
                .get(header::CONTENT_DISPOSITION)
                .map(|v| v.as_bytes().to_owned()),
            content_type: headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
        };
        if empty {
            file.total = Some(0);
            return Ok(Probe {
                file,
                whole: None,
                connection: None,
            });
        }
        match response.head.status {
            StatusCode::OK => {
                file.total = content_length(headers);
                Ok(Probe {
                    file,
                    whole: Some(response),
                    connection: None,
                })
            }
            StatusCode::PARTIAL_CONTENT => {
                let Some((Some((0, 1)), total)) = content_range(headers) else {
                    return Err(wrong_range(headers));
                };
                file.total = total;
                // Without a known size there is nothing to divide between connections.
                file.ranges = total.is_some();
                let connection = finish_small_body(response).await;
                Ok(Probe {
                    file,
                    whole: None,
                    connection,
                })
            }
            _ => Err(status_error(&response.head)),
        }
    }
}

/// Reads the single byte of a probe so that the connection can be used again.
async fn finish_small_body(response: Response) -> Option<Connection> {
    let read = http_body_util::Limited::new(response.body, 16).collect();
    match timeout(Duration::from_secs(5), read).await {
        Ok(Ok(_)) => Some(response.connection),
        _ => None,
    }
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

type ContentRange = (Option<(u64, u64)>, Option<u64>);

/// Reads `Content-Range` as a half-open range and the total size, each if known.
fn content_range(headers: &HeaderMap) -> Option<ContentRange> {
    let text = headers.get(header::CONTENT_RANGE)?.to_str().ok()?.trim();
    let (range, total) = text.strip_prefix("bytes")?.trim().split_once('/')?;
    let total = match total.trim() {
        "*" => None,
        total => Some(total.parse().ok()?),
    };
    let range = match range.trim() {
        "*" => None,
        range => {
            let (first, last) = range.split_once('-')?;
            let last: u64 = last.trim().parse().ok()?;
            Some((first.trim().parse().ok()?, last.checked_add(1)?))
        }
    };
    Some((range, total))
}

fn wrong_range(headers: &HeaderMap) -> Error {
    Error::new(
        ErrorKind::Protocol,
        format!(
            "the server sent the wrong part of the file: {:?}",
            headers.get(header::CONTENT_RANGE)
        ),
    )
}

/// Turns an unsuccessful response into an error.
fn status_error(head: &Parts) -> Error {
    let retry_after = head
        .headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|text| match text.trim().parse() {
            Ok(seconds) => Some(Duration::from_secs(seconds)),
            Err(_) => httpdate::parse_http_date(text)
                .ok()?
                .duration_since(SystemTime::now())
                .ok(),
        });
    Error::status(head.status.as_u16(), retry_after)
}

/// Makes sure a response really is the requested part of the expected file.
///
/// Skipping any of these checks could silently corrupt the download.
pub(crate) fn check_response(
    head: &Parts,
    range: Option<(u64, u64)>,
    total: Option<u64>,
    expected: &Validators,
) -> Result<()> {
    let changed = |why: &str| {
        Error::new(
            ErrorKind::RemoteChanged,
            format!("the file changed on the server: {why}"),
        )
    };
    let same_file = |size: Option<u64>| {
        if !expected.compatible(&Validators::from_headers(&head.headers)) {
            return Err(changed("different ETag or modification date"));
        }
        match (size, total) {
            (Some(size), Some(total)) if size != total => Err(changed("different size")),
            _ => Ok(()),
        }
    };
    match (head.status, range) {
        (StatusCode::PARTIAL_CONTENT, Some((start, end))) => {
            let Some((Some((first, last)), size)) = content_range(&head.headers) else {
                return Err(wrong_range(&head.headers));
            };
            same_file(size)?;
            // A shorter answer is allowed; the rest is simply requested again.
            if first != start || last > end {
                return Err(wrong_range(&head.headers));
            }
            Ok(())
        }
        (StatusCode::OK, Some(_)) => {
            same_file(content_length(&head.headers))?;
            Err(Error::new(
                ErrorKind::Protocol,
                "the server ignored the requested range",
            ))
        }
        (StatusCode::OK, None) => same_file(content_length(&head.headers)),
        (StatusCode::RANGE_NOT_SATISFIABLE, Some(_)) => Err(changed("it is shorter now")),
        _ => Err(status_error(head)),
    }
}

/// Runs `work` but gives up after `limit` without a result.
pub(crate) async fn stalled<T>(limit: Duration, work: impl Future<Output = T>) -> Result<T> {
    timeout(limit, work)
        .await
        .map_err(|_| Error::new(ErrorKind::Timeout, "the server stopped sending data"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn head(status: u16, headers: &[(&str, &str)]) -> Parts {
        let mut builder = hyper::Response::builder().status(status);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(()).unwrap().into_parts().0
    }

    #[test]
    fn only_web_addresses_are_accepted() {
        assert!(parse_url(" https://example.com/a ").is_ok());
        for bad in [
            "file:///c:/secret",
            "ftp://h/a",
            "javascript:alert(1)",
            "",
            "a.zip",
        ] {
            assert_eq!(parse_url(bad).unwrap_err().kind, ErrorKind::InvalidUrl);
        }
    }

    #[test]
    fn logged_urls_hold_no_secrets() {
        let logged = redact(&url("https://me:pw@h.com/a.zip?token=abc"));
        assert_eq!(logged, "https://h.com/a.zip");
    }

    #[test]
    fn credentials_stay_with_their_host() {
        let allowed = |a: &str, b: &str| may_receive_credentials(&url(a), &url(b));
        assert!(allowed("https://a.com/x", "https://a.com/y"));
        assert!(allowed("http://a.com/", "https://a.com/"));
        assert!(!allowed("https://a.com/", "http://a.com/"));
        assert!(!allowed("https://a.com/", "https://b.com/"));
        assert!(!allowed("https://a.com/", "https://a.com:8443/"));
    }

    #[test]
    fn engine_headers_cannot_be_overridden() {
        let given = [("Range", "bytes=0-1"), ("host", "evil"), ("Cookie", "a=b")]
            .map(|(a, b)| (a.to_owned(), b.to_owned()));
        let headers = parse_headers(&given).unwrap();
        assert_eq!(headers.len(), 1);
        assert!(headers.contains_key("cookie"));
        let injected = [("X-A".to_owned(), "1\r\nHost: evil".to_owned())];
        assert!(parse_headers(&injected).is_err());
    }

    #[test]
    fn content_range_is_parsed_strictly() {
        let parse = |text: &str| content_range(&head(206, &[("content-range", text)]).headers);
        assert_eq!(parse("bytes 0-0/10"), Some((Some((0, 1)), Some(10))));
        assert_eq!(parse("bytes 5-9/*"), Some((Some((5, 10)), None)));
        assert_eq!(parse("bytes */0"), Some((None, Some(0))));
        for bad in [
            "bytes 0-/10",
            "items 0-1/2",
            "bytes 0-1",
            "bytes 0-18446744073709551615/1",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn responses_are_checked_before_use() {
        let expected = Validators {
            etag: Some("\"a\"".into()),
            last_modified: None,
        };
        let check = |status, headers: &[(&str, &str)]| {
            check_response(&head(status, headers), Some((10, 20)), Some(100), &expected)
                .map_err(|e| e.kind)
        };
        let range = |text| ("content-range", text);
        assert_eq!(
            check(206, &[range("bytes 10-19/100"), ("etag", "\"a\"")]),
            Ok(())
        );
        assert_eq!(check(206, &[range("bytes 10-15/100")]), Ok(()));
        assert_eq!(
            check(206, &[range("bytes 0-9/100")]),
            Err(ErrorKind::Protocol)
        );
        assert_eq!(
            check(206, &[range("bytes 10-29/100")]),
            Err(ErrorKind::Protocol)
        );
        assert_eq!(check(206, &[]), Err(ErrorKind::Protocol));
        assert_eq!(
            check(206, &[range("bytes 10-19/100"), ("etag", "\"b\"")]),
            Err(ErrorKind::RemoteChanged)
        );
        assert_eq!(
            check(206, &[range("bytes 10-19/99")]),
            Err(ErrorKind::RemoteChanged)
        );
        assert_eq!(
            check(200, &[("etag", "\"b\"")]),
            Err(ErrorKind::RemoteChanged)
        );
        assert_eq!(
            check(200, &[("content-length", "7")]),
            Err(ErrorKind::RemoteChanged)
        );
        assert_eq!(check(200, &[("etag", "\"a\"")]), Err(ErrorKind::Protocol));
        assert_eq!(check(416, &[]), Err(ErrorKind::RemoteChanged));
        assert_eq!(check(503, &[]), Err(ErrorKind::Throttled));
    }

    #[test]
    fn weak_etags_are_not_sent_in_if_range() {
        let validators = |etag: &str| Validators {
            etag: Some(etag.into()),
            last_modified: Some("date".into()),
        };
        assert_eq!(validators("\"a\"").if_range(), Some("\"a\""));
        assert_eq!(validators("W/\"a\"").if_range(), Some("date"));
        assert!(validators("W/\"a\"").compatible(&validators("\"a\"")));
    }

    #[test]
    fn retry_after_accepts_seconds() {
        let error = status_error(&head(429, &[("retry-after", "7")]));
        assert_eq!(error.retry_after, Some(Duration::from_secs(7)));
    }

    #[test]
    fn address_families_alternate() {
        let parse = |list: &[&str]| -> Vec<SocketAddr> {
            list.iter().map(|a| a.parse().unwrap()).collect()
        };
        assert_eq!(
            alternate_families(parse(&[
                "[::1]:1",
                "[::2]:1",
                "1.1.1.1:1",
                "2.2.2.2:1",
                "3.3.3.3:1"
            ])),
            parse(&["[::1]:1", "1.1.1.1:1", "[::2]:1", "2.2.2.2:1", "3.3.3.3:1"])
        );
    }
}
