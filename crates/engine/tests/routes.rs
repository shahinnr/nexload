//! Mirrors, several server addresses, several network interfaces, encrypted DNS, data
//! caps, refreshed links, checksums, sequential mode and files inside archives.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::net::IpAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use nexload_engine::platform::{
    Date, DateTime, InterfaceKind, NativePlatform, NetworkInterface, Platform,
};
use nexload_engine::{
    AddDownload, Addresses, DataCap, DnsSetting, Download, DownloadId, Engine, EngineConfig,
    ErrorKind, Event, MeteredRule, NetworkSettings, ProxySetting, Resolve, RetryPolicy, State,
    SystemProxy, parse_metalink,
};
use nexload_testserver::{FileSpec, TestServer, first_mismatch};
use tempfile::TempDir;
use tokio::net::TcpSocket;
use tokio::sync::broadcast::Receiver;
use tokio::time::{sleep, timeout};

const MB: u64 = 1 << 20;

/// Network adapters and traffic as the tests want them; the disk is real.
#[derive(Debug, Default)]
struct FakePlatform {
    interfaces: Mutex<Vec<NetworkInterface>>,
    /// What the computer received besides our downloads.
    foreign: AtomicU64,
}

impl FakePlatform {
    /// Interfaces on the given loopback addresses. Binding to one of them makes the
    /// server see that address, as with real adapters.
    fn with(addresses: &[(&str, [u8; 4])]) -> Arc<Self> {
        let platform = Self::default();
        *platform.interfaces.lock().unwrap() = addresses
            .iter()
            .enumerate()
            .map(|(i, &(name, address))| NetworkInterface {
                id: name.into(),
                name: name.into(),
                index: i as u32 + 1,
                ipv4: Some(address.into()),
                ipv6: None,
                kind: InterfaceKind::Ethernet,
                metered: false,
            })
            .collect();
        Arc::new(platform)
    }
}

impl Platform for FakePlatform {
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
        Some(self.foreign.load(Ordering::SeqCst))
    }
    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        NativePlatform.protect(data)
    }
    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        NativePlatform.unprotect(data)
    }
    fn local_time(&self) -> DateTime {
        DateTime {
            date: Date {
                year: 2026,
                month: 1,
                day: 1,
            },
            hour: 12,
            minute: 0,
        }
    }
}

/// Finds every name at the given addresses.
#[derive(Debug)]
struct FixedResolver(Vec<IpAddr>);

impl Resolve for FixedResolver {
    fn resolve<'a>(&'a self, _: &'a str) -> BoxFuture<'a, nexload_engine::Result<Addresses>> {
        let addresses = self.0.clone();
        Box::pin(async move {
            Ok(Addresses {
                addresses,
                valid_for: Duration::from_secs(60),
            })
        })
    }
}

fn resolver(addresses: &[[u8; 4]]) -> DnsSetting {
    let addresses = addresses.iter().map(|&a| a.into()).collect();
    DnsSetting::Custom(Arc::new(FixedResolver(addresses)))
}

struct Bench {
    dir: TempDir,
    engine: Engine,
    events: Receiver<Event>,
}

impl Bench {
    async fn with(change: impl FnOnce(&mut EngineConfig)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut config = EngineConfig::new(dir.path().join("test.db"));
        config.platform = Arc::new(FakePlatform::default());
        config.proxy = ProxySetting::Direct;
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
        let events = engine.subscribe();
        Self {
            dir,
            engine,
            events,
        }
    }

    async fn new() -> Self {
        Self::with(|_| {}).await
    }

    fn request(&self, url: &str) -> AddDownload {
        AddDownload {
            url: url.into(),
            directory: self.dir.path().join("out"),
            ..AddDownload::default()
        }
    }

    async fn add(&self, url: &str, change: impl FnOnce(&mut AddDownload)) -> DownloadId {
        let mut request = self.request(url);
        change(&mut request);
        self.engine.add(request).await.unwrap()
    }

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

    /// Waits for an event that happens from now on, or already did.
    async fn event<T>(&mut self, mut wanted: impl FnMut(&Event) -> Option<T>) -> T {
        timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(event) = self.events.recv().await
                    && let Some(found) = wanted(&event)
                {
                    return found;
                }
            }
        })
        .await
        .expect("the event did not happen")
    }

    async fn reached(&mut self, bytes: u64) {
        self.event(|e| match e {
            Event::Progress(p) => (p.downloaded >= bytes).then_some(()),
            _ => None,
        })
        .await;
    }
}

#[track_caller]
fn assert_complete(download: &Download, spec: &FileSpec) {
    assert_eq!(download.state, State::Completed, "{:?}", download.error);
    let mut file = File::open(download.path().unwrap()).unwrap();
    let mismatch = first_mismatch(&mut file, spec.seed, spec.size).unwrap();
    assert_eq!(mismatch, None, "file is wrong at this offset");
}

#[track_caller]
fn assert_stopped(download: &Download, state: State, kind: ErrorKind) {
    assert_eq!(download.state, state, "{:?}", download.error);
    assert_eq!(download.error.as_ref().map(|e| e.kind), Some(kind));
}

#[tokio::test]
async fn mirrors_share_the_work() {
    let (a, b) = (TestServer::start().await, TestServer::start().await);
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    let first = a.add("/file", spec.clone());
    let second = b.add("/copy", spec.clone());
    let bench = Bench::new().await;
    let id = bench.add(&first, |r| r.mirrors = vec![second]).await;
    assert_complete(&bench.run(id).await, &spec);
    for server in [&a, &b] {
        assert!(server.stats().body_bytes() > 2 * MB);
    }
}

#[tokio::test]
async fn a_mirror_with_another_file_is_not_used() {
    let (a, b) = (TestServer::start().await, TestServer::start().await);
    let mut spec = FileSpec::new(4 * MB);
    spec.connection_bps = Some(MB);
    let first = a.add("/file", spec.clone());
    let mut other = spec.clone();
    other.etag = Some("\"v2\"".into());
    other.seed += 1;
    let second = b.add("/copy", other);
    let mut bench = Bench::new().await;
    let id = bench
        .add(&first, |r| r.mirrors = vec![second.clone()])
        .await;
    assert_complete(&bench.run(id).await, &spec);
    assert!(b.stats().body_bytes() <= 1, "only the probe");
    let dropped = bench
        .event(|e| match e {
            Event::SourceDropped { url, .. } => Some(url.clone()),
            _ => None,
        })
        .await;
    assert_eq!(dropped, second);
}

#[tokio::test]
async fn mirrors_replace_a_server_that_goes_away() {
    let (a, b) = (TestServer::start().await, TestServer::start().await);
    let mut spec = FileSpec::new(6 * MB);
    spec.connection_bps = Some(MB / 2);
    let first = a.add("/file", spec.clone());
    let second = b.add("/copy", spec.clone());
    let mut bench = Bench::new().await;
    let id = bench.add(&first, |_| {}).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(MB).await;
    bench.engine.add_mirror(id, &second).await.unwrap();
    bench.reached(2 * MB).await;
    drop(a);
    assert_complete(&bench.settled(id).await, &spec);
    assert!(b.stats().body_bytes() > MB);
}

#[tokio::test]
async fn a_dead_address_does_not_prevent_the_start() {
    let server = TestServer::start().await;
    let spec = FileSpec::new(2 * MB);
    let good = server.add("/file", spec.clone());
    let bench = Bench::new().await;
    let missing = server.url("/missing");
    let id = bench.add(&missing, |r| r.mirrors = vec![good]).await;
    assert_complete(&bench.run(id).await, &spec);
}

#[tokio::test]
async fn a_metalink_gives_mirrors_and_a_checksum() {
    let (a, b) = (TestServer::start().await, TestServer::start().await);
    let spec = FileSpec::with_body(vec![7; 3 * MB as usize]);
    // Different ETags and no dates: only the checksum shows that these are the same.
    let mut second = spec.clone();
    second.etag = Some("\"other\"".into());
    let xml = format!(
        "<metalink xmlns='urn:ietf:params:xml:ns:metalink'><file name='seven.bin'>
           <hash type='sha-256'>{}</hash>
           <url priority='1'>{}</url><url priority='2'>{}</url></file></metalink>",
        "00".repeat(32),
        a.add("/7", spec.clone()),
        b.add("/7", second),
    );
    let mut file = parse_metalink(&xml).unwrap().remove(0);
    let bench = Bench::new().await;
    let request = |file: &nexload_engine::MetalinkFile| AddDownload {
        file_name: Some(file.name.clone()),
        mirrors: file.urls[1..].to_vec(),
        checksum: file.checksum.clone(),
        ..bench.request(&file.urls[0])
    };
    let id = bench.engine.add(request(&file)).await.unwrap();
    let download = bench.run(id).await;
    assert_stopped(&download, State::Failed, ErrorKind::ChecksumMismatch);
    assert!(!download.path().unwrap().exists());

    // With the right checksum, the data that is already here is enough.
    let before = a.stats().body_bytes() + b.stats().body_bytes();
    file.checksum = Some(sha256_of_sevens(3 * MB as usize));
    bench
        .engine
        .set_checksum(id, file.checksum.clone())
        .await
        .unwrap();
    let download = bench.run(id).await;
    assert_eq!(download.state, State::Completed, "{:?}", download.error);
    assert_eq!(a.stats().body_bytes() + b.stats().body_bytes(), before);
    let id = bench.engine.add(request(&file)).await.unwrap();
    assert_eq!(bench.run(id).await.state, State::Completed);
}

fn sha256_of_sevens(len: usize) -> nexload_engine::Checksum {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(vec![7; len]);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    hex.parse().unwrap()
}

const IPS: [[u8; 4]; 3] = [[127, 0, 0, 1], [127, 0, 0, 2], [127, 0, 0, 3]];

fn named_url(server: &TestServer, path: &str) -> String {
    format!("http://cdn.test:{}{path}", server.address().port())
}

#[tokio::test]
async fn connections_are_spread_over_server_addresses() {
    let server = TestServer::start_on(&IPS).await;
    let mut spec = FileSpec::new(9 * MB);
    spec.connection_bps = Some(MB);
    server.add("/file", spec.clone());
    let bench = Bench::with(|c| c.dns = resolver(&IPS)).await;
    let id = bench.add(&named_url(&server, "/file"), |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);
    // Visitors come from 127.0.0.1, so only the other two can be told apart.
    for ip in &IPS[1..] {
        assert!(server.stats().body_bytes_of(*ip) > MB, "{ip:?}");
    }
}

#[tokio::test]
async fn bad_server_addresses_are_dropped() {
    let server = TestServer::start_on(&IPS).await;
    let mut spec = FileSpec::new(9 * MB);
    spec.connection_bps = Some(MB);
    spec.outdated_at = Some(IPS[1].into());
    spec.missing_at = Some(IPS[2].into());
    server.add("/file", spec.clone());
    // 127.0.0.9 is in the DNS as well, but nobody listens there.
    let mut all = IPS.to_vec();
    all.push([127, 0, 0, 9]);
    let bench = Bench::with(|c| c.dns = resolver(&all)).await;
    let id = bench.add(&named_url(&server, "/file"), |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);
}

const LAN: [u8; 4] = [127, 0, 0, 1];
const PHONE: [u8; 4] = [127, 0, 0, 5];

fn bonding() -> NetworkSettings {
    NetworkSettings {
        bonding: true,
        ..NetworkSettings::default()
    }
}

#[tokio::test]
async fn several_interfaces_work_together() {
    let server = TestServer::start_on(&[[127, 0, 0, 2]]).await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/file", spec.clone());
    let platform = FakePlatform::with(&[("lan", LAN), ("phone", PHONE)]);
    let mut bench = Bench::with(|c| c.platform = platform.clone()).await;

    // Only with the user's permission.
    let id = bench.add(&url, |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);
    assert_eq!(server.stats().body_bytes_of(PHONE), 0);

    bench.engine.set_network(bonding());
    bench.events = bench.engine.subscribe();
    let id = bench.add(&url, |_| {}).await;
    bench.engine.start(id).await.unwrap();
    let shares = bench
        .event(|e| match e {
            Event::Progress(p) if p.downloaded > 4 * MB => Some(p.interfaces.clone()),
            _ => None,
        })
        .await;
    assert_eq!(shares.len(), 2);
    assert!(shares.iter().all(|s| s.connections > 0), "{shares:?}");
    assert_complete(&bench.settled(id).await, &spec);
    let by_phone = server.stats().body_bytes_of(PHONE);
    assert!(by_phone > 2 * MB, "{by_phone}");

    // The counters see a little more than the file: headers and wasted pieces.
    let status = bench.engine.interfaces();
    let used = status[1].used.session;
    assert!((by_phone..by_phone * 11 / 10).contains(&used), "{used}");
}

#[tokio::test]
async fn an_interface_the_server_refuses_is_not_used_again() {
    let server = TestServer::start_on(&[[127, 0, 0, 2]]).await;
    let mut spec = FileSpec::new(6 * MB);
    spec.connection_bps = Some(MB);
    spec.reject_visitor = Some(PHONE.into());
    let url = server.add("/file", spec.clone());
    let platform = FakePlatform::with(&[("lan", LAN), ("phone", PHONE)]);
    let mut bench = Bench::with(|c| c.platform = platform.clone()).await;
    bench.engine.set_network(bonding());
    let id = bench.add(&url, |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);
    let dropped = bench
        .event(|e| match e {
            Event::InterfaceDropped { interface, .. } => Some(interface.clone()),
            _ => None,
        })
        .await;
    assert_eq!(dropped, "phone");

    let used = bench.engine.interfaces()[1].used.session;
    let id = bench.add(&url, |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);
    let again = bench.engine.interfaces()[1].used.session;
    assert_eq!(used, again, "the server is remembered");
}

#[tokio::test]
async fn work_moves_on_when_an_interface_disappears() {
    let server = TestServer::start_on(&[[127, 0, 0, 2]]).await;
    // Interfaces are listed every 5 seconds, so this has to take a while.
    let mut spec = FileSpec::new(100 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/file", spec.clone());
    let platform = FakePlatform::with(&[("lan", LAN), ("phone", PHONE)]);
    let mut bench = Bench::with(|c| c.platform = platform.clone()).await;
    bench.engine.set_network(bonding());
    let id = bench.add(&url, |_| {}).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(4 * MB).await;
    // The preferred one goes, and the other takes its place.
    platform.interfaces.lock().unwrap().remove(0);
    let alone = bench
        .event(|e| match e {
            Event::Progress(p) => {
                let busy: Vec<_> = p.interfaces.iter().filter(|i| i.connections > 0).collect();
                (busy.len() == 1 && busy[0].connections >= 7).then(|| busy[0].name.clone())
            }
            _ => None,
        })
        .await;
    assert_eq!(alone, "phone");
    assert_complete(&bench.settled(id).await, &spec);
}

#[tokio::test]
async fn a_used_up_data_cap_pauses_the_download() {
    let server = TestServer::start_on(&[[127, 0, 0, 2]]).await;
    let mut spec = FileSpec::new(10 * MB);
    spec.connection_bps = Some(MB / 2);
    let url = server.add("/file", spec.clone());
    // The system's choice is not tied to an address, so here that is 127.0.0.1.
    let platform = FakePlatform::with(&[("phone", LAN)]);
    let bench = Bench::with(|c| c.platform = platform).await;
    let mut settings = NetworkSettings::default();
    let cap = DataCap {
        day: Some(3 * MB),
        ..DataCap::default()
    };
    settings.caps.insert("phone".into(), cap);
    bench.engine.set_network(settings.clone());
    let id = bench.add(&url, |_| {}).await;
    let download = bench.run(id).await;
    assert_stopped(&download, State::Paused, ErrorKind::DataCapReached);
    let status = bench.engine.interfaces().remove(0);
    assert_eq!(status.remaining, Some(0));
    let used = status.used.day;
    assert!((3 * MB..4 * MB).contains(&used), "{used}");

    // Starting again changes nothing until the user raises the cap.
    let download = bench.run(id).await;
    assert_stopped(&download, State::Paused, ErrorKind::DataCapReached);
    settings.caps.clear();
    bench.engine.set_network(settings);
    assert_complete(&bench.run(id).await, &spec);
}

#[tokio::test]
async fn work_moves_on_when_a_data_cap_is_used_up() {
    let server = TestServer::start_on(&[[127, 0, 0, 2]]).await;
    let mut spec = FileSpec::new(16 * MB);
    spec.connection_bps = Some(MB / 2);
    let url = server.add("/file", spec.clone());
    let platform = FakePlatform::with(&[("lan", LAN), ("phone", PHONE)]);
    let bench = Bench::with(|c| c.platform = platform).await;
    let mut settings = bonding();
    let cap = DataCap {
        day: Some(2 * MB),
        ..DataCap::default()
    };
    settings.caps.insert("phone".into(), cap);
    bench.engine.set_network(settings);
    let id = bench.add(&url, |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);
    let phone = bench.engine.interfaces().remove(1);
    assert_eq!(phone.remaining, Some(0));
    let used = phone.used.day;
    assert!((2 * MB..3 * MB).contains(&used), "{used}");
}

#[tokio::test]
async fn metered_networks_are_avoided_or_slowed_down() {
    let server = TestServer::start_on(&[[127, 0, 0, 2]]).await;
    let spec = FileSpec::new(3 * MB);
    let url = server.add("/file", spec.clone());
    let platform = FakePlatform::with(&[("phone", LAN)]);
    platform.interfaces.lock().unwrap()[0].metered = true;
    let bench = Bench::with(|c| c.platform = platform).await;
    let rule = |metered| NetworkSettings {
        metered,
        ..NetworkSettings::default()
    };
    bench.engine.set_network(rule(MeteredRule::Avoid));
    let id = bench.add(&url, |_| {}).await;
    let download = bench.run(id).await;
    assert_stopped(&download, State::Paused, ErrorKind::MeteredConnection);
    assert_eq!(server.stats().requests(), 0);

    bench.engine.set_network(rule(MeteredRule::Limit(MB)));
    let begin = std::time::Instant::now();
    assert_complete(&bench.run(id).await, &spec);
    let elapsed = begin.elapsed().as_secs_f64();
    // Without the limit it would take a fraction of a second.
    assert!((2.3..15.0).contains(&elapsed), "{elapsed}");
}

#[tokio::test]
async fn smart_mode_makes_room_for_others() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(400 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/file", spec);
    let platform = Arc::new(FakePlatform::default());
    let mut bench = Bench::with(|c| c.platform = platform.clone()).await;
    bench.engine.set_smart_mode(true);
    let id = bench.add(&url, |_| {}).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(8 * MB).await;
    // Another program starts to receive 20 MB/s, on top of our 8.
    let noise = tokio::spawn(async move {
        loop {
            platform.foreign.fetch_add(28 * MB / 10, Ordering::SeqCst);
            sleep(Duration::from_millis(100)).await;
        }
    });
    let slow = bench
        .event(|e| match e {
            Event::Progress(p) => (p.bytes_per_second < 4 * MB).then_some(p.bytes_per_second),
            _ => None,
        })
        .await;
    assert!(slow > 0);
    noise.abort();
    bench
        .event(|e| match e {
            Event::Progress(p) => (p.bytes_per_second > 6 * MB).then_some(()),
            _ => None,
        })
        .await;
    bench.engine.cancel(id).await.unwrap();
}

#[tokio::test]
async fn encrypted_dns_is_used_for_names() {
    let server = TestServer::start().await;
    let spec = FileSpec::new(MB);
    server.add("/file", spec.clone());
    // A reply with one address record, 127.0.0.1. It also answers the question for IPv6
    // addresses correctly: there are none in it.
    let mut reply = vec![0, 0, 0x81, 0x80, 0, 0, 0, 1, 0, 0, 0, 0];
    reply.extend([3, b'c', b'd', b'n', 4, b't', b'e', b's', b't', 0]);
    reply.extend([0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 127, 0, 0, 1]);
    let dns = TestServer::start_tls().await;
    let service = dns.add("/dns-query", FileSpec::with_body(reply));
    let bench = Bench::with(|c| {
        c.dns = DnsSetting::Https(service);
        c.extra_roots = vec![dns.certificate().unwrap()];
    })
    .await;
    let id = bench.add(&named_url(&server, "/file"), |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);
    assert_eq!(
        dns.stats().requests(),
        2,
        "one per address family, then cached"
    );

    // No silent return to the system's DNS when the service is down.
    drop(dns);
    let url = format!("http://localhost:{}/file", server.address().port());
    let id = bench.add(&url, |_| {}).await;
    let download = bench.run(id).await;
    assert_stopped(&download, State::Failed, ErrorKind::Network);
    assert!(download.error.unwrap().message.contains("encrypted DNS"));
}

#[tokio::test]
async fn the_route_changes_while_the_engine_runs() {
    let server = TestServer::start().await;
    let spec = FileSpec::new(MB);
    server.add("/file", spec.clone());
    let bench = Bench::with(|c| c.dns = resolver(&[[127, 0, 0, 9]])).await;
    let url = named_url(&server, "/file");
    assert!(bench.engine.probe(&url, &[]).await.is_err());
    let engine = &bench.engine;
    engine
        .set_route(ProxySetting::Direct, resolver(&[[127, 0, 0, 1]]))
        .unwrap();
    let id = bench.add(&url, |_| {}).await;
    assert_complete(&bench.run(id).await, &spec);

    let dead = format!("http://127.0.0.9:{}", server.address().port());
    let dead = ProxySetting::Manual(nexload_engine::Proxy::parse(&dead).unwrap());
    engine.set_route(dead, DnsSetting::System).unwrap();
    let error = engine.probe(&url, &[]).await.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Proxy);
    let bad = DnsSetting::Https("http://1.1.1.1/".into());
    assert!(engine.set_route(ProxySetting::Direct, bad).is_err());

    assert_eq!(engine.setting("theme").await.unwrap(), None);
    for value in ["dark", "light"] {
        engine.save_setting("theme", value.into()).await.unwrap();
        assert_eq!(engine.setting("theme").await.unwrap().unwrap(), value);
    }
}

#[tokio::test]
async fn an_expired_link_can_be_replaced() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(8 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/old", spec.clone());
    let mut bench = Bench::new().await;
    let id = bench.add(&url, |_| {}).await;
    bench.engine.start(id).await.unwrap();
    bench.reached(3 * MB).await;
    bench.engine.pause(id).await.unwrap();
    server.update("/old", |s| s.fail_with = Some(403));
    let download = bench.run(id).await;
    assert_stopped(&download, State::Failed, ErrorKind::LinkExpired);

    let mut wrong = spec.clone();
    wrong.size += 1;
    let wrong = server.add("/wrong", wrong);
    let error = bench
        .engine
        .refresh_link(id, &wrong, Vec::new())
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::RemoteChanged);
    assert_eq!(bench.engine.get(id).await.unwrap().url, url, "unchanged");

    // The new link is on another server, with another ETag and a cookie.
    let other = TestServer::start_on(&[[127, 0, 0, 2]]).await;
    let mut moved = spec.clone();
    moved.etag = Some("\"elsewhere\"".into());
    moved.require_cookie = Some("key=1".into());
    let new = other.add("/new", moved);
    let cookie = vec![("Cookie".to_owned(), "key=1".to_owned())];
    bench.engine.refresh_link(id, &new, cookie).await.unwrap();
    assert_complete(&bench.settled(id).await, &spec);
    assert!(other.stats().body_bytes() < 6 * MB, "progress was kept");
}

#[tokio::test]
async fn sequential_mode_makes_videos_playable_early() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(32 * MB);
    spec.connection_bps = Some(MB);
    let url = server.add("/movie.mp4", spec.clone());
    let playable_at = async |sequential: bool| {
        let mut bench = Bench::new().await;
        let id = bench.add(&url, |r| r.sequential = sequential).await;
        bench.engine.start(id).await.unwrap();
        let progress = bench
            .event(|e| match e {
                Event::Progress(p) if p.playable => Some(p.clone()),
                _ => None,
            })
            .await;
        if sequential {
            let index = progress.segments.last().unwrap();
            assert_eq!(index.written, index.end, "the index at the end is there");
            assert_complete(&bench.settled(id).await, &spec);
        } else {
            bench.engine.cancel(id).await.unwrap();
        }
        progress.downloaded
    };
    let (in_order, at_once) = (playable_at(true).await, playable_at(false).await);
    assert!(in_order < 20 * MB, "{in_order}");
    assert!(in_order < at_once, "{in_order} {at_once}");
}

/// Builds a small archive by hand: (name, content, compressed, flags).
fn archive(files: &[(&str, &[u8], bool, u16)]) -> Vec<u8> {
    let (mut data, mut directory) = (vec![b'#'; 500_000], Vec::new());
    for &(name, content, compressed, flags) in files {
        let mut crc = flate2::Crc::new();
        crc.update(content);
        let packed = if compressed {
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
            encoder.write_all(content).unwrap();
            encoder.finish().unwrap()
        } else {
            content.to_vec()
        };
        let offset = data.len() as u32;
        let mut common = Vec::new();
        common.extend([20, 0]);
        common.extend(flags.to_le_bytes());
        common.extend([if compressed { 8 } else { 0 }, 0, 0, 0, 0, 0]);
        common.extend(crc.sum().to_le_bytes());
        common.extend((packed.len() as u32).to_le_bytes());
        common.extend((content.len() as u32).to_le_bytes());
        common.extend((name.len() as u16).to_le_bytes());
        // The local header has an extra field that the directory does not mention.
        data.extend(b"PK\x03\x04");
        data.extend(&common);
        data.extend([4, 0]);
        data.extend(name.as_bytes());
        data.extend([9, 9, 0, 0]);
        data.extend(&packed);
        directory.extend(b"PK\x01\x02\x14\x00");
        directory.extend(&common);
        directory.extend([0; 12]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let (count, offset) = (files.len() as u16, data.len() as u32);
    data.extend(&directory);
    data.extend(b"PK\x05\x06\0\0\0\0");
    data.extend(count.to_le_bytes());
    data.extend(count.to_le_bytes());
    data.extend((directory.len() as u32).to_le_bytes());
    data.extend(offset.to_le_bytes());
    data.extend([0, 0]);
    data
}

#[tokio::test]
async fn single_files_come_out_of_a_remote_archive() {
    let text = b"All work and no play makes Jack a dull boy. ".repeat(50_000);
    let noise: Vec<u8> = (0..3_000_000u32)
        .map(|i| (i.wrapping_mul(i) >> 7) as u8)
        .collect();
    let server = TestServer::start().await;
    let zip = archive(&[
        ("docs/", b"", false, 0),
        ("docs/jack.txt", &text, true, 0),
        ("unwanted.bin", &noise.repeat(2), false, 0),
        ("noise.bin", &noise, false, 0),
        ("empty", b"", false, 0),
        ("secret", b"x", false, 1),
    ]);
    let mut spec = FileSpec::with_body(zip.clone());
    spec.connection_bps = Some(MB / 4);
    let url = server.add("/all.zip", spec);
    let mut bench = Bench::new().await;
    let entries = bench.engine.zip_entries(&url, &[]).await.unwrap();
    let sizes: HashMap<_, _> = entries.iter().map(|e| (e.name.as_str(), e.size)).collect();
    assert_eq!(sizes["docs/jack.txt"], text.len() as u64);
    assert!(server.stats().body_bytes() < 300_000, "only the end");

    let names = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
    let request = bench.request(&url);
    let error = bench
        .engine
        .add_from_zip(request.clone(), &names(&["noise.bin", "secret"]))
        .await
        .unwrap_err();
    assert!(error.message.contains("encrypted"), "{error}");
    assert!(bench.engine.list().await.unwrap().is_empty());

    let wanted = names(&["docs/", "docs/jack.txt", "noise.bin", "empty"]);
    let ids = bench.engine.add_from_zip(request, &wanted).await.unwrap();
    assert_eq!(ids.len(), 3);
    // Pausing and resuming works as with any other download.
    bench.engine.start(ids[1]).await.unwrap();
    bench.reached(MB / 2).await;
    bench.engine.pause(ids[1]).await.unwrap();
    for &id in &ids {
        let download = bench.run(id).await;
        assert_eq!(download.state, State::Completed, "{:?}", download.error);
    }
    let out = bench.dir.path().join("out");
    let read = |name: &str| std::fs::read(out.join(name)).unwrap();
    assert!(read("docs/jack.txt") == text);
    assert!(read("noise.bin") == noise);
    assert!(read("empty").is_empty());
    let left: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 3, "no temporary files: {left:?}");
    // 3 MB of files, three times the end of the archive, and what was lost when pausing.
    let sent = server.stats().body_bytes();
    assert!(sent < zip.len() as u64 - 4_000_000, "{sent}");

    // A new version of the archive has its files in other places.
    let id = bench
        .engine
        .add_from_zip(bench.request(&url), &names(&["noise.bin"]))
        .await
        .unwrap()[0];
    server.update("/all.zip", |s| s.etag = Some("\"v2\"".into()));
    let download = bench.run(id).await;
    assert_stopped(&download, State::Failed, ErrorKind::RemoteChanged);
}
