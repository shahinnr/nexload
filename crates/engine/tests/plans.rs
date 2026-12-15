//! Downloads that a runner puts together from many pieces.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use nexload_engine::{
    AddDownload, Download, DownloadId, Engine, EngineConfig, ErrorKind, Event, Piece, ProxySetting,
    RetryPolicy, Runner, RunnerFuture, State, Task, TaskProgress,
};
use nexload_testserver::{FileSpec, TestServer, first_mismatch};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

/// Joins the files whose addresses are the lines of the plan.
#[derive(Debug, Default)]
struct Joiner {
    runs: AtomicU32,
}

impl Runner for Joiner {
    fn run<'a>(&'a self, task: &'a Task) -> RunnerFuture<'a> {
        Box::pin(async move {
            self.runs.fetch_add(1, Ordering::SeqCst);
            let pieces: Vec<Piece> = task
                .plan
                .lines()
                .enumerate()
                .map(|(number, url)| Piece {
                    url: url.into(),
                    range: None,
                    path: task.folder.join(number.to_string()),
                })
                .collect();
            task.fetch(&pieces, |p| {
                task.report(TaskProgress {
                    downloaded: p.downloaded,
                    bytes_per_second: p.bytes_per_second,
                    connections: p.connections,
                    ..TaskProgress::default()
                });
            })
            .await?;
            task.assembling();
            let mut whole = Vec::new();
            for piece in &pieces {
                whole.extend(std::fs::read(&piece.path).unwrap());
            }
            let made = task.folder.join("whole");
            std::fs::write(&made, whole).unwrap();
            Ok(made)
        })
    }
}

struct Bench {
    dir: TempDir,
    engine: Engine,
    runner: Arc<Joiner>,
    server: TestServer,
}

async fn open(dir: &Path, runner: Arc<Joiner>) -> Engine {
    let mut config = EngineConfig::new(dir.join("test.db"));
    config.proxy = ProxySetting::Direct;
    config.retry = RetryPolicy {
        max_attempts: 4,
        base_delay: Duration::from_millis(5),
        max_delay: Duration::from_millis(50),
    };
    config.runner = Some(runner);
    Engine::open(config).await.unwrap()
}

impl Bench {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(Joiner::default());
        Self {
            engine: open(dir.path(), runner.clone()).await,
            runner,
            server: TestServer::start().await,
            dir,
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("files")
    }

    /// Puts pieces of 50 kB on the server and adds a download for them.
    async fn add(&self, count: usize, change: impl Fn(usize, &mut FileSpec)) -> DownloadId {
        let mut plan = Vec::new();
        for number in 0..count {
            let mut spec = piece(number);
            change(number, &mut spec);
            plan.push(self.server.add(&format!("/{number}.ts"), spec));
        }
        self.engine
            .add(AddDownload {
                url: self.server.url("/page"),
                directory: self.folder(),
                file_name: Some("film.ts".into()),
                plan: Some(plan.join("\n")),
                headers: vec![("Cookie".into(), "a=1".into())],
                ..AddDownload::default()
            })
            .await
            .unwrap()
    }

    async fn settled(&self, id: DownloadId) -> Download {
        let wait = async {
            loop {
                let download = self.engine.get(id).await.unwrap();
                if !matches!(download.state, State::Active | State::Queued) {
                    return download;
                }
                sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(Duration::from_secs(30), wait).await.unwrap()
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.folder())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn piece(number: usize) -> FileSpec {
    FileSpec {
        seed: number as u64,
        ..FileSpec::new(50_000)
    }
}

fn assert_whole(path: &Path, count: usize) {
    let whole = std::fs::read(path).unwrap();
    assert_eq!(whole.len(), count * 50_000);
    for (number, mut part) in whole.chunks(50_000).enumerate() {
        let spec = piece(number);
        assert_eq!(
            first_mismatch(&mut part, spec.seed, spec.size).unwrap(),
            None
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pieces_become_one_file() {
    let bench = Bench::new().await;
    let id = bench
        .add(40, |number, spec| {
            spec.latency = Duration::from_millis(10);
            spec.require_cookie = Some("a=1".into());
            if number == 7 {
                // Breaks twice, then works.
                spec.disconnect_after = Some(20_000);
                spec.disconnects_left = 2;
            }
        })
        .await;
    let mut events = bench.engine.subscribe();
    bench.engine.start(id).await.unwrap();
    let done = bench.settled(id).await;
    assert_eq!(done.state, State::Completed, "{:?}", done.error);
    assert_eq!((done.total, done.downloaded), (Some(2_000_000), 2_000_000));
    assert_whole(&done.path().unwrap(), 40);
    assert_eq!(bench.files(), ["film.ts"]);
    assert!(bench.server.stats().peak_parallel() > 1);
    let mut assembled = false;
    while let Ok(event) = events.try_recv() {
        assembled |= matches!(event, Event::Assembling { .. });
    }
    assert!(assembled);
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_pieces_are_kept() {
    let bench = Bench::new().await;
    let id = bench
        .add(30, |_, spec| spec.connection_bps = Some(200_000))
        .await;
    bench.engine.start(id).await.unwrap();
    while !bench.folder().join(format!(".nexload-{id}/3")).is_file() {
        sleep(Duration::from_millis(10)).await;
    }
    bench.engine.pause(id).await.unwrap();
    let paused = bench.settled(id).await;
    assert_eq!(paused.state, State::Paused);
    let before = bench.server.stats().body_bytes();

    // As after a restart of the program.
    let Bench {
        dir,
        engine,
        runner,
        server,
    } = bench;
    engine.shutdown().await;
    drop(engine);
    // Background tasks let go of the database within a second.
    sleep(Duration::from_millis(1500)).await;
    let bench = Bench {
        engine: open(dir.path(), runner.clone()).await,
        dir,
        runner,
        server,
    };
    bench.engine.start(id).await.unwrap();
    let done = bench.settled(id).await;
    assert_eq!(done.state, State::Completed, "{:?}", done.error);
    assert_whole(&done.path().unwrap(), 30);
    let again = bench.server.stats().body_bytes() - before;
    assert!(again < 1_400_000, "{again} bytes were fetched again");
    assert_eq!(bench.runner.runs.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_leaves_nothing_behind() {
    let bench = Bench::new().await;
    let id = bench
        .add(10, |_, spec| spec.connection_bps = Some(20_000))
        .await;
    bench.engine.start(id).await.unwrap();
    sleep(Duration::from_millis(300)).await;
    assert_eq!(bench.files().len(), 2);
    bench.engine.cancel(id).await.unwrap();
    assert_eq!(bench.files(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_piece_is_an_error() {
    let bench = Bench::new().await;
    let id = bench
        .add(10, |number, spec| {
            if number == 5 {
                spec.fail_with = Some(404);
            }
        })
        .await;
    bench.engine.start(id).await.unwrap();
    let failed = bench.settled(id).await;
    assert_eq!(failed.state, State::Failed);
    assert_eq!(failed.error.unwrap().kind, ErrorKind::HttpStatus);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_for_the_program_itself() {
    let bench = Bench::new().await;
    let spec = FileSpec::new(9_000_000);
    let url = bench.server.add("/tool.zip", spec.clone());
    let folder = bench.dir.path().join("tool");
    let mut seen = 0;
    let path = bench
        .engine
        .fetch_file(&url, &folder, |arrived, total| {
            assert_eq!(total, Some(9_000_000));
            seen = arrived;
        })
        .await
        .unwrap();
    assert_eq!(seen, 9_000_000);
    let mut file = std::fs::File::open(&path).unwrap();
    assert_eq!(
        first_mismatch(&mut file, spec.seed, spec.size).unwrap(),
        None
    );
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    assert!(bench.engine.list().await.unwrap().is_empty());

    let small = bench
        .server
        .add("/a.json", FileSpec::with_body(b"{}".into()));
    let read = bench.engine.read(&small, &[], 10).await.unwrap();
    assert_eq!(read.body, b"{}");
    assert!(bench.engine.read(&small, &[], 1).await.is_err());
}
