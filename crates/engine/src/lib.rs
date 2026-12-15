//! Download engine. Knows nothing about any user interface.
//!
//! Start with [`Engine::open`]. See `docs/ARCHITECTURE.md` for how the parts fit together.

mod adaptive;
mod checksum;
mod coordinator;
mod dns;
mod engine;
mod error;
mod events;
mod fetch;
pub mod filename;
mod http;
mod job;
mod limits;
mod metalink;
mod network;
pub mod platform;
mod pool;
mod proxy;
mod queue;
mod retry;
mod segment;
mod smart;
mod source;
mod stats;
mod store;
mod task;
mod worker;
mod writer;
mod zip;

pub use checksum::Checksum;
pub use dns::{Addresses, DNS_PROVIDERS, DnsSetting, Resolve};
pub use engine::{AddDownload, Engine, EngineConfig, FileInfo, FolderRule, MAX_CONNECTIONS, split};
pub use error::{Error, ErrorKind, Result};
pub use events::{Event, InterfaceShare, Progress};
pub use fetch::{Document, Piece, PiecesProgress};
pub use metalink::{MetalinkFile, parse_metalink};
pub use network::{DataCap, InterfaceStatus, MeteredRule, NetworkSettings, Usage};
pub use proxy::{Proxy, ProxyKind, ProxySetting, SystemProxy};
pub use queue::{MAIN_QUEUE, MAX_ACTIVE, Queue, QueueId, QueueSettings, Schedule, WhenDone};
pub use retry::RetryPolicy;
pub use segment::SegmentProgress;
pub use stats::{DayStatistics, Statistics};
pub use store::{Download, DownloadId, State};
pub use task::{Runner, RunnerFuture, Task, TaskProgress};
pub use zip::{Compression, ZipEntry};

/// The product name. Everything that shows or derives from it uses this constant.
pub const APP_NAME: &str = "Nexload";

/// Ending of unfinished files.
pub(crate) fn temp_suffix() -> String {
    format!(".{}", APP_NAME.to_lowercase())
}
