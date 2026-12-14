use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

/// How one path on the test server behaves.
#[derive(Debug, Clone)]
pub struct FileSpec {
    pub size: u64,
    pub seed: u64,
    /// Serve this instead of generated content. Must be `size` bytes long.
    pub body: Option<Arc<Vec<u8>>>,
    /// Honour `Range` requests. When false, every request gets a full 200 reply.
    pub ranges: bool,
    /// Send `Content-Length` on 200 replies. When false, the body is chunked.
    pub content_length: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_disposition: Option<Vec<u8>>,
    pub content_type: Option<String>,
    /// Bytes per second for each connection.
    pub connection_bps: Option<u64>,
    /// Use this speed instead of `connection_bps` for some responses.
    pub slow_bps: Option<u64>,
    /// How many responses `slow_bps` still applies to. Probes do not count.
    pub slow_left: u32,
    /// Delay before response headers are sent.
    pub latency: Duration,
    /// Cut the connection after this many body bytes of a response.
    pub disconnect_after: Option<u64>,
    /// How many responses `disconnect_after` still applies to.
    pub disconnects_left: u32,
    /// Stop sending, without closing, after this many body bytes of a response.
    pub stall_after: Option<u64>,
    /// How many responses `stall_after` still applies to.
    pub stalls_left: u32,
    /// Answer with this status instead of the file.
    pub fail_with: Option<u16>,
    /// How many responses `fail_with` still applies to.
    pub failures_left: u32,
    pub retry_after: Option<u64>,
    /// Reply 403 once this long has passed since the server started.
    pub expires_after: Option<Duration>,
    /// Reply 429 to requests that would exceed this many parallel transfers.
    pub max_parallel: Option<usize>,
    pub redirect_to: Option<String>,
    /// Reply 403 unless the request carries exactly this `Cookie` header.
    pub require_cookie: Option<String>,
    /// Reply 403 to visitors from this address, as servers do that tie links to the
    /// address they were made for.
    pub reject_visitor: Option<IpAddr>,
    /// The server address where an older version of the file is left behind.
    pub outdated_at: Option<IpAddr>,
    /// The server address that always fails with status 404.
    pub missing_at: Option<IpAddr>,
}

impl FileSpec {
    /// A well-behaved file with the given content.
    pub fn with_body(body: Vec<u8>) -> Self {
        Self {
            body: Some(Arc::new(body.clone())),
            ..Self::new(body.len() as u64)
        }
    }

    /// A well-behaved file of `size` bytes.
    pub fn new(size: u64) -> Self {
        Self {
            size,
            seed: size ^ 0x5EED,
            body: None,
            ranges: true,
            content_length: true,
            etag: Some("\"v1\"".into()),
            last_modified: None,
            content_disposition: None,
            content_type: None,
            connection_bps: None,
            slow_bps: None,
            slow_left: 0,
            latency: Duration::ZERO,
            disconnect_after: None,
            disconnects_left: u32::MAX,
            stall_after: None,
            stalls_left: u32::MAX,
            fail_with: None,
            failures_left: u32::MAX,
            retry_after: None,
            expires_after: None,
            max_parallel: None,
            redirect_to: None,
            require_cookie: None,
            reject_visitor: None,
            outdated_at: None,
            missing_at: None,
        }
    }

    /// Builds a spec from query parameters, for manual use of the server binary.
    pub fn from_query(size: u64, query: &str) -> Result<Self, String> {
        let mut spec = Self::new(size);
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            let number = || {
                value
                    .parse::<u64>()
                    .map_err(|_| format!("{key} needs a number, got {value:?}"))
            };
            match key.as_ref() {
                "seed" => spec.seed = number()?,
                "ranges" => spec.ranges = number()? != 0,
                "length" => spec.content_length = number()? != 0,
                "conn_bps" => spec.connection_bps = Some(number()?.max(1)),
                "slow_bps" => spec.slow_bps = Some(number()?.max(1)),
                "slow_left" => spec.slow_left = number()? as u32,
                "latency_ms" => spec.latency = Duration::from_millis(number()?),
                "disconnect_after" => spec.disconnect_after = Some(number()?),
                "max_parallel" => spec.max_parallel = Some(number()? as usize),
                "expires_s" => spec.expires_after = Some(Duration::from_secs(number()?)),
                "etag" => spec.etag = Some(format!("\"{value}\"")),
                other => return Err(format!("unknown parameter {other:?}")),
            }
        }
        Ok(spec)
    }
}
