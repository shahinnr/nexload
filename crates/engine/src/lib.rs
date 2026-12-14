//! Download engine. Knows nothing about any user interface.
//!
//! Start with [`Engine::open`]. See `docs/ARCHITECTURE.md` for how the parts fit together.

mod adaptive;
mod coordinator;
mod engine;
mod error;
mod events;
pub mod filename;
mod http;
mod job;
mod limits;
pub mod platform;
mod proxy;
mod retry;
mod segment;
mod store;
mod worker;
mod writer;

pub use engine::{AddDownload, Engine, EngineConfig, FileInfo, MAX_CONNECTIONS};
pub use error::{Error, ErrorKind, Result};
pub use events::{Event, Progress};
pub use proxy::{Proxy, ProxyKind, ProxySetting, SystemProxy};
pub use retry::RetryPolicy;
pub use segment::SegmentProgress;
pub use store::{Download, DownloadId, State};

/// The product name. Everything that shows or derives from it uses this constant.
pub const APP_NAME: &str = "Vela";

/// Ending of unfinished files.
pub(crate) fn temp_suffix() -> String {
    format!(".{}", APP_NAME.to_lowercase())
}
