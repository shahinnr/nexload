//! A local HTTP server that misbehaves on demand.
//!
//! Used by integration tests and benchmarks. File contents are generated from a
//! seed, so multi-gigabyte files cost neither disk nor memory.

mod content;
mod server;
mod spec;

pub use content::{fill, first_mismatch};
pub use server::{Stats, TestServer};
pub use spec::FileSpec;
