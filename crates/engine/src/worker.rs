//! One connection downloading one segment.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use http_body_util::BodyExt;
use hyper::body::Body;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;

use crate::http::{Connection, Response, Route, stalled};
use crate::limits::SpeedLimiter;
use crate::segment::{Lease, SegmentId};
use crate::source::Source;
use crate::writer::Command;
use crate::{Error, ErrorKind, Result};

/// Buffered data is written at least this often, so progress stays visible and little is
/// lost in a crash even on slow connections.
const MAX_BUFFER_AGE: Duration = Duration::from_millis(500);

/// Received data counts against speed limits in pieces of at most this size.
const LIMITED_PIECE: usize = 16 * 1024;

/// What all connections of a download have in common.
pub(crate) struct Transfer {
    pub total: Option<u64>,
    /// False if the server only delivers whole files.
    pub ranges: bool,
    pub write_buffer: usize,
    pub read_timeout: Duration,
    pub commands: mpsc::Sender<Command>,
    /// Speed limits that apply to this download.
    pub limiters: Vec<Arc<SpeedLimiter>>,
    /// Bytes received from the network, for measuring speed.
    pub received: AtomicU64,
}

pub(crate) struct WorkerDone {
    pub slot: usize,
    pub lease: u64,
    pub segment: SegmentId,
    pub ended: Ended,
    /// At least one byte arrived.
    pub progressed: bool,
    /// Present if the connection can serve another request.
    pub connection: Option<Connection>,
}

#[derive(Debug)]
pub(crate) enum Ended {
    /// Everything up to the end of the segment was handed to the writer.
    Finished,
    /// Stopped on request.
    Stopped,
    Failed(Error),
}

pub(crate) struct Worker {
    pub transfer: Arc<Transfer>,
    pub source: Arc<Source>,
    pub route: Route,
    /// Told about every byte that arrives, to compare the ways it can come.
    pub counters: Vec<Arc<AtomicU64>>,
    pub slot: usize,
    pub lease: Lease,
    pub connection: Option<Connection>,
    /// A response that already started, see [`crate::http::Probe::whole`].
    pub whole: Option<Response>,
    pub stop: CancellationToken,
}

impl Worker {
    pub async fn run(mut self) {
        let mut position = self.lease.start;
        let mut buffer = Vec::new();
        let result = self.download(&mut position, &mut buffer).await;
        // Keep whatever arrived, however the transfer ended.
        let flushed = self.flush(&mut buffer, position).await;
        let (ended, connection) = match (result, flushed) {
            (Ok(result), Ok(())) => result,
            (Err(error), _) | (_, Err(error)) => (Ended::Failed(error), None),
        };
        let done = WorkerDone {
            slot: self.slot,
            lease: self.lease.id,
            segment: self.lease.segment,
            ended,
            progressed: position > self.lease.start,
            connection,
        };
        // Goes through the writer so that it arrives after our last write. If the writer
        // is gone, the coordinator notices by itself.
        let _ = self
            .transfer
            .commands
            .send(Command::Forward(Box::new(done)))
            .await;
    }

    async fn download(
        &mut self,
        position: &mut u64,
        buffer: &mut Vec<u8>,
    ) -> Result<(Ended, Option<Connection>)> {
        let transfer = self.transfer.clone();
        let range = transfer.ranges.then(|| (*position, self.lease.end()));
        let response = match self.whole.take() {
            Some(response) => {
                self.source.check_whole(&response)?;
                response
            }
            None => {
                let connection = self.connection.take();
                tokio::select! {
                    biased;
                    () = self.stop.cancelled() => return Ok((Ended::Stopped, None)),
                    response = self.source.open(range, &self.route, connection) => response?,
                }
            }
        };
        let mut limiters = transfer.limiters.clone();
        limiters.extend(response.connection.limiter.clone());

        let mut body = response.body;
        let mut flush_at = Instant::now() + MAX_BUFFER_AGE;
        loop {
            // Read on every round: another connection may have taken the tail over.
            let end = self.lease.end();
            if *position >= end {
                // Unread data would have to be thrown away before the next request, so
                // only a fully read response leaves a usable connection.
                let reusable = body.is_end_stream();
                return Ok((Ended::Finished, reusable.then_some(response.connection)));
            }
            let frame = tokio::select! {
                biased;
                () = self.stop.cancelled() => return Ok((Ended::Stopped, None)),
                () = sleep_until(flush_at), if !buffer.is_empty() => {
                    self.flush(buffer, *position).await?;
                    flush_at = Instant::now() + MAX_BUFFER_AGE;
                    continue;
                }
                frame = stalled(transfer.read_timeout, body.frame()) => frame?,
            };
            let Some(frame) = frame else {
                if transfer.total.is_none() {
                    return Ok((Ended::Finished, None));
                }
                return Err(Error::new(
                    ErrorKind::Network,
                    "the server ended the transfer early",
                ));
            };
            let frame = frame.map_err(|e| Error::network("connection lost", &e))?;
            let Some(data) = frame.data_ref() else {
                continue;
            };
            // One read can return several hundred KB. Passing that through a low speed
            // limit at once would make the progress jump and the data wait unsaved.
            for piece in data.chunks(LIMITED_PIECE) {
                self.wait_for_limits(&limiters, piece.len(), *position, buffer, &mut flush_at)
                    .await?;
                transfer
                    .received
                    .fetch_add(piece.len() as u64, Ordering::Relaxed);
                for counter in &self.counters {
                    counter.fetch_add(piece.len() as u64, Ordering::Relaxed);
                }
                let left = self.lease.end().saturating_sub(*position);
                let useful = (piece.len() as u64).min(left) as usize;
                if useful == 0 {
                    break;
                }
                if buffer.is_empty() {
                    buffer.reserve_exact(transfer.write_buffer);
                    flush_at = Instant::now() + MAX_BUFFER_AGE;
                }
                buffer.extend_from_slice(&piece[..useful]);
                *position += useful as u64;
                self.lease.set_received(*position);
                if buffer.len() >= transfer.write_buffer {
                    self.flush(buffer, *position).await?;
                }
            }
        }
    }

    /// Waits until the speed limits let `bytes` pass, or until told to stop, as data that
    /// is already here should not be lost. Keeps writing old data meanwhile.
    ///
    /// Not reading makes the server slow down through TCP flow control.
    async fn wait_for_limits(
        &self,
        limiters: &[Arc<SpeedLimiter>],
        bytes: usize,
        position: u64,
        buffer: &mut Vec<u8>,
        flush_at: &mut Instant,
    ) -> Result<()> {
        for limiter in limiters {
            let mut pass = std::pin::pin!(limiter.take(bytes));
            loop {
                tokio::select! {
                    biased;
                    () = self.stop.cancelled() => return Ok(()),
                    () = &mut pass => break,
                    () = sleep_until(*flush_at), if !buffer.is_empty() => {
                        self.flush(buffer, position).await?;
                        *flush_at = Instant::now() + MAX_BUFFER_AGE;
                    }
                }
            }
        }
        Ok(())
    }

    /// Hands the buffer, which ends at `position`, to the writer.
    async fn flush(&self, buffer: &mut Vec<u8>, position: u64) -> Result<()> {
        if buffer.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(buffer);
        self.transfer
            .commands
            .send(Command::Write {
                segment: self.lease.segment,
                offset: position - data.len() as u64,
                data,
            })
            .await
            .map_err(|_| Error::new(ErrorKind::Disk, "the file writer stopped"))
    }
}
