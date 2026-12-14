//! The thread that writes a download to disk.
//!
//! Commands run strictly in order. Connections rely on this: a message sent through
//! [`Command::Forward`] reaches the coordinator only after all earlier writes did.

use std::fs::File;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::platform::Platform;
use crate::segment::SegmentId;
use crate::worker::WorkerDone;
use crate::{Error, Result};

/// Buffers waiting for the disk. When it falls behind, connections wait too, which
/// limits memory use.
const QUEUE: usize = 8;

pub(crate) enum Command {
    Write {
        segment: SegmentId,
        offset: u64,
        data: Vec<u8>,
    },
    /// Make everything written so far survive a power loss.
    Sync,
    Forward(Box<WorkerDone>),
}

/// What the coordinator hears from the writer and, through it, from connections.
pub(crate) enum Message {
    Written {
        segment: SegmentId,
        offset: u64,
        len: u64,
    },
    Synced {
        took: Duration,
    },
    WriteFailed(Error),
    WorkerDone(Box<WorkerDone>),
}

/// Starts the writer. It ends, returning the file, when all command senders are gone.
pub(crate) fn spawn(
    platform: Arc<dyn Platform>,
    file: File,
    messages: mpsc::UnboundedSender<Message>,
) -> (mpsc::Sender<Command>, JoinHandle<File>) {
    let (commands, receiver) = mpsc::channel(QUEUE);
    let task = tokio::task::spawn_blocking(move || {
        run(&*platform, &file, receiver, &messages);
        file
    });
    (commands, task)
}

fn run(
    platform: &dyn Platform,
    file: &File,
    mut commands: mpsc::Receiver<Command>,
    messages: &mpsc::UnboundedSender<Message>,
) {
    let mut failed = false;
    while let Some(command) = commands.blocking_recv() {
        let result: Result<Message> = match command {
            Command::Forward(done) => Ok(Message::WorkerDone(done)),
            // After a failure the data on disk has a gap, so nothing more may be recorded.
            _ if failed => continue,
            Command::Write {
                segment,
                offset,
                data,
            } => platform
                .write_at(file, &data, offset)
                .map(|()| Message::Written {
                    segment,
                    offset,
                    len: data.len() as u64,
                })
                .map_err(|e| Error::disk("cannot write to the file", &e)),
            Command::Sync => {
                let start = Instant::now();
                file.sync_data()
                    .map(|()| Message::Synced {
                        took: start.elapsed(),
                    })
                    .map_err(|e| Error::disk("cannot save the file", &e))
            }
        };
        let message = result.unwrap_or_else(|error| {
            failed = true;
            Message::WriteFailed(error)
        });
        // Nobody listens any more once the coordinator is gone; just drain the queue.
        let _ = messages.send(message);
    }
}
