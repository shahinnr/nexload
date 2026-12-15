//! Queues, schedules, folders by type, replacing files, and statistics.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nexload_engine::platform::{Date, DateTime, NativePlatform, NetworkInterface, Platform};
use nexload_engine::{
    AddDownload, DownloadId, Engine, EngineConfig, Event, FolderRule, MAIN_QUEUE, ProxySetting,
    QueueId, QueueSettings, Schedule, State, SystemProxy, WhenDone,
};
use nexload_testserver::{FileSpec, TestServer, first_mismatch};
use tempfile::TempDir;
use tokio::net::TcpSocket;
use tokio::sync::broadcast;
use tokio::time::{sleep, timeout};

const MB: u64 = 1 << 20;

/// The real disk with a clock that the tests set.
#[derive(Debug, Default)]
struct Clock {
    /// Minutes after the beginning of 2026, a Thursday.
    minutes: AtomicU64,
}

impl Clock {
    fn set(&self, day: u64, hour: u64, minute: u64) {
        let minutes = ((day - 1) * 24 + hour) * 60 + minute;
        self.minutes.store(minutes, Ordering::SeqCst);
    }
}

impl Platform for Clock {
    fn allocate(&self, file: &File, len: u64) -> io::Result<()> {
        NativePlatform.allocate(file, len)
    }
    fn free_space(&self, directory: &Path) -> io::Result<u64> {
        NativePlatform.free_space(directory)
    }
    fn write_at(&self, file: &File, data: &[u8], offset: u64) -> io::Result<()> {
        NativePlatform.write_at(file, data, offset)
    }
    fn rename_new(&self, from: &Path, to: &Path) -> io::Result<()> {
        NativePlatform.rename_new(from, to)
    }
    fn mark_from_internet(&self, file: &Path) -> io::Result<()> {
        NativePlatform.mark_from_internet(file)
    }
    fn is_online(&self) -> bool {
        true
    }
    fn system_proxy(&self) -> Option<SystemProxy> {
        None
    }
    fn scripted_proxy(&self, _: &str) -> io::Result<Option<Vec<String>>> {
        Ok(None)
    }
    fn interfaces(&self) -> io::Result<Vec<NetworkInterface>> {
        Ok(Vec::new())
    }
    fn bind_to_interface(&self, _: &TcpSocket, _: &NetworkInterface, _: bool) -> io::Result<()> {
        Ok(())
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
        let minutes = self.minutes.load(Ordering::SeqCst) as u16;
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

struct Bench {
    dir: TempDir,
    engine: Engine,
    clock: Arc<Clock>,
    events: broadcast::Receiver<Event>,
    server: TestServer,
}

impl Bench {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(Clock::default());
        clock.set(1, 12, 0);
        let engine = open(&dir, &clock).await;
        engine.run_queues(&[]).await.unwrap();
        Self {
            events: engine.subscribe(),
            engine,
            clock,
            dir,
            server: TestServer::start().await,
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    /// A file that takes long enough to look at what else happens.
    fn slow(&self, name: &str) -> AddDownload {
        self.file(name, slow(MB, 2 * MB))
    }

    fn file(&self, name: &str, spec: FileSpec) -> AddDownload {
        AddDownload {
            url: self.server.add(&format!("/{name}"), spec),
            directory: self.folder(),
            connections: Some(1),
            ..AddDownload::default()
        }
    }

    async fn start(&self, request: AddDownload) -> DownloadId {
        let id = self.engine.add(request).await.unwrap();
        self.engine.start(id).await.unwrap();
        id
    }

    async fn state(&self, id: DownloadId) -> State {
        self.engine.get(id).await.unwrap().state
    }

    async fn wait_for(&self, id: DownloadId, state: State) {
        timeout(Duration::from_secs(20), async {
            while self.state(id).await != state {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("download {id} never became {state:?}"));
    }

    async fn finished(&mut self) -> (QueueId, WhenDone) {
        timeout(Duration::from_secs(20), async {
            loop {
                if let Ok(Event::QueueFinished { queue, when_done }) = self.events.recv().await {
                    return (queue, when_done);
                }
            }
        })
        .await
        .expect("the queue did not finish")
    }

    async fn is_running(&self, queue: QueueId) -> bool {
        let queues = self.engine.queues().await.unwrap();
        queues.iter().find(|q| q.id == queue).unwrap().running
    }
}

async fn open(dir: &TempDir, clock: &Arc<Clock>) -> Engine {
    let mut config = EngineConfig::with_platform(dir.path().join("test.db"), clock.clone());
    config.proxy = ProxySetting::Direct;
    for _ in 0..100 {
        if let Ok(engine) = Engine::open(config.clone()).await {
            return engine;
        }
        // The previous engine is still closing the database.
        sleep(Duration::from_millis(20)).await;
    }
    panic!("cannot open the database");
}

fn slow(size: u64, bytes_per_second: u64) -> FileSpec {
    FileSpec {
        connection_bps: Some(bytes_per_second),
        ..FileSpec::new(size)
    }
}

fn settings(name: &str, max_active: u32) -> QueueSettings {
    QueueSettings {
        name: name.into(),
        max_active,
        ..QueueSettings::default()
    }
}

#[tokio::test]
async fn a_queue_keeps_its_limit_and_order() {
    let mut bench = Bench::new().await;
    let queue = bench.engine.add_queue(settings("One", 1)).await.unwrap();
    let mut ids = Vec::new();
    for name in ["a.bin", "b.bin", "c.bin"] {
        let request = AddDownload {
            queue: Some(queue),
            ..bench.slow(name)
        };
        ids.push(bench.start(request).await);
    }
    let [a, b, c] = ids[..] else { unreachable!() };
    bench.wait_for(a, State::Active).await;
    assert_eq!(bench.state(b).await, State::Waiting);
    bench.engine.set_place(c, true).await.unwrap();

    // The main queue is not affected, and nobody has to wait who is told not to.
    let other = bench.start(bench.slow("other.bin")).await;
    bench.wait_for(other, State::Active).await;
    bench.wait_for(a, State::Completed).await;
    bench.wait_for(c, State::Active).await;
    assert_eq!(bench.state(b).await, State::Waiting);
    bench.engine.start_now(b).await.unwrap();
    assert_eq!(bench.state(b).await, State::Active);

    let mut done = [bench.finished().await.0, bench.finished().await.0];
    done.sort_unstable();
    assert_eq!(done, [MAIN_QUEUE, queue]);
    for id in [a, b, c, other] {
        assert_eq!(bench.state(id).await, State::Completed);
    }
}

#[tokio::test]
async fn pausing_makes_room_and_pausing_all_does_not() {
    let bench = Bench::new().await;
    let main = settings("", 1);
    bench.engine.change_queue(MAIN_QUEUE, main).await.unwrap();
    let a = bench.start(bench.slow("a.bin")).await;
    let b = bench.start(bench.slow("b.bin")).await;
    let c = bench.start(bench.slow("c.bin")).await;
    bench.wait_for(a, State::Active).await;
    bench.engine.pause(c).await.unwrap();
    assert_eq!(bench.state(c).await, State::Paused);
    bench.engine.pause(a).await.unwrap();
    bench.wait_for(b, State::Active).await;

    bench.engine.start(a).await.unwrap();
    bench.engine.pause_all().await.unwrap();
    sleep(Duration::from_millis(100)).await;
    for id in [a, b, c] {
        assert_eq!(bench.state(id).await, State::Paused);
    }
    // Starting the queue continues everything in it.
    bench.engine.start_queue(MAIN_QUEUE).await.unwrap();
    for id in [a, b, c] {
        bench.wait_for(id, State::Completed).await;
    }
}

#[tokio::test]
async fn a_stopped_queue_waits_also_after_a_restart() {
    let mut bench = Bench::new().await;
    let queue = bench.engine.add_queue(settings("Later", 2)).await.unwrap();
    let request = AddDownload {
        queue: Some(queue),
        ..bench.slow("a.bin")
    };
    let id = bench.start(request).await;
    bench.wait_for(id, State::Active).await;
    sleep(Duration::from_millis(200)).await;
    bench.engine.stop_queue(queue).await.unwrap();
    assert_eq!(bench.state(id).await, State::Waiting);

    bench.engine.shutdown().await;
    let (dir, clock) = (&bench.dir, &bench.clock);
    // The old engine must be gone before the database can be opened again.
    let spare = tempfile::tempdir().unwrap();
    bench.engine = open(&spare, clock).await;
    bench.engine = open(dir, clock).await;
    assert_eq!(bench.state(id).await, State::Waiting);
    bench.engine.run_queues(&[]).await.unwrap();
    sleep(Duration::from_millis(100)).await;
    assert_eq!(bench.state(id).await, State::Waiting, "still stopped");
    bench.engine.start_queue(queue).await.unwrap();
    bench.wait_for(id, State::Completed).await;

    bench.engine.remove_queue(queue).await.unwrap();
    assert_eq!(bench.engine.get(id).await.unwrap().queue, MAIN_QUEUE);
    assert!(bench.engine.remove_queue(MAIN_QUEUE).await.is_err());
}

#[tokio::test]
async fn the_clock_starts_and_stops_a_queue() {
    let mut bench = Bench::new().await;
    let night = QueueSettings {
        schedule: Schedule {
            start: Some(2 * 60),
            stop: Some(6 * 60),
            days: Schedule::EVERY_DAY,
        },
        when_done: WhenDone::ShutDown,
        ..settings("Night", 1)
    };
    let queue = bench.engine.add_queue(night).await.unwrap();
    assert!(!bench.is_running(queue).await, "it is noon");
    let in_queue = |request| AddDownload {
        queue: Some(queue),
        ..request
    };
    let long = bench.file("a.bin", slow(MB, MB / 4));
    let a = bench.start(in_queue(long)).await;
    // Never started, only added. The schedule takes care of it, too.
    let b = bench.engine.add(in_queue(bench.slow("b.bin"))).await;
    let b = b.unwrap();
    sleep(Duration::from_millis(100)).await;
    assert_eq!(bench.state(a).await, State::Waiting);

    bench.clock.set(2, 2, 1);
    bench.wait_for(a, State::Active).await;
    bench.clock.set(2, 6, 0);
    bench.wait_for(a, State::Waiting).await;
    assert!(!bench.is_running(queue).await);
    bench.clock.set(3, 2, 30);
    assert_eq!(bench.finished().await, (queue, WhenDone::ShutDown));
    for id in [a, b] {
        assert_eq!(bench.state(id).await, State::Completed);
    }
    assert!(!bench.is_running(queue).await, "new files wait for a night");
}

#[tokio::test]
async fn files_go_to_the_folder_of_their_type() {
    let bench = Bench::new().await;
    let music = bench.dir.path().join("Music");
    bench.engine.set_folder_rules(vec![FolderRule {
        extensions: vec!["mp3".into()],
        directory: music.clone(),
    }]);
    // The address says nothing; only the server knows the name.
    let song = FileSpec {
        content_disposition: Some(b"attachment; filename=\"Song.MP3\"".to_vec()),
        ..FileSpec::new(1000)
    };
    for (name, spec, expected) in [
        ("get", song, music.join("Song.MP3")),
        ("b.txt", FileSpec::new(1000), bench.folder().join("b.txt")),
    ] {
        let request = AddDownload {
            sort: true,
            ..bench.file(name, spec)
        };
        let id = bench.start(request).await;
        bench.wait_for(id, State::Completed).await;
        let download = bench.engine.get(id).await.unwrap();
        assert_eq!(download.path().unwrap(), expected);
        assert!(expected.is_file());
    }
}

#[tokio::test]
async fn an_existing_file_is_replaced_only_on_request() {
    let bench = Bench::new().await;
    let spec = FileSpec::new(5000);
    let path = bench.folder().join("a.bin");
    std::fs::create_dir_all(bench.folder()).unwrap();
    std::fs::write(&path, "old").unwrap();

    let request = bench.file("a.bin", spec.clone());
    let url = request.url.clone();
    assert!(bench.engine.find_same(&url, None).await.unwrap().is_empty());
    let kept = bench.start(request.clone()).await;
    bench.wait_for(kept, State::Completed).await;
    assert_eq!(std::fs::read(&path).unwrap(), b"old");

    let replaced = bench
        .start(AddDownload {
            overwrite: true,
            ..request
        })
        .await;
    bench.wait_for(replaced, State::Completed).await;
    assert_eq!(
        bench.engine.get(replaced).await.unwrap().path(),
        Some(path.clone())
    );
    let mut file = File::open(&path).unwrap();
    let mismatch = first_mismatch(&mut file, spec.seed, spec.size);
    assert_eq!(mismatch.unwrap(), None);

    let same = bench.engine.find_same(&url, None).await.unwrap();
    assert_eq!(
        same.iter().map(|d| d.id).collect::<Vec<_>>(),
        [replaced, kept]
    );
    let same = bench
        .engine
        .find_same("http://other/", Some(&path))
        .await
        .unwrap();
    assert_eq!(same.len(), 1);
}

#[tokio::test]
async fn statistics_are_collected() {
    let bench = Bench::new().await;
    let request = AddDownload {
        connections: Some(4),
        ..bench.file("a.bin", slow(12 * MB, MB))
    };
    let id = bench.start(request).await;
    bench.wait_for(id, State::Completed).await;
    let since = Date {
        year: 2026,
        month: 1,
        day: 1,
    };
    let found = bench.engine.statistics(since, 5).await.unwrap();
    let [(day, figures)] = found.days[..] else {
        panic!("{found:?}");
    };
    assert_eq!(day, since);
    assert!((11 * MB..13 * MB).contains(&figures.bytes), "{figures:?}");
    assert!((2..6).contains(&figures.seconds), "{figures:?}");
    assert!(figures.peak > 2 * MB, "{figures:?}");
    // One connection would need 12 seconds instead of 3.
    assert!((4..=10).contains(&figures.saved), "{figures:?}");
    let (host, bytes) = &found.hosts[0];
    assert_eq!(host, "127.0.0.1");
    assert!((11 * MB..=13 * MB).contains(bytes), "{bytes}");
}
