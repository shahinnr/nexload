use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream;
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Frame, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::{FileSpec, fill};

type Body = UnsyncBoxBody<Bytes, io::Error>;

/// How far the shared link may catch up after being late.
const LINK_SLACK: Duration = Duration::from_millis(50);

/// Counters describing what clients did.
#[derive(Debug, Default)]
pub struct Stats {
    pub connections: AtomicU64,
    pub requests: AtomicU64,
    pub body_bytes: AtomicU64,
    active: AtomicUsize,
    peak: AtomicUsize,
    /// File bytes by the address of the visitor and of the server.
    by_address: Mutex<HashMap<IpAddr, u64>>,
}

impl Stats {
    pub fn connections(&self) -> u64 {
        self.connections.load(Ordering::SeqCst)
    }

    pub fn requests(&self) -> u64 {
        self.requests.load(Ordering::SeqCst)
    }

    pub fn body_bytes(&self) -> u64 {
        self.body_bytes.load(Ordering::SeqCst)
    }

    /// File bytes sent from a server address or to a visitor's address. Only tells the two
    /// apart if they differ.
    pub fn body_bytes_of(&self, address: [u8; 4]) -> u64 {
        let by_address = lock(&self.by_address);
        by_address.get(&address.into()).copied().unwrap_or(0)
    }

    /// Highest number of file transfers that ran at the same time.
    pub fn peak_parallel(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }
}

#[derive(Debug)]
struct Shared {
    files: Mutex<HashMap<String, FileSpec>>,
    stats: Stats,
    started: Instant,
    total_bps: Option<u64>,
    /// When the shared link is next free; used for the total bandwidth cap.
    link_free_at: Mutex<Instant>,
}

/// A running server. Dropping it closes every connection.
#[derive(Debug)]
pub struct TestServer {
    address: SocketAddr,
    shared: Arc<Shared>,
    certificate: Option<CertificateDer<'static>>,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    /// Starts on a free loopback port.
    pub async fn start() -> Self {
        Self::bind(0, None, false)
            .await
            .expect("bind loopback port")
    }

    /// Starts with TLS and a fresh self-signed certificate for `localhost`.
    pub async fn start_tls() -> Self {
        Self::bind(0, None, true).await.expect("bind loopback port")
    }

    /// Starts with a bandwidth limit shared by all connections.
    pub async fn start_with_total_bps(total_bps: u64) -> Self {
        Self::bind(0, Some(total_bps), false)
            .await
            .expect("bind loopback port")
    }

    /// Starts one server that answers on several loopback addresses with the same port,
    /// like a site with several IP addresses.
    pub async fn start_on(addresses: &[[u8; 4]]) -> Self {
        Self::bind_all(addresses, 0, None, false)
            .await
            .expect("bind loopback addresses")
    }

    pub async fn bind(port: u16, total_bps: Option<u64>, tls: bool) -> io::Result<Self> {
        Self::bind_all(&[Ipv4Addr::LOCALHOST.octets()], port, total_bps, tls).await
    }

    async fn bind_all(
        addresses: &[[u8; 4]],
        mut port: u16,
        total_bps: Option<u64>,
        tls: bool,
    ) -> io::Result<Self> {
        let mut listeners = Vec::new();
        for address in addresses {
            let listener = TcpListener::bind((Ipv4Addr::from(*address), port)).await?;
            port = listener.local_addr()?.port();
            listeners.push(listener);
        }
        let address = listeners[0].local_addr()?;
        let (acceptor, certificate) = if tls {
            let (acceptor, certificate) = self_signed();
            (Some(acceptor), Some(certificate))
        } else {
            (None, None)
        };
        let shared = Arc::new(Shared {
            files: Mutex::default(),
            stats: Stats::default(),
            started: Instant::now(),
            total_bps,
            link_free_at: Mutex::new(Instant::now()),
        });
        let loops: Vec<_> = listeners
            .into_iter()
            .map(|listener| accept_loop(listener, acceptor.clone(), shared.clone()))
            .collect();
        let task = tokio::spawn(async move {
            futures_util::future::join_all(loops).await;
        });
        Ok(Self {
            address,
            shared,
            certificate,
            task,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn certificate(&self) -> Option<CertificateDer<'static>> {
        self.certificate.clone()
    }

    pub fn url(&self, path: &str) -> String {
        match self.certificate {
            Some(_) => format!("https://localhost:{}{path}", self.address.port()),
            None => format!("http://{}{path}", self.address),
        }
    }

    /// Serves `spec` at `path` and returns its URL.
    pub fn add(&self, path: &str, spec: FileSpec) -> String {
        lock(&self.shared.files).insert(path.to_owned(), spec);
        self.url(path)
    }

    /// Changes a file while the server is running.
    pub fn update(&self, path: &str, change: impl FnOnce(&mut FileSpec)) {
        change(
            lock(&self.shared.files)
                .get_mut(path)
                .expect("path was added"),
        );
    }

    pub fn stats(&self) -> &Stats {
        &self.shared.stats
    }

    /// Serves until the process ends.
    pub async fn run_forever(mut self) {
        let _ = (&mut self.task).await;
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn self_signed() -> (TlsAcceptor, CertificateDer<'static>) {
    let generated =
        rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("generate certificate");
    let certificate = generated.cert.der().clone();
    let key = PrivateKeyDer::try_from(generated.signing_key.serialize_der()).expect("encode key");
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)
        .expect("server certificate");
    (TlsAcceptor::from(Arc::new(config)), certificate)
}

async fn accept_loop(listener: TcpListener, acceptor: Option<TlsAcceptor>, shared: Arc<Shared>) {
    // Owning the connection tasks here means aborting this task closes them too.
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, visitor)) = accepted else { continue };
                let Ok(here) = stream.local_addr() else { continue };
                let ends = Ends { here: here.ip(), visitor: visitor.ip() };
                shared.stats.connections.fetch_add(1, Ordering::SeqCst);
                let shared = shared.clone();
                let acceptor = acceptor.clone();
                connections.spawn(async move {
                    match acceptor {
                        Some(acceptor) => {
                            if let Ok(stream) = acceptor.accept(stream).await {
                                serve(stream, shared, ends).await;
                            }
                        }
                        None => serve(stream, shared, ends).await,
                    }
                });
            }
            Some(_) = connections.join_next() => {}
        }
    }
}

/// The two addresses of a connection.
#[derive(Debug, Clone, Copy)]
struct Ends {
    here: IpAddr,
    visitor: IpAddr,
}

async fn serve(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    shared: Arc<Shared>,
    ends: Ends,
) {
    let service = service_fn(move |request| {
        let shared = shared.clone();
        async move { Ok::<_, Infallible>(respond(request, shared, ends).await) }
    });
    // Errors are expected here: simulated disconnects end up in this result.
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

fn plain(status: u16, text: &str) -> Response<Body> {
    let body = Full::new(Bytes::copy_from_slice(text.as_bytes()))
        .map_err(|never| match never {})
        .boxed_unsync();
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::from_u16(status).expect("valid status");
    response
}

/// Consumes one use of a "the next N responses" counter.
fn take(counter: &mut u32) -> bool {
    match *counter {
        0 => false,
        u32::MAX => true,
        _ => {
            *counter -= 1;
            true
        }
    }
}

async fn respond(request: Request<Incoming>, shared: Arc<Shared>, ends: Ends) -> Response<Body> {
    shared.stats.requests.fetch_add(1, Ordering::SeqCst);
    let path = request.uri().path().to_owned();

    // Decide everything that depends on mutable state while holding the lock once.
    let (spec, failed, disconnect, stall) = {
        let mut files = lock(&shared.files);
        if !files.contains_key(&path)
            && let Some(size) = path.strip_prefix("/file/").and_then(|s| s.parse().ok())
        {
            match FileSpec::from_query(size, request.uri().query().unwrap_or_default()) {
                Ok(spec) => files.insert(path.clone(), spec),
                Err(message) => return plain(400, &message),
            };
        }
        let Some(spec) = files.get_mut(&path) else {
            return plain(404, "no such file");
        };
        let failed = spec.fail_with.filter(|_| take(&mut spec.failures_left));
        let disconnect = spec
            .disconnect_after
            .filter(|_| failed.is_none() && take(&mut spec.disconnects_left));
        let stall = spec
            .stall_after
            .filter(|_| failed.is_none() && take(&mut spec.stalls_left));
        let probe = request
            .headers()
            .get(header::RANGE)
            .is_some_and(|r| r.as_bytes() == b"bytes=0-0");
        let slow = spec
            .slow_bps
            .filter(|_| failed.is_none() && !probe && take(&mut spec.slow_left));
        let mut spec = spec.clone();
        spec.connection_bps = slow.or(spec.connection_bps);
        if spec.outdated_at == Some(ends.here) {
            spec.etag = Some("\"old\"".into());
            spec.last_modified = None;
            spec.seed ^= 1;
        }
        (spec, failed, disconnect, stall)
    };

    tokio::time::sleep(spec.latency).await;
    if let Some(location) = &spec.redirect_to {
        let mut response = plain(302, "");
        response.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(location).expect("valid location"),
        );
        return response;
    }
    if spec.reject_visitor == Some(ends.visitor) {
        return plain(403, "this link belongs to another address");
    }
    if spec.missing_at == Some(ends.here) {
        return plain(404, "not on this server");
    }
    if let Some(status) = failed {
        return with_retry_after(plain(status, "simulated failure"), &spec);
    }
    if spec
        .expires_after
        .is_some_and(|limit| shared.started.elapsed() >= limit)
    {
        return plain(403, "link expired");
    }
    if let Some(cookie) = &spec.require_cookie
        && request
            .headers()
            .get(header::COOKIE)
            .map(HeaderValue::as_bytes)
            != Some(cookie.as_bytes())
    {
        return plain(403, "missing cookie");
    }

    let Some(transfer) = Transfer::begin(shared.clone(), spec.max_parallel) else {
        return with_retry_after(plain(429, "too many connections"), &spec);
    };

    let range = match requested_range(&request, &spec) {
        Ok(range) => range,
        Err(()) => {
            let mut response = plain(416, "");
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{}", spec.size)).expect("ascii"),
            );
            return response;
        }
    };
    file_response(spec, range, disconnect, stall, transfer, ends)
}

fn with_retry_after(mut response: Response<Body>, spec: &FileSpec) -> Response<Body> {
    if let Some(seconds) = spec.retry_after {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
    }
    response
}

/// Returns the half-open range to send, or `None` for the whole file.
fn requested_range(request: &Request<Incoming>, spec: &FileSpec) -> Result<Option<(u64, u64)>, ()> {
    let text = |name| request.headers().get(name).and_then(|v| v.to_str().ok());
    let Some(range) = text(header::RANGE).filter(|_| spec.ranges) else {
        return Ok(None);
    };
    if let Some(condition) = text(header::IF_RANGE)
        && Some(condition) != spec.etag.as_deref()
        && Some(condition) != spec.last_modified.as_deref()
    {
        return Ok(None);
    }
    let (start, end) = range
        .strip_prefix("bytes=")
        .and_then(|r| r.split_once('-'))
        .ok_or(())?;
    let start: u64 = start.parse().map_err(|_| ())?;
    let end = match end {
        "" => spec.size,
        end => end.parse::<u64>().map_err(|_| ())?.saturating_add(1),
    };
    if start >= spec.size || start >= end {
        return Err(());
    }
    Ok(Some((start, end.min(spec.size))))
}

fn file_response(
    spec: FileSpec,
    range: Option<(u64, u64)>,
    disconnect: Option<u64>,
    stall: Option<u64>,
    transfer: Transfer,
    ends: Ends,
) -> Response<Body> {
    let (start, end) = range.unwrap_or((0, spec.size));
    let mut builder = Response::builder().status(if range.is_some() { 206 } else { 200 });
    if range.is_some() {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{}", end - 1, spec.size),
        );
    }
    if range.is_some() || spec.content_length {
        builder = builder.header(header::CONTENT_LENGTH, end - start);
    }
    if spec.ranges {
        builder = builder.header(header::ACCEPT_RANGES, "bytes");
    }
    if let Some(value) = &spec.etag {
        builder = builder.header(header::ETAG, value);
    }
    if let Some(value) = &spec.last_modified {
        builder = builder.header(header::LAST_MODIFIED, value);
    }
    if let Some(value) = &spec.content_type {
        builder = builder.header(header::CONTENT_TYPE, value);
    }
    if let Some(value) = &spec.content_disposition {
        builder = builder.header(header::CONTENT_DISPOSITION, value.as_slice());
    }

    let sender = Sender {
        seed: spec.seed,
        body: spec.body.clone(),
        ends,
        start,
        position: start,
        end,
        connection_bps: spec.connection_bps,
        began: Instant::now(),
        disconnect_at: disconnect.map(|n| start + n),
        stall_at: stall.map(|n| start + n),
        transfer,
    };
    type Frames = Pin<Box<dyn futures_util::Stream<Item = io::Result<Frame<Bytes>>> + Send>>;
    let frames: Frames = Box::pin(stream::unfold(Some(sender), |sender| async move {
        let mut sender = sender?;
        match sender.next_chunk().await {
            Some(Ok(chunk)) => Some((Ok(Frame::data(chunk)), Some(sender))),
            Some(Err(error)) => Some((Err(error), None)),
            None => None,
        }
    }));
    builder
        .body(StreamBody::new(frames).boxed_unsync())
        .expect("valid response")
}

/// Keeps the count of parallel transfers correct, however a transfer ends.
#[derive(Debug)]
struct Transfer {
    shared: Arc<Shared>,
}

impl Transfer {
    fn begin(shared: Arc<Shared>, limit: Option<usize>) -> Option<Self> {
        let active = shared.stats.active.fetch_add(1, Ordering::SeqCst) + 1;
        let transfer = Self { shared };
        if limit.is_some_and(|limit| active > limit) {
            return None;
        }
        transfer
            .shared
            .stats
            .peak
            .fetch_max(active, Ordering::SeqCst);
        Some(transfer)
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.shared.stats.active.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Sender {
    seed: u64,
    body: Option<Arc<Vec<u8>>>,
    ends: Ends,
    start: u64,
    position: u64,
    end: u64,
    connection_bps: Option<u64>,
    began: Instant,
    disconnect_at: Option<u64>,
    stall_at: Option<u64>,
    transfer: Transfer,
}

impl Sender {
    async fn next_chunk(&mut self) -> Option<io::Result<Bytes>> {
        if self.position >= self.end {
            return None;
        }
        if self.disconnect_at.is_some_and(|at| self.position >= at) {
            // Give hyper time to send what it buffered; an error discards the rest.
            tokio::time::sleep(Duration::from_millis(50)).await;
            return Some(Err(io::Error::other("simulated disconnect")));
        }
        if self.stall_at.is_some_and(|at| self.position >= at) {
            std::future::pending::<()>().await;
        }

        // Around 20 chunks per second when throttled, so pacing stays smooth.
        let largest = self
            .connection_bps
            .map_or(64 * 1024, |bps| (bps / 20).clamp(1, 64 * 1024));
        let mut stop = self.end.min(self.position + largest);
        for limit in [self.disconnect_at, self.stall_at].into_iter().flatten() {
            stop = stop.min(limit);
        }
        let mut chunk = vec![0; (stop - self.position) as usize];
        match &self.body {
            Some(body) => {
                chunk.copy_from_slice(&body[self.position as usize..stop as usize]);
            }
            None => fill(self.seed, self.position, &mut chunk),
        }
        self.position = stop;

        if let Some(bps) = self.connection_bps {
            let due = Duration::from_secs_f64((self.position - self.start) as f64 / bps as f64);
            tokio::time::sleep_until((self.began + due).into()).await;
        }
        let shared = &self.transfer.shared;
        if let Some(bps) = shared.total_bps {
            let due = {
                let mut free_at = lock(&shared.link_free_at);
                // Sleeps end up to 16 ms late on Windows. Without this allowance, the
                // time lost that way would make the link much slower than asked for.
                let earliest = Instant::now() - LINK_SLACK;
                let begin = (*free_at).max(earliest);
                *free_at = begin + Duration::from_secs_f64(chunk.len() as f64 / bps as f64);
                *free_at
            };
            tokio::time::sleep_until(due.into()).await;
        }
        shared
            .stats
            .body_bytes
            .fetch_add(chunk.len() as u64, Ordering::SeqCst);
        let mut by_address = lock(&shared.stats.by_address);
        for address in [self.ends.here, self.ends.visitor] {
            *by_address.entry(address).or_default() += chunk.len() as u64;
        }
        drop(by_address);
        Some(Ok(chunk.into()))
    }
}
