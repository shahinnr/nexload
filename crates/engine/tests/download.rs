//! Runs the whole engine against the misbehaving test server.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nexload_engine::platform::{Date, DateTime, NativePlatform, NetworkInterface, Platform};
use nexload_engine::{
    AddDownload, Download, DownloadId, Engine, EngineConfig, ErrorKind, Event, Proxy, ProxySetting,
    RetryPolicy, State, SystemProxy,
};
use nexload_testserver::{FileSpec, TestServer, first_mismatch};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::time::{sleep, timeout};

const MB: u64 = 1 << 20;

struct Bench {
    dir: TempDir,
    engine: Engine,
}

impl Bench {
    async fn new() -> Self {
        Self::with(|_| {}).await
    }

    async fn with(change: impl FnOnce(&mut EngineConfig)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut config = EngineConfig::new(dir.path().join("test.db"));
        config.proxy = ProxySetting::Direct;
        // Most tests want many connections at once; adaptive ones choose `None`.
        config.connections = Some(8);
        config.min_segment = 64 * 1024;
        config.write_buffer = 64 * 1024;
        config.checkpoint_interval = Duration::from_millis(100);
        config.retry = RetryPolicy {
            max_attempts: 5,
            base_delay: Duration::from_millis(10),
            max_delay: Duration::from_millis(50),
        };
        change(&mut config);
        let engine = Engine::open(config).await.unwrap();
        Self { dir, engine }
    }

    /// Ends the engine and opens its database with a new one.
    async fn reopen(self) -> Self {
        self.engine.shutdown().await;
        let Self { dir, engine } = self;
        drop(engine);
        let mut config = EngineConfig::new(dir.path().join("test.db"));
        config.proxy = ProxySetting::Direct;
        let engine = loop {
            // The database closes shortly after the last handle is gone.
            match Engine::open(config.clone()).await {
                Ok(engine) => break engine,
                Err(_) => sleep(Duration::from_millis(20)).await,
            }
        };
        Self { dir, engine }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    async fn add(&self, url: &str) -> DownloadId {
        self.add_with(url, |_| {}).await
    }

    async fn add_with(&self, url: &str, change: impl FnOnce(&mut AddDownload)) -> DownloadId {
        let mut request = AddDownload {
            url: url.into(),
            directory: self.folder(),
            ..AddDownload::default()
        };
        change(&mut request);
        self.engine.add(request).await.unwrap()
    }

    /// Starts the download and waits until it is no longer active.
    async fn run(&self, id: DownloadId) -> Download {
        self.engine.start(id).await.unwrap();
        self.settled(id).await
    }

    async fn settled(&self, id: DownloadId) -> Download {
        timeout(Duration::from_secs(60), async {
            loop {
                let download = self.engine.get(id).await.unwrap();
                if download.state != State::Active {
                    return download;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("download did not settle in time")
    }

    /// Waits until at least `bytes` of an active download are reported.
    async fn reached(&self, id: DownloadId, bytes: u64) {
        let mut events = self.engine.subscribe();
        timeout(Duration::from_secs(30), async {
            loop {
                match events.recv().await {
                    Ok(Event::Progress(p)) if p.id == id && p.downloaded >= bytes => return,
                    Ok(Event::StateChanged { state, error, .. }) if state != State::Active => {
                        panic!("ended early: {state:?} {error:?}")
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("no progress");
    }

    /// What the next progress report says.
    async fn downloaded_now(&self, id: DownloadId) -> u64 {
        let mut events = self.engine.subscribe();
        loop {
            match events.recv().await.unwrap() {
                Event::Progress(p) if p.id == id => return p.downloaded,
                Event::StateChanged { state, .. } => panic!("unexpected {state:?}"),
                _ => {}
            }
        }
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

#[track_caller]
fn assert_complete(download: &Download, spec: &FileSpec) {
    assert_eq!(download.state, State::Completed, "{:?}", download.error);
    assert_contents(&download.path().unwrap(), spec);
}

#[track_caller]
fn assert_contents(path: &Path, spec: &FileSpec) {
    let mut file = File::open(path).unwrap();
    let mismatch = first_mismatch(&mut file, spec.seed, spec.size).unwrap();
    assert_eq!(mismatch, None, "file is wrong at this offset");
}

#[track_caller]
fn assert_failed(download: &Download, kind: ErrorKind) {
    assert_eq!(download.state, State::Failed);
    assert_eq!(download.error.as_ref().unwrap().kind, kind);
}

#[tokio::test]
async fn downloads_with_several_connections() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB + 12345);
    spec.connection_bps = Some(4 * MB);
    let url = server.add("/big.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    let done = bench.run(id).await;
    assert_complete(&done, &spec);
    assert_eq!(done.downloaded, spec.size);
    assert_eq!(done.resumable, Some(true));
    assert_eq!(server.stats().peak_parallel(), 8);
    assert_eq!(bench.files(), ["big.bin"], "no temporary file is left");
    // Work stealing may fetch a few bytes twice, but not much more.
    let sent = server.stats().body_bytes();
    assert!(sent < spec.size + 2 * MB, "sent {sent}");
}

#[tokio::test]
async fn downloads_with_one_connection() {
    let server = TestServer::start().await;
    let spec = FileSpec::new(3 * MB);
    let url = server.add("/a.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add_with(&url, |r| r.connections = Some(1)).await;
    assert_complete(&bench.run(id).await, &spec);
    assert_eq!(server.stats().peak_parallel(), 1);
    assert_eq!(
        server.stats().connections(),
        1,
        "the probe's connection is reused"
    );
}

#[tokio::test]
async fn small_and_empty_files() {
    let server = TestServer::start().await;
    let bench = Bench::new().await;
    for (size, ranges, length) in [
        (0, true, true),
        (0, false, true),
        (0, false, false),
        (1, true, true),
        (1, false, true),
        (65537, true, true),
    ] {
        let mut spec = FileSpec::new(size);
        spec.ranges = ranges;
        spec.content_length = length;
        let url = server.add("/small.bin", spec.clone());
        let id = bench.add(&url).await;
        assert_complete(&bench.run(id).await, &spec);
    }
}

#[tokio::test]
async fn servers_without_ranges() {
    let server = TestServer::start().await;
    let bench = Bench::new().await;
    for content_length in [true, false] {
        let mut spec = FileSpec::new(2 * MB + 7);
        spec.ranges = false;
        spec.content_length = content_length;
        let url = server.add("/plain.bin", spec.clone());
        let before = server.stats().requests();
        let id = bench.add(&url).await;
        let done = bench.run(id).await;
        assert_complete(&done, &spec);
        assert_eq!(done.resumable, Some(false));
        assert_eq!(done.total, Some(spec.size));
        // Matters for links that work only once.
        assert_eq!(server.stats().requests() - before, 1);
    }
}

#[tokio::test]
async fn interrupted_download_without_ranges_starts_over() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(2 * MB);
    spec.ranges = false;
    spec.disconnect_after = Some(MB + 5);
    spec.disconnects_left = 2;
    let url = server.add("/plain.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    assert_complete(&bench.run(id).await, &spec);
    assert_eq!(server.stats().requests(), 3);
}

#[tokio::test]
async fn recovers_from_constant_disconnects() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(6 * MB);
    spec.disconnect_after = Some(300_000);
    let url = server.add("/flaky.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    assert_complete(&bench.run(id).await, &spec);
}

#[tokio::test]
async fn recovers_from_silent_connections() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(4 * MB);
    spec.stall_after = Some(100_000);
    spec.stalls_left = 5;
    let url = server.add("/stall.bin", spec.clone());
    let bench = Bench::with(|c| c.read_timeout = Duration::from_millis(300)).await;
    let id = bench.add(&url).await;
    assert_complete(&bench.run(id).await, &spec);
}

#[tokio::test]
async fn retries_server_errors_but_not_forever() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(MB);
    spec.fail_with = Some(500);
    spec.failures_left = 4;
    let url = server.add("/busy.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    assert_complete(&bench.run(id).await, &spec);

    server.update("/busy.bin", |s| s.failures_left = u32::MAX);
    let before = server.stats().requests();
    let id = bench.add(&url).await;
    assert_failed(&bench.run(id).await, ErrorKind::HttpStatus);
    assert_eq!(server.stats().requests() - before, 6, "1 try and 5 retries");
}

#[tokio::test]
async fn missing_file_fails_at_once() {
    let server = TestServer::start().await;
    let bench = Bench::new().await;
    let id = bench.add(&server.url("/nothing")).await;
    assert_failed(&bench.run(id).await, ErrorKind::HttpStatus);
    assert_eq!(server.stats().requests(), 1);
}

#[tokio::test]
async fn respects_a_server_that_limits_connections() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(4 * MB);
    spec.max_parallel = Some(2);
    spec.connection_bps = Some(4 * MB);
    let url = server.add("/limited.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    assert_complete(&bench.run(id).await, &spec);
    assert!(server.stats().peak_parallel() <= 2);
}

#[tokio::test]
async fn pause_and_resume_do_not_repeat_work() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/pause.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, 3 * MB).await;
    bench.engine.pause(id).await.unwrap();

    let paused = bench.engine.get(id).await.unwrap();
    assert_eq!(paused.state, State::Paused);
    assert!(paused.downloaded >= 3 * MB);
    assert_eq!(bench.files(), ["pause.bin.nexload"]);
    let sent = server.stats().body_bytes();
    sleep(Duration::from_millis(300)).await;
    assert!(
        server.stats().body_bytes() - sent < MB / 2,
        "connections are closed"
    );

    let before = server.stats().body_bytes();
    assert_complete(&bench.run(id).await, &spec);
    let resumed = server.stats().body_bytes() - before;
    let missing = spec.size - paused.downloaded;
    assert!(
        resumed < missing + MB,
        "{resumed} sent for {missing} missing"
    );
}

#[tokio::test]
async fn resumes_with_a_new_engine() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/again.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, 2 * MB).await;
    bench.engine.shutdown().await;
    assert_eq!(
        bench.engine.start(id).await.unwrap_err().kind,
        ErrorKind::InvalidState
    );
    let bench = bench.reopen().await;
    assert!(bench.engine.get(id).await.unwrap().downloaded >= 2 * MB);
    assert_complete(&bench.run(id).await, &spec);
}

#[tokio::test]
async fn connections_can_change_while_downloading() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/live.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add_with(&url, |r| r.connections = Some(1)).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, MB / 4).await;
    assert_eq!(server.stats().peak_parallel(), 1);
    // The only segment has to be split for this to have any effect.
    bench.engine.set_connections(id, Some(8)).await.unwrap();
    bench.reached(id, 3 * MB).await;
    assert_eq!(server.stats().peak_parallel(), 8);
    bench.engine.set_connections(id, Some(2)).await.unwrap();
    assert_complete(&bench.settled(id).await, &spec);
    assert!(bench.engine.set_connections(id, Some(0)).await.is_err());
    assert!(bench.engine.set_connections(id, Some(33)).await.is_err());
}

#[tokio::test]
async fn a_file_that_changed_while_paused_is_not_mixed() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(4 * MB);
    spec.connection_bps = Some(MB / 2);
    let url = server.add("/change.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, MB).await;
    bench.engine.pause(id).await.unwrap();

    spec.seed += 1;
    spec.etag = Some("\"v2\"".into());
    spec.connection_bps = None;
    server.add("/change.bin", spec.clone());
    let failed = bench.run(id).await;
    assert_failed(&failed, ErrorKind::RemoteChanged);
    assert!(
        failed.downloaded >= MB,
        "progress is kept until the user decides"
    );

    bench.engine.restart(id).await.unwrap();
    assert_complete(&bench.settled(id).await, &spec);
    assert_eq!(bench.files(), ["change.bin"]);
}

#[tokio::test]
async fn a_file_that_changes_during_the_download_is_not_mixed() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    spec.disconnect_after = Some(MB / 2);
    let url = server.add("/change.bin", spec);
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, MB).await;
    server.update("/change.bin", |s| {
        s.seed += 1;
        s.etag = Some("\"v2\"".into());
    });
    assert_failed(&bench.settled(id).await, ErrorKind::RemoteChanged);
}

#[tokio::test]
async fn an_expired_link_keeps_its_progress() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    spec.disconnect_after = Some(MB / 2);
    let url = server.add("/signed.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, MB).await;
    server.update("/signed.bin", |s| s.fail_with = Some(403));
    let failed = bench.settled(id).await;
    assert_failed(&failed, ErrorKind::LinkExpired);
    assert!(failed.downloaded >= MB);

    // The same answer when trying to resume, and recovery once the link works again.
    assert_failed(&bench.run(id).await, ErrorKind::LinkExpired);
    server.update("/signed.bin", |s| s.fail_with = None);
    assert_complete(&bench.run(id).await, &spec);
}

#[tokio::test]
async fn names_come_from_the_server_and_never_collide() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(1000);
    spec.content_disposition =
        Some(b"attachment; filename*=UTF-8''%D9%81%D8%A7%DB%8C%D9%84.zip".into());
    let url = server.add("/get", spec.clone());
    let bench = Bench::new().await;
    for expected in ["فایل.zip", "فایل (1).zip", "فایل (2).zip"] {
        let id = bench.add(&url).await;
        let done = bench.run(id).await;
        assert_complete(&done, &spec);
        assert_eq!(done.file_name.as_deref(), Some(expected));
    }
    let id = bench
        .add_with(&url, |r| r.file_name = Some("../my:name.zip".into()))
        .await;
    let done = bench.run(id).await;
    assert_eq!(done.path().unwrap().parent().unwrap(), bench.folder());
    assert_eq!(done.file_name.as_deref(), Some(".._my_name.zip"));
}

#[tokio::test]
async fn cookies_are_sent_but_not_to_other_hosts() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(MB);
    spec.require_cookie = Some("session=1".into());
    let url = server.add("/private.bin", spec.clone());
    let cookie = || vec![("Cookie".to_owned(), "session=1".to_owned())];
    let bench = Bench::new().await;

    let id = bench.add(&url).await;
    assert_failed(&bench.run(id).await, ErrorKind::HttpStatus);
    let id = bench.add_with(&url, |r| r.headers = cookie()).await;
    assert_complete(&bench.run(id).await, &spec);

    // `localhost` and `127.0.0.1` reach the same server but are different hosts.
    let mut redirect = FileSpec::new(0);
    redirect.redirect_to = Some(url.clone());
    let same_host = server.add("/redirect", redirect);
    let other_host = same_host.replace("127.0.0.1", "localhost");
    let id = bench.add_with(&same_host, |r| r.headers = cookie()).await;
    assert_complete(&bench.run(id).await, &spec);
    let id = bench.add_with(&other_host, |r| r.headers = cookie()).await;
    assert_failed(&bench.run(id).await, ErrorKind::HttpStatus);
}

#[tokio::test]
async fn cookies_survive_a_restart_but_not_the_download() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(4 * MB);
    spec.connection_bps = Some(MB);
    spec.require_cookie = Some("session=secret".into());
    let url = server.add("/private.bin", spec.clone());
    let bench = Bench::new().await;
    let cookie = vec![("Cookie".to_owned(), "session=secret".to_owned())];
    let id = bench.add_with(&url, |r| r.headers = cookie).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, MB).await;
    let bench = bench.reopen().await;
    assert_complete(&bench.run(id).await, &spec);
    // Nothing is left for downloading it once more.
    bench.engine.restart(id).await.unwrap();
    assert_failed(&bench.settled(id).await, ErrorKind::HttpStatus);

    bench.engine.shutdown().await;
    let Bench { dir, engine } = bench;
    drop(engine);
    let database = dir.path().join("test.db");
    let bytes = loop {
        // Locked until the engine is gone.
        match std::fs::read(&database) {
            Ok(bytes) => break bytes,
            Err(_) => sleep(Duration::from_millis(20)).await,
        }
    };
    let contains = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
    assert!(contains(b"/private.bin") && !contains(b"session=secret"));
}

#[tokio::test]
async fn redirects_are_followed_within_reason() {
    let server = TestServer::start().await;
    let spec = FileSpec::new(MB);
    server.add("/real/file.iso", spec.clone());
    let redirect = |to: &str| {
        let mut spec = FileSpec::new(0);
        spec.redirect_to = Some(to.into());
        spec
    };
    let url = server.add("/a", redirect("b"));
    server.add("/b", redirect("/real/file.iso"));
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    let done = bench.run(id).await;
    assert_complete(&done, &spec);
    assert_eq!(done.file_name.as_deref(), Some("file.iso"));

    let url = server.add("/loop", redirect("/loop"));
    let id = bench.add(&url).await;
    assert_failed(&bench.run(id).await, ErrorKind::HttpStatus);
}

#[tokio::test]
async fn cancel_removes_every_trace() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB / 2);
    let url = server.add("/cancel.bin", spec);
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, MB / 2).await;
    bench.engine.cancel(id).await.unwrap();
    assert!(bench.files().is_empty());
    assert!(bench.engine.list().await.unwrap().is_empty());
    assert_eq!(
        bench.engine.pause(id).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[tokio::test]
async fn probe_describes_a_file() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(5 * MB);
    spec.content_type = Some("video/mp4".into());
    let url = server.add("/watch", spec);
    let info = Bench::new().await.engine.probe(&url, &[]).await.unwrap();
    assert_eq!(info.file_name, "watch.mp4");
    assert_eq!(info.total, Some(5 * MB));
    assert!(info.resumable);
}

#[tokio::test]
async fn secure_connections_are_verified() {
    let server = TestServer::start_tls().await;
    let spec = FileSpec::new(3 * MB);
    let url = server.add("/secure.bin", spec.clone());

    let trusting = Bench::with(|c| c.extra_roots = vec![server.certificate().unwrap()]).await;
    let id = trusting.add(&url).await;
    assert_complete(&trusting.run(id).await, &spec);

    let requests = server.stats().requests();
    let normal = Bench::new().await;
    let id = normal.add(&url).await;
    assert_failed(&normal.run(id).await, ErrorKind::Certificate);
    assert_eq!(server.stats().requests(), requests);
}

#[tokio::test]
async fn adaptive_mode_grows_and_remembers() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(40 * MB);
    spec.connection_bps = Some(MB / 2);
    let url = server.add("/grow.bin", spec.clone());
    let bench = Bench::with(|c| c.connections = None).await;
    let id = bench.add(&url).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(id, MB / 2).await;
    assert_eq!(server.stats().peak_parallel(), 4, "starts small");
    assert_complete(&bench.settled(id).await, &spec);
    assert_eq!(server.stats().peak_parallel(), 16);

    // The second download from the same server starts where the first one ended.
    server.update("/grow.bin", |s| s.size = 8 * MB);
    let id = bench.add(&url).await;
    let mut events = bench.engine.subscribe();
    bench.engine.start(id).await.unwrap();
    loop {
        if let Ok(Event::Progress(p)) = events.recv().await
            && p.downloaded > 0
        {
            assert!(p.connections > 4, "only {} connections", p.connections);
            break;
        }
    }
    bench.engine.cancel(id).await.unwrap();
}

#[tokio::test]
async fn downloads_share_the_limit_per_host() {
    let server = TestServer::start().await;
    let bench = Bench::with(|c| c.max_per_host = 5).await;
    let mut spec = FileSpec::new(4 * MB);
    spec.connection_bps = Some(MB);
    let mut ids = Vec::new();
    for name in ["/a", "/b", "/c"] {
        let url = server.add(name, spec.clone());
        let id = bench.add(&url).await;
        bench.engine.start(id).await.unwrap();
        ids.push(id);
    }
    for id in ids {
        assert_complete(&bench.settled(id).await, &spec);
    }
    // Each download may always have one connection, so a late one can exceed the limit.
    let peak = server.stats().peak_parallel();
    assert!((5..=7).contains(&peak), "{peak}");
}

#[tokio::test]
async fn end_game_does_not_wait_for_a_stuck_connection() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(2 * MB);
    spec.stall_after = Some(100_000);
    // The probe is the first response, so one real connection hangs.
    spec.stalls_left = 2;
    let url = server.add("/stuck.bin", spec.clone());
    // The time limit for silent connections must not be what saves us.
    let bench = Bench::with(|c| c.read_timeout = Duration::from_secs(300)).await;
    let id = bench.add(&url).await;
    let begin = std::time::Instant::now();
    assert_complete(&bench.run(id).await, &spec);
    assert!(begin.elapsed() < Duration::from_secs(15));
}

#[tokio::test]
async fn slow_connections_are_replaced() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(80 * MB);
    spec.connection_bps = Some(MB);
    spec.slow_bps = Some(20_000);
    spec.slow_left = 2;
    let url = server.add("/crawl.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&url).await;
    let begin = std::time::Instant::now();
    let done = bench.run(id).await;
    // Before checking the contents, which takes a while for this much data.
    let elapsed = begin.elapsed().as_secs_f64();
    assert_complete(&done, &spec);
    // 8 good connections need 10 s; 6 good ones would need more than 13 s.
    assert!(elapsed < 13.0, "{elapsed}");
}

#[tokio::test]
async fn speed_limits_work_and_change_live() {
    let server = TestServer::start().await;
    let spec = FileSpec::new(6 * MB);
    let url = server.add("/limit.bin", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add_with(&url, |r| r.speed_limit = Some(MB)).await;
    let begin = std::time::Instant::now();
    bench.engine.start(id).await.unwrap();
    bench.reached(id, 2 * MB).await;
    let elapsed = begin.elapsed().as_secs_f64();
    assert!((1.2..3.5).contains(&elapsed), "2 MB took {elapsed} s");

    // The global limit applies as well, and lifting both finishes quickly.
    bench.engine.set_global_speed_limit(Some(MB / 4));
    bench.engine.set_speed_limit(id, None).await.unwrap();
    sleep(Duration::from_millis(500)).await;
    let before = server.stats().body_bytes();
    let first = bench.downloaded_now(id).await;
    sleep(Duration::from_secs(3)).await;
    let gained = bench.downloaded_now(id).await - first;
    // 3/4 MB; written data lags up to half a second behind at either end.
    assert!((MB / 2..MB).contains(&gained), "{gained} in 3 s");
    assert!(
        server.stats().body_bytes() - before < 2 * MB,
        "the server is slowed down"
    );
    bench.engine.set_global_speed_limit(None);
    let begin = std::time::Instant::now();
    assert_complete(&bench.settled(id).await, &spec);
    assert!(begin.elapsed() < Duration::from_secs(3));
}

/// Simulates operating system conditions on top of the real platform.
#[derive(Debug, Default)]
struct FakePlatform {
    offline: AtomicBool,
    /// Bytes that fit on the disk; zero means no limit.
    capacity: AtomicU64,
    written: AtomicU64,
    free_space: Option<u64>,
    interfaces: Mutex<Vec<NetworkInterface>>,
    /// Minutes after the beginning of 2026.
    clock: AtomicU64,
}

impl Platform for FakePlatform {
    fn allocate(&self, file: &File, len: u64) -> io::Result<()> {
        NativePlatform.allocate(file, len)
    }
    fn free_space(&self, directory: &Path) -> io::Result<u64> {
        match self.free_space {
            Some(bytes) => Ok(bytes),
            None => NativePlatform.free_space(directory),
        }
    }
    fn write_at(&self, file: &File, data: &[u8], offset: u64) -> io::Result<()> {
        let written = self.written.fetch_add(data.len() as u64, Ordering::SeqCst);
        let capacity = self.capacity.load(Ordering::SeqCst);
        if capacity > 0 && written > capacity {
            return Err(io::ErrorKind::StorageFull.into());
        }
        NativePlatform.write_at(file, data, offset)
    }
    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()> {
        NativePlatform.rename_new(from, to)
    }
    fn mark_from_internet(&self, file: &Path) -> io::Result<()> {
        NativePlatform.mark_from_internet(file)
    }
    fn is_online(&self) -> bool {
        !self.offline.load(Ordering::SeqCst)
    }
    fn system_proxy(&self) -> Option<SystemProxy> {
        None
    }
    fn scripted_proxy(&self, _: &str) -> io::Result<Option<Vec<String>>> {
        Ok(None)
    }
    fn interfaces(&self) -> io::Result<Vec<NetworkInterface>> {
        Ok(self.interfaces.lock().unwrap().clone())
    }
    fn bind_to_interface(
        &self,
        socket: &TcpSocket,
        interface: &NetworkInterface,
        _: bool,
    ) -> io::Result<()> {
        socket.bind((interface.ipv4.unwrap(), 0).into())
    }
    fn received_bytes(&self) -> Option<u64> {
        None
    }
    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        NativePlatform.protect(data)
    }
    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        NativePlatform.unprotect(data)
    }
    fn local_time(&self) -> DateTime {
        let minutes = self.clock.load(Ordering::SeqCst) as u16;
        DateTime {
            date: Date {
                year: 2026,
                month: 1,
                day: 1 + minutes / 1440,
            },
            hour: minutes / 60 % 24,
            minute: minutes % 60,
        }
    }
}

#[tokio::test]
async fn too_little_space_is_noticed_before_downloading() {
    let server = TestServer::start().await;
    let url = server.add("/big.bin", FileSpec::new(5 * MB));
    let platform = Arc::new(FakePlatform {
        free_space: Some(MB),
        ..FakePlatform::default()
    });
    let bench = Bench::with(|c| c.platform = platform).await;
    let id = bench.add(&url).await;
    assert_failed(&bench.run(id).await, ErrorKind::DiskFull);
    assert!(server.stats().body_bytes() < MB);
}

#[tokio::test]
async fn a_disk_that_fills_up_loses_nothing() {
    let server = TestServer::start().await;
    let spec = FileSpec::new(6 * MB);
    let url = server.add("/big.bin", spec.clone());
    let platform = Arc::new(FakePlatform::default());
    platform.capacity.store(2 * MB, Ordering::SeqCst);
    let bench = Bench::with(|c| c.platform = platform.clone()).await;
    let id = bench.add(&url).await;
    assert_failed(&bench.run(id).await, ErrorKind::DiskFull);

    platform.capacity.store(0, Ordering::SeqCst);
    assert_complete(&bench.run(id).await, &spec);
}

#[tokio::test]
async fn waits_while_the_computer_is_offline() {
    // Reserve a port, then close it: connecting fails until a server appears there.
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let platform = Arc::new(FakePlatform::default());
    platform.offline.store(true, Ordering::SeqCst);
    let bench = Bench::with(|c| {
        c.platform = platform.clone();
        c.retry.max_attempts = 0;
    })
    .await;
    let spec = FileSpec::new(MB);
    let id = bench
        .add(&format!("http://127.0.0.1:{port}/late.bin"))
        .await;
    let mut events = bench.engine.subscribe();
    bench.engine.start(id).await.unwrap();
    timeout(Duration::from_secs(10), async {
        while !matches!(events.recv().await, Ok(Event::WaitingForNetwork { .. })) {}
    })
    .await
    .unwrap();

    let server = TestServer::bind(port, None, false).await.unwrap();
    server.add("/late.bin", spec.clone());
    platform.offline.store(false, Ordering::SeqCst);
    assert_complete(&bench.settled(id).await, &spec);
}

/// A minimal proxy: HTTP `CONNECT`, HTTP with full URLs, and SOCKS5 without a password.
async fn start_proxy() -> (u16, Arc<AtomicU64>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let used = Arc::new(AtomicU64::new(0));
    let counter = used.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let _ = serve_proxy(stream).await;
            });
        }
    });
    (port, used)
}

async fn serve_proxy(mut client: TcpStream) -> io::Result<()> {
    let first = client.read_u8().await?;
    if first == 5 {
        let methods = client.read_u8().await?;
        client.read_exact(&mut vec![0; methods as usize]).await?;
        client.write_all(&[5, 0]).await?;
        let mut request = [0; 4];
        client.read_exact(&mut request).await?;
        let host = match request[3] {
            1 => std::net::Ipv4Addr::from(client.read_u32().await?).to_string(),
            3 => {
                let mut name = vec![0; client.read_u8().await? as usize];
                client.read_exact(&mut name).await?;
                String::from_utf8(name).unwrap()
            }
            other => panic!("address type {other}"),
        };
        let port = client.read_u16().await?;
        let mut target = TcpStream::connect((host, port)).await?;
        client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        copy_bidirectional(&mut client, &mut target).await?;
        return Ok(());
    }

    let mut head = vec![first];
    while !head.ends_with(b"\r\n\r\n") {
        head.push(client.read_u8().await?);
    }
    let text = String::from_utf8(head.clone()).unwrap();
    // Base64 of "me:secret".
    if !text
        .to_lowercase()
        .contains("proxy-authorization: basic bwu6c2vjcmv0")
    {
        return client
            .write_all(b"HTTP/1.1 407 Login\r\nContent-Length: 0\r\n\r\n")
            .await;
    }
    let target = text.split(' ').nth(1).unwrap();
    if text.starts_with("CONNECT ") {
        let mut target = TcpStream::connect(target).await?;
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
        copy_bidirectional(&mut client, &mut target).await?;
    } else {
        let host = target
            .strip_prefix("http://")
            .expect("full URL")
            .split('/')
            .next()
            .unwrap();
        // The test server understands full URLs too, so the request can pass unchanged.
        let mut target = TcpStream::connect(host).await?;
        target.write_all(&head).await?;
        copy_bidirectional(&mut client, &mut target).await?;
    }
    Ok(())
}

#[tokio::test]
async fn proxies_carry_all_traffic() {
    let plain = TestServer::start().await;
    let secure = TestServer::start_tls().await;
    let spec = FileSpec::new(2 * MB);
    let urls = [
        plain.add("/p.bin", spec.clone()),
        secure.add("/s.bin", spec.clone()),
    ];
    let (port, used) = start_proxy().await;
    for proxy in [
        format!("http://me:secret@127.0.0.1:{port}"),
        format!("socks5://127.0.0.1:{port}"),
    ] {
        let bench = Bench::with(|c| {
            c.proxy = ProxySetting::Manual(Proxy::parse(&proxy).unwrap());
            c.extra_roots = vec![secure.certificate().unwrap()];
        })
        .await;
        for url in &urls {
            let before = used.load(Ordering::SeqCst);
            let id = bench.add(url).await;
            assert_complete(&bench.run(id).await, &spec);
            assert!(used.load(Ordering::SeqCst) > before, "{proxy} was not used");
        }
    }

    let wrong = format!("http://me:wrong@127.0.0.1:{port}");
    let bench = Bench::with(|c| {
        c.proxy = ProxySetting::Manual(Proxy::parse(&wrong).unwrap());
        c.extra_roots = vec![secure.certificate().unwrap()];
    })
    .await;
    let id = bench.add(&urls[1]).await;
    assert_failed(&bench.run(id).await, ErrorKind::Proxy);
}
