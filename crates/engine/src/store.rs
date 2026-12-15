//! SQLite persistence.
//!
//! One thread owns the connection and runs queries in order, so async code never blocks
//! on the disk and no pool is needed.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::http::{RemoteFile, Validators};
use crate::platform::Date;
use crate::queue::{MAIN_QUEUE, Queue, QueueId, QueueSettings, Schedule, WhenDone};
use crate::source::check_same_file;
use crate::stats::{DayStatistics, Statistics};
use crate::zip::Part;
use crate::{Checksum, Error, ErrorKind, Result, SegmentProgress};

/// Each entry upgrades the schema by one version. Never edit an entry after release.
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE downloads (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        url           TEXT NOT NULL,
        headers       TEXT NOT NULL,
        directory     TEXT NOT NULL,
        file_name     TEXT,
        temp_name     TEXT,
        state         TEXT NOT NULL,
        error_kind    TEXT,
        error_message TEXT,
        total         INTEGER,
        resumable     INTEGER,
        etag          TEXT,
        last_modified TEXT,
        connections   INTEGER NOT NULL,
        created_at    INTEGER NOT NULL,
        completed_at  INTEGER
    );
    CREATE TABLE segments (
        download_id INTEGER NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
        start       INTEGER NOT NULL,
        written     INTEGER NOT NULL,
        end         INTEGER NOT NULL,
        PRIMARY KEY (download_id, start)
    ) WITHOUT ROWID;
",
    // In `connections`, 0 means automatic. Until now nobody could choose that, so older
    // downloads that merely used the default switch over as well.
    "
    ALTER TABLE downloads ADD COLUMN speed_limit INTEGER;
    UPDATE downloads SET connections = 0 WHERE connections = 8;
    CREATE TABLE hosts (
        host        TEXT PRIMARY KEY,
        connections INTEGER NOT NULL,
        updated_at  INTEGER NOT NULL
    ) WITHOUT ROWID;
",
    // `day` is written as YYYYMMDD. `part` describes a file inside an archive.
    "
    ALTER TABLE downloads ADD COLUMN mirrors TEXT NOT NULL DEFAULT '[]';
    ALTER TABLE downloads ADD COLUMN checksum TEXT;
    ALTER TABLE downloads ADD COLUMN sequential INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE downloads ADD COLUMN part TEXT;
    ALTER TABLE downloads ADD COLUMN validated_host TEXT;
    ALTER TABLE hosts ADD COLUMN single_interface INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE traffic (
        interface TEXT NOT NULL,
        day       INTEGER NOT NULL,
        bytes     INTEGER NOT NULL,
        PRIMARY KEY (interface, day)
    ) WITHOUT ROWID;
",
    "
    CREATE TABLE settings (
        name  TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
",
    // Queues, with the main queue as number 1, and figures for statistics. `seconds` and
    // the like are unknown for days before this version.
    "
    CREATE TABLE queues (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        name       TEXT NOT NULL,
        max_active INTEGER NOT NULL,
        running    INTEGER NOT NULL,
        decided_at INTEGER NOT NULL,
        start      INTEGER,
        stop       INTEGER,
        days       INTEGER NOT NULL,
        when_done  TEXT NOT NULL
    );
    INSERT INTO queues VALUES (1, '', 4, 1, 0, NULL, NULL, 127, 'nothing');
    ALTER TABLE downloads ADD COLUMN queue INTEGER NOT NULL DEFAULT 1;
    ALTER TABLE downloads ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
    UPDATE downloads SET position = id;
    ALTER TABLE downloads ADD COLUMN overwrite INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE downloads ADD COLUMN sort INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE downloads ADD COLUMN extra TEXT;
    CREATE TABLE interface_names (
        id   TEXT PRIMARY KEY,
        name TEXT NOT NULL
    ) WITHOUT ROWID;
    CREATE TABLE host_traffic (
        host  TEXT NOT NULL,
        day   INTEGER NOT NULL,
        bytes INTEGER NOT NULL,
        PRIMARY KEY (host, day)
    ) WITHOUT ROWID;
    CREATE TABLE days (
        day     INTEGER PRIMARY KEY,
        bytes   INTEGER NOT NULL,
        seconds INTEGER NOT NULL,
        peak    INTEGER NOT NULL,
        saved   INTEGER NOT NULL
    );
    INSERT INTO days SELECT day, SUM(bytes), 0, 0, 0 FROM traffic GROUP BY day;
",
    // Encrypted cookies and logins, until the download is complete.
    "
    ALTER TABLE downloads ADD COLUMN secrets BLOB;
",
    // How to make a file from many pieces. Only a runner understands it.
    "
    ALTER TABLE downloads ADD COLUMN plan TEXT;
",
];

/// Servers change, so what was learned about them is used for 30 days.
const HOST_MEMORY_SECONDS: i64 = 30 * 24 * 60 * 60;

pub type DownloadId = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Added but never started.
    Queued,
    /// Starts as soon as its queue is running and has room.
    Waiting,
    Active,
    Paused,
    Completed,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Waiting => "waiting",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::Queued,
            Self::Waiting,
            Self::Active,
            Self::Paused,
            Self::Completed,
            Self::Failed,
        ]
        .into_iter()
        .find(|s| s.as_str() == text)
    }
}

/// A download as stored in the database.
#[derive(Debug, Clone)]
pub struct Download {
    pub id: DownloadId,
    pub url: String,
    pub directory: PathBuf,
    /// Unknown until the server has been contacted, unless the user chose one.
    pub file_name: Option<String>,
    pub state: State,
    /// Why the download failed.
    pub error: Option<Error>,
    pub total: Option<u64>,
    pub downloaded: u64,
    /// Whether the server supports resuming. Unknown until it has been contacted.
    pub resumable: Option<bool>,
    /// `None` finds the best number automatically.
    pub connections: Option<u32>,
    /// Bytes per second.
    pub speed_limit: Option<u64>,
    /// More addresses of the same file.
    pub mirrors: Vec<String>,
    pub checksum: Option<Checksum>,
    /// Fetch the beginning first.
    pub sequential: bool,
    pub queue: QueueId,
    /// Downloads with smaller numbers start first.
    pub position: i64,
    /// Replace an existing file of the same name.
    pub overwrite: bool,
    /// The folder is chosen by file type once the name is known.
    pub sort: bool,
    /// Whatever the front end wants to remember about this download.
    pub extra: Option<String>,
    /// Seconds since the Unix epoch.
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) temp_name: Option<String>,
    pub(crate) validators: Validators,
    /// The server that `validators` came from.
    pub(crate) validated_host: Option<String>,
    pub(crate) part: Option<Part>,
    /// For a [`crate::Runner`]. `None` for ordinary downloads.
    pub plan: Option<String>,
}

/// Everything needed to add a download.
#[derive(Debug, Default)]
pub(crate) struct NewDownload {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub directory: PathBuf,
    pub file_name: Option<String>,
    pub connections: Option<u32>,
    pub speed_limit: Option<u64>,
    pub mirrors: Vec<String>,
    pub checksum: Option<Checksum>,
    pub sequential: bool,
    /// 0 for the main queue.
    pub queue: QueueId,
    pub overwrite: bool,
    pub sort: bool,
    pub extra: Option<String>,
    pub part: Option<Part>,
    pub plan: Option<String>,
    pub validators: Validators,
    pub validated_host: Option<String>,
}

/// What earlier downloads taught us about a server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct KnownHost {
    /// The best number of connections.
    pub connections: Option<u32>,
    /// Refuses downloads that use several network interfaces.
    pub single_interface: bool,
}

impl Download {
    /// Where the finished file is or will be.
    pub fn path(&self) -> Option<PathBuf> {
        Some(self.directory.join(self.file_name.as_ref()?))
    }

    /// Size of the finished file, which for a file from an archive is more than what gets
    /// downloaded.
    pub fn file_size(&self) -> Option<u64> {
        self.part.as_ref().map(|part| part.size).or(self.total)
    }

    /// Whether the server's file is still the one this download began with.
    pub(crate) fn is_unchanged(&self, remote: &RemoteFile) -> bool {
        let host = remote.url.host_str();
        let same_host = self.validated_host.is_none() || self.validated_host.as_deref() == host;
        // For a file in an archive, `total` is not the size of what the server has.
        let same_size = self.part.is_some() || self.total.is_none() || self.total == remote.total;
        if !same_size {
            return false;
        }
        if same_host {
            return self.validators.compatible(&remote.validators);
        }
        let expected = (remote.total, &self.validators);
        check_same_file(expected, remote, self.checksum.is_some()).is_ok()
    }

    /// Where the data is until the download is complete.
    pub fn temp_path(&self) -> Option<PathBuf> {
        Some(self.directory.join(self.temp_name.as_ref()?))
    }
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

#[derive(Debug, Clone)]
pub(crate) struct Store {
    jobs: mpsc::UnboundedSender<Job>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn not_found(id: DownloadId) -> Error {
    Error::new(ErrorKind::NotFound, format!("there is no download {id}"))
}

impl Store {
    pub async fn open(path: &Path) -> Result<Self> {
        let path = path.to_owned();
        let (jobs, mut receiver) = mpsc::unbounded_channel::<Job>();
        let (ready, opened) = oneshot::channel();
        std::thread::Builder::new()
            .name("nexload-store".into())
            .spawn(move || {
                let mut connection = match open_connection(&path) {
                    Ok(connection) => connection,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                while let Some(job) = receiver.blocking_recv() {
                    job(&mut connection);
                }
            })
            .map_err(|e| Error::new(ErrorKind::Database, format!("cannot start thread: {e}")))?;
        opened.await.map_err(|_| closed())??;
        Ok(Self { jobs })
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, result) = oneshot::channel();
        let job: Job = Box::new(move |connection| {
            let _ = reply.send(work(connection));
        });
        self.jobs.send(job).map_err(|_| closed())?;
        result.await.map_err(|_| closed())?
    }

    pub async fn add(&self, new: NewDownload) -> Result<DownloadId> {
        let directory = new.directory.into_os_string().into_string().map_err(|_| {
            Error::new(ErrorKind::InvalidInput, "the folder name is not valid text")
        })?;
        let headers = to_json(&new.headers)?;
        let mirrors = to_json(&new.mirrors)?;
        let part = new.part.as_ref().map(to_json).transpose()?;
        self.run(move |db| {
            db.execute(
                "INSERT INTO downloads
                    (url, headers, directory, file_name, state, connections, speed_limit,
                     created_at, mirrors, checksum, sequential, part, etag, last_modified,
                     validated_host, queue, overwrite, sort, extra, plan, position)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                     (SELECT COALESCE(MAX(position), 0) + 1 FROM downloads))",
                params![
                    new.url,
                    headers,
                    directory,
                    new.file_name,
                    State::Queued.as_str(),
                    new.connections.unwrap_or(0),
                    new.speed_limit.map(|n| n as i64),
                    now(),
                    mirrors,
                    new.checksum.map(|c| c.to_string()),
                    new.sequential,
                    part,
                    new.validators.etag,
                    new.validators.last_modified,
                    new.validated_host,
                    existing_queue(db, new.queue)?,
                    new.overwrite,
                    new.sort,
                    new.extra,
                    new.plan,
                ],
            )?;
            Ok(db.last_insert_rowid())
        })
        .await
    }

    pub async fn get(&self, id: DownloadId) -> Result<Download> {
        self.run(move |db| {
            db.query_row(&select("WHERE d.id = ?"), [id], read_download)
                .optional()?
                .ok_or_else(|| not_found(id))
        })
        .await
    }

    pub async fn list(&self) -> Result<Vec<Download>> {
        self.run(|db| {
            let mut statement = db.prepare(&select("ORDER BY d.id"))?;
            let rows = statement.query_map([], read_download)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn set_state(
        &self,
        id: DownloadId,
        state: State,
        error: Option<Error>,
    ) -> Result<()> {
        self.run(move |db| {
            let changed = db.execute(
                "UPDATE downloads SET state = ?, error_kind = ?, error_message = ?,
                    completed_at = ? WHERE id = ?",
                params![
                    state.as_str(),
                    error.as_ref().map(|e| e.kind.as_str()),
                    error.as_ref().map(|e| e.message.as_str()),
                    (state == State::Completed).then(now),
                    id
                ],
            )?;
            if changed == 0 {
                return Err(not_found(id));
            }
            Ok(())
        })
        .await
    }

    /// Saves what was learned about the file, together with its initial segments.
    pub async fn save_prepared(
        &self,
        download: &Download,
        segments: Vec<SegmentProgress>,
    ) -> Result<()> {
        let d = download.clone();
        let directory = d.directory.to_str().map(str::to_owned).ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "the folder name is not valid text")
        })?;
        self.run(move |db| {
            let transaction = db.transaction()?;
            transaction.execute(
                "UPDATE downloads SET file_name = ?, temp_name = ?, total = ?, resumable = ?,
                    etag = ?, last_modified = ?, validated_host = ?, directory = ?, sort = ?
                 WHERE id = ?",
                params![
                    d.file_name,
                    d.temp_name,
                    d.total.map(|n| n as i64),
                    d.resumable,
                    d.validators.etag,
                    d.validators.last_modified,
                    d.validated_host,
                    directory,
                    d.sort,
                    d.id
                ],
            )?;
            replace_segments(&transaction, d.id, &segments)?;
            Ok(transaction.commit()?)
        })
        .await
    }

    /// Saves how far a planned download is. Returns at once; what is saved later through
    /// other functions still wins.
    pub fn save_task_progress(&self, id: DownloadId, downloaded: u64, total: Option<u64>) {
        let end = total.unwrap_or(downloaded).max(downloaded) + 1;
        let segment = SegmentProgress {
            start: 0,
            written: downloaded,
            // Never looks complete.
            end,
            active: false,
        };
        let job: Job = Box::new(move |db| {
            let saved = db.transaction().and_then(|transaction| {
                transaction.execute(
                    "UPDATE downloads SET total = ? WHERE id = ?",
                    params![total.map(|n| n as i64), id],
                )?;
                replace_segments(&transaction, id, &[segment])?;
                transaction.commit()
            });
            if let Err(error) = saved {
                tracing::error!(id, %error, "cannot save the progress");
            }
        });
        // Without the database there is nobody to save anything for.
        let _ = self.jobs.send(job);
    }

    pub async fn set_file_name(&self, id: DownloadId, name: String) -> Result<()> {
        self.run(move |db| {
            db.execute(
                "UPDATE downloads SET file_name = ? WHERE id = ?",
                params![name, id],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn set_connections(&self, id: DownloadId, connections: Option<u32>) -> Result<()> {
        self.run(move |db| {
            let changed = db.execute(
                "UPDATE downloads SET connections = ? WHERE id = ?",
                params![connections.unwrap_or(0), id],
            )?;
            if changed == 0 {
                return Err(not_found(id));
            }
            Ok(())
        })
        .await
    }

    pub async fn set_speed_limit(&self, id: DownloadId, limit: Option<u64>) -> Result<()> {
        self.set_column(id, "speed_limit", limit.map(|n| n as i64))
            .await
    }

    pub async fn set_mirrors(&self, id: DownloadId, mirrors: &[String]) -> Result<()> {
        self.set_column(id, "mirrors", to_json(&mirrors)?).await
    }

    pub async fn set_checksum(&self, id: DownloadId, checksum: Option<Checksum>) -> Result<()> {
        self.set_column(id, "checksum", checksum.map(|c| c.to_string()))
            .await
    }

    pub async fn set_sequential(&self, id: DownloadId, sequential: bool) -> Result<()> {
        self.set_column(id, "sequential", sequential).await
    }

    pub async fn set_extra(&self, id: DownloadId, extra: Option<String>) -> Result<()> {
        self.set_column(id, "extra", extra).await
    }

    /// Headers that nobody else may read, encrypted by the caller.
    pub async fn set_secrets(&self, id: DownloadId, secrets: Option<Vec<u8>>) -> Result<()> {
        self.set_column(id, "secrets", secrets).await
    }

    pub async fn secrets(&self, id: DownloadId) -> Result<Option<Vec<u8>>> {
        self.run(move |db| {
            let query = "SELECT secrets FROM downloads WHERE id = ?";
            let found = db.query_row(query, [id], |row| row.get(0)).optional()?;
            found.ok_or_else(|| not_found(id))
        })
        .await
    }

    pub async fn set_queue(&self, id: DownloadId, queue: QueueId) -> Result<()> {
        self.run(move |db| {
            let changed = db.execute(
                "UPDATE downloads SET queue = ? WHERE id = ?",
                params![existing_queue(db, queue)?, id],
            )?;
            if changed == 0 {
                return Err(not_found(id));
            }
            Ok(())
        })
        .await
    }

    /// Puts a download before or behind all others.
    pub async fn set_place(&self, id: DownloadId, first: bool) -> Result<()> {
        self.run(move |db| {
            let edge = if first {
                "MIN(position) - 1"
            } else {
                "MAX(position) + 1"
            };
            let changed = db.execute(
                &format!(
                    "UPDATE downloads SET position = (SELECT {edge} FROM downloads)
                     WHERE id = ?"
                ),
                [id],
            )?;
            if changed == 0 {
                return Err(not_found(id));
            }
            Ok(())
        })
        .await
    }

    /// Downloads from this address, or that have or will have this file. Files from inside
    /// archives share their address, so they only count by name.
    pub async fn find_same(&self, url: &str, file: Option<&Path>) -> Result<Vec<Download>> {
        let url = url.to_owned();
        let text = |part: Option<&std::ffi::OsStr>| part?.to_str().map(str::to_owned);
        let directory = text(file.and_then(Path::parent).map(Path::as_os_str));
        let name = text(file.and_then(Path::file_name));
        self.run(move |db| {
            let mut statement = db.prepare(&select(
                "WHERE (d.url = ? AND d.part IS NULL AND d.plan IS NULL)
                    OR (d.directory = ? COLLATE NOCASE AND d.file_name = ? COLLATE NOCASE)
                 ORDER BY d.id DESC",
            ))?;
            let rows = statement.query_map(params![url, directory, name], read_download)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    /// Downloads of a queue that are in the given state, in their order.
    pub async fn in_queue(&self, queue: QueueId, state: State) -> Result<Vec<DownloadId>> {
        self.run(move |db| {
            let mut statement = db.prepare_cached(
                "SELECT id FROM downloads WHERE queue = ? AND state = ? ORDER BY position, id",
            )?;
            let rows = statement.query_map(params![queue, state.as_str()], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn queues(&self) -> Result<Vec<Queue>> {
        self.run(|db| {
            let mut statement = db.prepare_cached(
                "SELECT id, name, max_active, running, decided_at, start, stop, days, when_done
                 FROM queues ORDER BY id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok(Queue {
                    id: row.get(0)?,
                    settings: QueueSettings {
                        name: row.get(1)?,
                        max_active: row.get(2)?,
                        schedule: Schedule {
                            start: row.get(5)?,
                            stop: row.get(6)?,
                            days: row.get(7)?,
                        },
                        when_done: WhenDone::parse(&row.get::<_, String>(8)?).unwrap_or_default(),
                    },
                    running: row.get(3)?,
                    decided_at: row.get(4)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn add_queue(&self, queue: QueueSettings) -> Result<QueueId> {
        self.run(move |db| {
            db.execute(
                "INSERT INTO queues
                    (name, max_active, running, decided_at, start, stop, days, when_done)
                 VALUES (?, ?, 1, 0, ?, ?, ?, ?)",
                params![
                    queue.name,
                    queue.max_active,
                    queue.schedule.start,
                    queue.schedule.stop,
                    queue.schedule.days,
                    queue.when_done.as_str(),
                ],
            )?;
            Ok(db.last_insert_rowid())
        })
        .await
    }

    pub async fn change_queue(&self, id: QueueId, queue: QueueSettings) -> Result<()> {
        self.run(move |db| {
            db.execute(
                "UPDATE queues SET name = ?, max_active = ?, start = ?, stop = ?, days = ?,
                    when_done = ? WHERE id = ?",
                params![
                    queue.name,
                    queue.max_active,
                    queue.schedule.start,
                    queue.schedule.stop,
                    queue.schedule.days,
                    queue.when_done.as_str(),
                    existing_queue(db, id)?,
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn set_running(&self, id: QueueId, running: bool, decided_at: i64) -> Result<()> {
        self.run(move |db| {
            db.execute(
                "UPDATE queues SET running = ?, decided_at = ? WHERE id = ?",
                params![running, decided_at, existing_queue(db, id)?],
            )?;
            Ok(())
        })
        .await
    }

    /// Deletes a queue. Its downloads move to the main queue.
    pub async fn remove_queue(&self, id: QueueId) -> Result<()> {
        self.run(move |db| {
            let transaction = db.transaction()?;
            existing_queue(&transaction, id)?;
            transaction.execute(
                "UPDATE downloads SET queue = ? WHERE queue = ?",
                [MAIN_QUEUE, id],
            )?;
            transaction.execute("DELETE FROM queues WHERE id = ?", [id])?;
            Ok(transaction.commit()?)
        })
        .await
    }

    async fn set_column(
        &self,
        id: DownloadId,
        column: &'static str,
        value: impl rusqlite::ToSql + Send + 'static,
    ) -> Result<()> {
        self.run(move |db| {
            let changed = db.execute(
                &format!("UPDATE downloads SET {column} = ? WHERE id = ?"),
                params![value, id],
            )?;
            if changed == 0 {
                return Err(not_found(id));
            }
            Ok(())
        })
        .await
    }

    /// Gives a download a new address for the same file.
    pub async fn set_address(
        &self,
        id: DownloadId,
        url: String,
        headers: &[(String, String)],
        validators: Validators,
        host: String,
    ) -> Result<()> {
        let headers = to_json(&headers)?;
        self.run(move |db| {
            db.execute(
                "UPDATE downloads SET url = ?, headers = ?, etag = ?, last_modified = ?,
                    validated_host = ? WHERE id = ?",
                params![
                    url,
                    headers,
                    validators.etag,
                    validators.last_modified,
                    host,
                    id
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn setting(&self, name: &str) -> Result<Option<String>> {
        let name = name.to_owned();
        self.run(move |db| {
            Ok(db
                .query_row("SELECT value FROM settings WHERE name = ?", [name], |row| {
                    row.get(0)
                })
                .optional()?)
        })
        .await
    }

    pub async fn save_setting(&self, name: &str, value: String) -> Result<()> {
        let name = name.to_owned();
        self.run(move |db| {
            db.execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = ?2",
                params![name, value],
            )?;
            Ok(())
        })
        .await
    }

    /// Bytes per interface for the given day and for its whole month.
    pub async fn traffic(&self, today: Date) -> Result<Vec<(String, u64, u64)>> {
        self.run(move |db| {
            let day = day_number(today);
            let mut statement = db.prepare(
                "SELECT interface, SUM(CASE WHEN day = ?1 THEN bytes ELSE 0 END), SUM(bytes)
                 FROM traffic WHERE day / 100 = ?1 / 100 GROUP BY interface",
            )?;
            let rows = statement.query_map([day], |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)? as u64,
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn add_traffic(&self, day: Date, bytes: Vec<(String, u64)>) -> Result<()> {
        self.run(move |db| {
            let transaction = db.transaction()?;
            for (interface, bytes) in bytes {
                transaction.execute(
                    "INSERT INTO traffic (interface, day, bytes) VALUES (?1, ?2, ?3)
                     ON CONFLICT (interface, day) DO UPDATE SET bytes = bytes + ?3",
                    params![interface, day_number(day), bytes as i64],
                )?;
            }
            Ok(transaction.commit()?)
        })
        .await
    }

    /// Remembers what adapters are called, also for the time when they are gone.
    pub async fn name_interfaces(&self, names: Vec<(String, String)>) -> Result<()> {
        self.run(move |db| {
            let transaction = db.transaction()?;
            for (id, name) in names {
                transaction.execute(
                    "INSERT INTO interface_names (id, name) VALUES (?1, ?2)
                     ON CONFLICT (id) DO UPDATE SET name = ?2",
                    params![id, name],
                )?;
            }
            Ok(transaction.commit()?)
        })
        .await
    }

    pub async fn add_statistics(
        &self,
        day: Date,
        new: DayStatistics,
        hosts: Vec<(String, u64)>,
    ) -> Result<()> {
        self.run(move |db| {
            let day = day_number(day);
            let transaction = db.transaction()?;
            transaction.execute(
                "INSERT INTO days (day, bytes, seconds, peak, saved) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (day) DO UPDATE SET bytes = bytes + ?2, seconds = seconds + ?3,
                    peak = MAX(peak, ?4), saved = saved + ?5",
                params![
                    day,
                    new.bytes as i64,
                    new.seconds as i64,
                    new.peak as i64,
                    new.saved as i64
                ],
            )?;
            for (host, bytes) in hosts {
                transaction.execute(
                    "INSERT INTO host_traffic (host, day, bytes) VALUES (?1, ?2, ?3)
                     ON CONFLICT (host, day) DO UPDATE SET bytes = bytes + ?3",
                    params![host, day, bytes as i64],
                )?;
            }
            Ok(transaction.commit()?)
        })
        .await
    }

    pub async fn statistics(&self, since: Date, hosts: u32) -> Result<Statistics> {
        self.run(move |db| {
            let since = day_number(since);
            let mut days = db.prepare(
                "SELECT day, bytes, seconds, peak, saved FROM days WHERE day >= ? ORDER BY day",
            )?;
            let days = days.query_map([since], |row| {
                let number = |i| row.get::<_, i64>(i).map(|n| n as u64);
                let statistics = DayStatistics {
                    bytes: number(1)?,
                    seconds: number(2)?,
                    peak: number(3)?,
                    saved: number(4)?,
                };
                Ok((date_of(row.get(0)?), statistics))
            })?;
            let named = |row: &Row<'_>| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64));
            let mut interfaces = db.prepare(
                "SELECT COALESCE(n.name, t.interface), SUM(t.bytes) FROM traffic t
                 LEFT JOIN interface_names n ON n.id = t.interface
                 WHERE t.day >= ? GROUP BY 1 ORDER BY 2 DESC",
            )?;
            let mut top = db.prepare(
                "SELECT host, SUM(bytes) FROM host_traffic WHERE day >= ?
                 GROUP BY host ORDER BY 2 DESC LIMIT ?",
            )?;
            Ok(Statistics {
                days: days.collect::<rusqlite::Result<_>>()?,
                interfaces: interfaces
                    .query_map([since], named)?
                    .collect::<rusqlite::Result<_>>()?,
                hosts: top
                    .query_map(params![since, hosts], named)?
                    .collect::<rusqlite::Result<_>>()?,
            })
        })
        .await
    }

    /// What was learned about a server, unless that is too long ago.
    pub async fn known_host(&self, host: &str) -> Result<KnownHost> {
        let host = host.to_owned();
        self.run(move |db| {
            Ok(db
                .query_row(
                    "SELECT connections, single_interface FROM hosts
                     WHERE host = ? AND updated_at > ?",
                    params![host, now() - HOST_MEMORY_SECONDS],
                    |row| {
                        Ok(KnownHost {
                            connections: Some(row.get(0)?).filter(|&n| n > 0),
                            single_interface: row.get(1)?,
                        })
                    },
                )
                .optional()?
                .unwrap_or_default())
        })
        .await
    }

    /// Remembers what is known about a server; `connections: None` keeps the old number.
    pub async fn remember_host(&self, host: &str, known: KnownHost) -> Result<()> {
        let host = host.to_owned();
        self.run(move |db| {
            db.execute(
                "INSERT INTO hosts (host, connections, single_interface, updated_at)
                 VALUES (?1, COALESCE(?2, 0), ?3, ?4)
                 ON CONFLICT (host) DO UPDATE SET connections = COALESCE(?2, connections),
                    single_interface = ?3, updated_at = ?4",
                params![host, known.connections, known.single_interface, now()],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn segments(&self, id: DownloadId) -> Result<Vec<SegmentProgress>> {
        self.run(move |db| {
            let mut statement = db.prepare_cached(
                "SELECT start, written, end FROM segments WHERE download_id = ? ORDER BY start",
            )?;
            let rows = statement.query_map([id], |row| {
                Ok(SegmentProgress {
                    start: row.get::<_, i64>(0)? as u64,
                    written: row.get::<_, i64>(1)? as u64,
                    end: row.get::<_, i64>(2)? as u64,
                    active: false,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn save_segments(
        &self,
        id: DownloadId,
        segments: Vec<SegmentProgress>,
    ) -> Result<()> {
        self.run(move |db| {
            let transaction = db.transaction()?;
            replace_segments(&transaction, id, &segments)?;
            Ok(transaction.commit()?)
        })
        .await
    }

    pub async fn remove(&self, id: DownloadId) -> Result<()> {
        self.run(move |db| {
            db.execute("DELETE FROM downloads WHERE id = ?", [id])?;
            Ok(())
        })
        .await
    }
}

fn to_json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::new(ErrorKind::InvalidInput, e.to_string()))
}

fn day_number(date: Date) -> i64 {
    i64::from(date.year) * 10_000 + i64::from(date.month) * 100 + i64::from(date.day)
}

fn date_of(day_number: i64) -> Date {
    Date {
        year: (day_number / 10_000) as u16,
        month: (day_number / 100 % 100) as u16,
        day: (day_number % 100) as u16,
    }
}

/// Checks that a queue exists; 0 stands for the main queue.
fn existing_queue(db: &Connection, id: QueueId) -> Result<QueueId> {
    let id = if id == 0 { MAIN_QUEUE } else { id };
    db.query_row("SELECT id FROM queues WHERE id = ?", [id], |row| row.get(0))
        .optional()?
        .ok_or_else(|| Error::new(ErrorKind::NotFound, format!("there is no queue {id}")))
}

fn closed() -> Error {
    Error::new(ErrorKind::Database, "the database is closed")
}

fn open_connection(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            Error::new(
                ErrorKind::Database,
                format!("cannot create {}: {e}", parent.display()),
            )
        })?;
    }
    let mut db = Connection::open(path)?;
    // Exclusive: two engines on one database would overwrite each other's progress.
    let locked = db
        .pragma_update(None, "locking_mode", "EXCLUSIVE")
        .and_then(|()| db.pragma_update(None, "journal_mode", "WAL"))
        .and_then(|()| db.pragma_update(None, "synchronous", "NORMAL"))
        .and_then(|()| db.pragma_update(None, "foreign_keys", true))
        .and_then(|()| db.execute_batch("BEGIN IMMEDIATE; COMMIT"));
    if let Err(error) = locked {
        return Err(match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                Error::new(
                    ErrorKind::Database,
                    "the download database is in use by another process",
                )
            }
            _ => error.into(),
        });
    }
    migrate(&mut db)?;
    // Downloads that were active when the program died are simply paused.
    let interrupted = db.execute(
        "UPDATE downloads SET state = ? WHERE state = ?",
        params![State::Paused.as_str(), State::Active.as_str()],
    )?;
    if interrupted > 0 {
        tracing::info!(interrupted, "found downloads from an interrupted session");
    }
    Ok(db)
}

fn migrate(db: &mut Connection) -> Result<()> {
    let version: usize =
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))? as usize;
    if version > MIGRATIONS.len() {
        return Err(Error::new(
            ErrorKind::Database,
            "the database was created by a newer version of the program",
        ));
    }
    for (i, migration) in MIGRATIONS.iter().enumerate().skip(version) {
        let transaction = db.transaction()?;
        transaction.execute_batch(migration)?;
        transaction.pragma_update(None, "user_version", (i + 1) as i64)?;
        transaction.commit()?;
    }
    Ok(())
}

fn replace_segments(
    db: &Connection,
    id: DownloadId,
    segments: &[SegmentProgress],
) -> rusqlite::Result<()> {
    db.execute("DELETE FROM segments WHERE download_id = ?", [id])?;
    let mut insert = db.prepare_cached(
        "INSERT INTO segments (download_id, start, written, end) VALUES (?, ?, ?, ?)",
    )?;
    for s in segments {
        insert.execute(params![id, s.start as i64, s.written as i64, s.end as i64])?;
    }
    Ok(())
}

fn select(rest: &str) -> String {
    format!(
        "SELECT d.id, d.url, d.headers, d.directory, d.file_name, d.temp_name, d.state,
            d.error_kind, d.error_message, d.total, d.resumable, d.etag, d.last_modified,
            d.connections, d.speed_limit, d.created_at, d.completed_at,
            (SELECT COALESCE(SUM(written - start), 0) FROM segments WHERE download_id = d.id),
            d.mirrors, d.checksum, d.sequential, d.part, d.validated_host, d.queue,
            d.position, d.overwrite, d.sort, d.extra, d.plan
         FROM downloads d {rest}"
    )
}

fn read_download(row: &Row<'_>) -> rusqlite::Result<Download> {
    let invalid = |column: usize, what: &str| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, what.to_owned().into())
    };
    let headers: String = row.get(2)?;
    let state: String = row.get(6)?;
    let error_kind: Option<String> = row.get(7)?;
    let error_message: Option<String> = row.get(8)?;
    let mirrors: String = row.get(18)?;
    let checksum: Option<String> = row.get(19)?;
    let part: Option<String> = row.get(21)?;
    Ok(Download {
        id: row.get(0)?,
        url: row.get(1)?,
        headers: serde_json::from_str(&headers).map_err(|_| invalid(2, "bad headers"))?,
        directory: PathBuf::from(row.get::<_, String>(3)?),
        file_name: row.get(4)?,
        temp_name: row.get(5)?,
        state: State::parse(&state).ok_or_else(|| invalid(6, "unknown state"))?,
        error: match error_kind {
            Some(kind) => Some(Error::new(
                ErrorKind::parse(&kind).ok_or_else(|| invalid(7, "unknown error kind"))?,
                error_message.unwrap_or_default(),
            )),
            None => None,
        },
        total: row.get::<_, Option<i64>>(9)?.map(|n| n as u64),
        resumable: row.get(10)?,
        validators: Validators {
            etag: row.get(11)?,
            last_modified: row.get(12)?,
        },
        connections: Some(row.get(13)?).filter(|&n| n > 0),
        speed_limit: row.get::<_, Option<i64>>(14)?.map(|n| n as u64),
        created_at: row.get(15)?,
        completed_at: row.get(16)?,
        downloaded: row.get::<_, i64>(17)? as u64,
        mirrors: serde_json::from_str(&mirrors).map_err(|_| invalid(18, "bad mirrors"))?,
        checksum: checksum
            .map(|text| text.parse())
            .transpose()
            .map_err(|_| invalid(19, "bad checksum"))?,
        sequential: row.get(20)?,
        part: part
            .map(|text| serde_json::from_str(&text))
            .transpose()
            .map_err(|_| invalid(21, "bad archive part"))?,
        validated_host: row.get(22)?,
        queue: row.get(23)?,
        position: row.get(24)?,
        overwrite: row.get(25)?,
        sort: row.get(26)?,
        extra: row.get(27)?,
        plan: row.get(28)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn add(store: &Store) -> DownloadId {
        store
            .add(NewDownload {
                url: "http://h/a".into(),
                headers: vec![("Referer".to_owned(), "http://r/".to_owned())],
                directory: "C:\\dl".into(),
                mirrors: vec!["http://m/a".into()],
                checksum: Some("ab".repeat(32).parse().unwrap()),
                sequential: true,
                part: Some(Part {
                    offset: 5,
                    length: 10,
                    size: 20,
                    deflated: true,
                    crc32: u32::MAX,
                }),
                ..NewDownload::default()
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn downloads_round_trip_and_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("test.db");
        let store = Store::open(&path).await.unwrap();
        let id = add(&store).await;
        let mut download = store.get(id).await.unwrap();
        assert_eq!(download.state, State::Queued);
        assert_eq!(download.headers.len(), 1);
        assert_eq!(download.mirrors, ["http://m/a"]);
        assert!(download.checksum.is_some() && download.sequential);
        assert_eq!(download.part.as_ref().unwrap().crc32, u32::MAX);

        download.file_name = Some("سلام.zip".into());
        download.total = Some(100);
        download.resumable = Some(true);
        download.validators.etag = Some("\"x\"".into());
        let segments = vec![
            SegmentProgress {
                start: 0,
                written: 30,
                end: 50,
                active: false,
            },
            SegmentProgress {
                start: 50,
                written: 60,
                end: 100,
                active: false,
            },
        ];
        store
            .save_prepared(&download, segments.clone())
            .await
            .unwrap();
        store.set_state(id, State::Active, None).await.unwrap();
        drop(store);

        let store = reopen(&path).await;
        let loaded = store.get(id).await.unwrap();
        assert_eq!(loaded.state, State::Paused, "interrupted means paused");
        assert_eq!(loaded.file_name.as_deref(), Some("سلام.zip"));
        assert_eq!((loaded.downloaded, loaded.total), (40, Some(100)));
        assert_eq!(loaded.validators, download.validators);
        assert_eq!(store.segments(id).await.unwrap(), segments);

        store.remove(id).await.unwrap();
        assert!(store.segments(id).await.unwrap().is_empty());
        assert_eq!(store.get(id).await.unwrap_err().kind, ErrorKind::NotFound);
    }

    /// The old store's thread closes the file shortly after the handle is dropped.
    async fn reopen(path: &Path) -> Store {
        for _ in 0..100 {
            if let Ok(store) = Store::open(path).await {
                return store;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("database stayed locked");
    }

    #[tokio::test]
    async fn queues_keep_order_and_survive_their_removal() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).await.unwrap();
        let settings = QueueSettings {
            name: "شب".into(),
            max_active: 2,
            schedule: Schedule {
                start: Some(120),
                stop: None,
                days: 3,
            },
            when_done: WhenDone::Sleep,
        };
        let night = store.add_queue(settings.clone()).await.unwrap();
        store.set_running(night, false, 77).await.unwrap();
        let queues = store.queues().await.unwrap();
        assert_eq!((queues[0].id, queues[0].running), (MAIN_QUEUE, true));
        assert_eq!(queues[1].settings, settings);
        assert_eq!((queues[1].running, queues[1].decided_at), (false, 77));

        let (a, b, c) = (add(&store).await, add(&store).await, add(&store).await);
        for id in [a, b, c] {
            store.set_queue(id, night).await.unwrap();
            store.set_state(id, State::Waiting, None).await.unwrap();
        }
        store.set_place(c, true).await.unwrap();
        store.set_place(a, false).await.unwrap();
        let waiting = |queue| store.in_queue(queue, State::Waiting);
        assert_eq!(waiting(night).await.unwrap(), [c, b, a]);
        assert!(store.set_queue(a, 99).await.is_err());
        store.remove_queue(night).await.unwrap();
        assert_eq!(waiting(MAIN_QUEUE).await.unwrap(), [c, b, a]);
        assert_eq!(store.queues().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn statistics_add_up() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).await.unwrap();
        let day = |day| Date {
            year: 2026,
            month: 5,
            day,
        };
        let new = DayStatistics {
            bytes: 100,
            seconds: 5,
            peak: 30,
            saved: 1,
        };
        let hosts = |n| vec![("a.example".to_owned(), n), ("b.example".to_owned(), 5)];
        store.add_statistics(day(1), new, hosts(1)).await.unwrap();
        store.add_statistics(day(2), new, hosts(2)).await.unwrap();
        let slower = DayStatistics { peak: 20, ..new };
        store
            .add_statistics(day(2), slower, hosts(2))
            .await
            .unwrap();
        store
            .add_traffic(day(2), vec![("id".into(), 9)])
            .await
            .unwrap();
        store
            .name_interfaces(vec![("id".into(), "Wi-Fi".into())])
            .await
            .unwrap();
        let found = store.statistics(day(2), 1).await.unwrap();
        let sum = DayStatistics {
            bytes: 200,
            seconds: 10,
            peak: 30,
            saved: 2,
        };
        assert_eq!(found.days, [(day(2), sum)]);
        assert_eq!(found.hosts, [("b.example".to_owned(), 10)]);
        assert_eq!(found.interfaces, [("Wi-Fi".to_owned(), 9)]);
    }

    #[tokio::test]
    async fn the_same_address_or_file_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).await.unwrap();
        let new = |url: &str, name: &str| NewDownload {
            url: url.into(),
            directory: "C:\\dl".into(),
            file_name: Some(name.into()),
            ..NewDownload::default()
        };
        let a = store.add(new("http://h/a", "a.zip")).await.unwrap();
        let part = add(&store).await;
        let find = async |url: &str, file: &str| {
            let file = Some(file).filter(|f| !f.is_empty()).map(Path::new);
            let found = store.find_same(url, file).await.unwrap();
            found.iter().map(|d| d.id).collect::<Vec<_>>()
        };
        assert_eq!(find("http://h/a", "").await, [a], "not {part}");
        assert_eq!(find("http://h/b", "c:\\DL\\A.zip").await, [a]);
        assert!(find("http://h/b", "C:\\dl\\b.zip").await.is_empty());
    }

    #[tokio::test]
    async fn errors_are_stored_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).await.unwrap();
        let id = add(&store).await;
        let error = Error::new(ErrorKind::DiskFull, "no room");
        store
            .set_state(id, State::Failed, Some(error.clone()))
            .await
            .unwrap();
        assert_eq!(store.get(id).await.unwrap().error, Some(error));
        store.set_state(id, State::Active, None).await.unwrap();
        assert_eq!(store.get(id).await.unwrap().error, None);
    }

    #[tokio::test]
    async fn best_connection_counts_are_remembered_per_host() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).await.unwrap();
        let known = |connections, single_interface| KnownHost {
            connections,
            single_interface,
        };
        assert_eq!(store.known_host("a").await.unwrap(), KnownHost::default());
        store
            .remember_host("a", known(Some(12), false))
            .await
            .unwrap();
        store
            .remember_host("a", known(Some(6), false))
            .await
            .unwrap();
        store.remember_host("a", known(None, true)).await.unwrap();
        assert_eq!(store.known_host("a").await.unwrap(), known(Some(6), true));
        store.remember_host("b", known(None, true)).await.unwrap();
        assert_eq!(store.known_host("b").await.unwrap(), known(None, true));
    }

    #[tokio::test]
    async fn a_second_engine_cannot_open_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let _store = Store::open(&path).await.unwrap();
        let error = Store::open(&path).await.unwrap_err();
        assert!(error.message.contains("another process"), "{error}");
    }
}
