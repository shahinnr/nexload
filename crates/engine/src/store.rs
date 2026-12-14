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

use crate::http::Validators;
use crate::{Error, ErrorKind, Result, SegmentProgress};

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
];

/// Servers change, so what was learned about them is used for 30 days.
const HOST_MEMORY_SECONDS: i64 = 30 * 24 * 60 * 60;

pub type DownloadId = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Added but never started.
    Queued,
    Active,
    Paused,
    Completed,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::Queued,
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
    /// Seconds since the Unix epoch.
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) temp_name: Option<String>,
    pub(crate) validators: Validators,
}

impl Download {
    /// Where the finished file is or will be.
    pub fn path(&self) -> Option<PathBuf> {
        Some(self.directory.join(self.file_name.as_ref()?))
    }

    pub(crate) fn temp_path(&self) -> Option<PathBuf> {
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
            .name("vela-store".into())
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

    pub async fn add(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        directory: PathBuf,
        file_name: Option<String>,
        connections: Option<u32>,
        speed_limit: Option<u64>,
    ) -> Result<DownloadId> {
        let directory = directory.into_os_string().into_string().map_err(|_| {
            Error::new(ErrorKind::InvalidInput, "the folder name is not valid text")
        })?;
        let headers = serde_json::to_string(&headers)
            .map_err(|e| Error::new(ErrorKind::InvalidInput, e.to_string()))?;
        self.run(move |db| {
            db.execute(
                "INSERT INTO downloads
                    (url, headers, directory, file_name, state, connections, speed_limit,
                     created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    url,
                    headers,
                    directory,
                    file_name,
                    State::Queued.as_str(),
                    connections.unwrap_or(0),
                    speed_limit.map(|n| n as i64),
                    now()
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
        self.run(move |db| {
            let transaction = db.transaction()?;
            transaction.execute(
                "UPDATE downloads SET file_name = ?, temp_name = ?, total = ?, resumable = ?,
                    etag = ?, last_modified = ? WHERE id = ?",
                params![
                    d.file_name,
                    d.temp_name,
                    d.total.map(|n| n as i64),
                    d.resumable,
                    d.validators.etag,
                    d.validators.last_modified,
                    d.id
                ],
            )?;
            replace_segments(&transaction, d.id, &segments)?;
            Ok(transaction.commit()?)
        })
        .await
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
        self.run(move |db| {
            let changed = db.execute(
                "UPDATE downloads SET speed_limit = ? WHERE id = ?",
                params![limit.map(|n| n as i64), id],
            )?;
            if changed == 0 {
                return Err(not_found(id));
            }
            Ok(())
        })
        .await
    }

    /// The best number of connections found earlier, unless that is too long ago.
    pub async fn known_host(&self, host: &str) -> Result<Option<u32>> {
        let host = host.to_owned();
        self.run(move |db| {
            Ok(db
                .query_row(
                    "SELECT connections FROM hosts WHERE host = ? AND updated_at > ?",
                    params![host, now() - HOST_MEMORY_SECONDS],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await
    }

    pub async fn remember_host(&self, host: &str, connections: u32) -> Result<()> {
        let host = host.to_owned();
        self.run(move |db| {
            db.execute(
                "INSERT INTO hosts (host, connections, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (host) DO UPDATE SET connections = ?2, updated_at = ?3",
                params![host, connections, now()],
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
            (SELECT COALESCE(SUM(written - start), 0) FROM segments WHERE download_id = d.id)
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn add(store: &Store) -> DownloadId {
        let headers = vec![("Referer".to_owned(), "http://r/".to_owned())];
        store
            .add(
                "http://h/a".into(),
                headers,
                "C:\\dl".into(),
                None,
                None,
                None,
            )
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
        assert_eq!(store.known_host("a").await.unwrap(), None);
        store.remember_host("a", 12).await.unwrap();
        store.remember_host("a", 6).await.unwrap();
        assert_eq!(store.known_host("a").await.unwrap(), Some(6));
        assert_eq!(store.known_host("b").await.unwrap(), None);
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
