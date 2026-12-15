use std::fmt;
use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Coarse failure category. Stored in the database and used by front ends to pick
/// a translated message and a suggested action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    InvalidUrl,
    /// A setting or request header makes no sense.
    InvalidInput,
    /// The connection could not be made or was lost.
    Network,
    Timeout,
    /// The server's certificate was rejected.
    Certificate,
    Proxy,
    /// The server answered with an unexpected status.
    HttpStatus,
    /// The server refused a download that had been working.
    LinkExpired,
    /// The server asked us to slow down.
    Throttled,
    /// The file on the server is no longer the one we started downloading.
    RemoteChanged,
    /// The server broke the HTTP protocol or its own promises.
    Protocol,
    DiskFull,
    Disk,
    Database,
    NotFound,
    /// The operation does not make sense in the download's current state.
    InvalidState,
    /// The user's data cap leaves no network interface to use.
    DataCapReached,
    /// Only metered connections are left, and the user wants to avoid them.
    MeteredConnection,
    /// The finished file is not the expected one.
    ChecksumMismatch,
    /// Not a ZIP archive we can read, or a file in it that we cannot unpack.
    InvalidArchive,
    /// The content is locked by copy protection, which we do not touch.
    DrmProtected,
    /// A broadcast that has not ended, so there is no complete file yet.
    LiveStream,
    /// A video or stream that we cannot read.
    MediaUnsupported,
    /// The site does not have the video any more, or not for this user or country.
    MediaUnavailable,
    /// The site shows the video only to users that are logged in.
    LoginNeeded,
    /// A program that is needed for videos is not installed.
    ComponentMissing,
    /// A program that is needed for videos failed.
    ComponentFailed,
}

impl ErrorKind {
    /// The stable name used in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid_url",
            Self::InvalidInput => "invalid_input",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::Certificate => "certificate",
            Self::Proxy => "proxy",
            Self::HttpStatus => "http_status",
            Self::LinkExpired => "link_expired",
            Self::Throttled => "throttled",
            Self::RemoteChanged => "remote_changed",
            Self::Protocol => "protocol",
            Self::DiskFull => "disk_full",
            Self::Disk => "disk",
            Self::Database => "database",
            Self::NotFound => "not_found",
            Self::InvalidState => "invalid_state",
            Self::DataCapReached => "data_cap_reached",
            Self::MeteredConnection => "metered_connection",
            Self::ChecksumMismatch => "checksum_mismatch",
            Self::InvalidArchive => "invalid_archive",
            Self::DrmProtected => "drm_protected",
            Self::LiveStream => "live_stream",
            Self::MediaUnsupported => "media_unsupported",
            Self::MediaUnavailable => "media_unavailable",
            Self::LoginNeeded => "login_needed",
            Self::ComponentMissing => "component_missing",
            Self::ComponentFailed => "component_failed",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(text.to_owned())).ok()
    }
}

/// An engine failure. Cheap to clone so it can be both stored and broadcast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    /// Technical detail in English, for logs and a "Details" view.
    pub message: String,
    pub status: Option<u16>,
    pub retry_after: Option<Duration>,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: None,
            retry_after: None,
        }
    }

    pub(crate) fn status(status: u16, retry_after: Option<Duration>) -> Self {
        let kind = match status {
            429 | 503 => ErrorKind::Throttled,
            _ => ErrorKind::HttpStatus,
        };
        Self {
            kind,
            message: format!("server replied with status {status}"),
            status: Some(status),
            retry_after,
        }
    }

    /// Wraps an error from reading or writing the downloaded file.
    pub(crate) fn disk(action: &str, error: &io::Error) -> Self {
        let kind = match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => ErrorKind::DiskFull,
            _ => ErrorKind::Disk,
        };
        Self::new(kind, format!("{action}: {error}"))
    }

    /// Wraps an error from a socket or TLS stream.
    pub(crate) fn network(action: &str, error: &(dyn std::error::Error + 'static)) -> Self {
        let mut kind = ErrorKind::Network;
        let mut message = format!("{action}: {error}");
        let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
        while let Some(current) = source {
            // An io::Error hides its payload from `source()`, so look inside explicitly.
            let inner = current
                .downcast_ref::<io::Error>()
                .and_then(io::Error::get_ref)
                .map(|e| e as &(dyn std::error::Error + 'static));
            let tls = current
                .downcast_ref::<rustls::Error>()
                .or_else(|| inner.and_then(|e| e.downcast_ref()));
            if matches!(tls, Some(rustls::Error::InvalidCertificate(_))) {
                kind = ErrorKind::Certificate;
            }
            source = inner.or_else(|| current.source());
            if let Some(next) = source {
                let text = next.to_string();
                if !message.contains(&text) {
                    message = format!("{message}: {text}");
                }
            }
        }
        Self::new(kind, message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::new(ErrorKind::Database, format!("database: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names_round_trip() {
        for kind in [
            ErrorKind::InvalidUrl,
            ErrorKind::InvalidInput,
            ErrorKind::Network,
            ErrorKind::Timeout,
            ErrorKind::Certificate,
            ErrorKind::Proxy,
            ErrorKind::HttpStatus,
            ErrorKind::LinkExpired,
            ErrorKind::Throttled,
            ErrorKind::RemoteChanged,
            ErrorKind::Protocol,
            ErrorKind::DiskFull,
            ErrorKind::Disk,
            ErrorKind::Database,
            ErrorKind::NotFound,
            ErrorKind::InvalidState,
            ErrorKind::DataCapReached,
            ErrorKind::MeteredConnection,
            ErrorKind::ChecksumMismatch,
            ErrorKind::InvalidArchive,
            ErrorKind::DrmProtected,
            ErrorKind::LiveStream,
            ErrorKind::MediaUnsupported,
            ErrorKind::MediaUnavailable,
            ErrorKind::LoginNeeded,
            ErrorKind::ComponentMissing,
            ErrorKind::ComponentFailed,
        ] {
            assert_eq!(ErrorKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(ErrorKind::parse("nonsense"), None);
    }

    #[test]
    fn certificate_errors_are_found_inside_io_errors() {
        let tls = rustls::Error::InvalidCertificate(rustls::CertificateError::Expired);
        let error = io::Error::new(io::ErrorKind::InvalidData, tls);
        assert_eq!(
            Error::network("connect", &error).kind,
            ErrorKind::Certificate
        );
        let reset = io::Error::from(io::ErrorKind::ConnectionReset);
        assert_eq!(Error::network("read", &reset).kind, ErrorKind::Network);
    }
}
