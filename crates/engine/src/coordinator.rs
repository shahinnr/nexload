//! Hands segments of one download to connections and records what was written.

use std::fs::File;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant as StdInstant};

use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, sleep_until};
use tokio_util::sync::CancellationToken;

use crate::adaptive::{Controller, Tuning};
use crate::engine::MAX_CONNECTIONS;
use crate::events::{InterfaceShare, SpeedMeter};
use crate::http::{Connection, Response, Route, parse_url};
use crate::job::{Contact, Job, OFFLINE_INTERVAL, explain_refusal, single_segment};
use crate::limits::Permit;
use crate::network::Selection;
use crate::platform::NetworkInterface;
use crate::pool::Pool;
use crate::retry::{Reaction, reaction};
use crate::segment::{Lease, SegmentMap};
use crate::source::{Source, check_same_file, headers_for_mirror};
use crate::stats::time_saved;
use crate::store::{Download, KnownHost};
use crate::worker::{Ended, Transfer, Worker, WorkerDone};
use crate::writer::{self, Command, Message};
use crate::{Error, ErrorKind, Event, Progress, Result, SegmentProgress};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Segments may get this small near the end, where connections are slow.
const SMALLEST_SPLIT: u64 = 64 * 1024;

/// A connection below this part of the median speed counts as slow.
const SLOW_FRACTION: f64 = 0.3;
/// Speeds of younger connections are not judged.
const SLOW_MIN_AGE: Duration = Duration::from_secs(2);
/// How long a connection must be slow before it is replaced.
const SLOW_PATIENCE: Duration = Duration::from_secs(3);

/// A segment is fetched twice if its connection needs longer than this to finish it while
/// another connection has nothing to do.
const END_GAME_SECONDS: f64 = 1.0;

/// In sequential mode each connection fetches about this much at a time.
const BLOCK_SECONDS: u64 = 4;

const MB: u64 = 1 << 20;

/// An address of the file, and the servers behind it.
struct Origin {
    source: Arc<Source>,
    /// As the user wrote it.
    address: String,
    /// Empty until looked up, and always when a proxy is in between.
    servers: Pool<IpAddr>,
    /// Most connections this server accepts, once it complained.
    limit: Option<u32>,
    /// How much of what it sent is in the statistics.
    counted: u64,
}

impl Origin {
    fn new(source: Arc<Source>, address: String) -> Self {
        Self {
            source,
            address,
            servers: Pool::default(),
            limit: None,
            counted: 0,
        }
    }

    fn add_servers(&mut self, found: Vec<IpAddr>) {
        for address in found {
            if self.servers.iter().all(|(_, e)| e.item != address) {
                self.servers.add(address);
            }
        }
    }
}

/// A way out of this computer.
struct Gateway {
    /// `None` if the system could not list its interfaces.
    interface: Option<NetworkInterface>,
    /// Tie connections to it instead of following the system's routes.
    bind: bool,
}

impl Gateway {
    fn speaks(&self, address: &IpAddr) -> bool {
        !self.bind || self.interface.as_ref().is_none_or(|i| i.speaks(address))
    }
}

/// How one connection gets its data. The numbers are positions in the pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Path {
    source: usize,
    server: Option<usize>,
    gateway: usize,
}

/// Something found out in the background.
enum Discovery {
    Servers {
        source: usize,
        found: Result<Vec<IpAddr>>,
    },
    Mirror {
        address: String,
        found: Result<(Arc<Source>, Vec<IpAddr>)>,
    },
}

/// A place for one connection.
#[derive(Default)]
struct Slot {
    state: SlotState,
    /// Consecutive failures without a single byte in between.
    failures: u32,
    /// Bytes the whole download had received at the first of those failures.
    received_then: u64,
}

#[derive(Default)]
enum SlotState {
    #[default]
    Idle,
    Busy(Active),
    /// Waiting to try again.
    Cooling(Instant),
}

struct Active {
    lease: Lease,
    path: Path,
    stop: CancellationToken,
    since: StdInstant,
    meter: SpeedMeter,
    speed: f64,
    slow_since: Option<StdInstant>,
    _permit: Permit,
}

impl Active {
    /// Estimated time until the segment is done.
    fn seconds_left(&self) -> f64 {
        let left = self.lease.end().saturating_sub(self.lease.position());
        left as f64 / self.speed.max(1.0)
    }
}

impl Slot {
    fn active(&self) -> Option<&Active> {
        match &self.state {
            SlotState::Busy(active) => Some(active),
            _ => None,
        }
    }
}

/// Settings a user can change while the download runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LiveSettings {
    /// `None` finds the best number automatically.
    pub connections: Option<u32>,
    pub sequential: bool,
    pub mirrors: Vec<String>,
}

pub(crate) struct Coordinator<'a> {
    job: &'a Job,
    transfer: Arc<Transfer>,
    sources: Pool<Origin>,
    gateways: Pool<Gateway>,
    /// What the gateways were made from, to notice changes.
    selection: Option<Selection>,
    discoveries: JoinSet<Discovery>,
    /// Addresses that are in `sources`, being examined, or rejected.
    examined: Vec<String>,
    known: KnownHost,
    /// An interface was refused. Worth remembering if the download then succeeds.
    interface_refused: bool,
    has_checksum: bool,
    sequential: bool,
    /// Bytes at the end of the file that players need early.
    tail: u64,
    map: SegmentMap,
    slots: Vec<Slot>,
    controller: Controller,
    messages: mpsc::UnboundedReceiver<Message>,
    writer: tokio::task::JoinHandle<File>,
    workers: JoinSet<()>,
    idle_connections: Vec<(Path, Connection)>,
    whole: Option<Response>,
    settings: watch::Receiver<LiveSettings>,
    speed: SpeedMeter,
    bytes_per_second: u64,
    last_tick: StdInstant,
    next_replacement: StdInstant,
    replacements: u32,
    /// Set once a server without ranges has delivered the whole file.
    whole_done: bool,
    offline: bool,
    stopping: bool,
    failure: Option<Error>,
    write_failed: bool,
    /// Progress that becomes valid in the database once the running sync is done.
    checkpoint: Option<Vec<SegmentProgress>>,
    next_checkpoint: StdInstant,
}

impl<'a> Coordinator<'a> {
    /// `start` is the number of connections to begin with in automatic mode.
    pub fn start(
        job: &'a Job,
        record: &Download,
        contact: Contact,
        file: File,
        map: SegmentMap,
        start: u32,
        known: KnownHost,
    ) -> Self {
        let config = &job.config;
        let (sender, messages) = mpsc::unbounded_channel();
        // Only the writer holds the sender, so its death is noticed here.
        let (commands, writer) = writer::spawn(config.platform.clone(), file, sender);
        let Contact {
            source,
            address,
            probe,
        } = contact;
        let transfer = Arc::new(Transfer {
            total: record.total,
            ranges: probe.file.ranges,
            write_buffer: config.write_buffer,
            read_timeout: config.read_timeout,
            commands,
            limiters: job.limiters.clone(),
            received: AtomicU64::new(0),
        });
        let now = StdInstant::now();
        let settings = job.settings.borrow().clone();
        let hosts = 1 + record.mirrors.len() as u32;

        let mut origin = Origin::new(source, address.clone());
        let peer = probe
            .connection
            .as_ref()
            .or(probe.whole.as_ref().map(|w| &w.connection));
        let server = peer.and_then(|c| c.peer).map(|ip| {
            let index = origin.servers.add(ip);
            // It answered the probe, so it works.
            origin
                .servers
                .get(index)
                .received
                .store(1, Ordering::Relaxed);
            index
        });
        let mut sources = Pool::default();
        let index = sources.add(origin);
        sources.get(index).received.store(1, Ordering::Relaxed);
        let first = Path {
            source: index,
            server,
            gateway: 0,
        };
        let mut coordinator = Self {
            job,
            transfer,
            sources,
            gateways: Pool::default(),
            selection: None,
            discoveries: JoinSet::new(),
            examined: vec![address],
            known,
            interface_refused: false,
            has_checksum: record.checksum.is_some(),
            sequential: settings.sequential,
            tail: record
                .total
                .map_or(0, |total| index_size(record.file_name.as_deref(), total)),
            map,
            slots: Vec::new(),
            controller: Controller::new(
                settings.connections,
                start,
                job.budget
                    .max_per_host()
                    .saturating_mul(hosts)
                    .min(MAX_CONNECTIONS),
                Tuning::default(),
                now,
            ),
            messages,
            writer,
            workers: JoinSet::new(),
            idle_connections: probe.connection.map(|c| (first, c)).into_iter().collect(),
            whole: probe.whole,
            settings: job.settings.clone(),
            speed: SpeedMeter::default(),
            bytes_per_second: 0,
            last_tick: now,
            next_replacement: now,
            replacements: 0,
            whole_done: false,
            offline: false,
            stopping: false,
            failure: None,
            write_failed: false,
            checkpoint: None,
            next_checkpoint: now + config.checkpoint_interval,
        };
        coordinator.update_gateways();
        if coordinator.transfer.ranges {
            coordinator.look_up_servers(index);
            coordinator.examine_mirrors(std::iter::once(&record.url).chain(&record.mirrors));
        }
        coordinator
    }

    /// Finds all addresses of a server in the background.
    fn look_up_servers(&mut self, index: usize) {
        let source = self.sources.get(index).item.source.clone();
        self.discoveries.spawn(async move {
            Discovery::Servers {
                source: index,
                found: source.http.addresses(&source.url).await,
            }
        });
    }

    /// Checks in the background whether more addresses have the same file.
    fn examine_mirrors<'b>(&mut self, addresses: impl Iterator<Item = &'b String>) {
        let Some((_, first)) = self.sources.iter().next() else {
            return;
        };
        let reference = first.item.source.clone();
        for address in addresses {
            if self.examined.contains(address) {
                continue;
            }
            self.examined.push(address.clone());
            let (address, reference) = (address.clone(), reference.clone());
            let headers = self.job.headers.clone();
            let has_checksum = self.has_checksum;
            let route = self.route_through(0);
            self.discoveries.spawn(async move {
                let found = async {
                    let url = parse_url(&address)?;
                    let headers = headers_for_mirror(&headers, &reference.given, &url);
                    let http = &reference.http;
                    let file = http.probe(&url, &headers, &route).await?.file;
                    let expected = (reference.total, &reference.validators);
                    check_same_file(expected, &file, has_checksum)?;
                    if !file.ranges {
                        return Err(Error::new(
                            ErrorKind::Protocol,
                            "the server only delivers whole files",
                        ));
                    }
                    let servers = http.addresses(&file.url).await?;
                    let source = Source::new(http.clone(), url, headers, &file, reference.offset);
                    Ok((Arc::new(source), servers))
                };
                let found = found.await;
                Discovery::Mirror { address, found }
            });
        }
    }

    fn discovered(&mut self, discovery: Discovery) {
        match discovery {
            Discovery::Servers { source, found } => match found {
                Ok(found) => {
                    let servers = &mut self.sources.get_mut(source).item;
                    servers.add_servers(found);
                    let surplus = servers.servers.surplus();
                    self.make_room(surplus, |p| (p.source == source).then_some(p.server?));
                }
                Err(error) => {
                    tracing::warn!(id = self.job.id, %error, "cannot look up all servers");
                }
            },
            Discovery::Mirror { address, found } => match found {
                Ok((source, servers)) => {
                    tracing::info!(id = self.job.id, host = source.host(), "using a mirror");
                    let mut origin = Origin::new(source, address);
                    origin.add_servers(servers);
                    self.sources.add(origin);
                    self.make_room(self.sources.surplus(), |p| Some(p.source));
                }
                Err(error) => self.source_dropped(address, error),
            },
        }
    }

    fn source_dropped(&self, url: String, error: Error) {
        tracing::warn!(id = self.job.id, %error, "not using one of the addresses");
        let id = self.job.id;
        let _ = self
            .job
            .events
            .send(Event::SourceDropped { id, url, error });
    }

    /// Follows changes of the network and of the user's rules for it.
    fn update_gateways(&mut self) {
        let mut selection = match self.job.network.selection() {
            Ok(selection) => selection,
            Err(error) => return self.fail(error),
        };
        // Behind a proxy all connections look the same to the server, and servers that
        // deliver whole files need only one.
        let proxied = self
            .sources
            .iter()
            .any(|(_, e)| e.item.servers.iter().next().is_none());
        if self.known.single_interface || proxied || !self.transfer.ranges {
            selection.interfaces.truncate(1);
        }
        if self.selection.as_ref() == Some(&selection) {
            return;
        }
        let mut wanted: Vec<Gateway> = selection
            .interfaces
            .iter()
            .enumerate()
            .map(|(i, interface)| Gateway {
                interface: Some(interface.clone()),
                bind: i > 0 || selection.bind_first,
            })
            .collect();
        if wanted.is_empty() {
            wanted.push(Gateway {
                interface: None,
                bind: false,
            });
        }
        self.selection = Some(selection);

        let key = |g: &Gateway| {
            let interface = g.interface.as_ref();
            (interface.map(|i| (i.id.clone(), i.ipv4, i.ipv6)), g.bind)
        };
        let mut gone = Vec::new();
        for (index, entry) in self.gateways.iter() {
            match wanted.iter().position(|g| key(g) == key(&entry.item)) {
                Some(known) => drop(wanted.remove(known)),
                None => gone.push(index),
            }
        }
        for gateway in wanted {
            let index = self.gateways.add(gateway);
            if index == 0 {
                // The probe went through it, so it works.
                self.gateways.get(0).received.store(1, Ordering::Relaxed);
            }
        }
        for index in gone {
            self.gateways.disable(index);
            self.stop_where(|path| path.gateway == index);
        }
        self.make_room(self.gateways.surplus(), |p| Some(p.gateway));
    }

    /// Stops the newest connections on crowded ways, so that their work moves to ways that
    /// were just found. `key` tells which entry of the pool in question a path uses.
    fn make_room(&self, surplus: Vec<(usize, u32)>, key: impl Fn(Path) -> Option<usize>) {
        for (index, count) in surplus {
            let mut affected: Vec<&Active> = self
                .active()
                .filter(|a| key(a.path) == Some(index) && !a.stop.is_cancelled())
                .collect();
            affected.sort_by_key(|a| std::cmp::Reverse(a.since));
            for active in affected.into_iter().take(count as usize) {
                active.stop.cancel();
            }
        }
    }

    fn route_through(&self, gateway: usize) -> Route {
        let gateway = &self.gateways.get(gateway).item;
        Route {
            interface: gateway.interface.clone().filter(|_| gateway.bind),
            ..Route::default()
        }
    }

    fn route(&self, path: Path) -> Route {
        let origin = &self.sources.get(path.source).item;
        let address = path
            .server
            .map(|i| (origin.source.host().to_owned(), origin.servers.get(i).item));
        Route {
            address: address.map(|(host, ip)| (host.trim_matches(['[', ']']).to_owned(), ip)),
            impatient: self.sources.usable() > 1
                || self.gateways.usable() > 1
                || origin.servers.usable() > 1,
            ..self.route_through(path.gateway)
        }
    }

    /// Decides where the next connection goes and reserves a place for it.
    fn choose_path(&self, essential: bool) -> Option<(Path, Permit)> {
        let mut excluded = Vec::new();
        loop {
            let source = self.sources.pick(|i, origin| {
                let active = self.sources.get(i).active();
                !excluded.contains(&i) && origin.limit.is_none_or(|limit| active < limit)
            })?;
            let origin = &self.sources.get(source).item;
            let servers = &origin.servers;
            let reachable = |g: &Gateway| {
                servers.usable() == 0
                    || servers
                        .iter()
                        .any(|(i, e)| servers.is_usable(i) && g.speaks(&e.item))
            };
            let gateway = self.gateways.pick(|_, g| reachable(g));
            let Some(gateway) = gateway.or_else(|| self.gateways.pick(|_, _| essential)) else {
                excluded.push(source);
                continue;
            };
            let Some(permit) = self.job.budget.acquire(origin.source.host(), essential) else {
                excluded.push(source);
                continue;
            };
            let way = &self.gateways.get(gateway).item;
            let path = Path {
                source,
                server: servers.pick(|_, address| way.speaks(address)),
                gateway,
            };
            return Some((path, permit));
        }
    }

    fn connected(&mut self, path: Path) -> Vec<Arc<AtomicU64>> {
        self.sources.connected(path.source);
        self.gateways.connected(path.gateway);
        let mut counters = vec![
            self.sources.get(path.source).received.clone(),
            self.gateways.get(path.gateway).received.clone(),
        ];
        if let Some(server) = path.server {
            let servers = &mut self.sources.get_mut(path.source).item.servers;
            servers.connected(server);
            counters.push(servers.get(server).received.clone());
        }
        counters
    }

    fn disconnected(&mut self, path: Path, progressed: bool) {
        self.sources.disconnected(path.source);
        self.gateways.disconnected(path.gateway);
        let source = self.sources.get_mut(path.source);
        if progressed {
            source.failures = 0;
        }
        if let Some(server) = path.server {
            source.item.servers.disconnected(server);
            if progressed {
                source.item.servers.get_mut(server).failures = 0;
            }
        }
        if progressed {
            self.gateways.get_mut(path.gateway).failures = 0;
        }
    }

    /// Ends the connections whose path matches.
    fn stop_where(&self, affected: impl Fn(Path) -> bool) {
        for active in self.active().filter(|a| affected(a.path)) {
            active.stop.cancel();
        }
    }

    /// Takes the most likely culprit of a failure out of use: one of several servers,
    /// network interfaces or addresses. Returns false if there is none to blame.
    ///
    /// Whatever never worked is suspected first. Only parts with an alternative can be
    /// dropped, so the last way always remains.
    fn reroute(&mut self, path: Path, error: &Error) -> bool {
        let refused = reaction(error) == Reaction::Refused
            || matches!(
                error.kind,
                ErrorKind::RemoteChanged | ErrorKind::Certificate | ErrorKind::Protocol
            );
        let unreachable = matches!(error.kind, ErrorKind::Network | ErrorKind::Timeout);
        if !refused && !unreachable {
            return false;
        }
        let servers = &self.sources.get(path.source).item.servers;
        let dropped = !self.sources.is_usable(path.source)
            || !self.gateways.is_usable(path.gateway)
            || path.server.is_some_and(|i| !servers.is_usable(i));
        if dropped {
            // Several connections can fail for the same reason; the first one settled it.
            return true;
        }
        self.gateways.get_mut(path.gateway).failures += 1;
        let source = self.sources.get_mut(path.source);
        source.failures += 1;
        let servers = &mut source.item.servers;
        if let Some(server) = path.server {
            servers.get_mut(server).failures += 1;
        }

        let bad_server = path.server.filter(|&i| {
            servers.usable() > 1 && servers.is_usable(i) && servers.get(i).is_suspect()
        });
        let bad_gateway = self.gateways.usable() > 1
            && self.gateways.is_usable(path.gateway)
            && self.gateways.get(path.gateway).is_suspect();
        // Servers that tie links to the visitor's address answer like this.
        let about_us = matches!(error.status, Some(401 | 403 | 404 | 410));

        if bad_gateway && (about_us || bad_server.is_none()) {
            self.drop_gateway(path.gateway, error, about_us);
            return true;
        }
        if let Some(server) = bad_server {
            let origin = &mut self.sources.get_mut(path.source).item;
            origin.servers.disable(server);
            let (host, address) = (origin.source.host(), origin.servers.get(server).item);
            tracing::warn!(id = self.job.id, %error, host, %address, "dropping a server");
            self.job.http.avoid(host.trim_matches(['[', ']']), address);
            self.stop_where(|p| p.source == path.source && p.server == Some(server));
            return true;
        }
        let source = self.sources.get(path.source);
        if self.sources.usable() > 1
            && self.sources.is_usable(path.source)
            && (source.is_suspect() || (refused && source.active() == 0))
        {
            let address = source.item.address.clone();
            self.sources.disable(path.source);
            self.stop_where(|p| p.source == path.source);
            self.source_dropped(address, error.clone());
            return true;
        }
        false
    }

    fn drop_gateway(&mut self, index: usize, error: &Error, refused: bool) {
        self.interface_refused |= refused;
        self.gateways.disable(index);
        self.stop_where(|p| p.gateway == index);
        let interface = self.gateways.get(index).item.interface.as_ref();
        let interface = interface.map(|i| i.name.clone()).unwrap_or_default();
        tracing::warn!(id = self.job.id, %error, interface, "dropping a network interface");
        let _ = self.job.events.send(Event::InterfaceDropped {
            id: self.job.id,
            interface,
            error: error.clone(),
        });
    }

    /// Downloads until done, cancelled or failed. All progress is saved in every case.
    ///
    /// Returns the size of the complete file, or `None` if cancelled.
    pub async fn run(mut self) -> Result<Option<u64>> {
        let mut ticks = tokio::time::interval(PROGRESS_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            if !self.stopping && !self.is_complete() {
                self.assign_work();
            }
            let busy = self.busy() > 0;
            if !busy && (self.stopping || self.is_complete()) {
                break;
            }
            let wake_at = self.next_retry();
            if !busy && wake_at.is_none() {
                // Cannot happen by design; better an error than a download that hangs.
                self.failure = Some(Error::new(
                    ErrorKind::InvalidState,
                    "no connection can continue the download",
                ));
                break;
            }
            let canceled = self.job.cancel.clone();
            tokio::select! {
                () = canceled.cancelled(), if !self.stopping => self.stop(),
                Ok(()) = self.settings.changed(), if !self.stopping => self.settings_changed(),
                message = self.messages.recv() => match message {
                    Some(message) => self.handle(message).await,
                    None => {
                        self.write_failed = true;
                        self.fail(Error::new(ErrorKind::Disk, "the file writer stopped"));
                        break;
                    }
                },
                Some(Err(error)) = self.workers.join_next() => {
                    // A crashed connection never reports back, so do not wait for it.
                    self.fail(Error::new(
                        ErrorKind::InvalidState,
                        format!("a connection task crashed: {error}"),
                    ));
                    break;
                }
                Some(found) = self.discoveries.join_next() => match found {
                    Ok(discovery) => self.discovered(discovery),
                    Err(error) => tracing::error!(id = self.job.id, %error, "a lookup crashed"),
                },
                _ = ticks.tick() => self.tick(),
                () = sleep_until(wake_at.unwrap_or_else(Instant::now)), if wake_at.is_some() => {}
            }
        }
        self.conclude().await
    }

    fn is_complete(&self) -> bool {
        if self.transfer.ranges {
            self.map.is_complete()
        } else {
            self.whole_done || self.transfer.total == Some(0)
        }
    }

    fn busy(&self) -> usize {
        self.active().count()
    }

    fn active(&self) -> impl Iterator<Item = &Active> {
        self.slots.iter().filter_map(Slot::active)
    }

    fn allowed(&self) -> usize {
        if self.transfer.ranges {
            self.controller.limit() as usize
        } else {
            1
        }
    }

    /// Smallest piece worth a request of its own.
    ///
    /// Connections should have about a second of work each. On slow connections that is
    /// little data, so the last part of the file can be shared out finely.
    fn min_split(&self) -> u64 {
        let largest = self.job.config.min_segment;
        let busy = self.busy() as u64;
        if busy == 0 || self.bytes_per_second == 0 {
            return largest;
        }
        (self.bytes_per_second / busy).clamp(SMALLEST_SPLIT.min(largest), largest)
    }

    /// Gives free connections something to do, as far as the limits allow.
    fn assign_work(&mut self) {
        let now = Instant::now();
        for slot in &mut self.slots {
            if matches!(slot.state, SlotState::Cooling(until) if until <= now) {
                slot.state = SlotState::Idle;
            }
        }
        loop {
            let occupied = self
                .slots
                .iter()
                .filter(|s| !matches!(s.state, SlotState::Idle))
                .count();
            if occupied >= self.allowed() {
                return;
            }
            let essential = self.busy() == 0;
            let Some((mut path, permit)) = self.choose_path(essential) else {
                return;
            };
            let Some(lease) = self.next_lease() else {
                return;
            };
            // Keep using an open connection if it leads the same way.
            let open = self.idle_connections.iter().position(|(p, _)| {
                let servers = &self.sources.get(p.source).item.servers;
                p.source == path.source
                    && p.gateway == path.gateway
                    && p.server.is_none_or(|i| servers.is_usable(i))
            });
            let connection = open.map(|i| {
                let (used, connection) = self.idle_connections.swap_remove(i);
                path = used;
                connection
            });
            // Prefer the slot with the most failures, so that they add up there and
            // a hopeless download ends soon.
            let free = (0..self.slots.len())
                .filter(|&i| matches!(self.slots[i].state, SlotState::Idle))
                .max_by_key(|&i| self.slots[i].failures);
            let index = free.unwrap_or_else(|| {
                self.slots.push(Slot::default());
                self.slots.len() - 1
            });
            tracing::debug!(
                id = self.job.id,
                slot = index,
                start = lease.start,
                end = lease.end(),
                ?path,
                "segment assigned"
            );
            let stop = CancellationToken::new();
            self.slots[index].state = SlotState::Busy(Active {
                lease: lease.clone(),
                path,
                stop: stop.clone(),
                since: StdInstant::now(),
                meter: SpeedMeter::default(),
                speed: 0.0,
                slow_since: None,
                _permit: permit,
            });
            let worker = Worker {
                transfer: self.transfer.clone(),
                source: self.sources.get(path.source).item.source.clone(),
                route: self.route(path),
                counters: self.connected(path),
                slot: index,
                lease,
                connection,
                whole: self.whole.take(),
                stop,
            };
            self.workers.spawn(worker.run());
        }
    }

    fn next_lease(&mut self) -> Option<Lease> {
        let split = self.min_split();
        let lease = if self.sequential {
            let each = self.bytes_per_second / (self.busy() as u64).max(1);
            let smallest = self.job.config.min_segment;
            let block = (each * BLOCK_SECONDS).clamp(smallest, smallest.saturating_mul(16));
            self.map.lease_in_order(block, self.tail, split)
        } else {
            self.map.lease(split)
        };
        if lease.is_some() {
            return lease;
        }
        // Nothing left to divide: race the connections that would keep us waiting.
        let waiting: Vec<(u64, f64)> = self
            .active()
            .filter(|a| a.since.elapsed() > Duration::from_secs(1))
            .map(|a| (a.lease.id, a.seconds_left()))
            .filter(|&(_, seconds)| seconds > END_GAME_SECONDS)
            .collect();
        let lease = self.map.duplicate(|lease| {
            let found = waiting.iter().find(|(id, _)| *id == lease.id);
            found.map(|&(_, seconds)| seconds)
        })?;
        tracing::debug!(id = self.job.id, start = lease.start, "end game");
        Some(lease)
    }

    /// When the next waiting slot may try again.
    fn next_retry(&self) -> Option<Instant> {
        if self.stopping {
            return None;
        }
        self.slots
            .iter()
            .filter_map(|slot| match slot.state {
                SlotState::Cooling(until) => Some(until),
                _ => None,
            })
            .min()
    }

    fn settings_changed(&mut self) {
        let settings = self.settings.borrow_and_update().clone();
        if self.transfer.ranges {
            self.examine_mirrors(settings.mirrors.iter());
        }
        if settings.sequential && !self.sequential {
            // Connections far back in the file should come to the front.
            self.stop_where(|_| true);
        }
        self.sequential = settings.sequential;
        self.controller
            .set_fixed(settings.connections, StdInstant::now());
        // An explicit change is a reason to try again everywhere.
        for slot in &mut self.slots {
            slot.failures = 0;
            if matches!(slot.state, SlotState::Cooling(_)) {
                slot.state = SlotState::Idle;
            }
        }
        self.stop_excess();
    }

    /// Closes the newest connections above the limit.
    fn stop_excess(&mut self) {
        let mut running: Vec<&Active> = self
            .active()
            .filter(|active| !active.stop.is_cancelled())
            .collect();
        running.sort_by_key(|active| active.since);
        for active in running.iter().skip(self.allowed()) {
            active.stop.cancel();
        }
    }

    fn stop(&mut self) {
        self.stopping = true;
        for active in self.active() {
            active.stop.cancel();
        }
    }

    fn fail(&mut self, error: Error) {
        self.failure.get_or_insert(error);
        self.stop();
    }

    async fn handle(&mut self, message: Message) {
        match message {
            Message::Written {
                segment,
                offset,
                len,
            } => {
                self.offline = false;
                self.map.written(segment, offset, len);
            }
            Message::Synced { took } => {
                if let Some(segments) = self.checkpoint.take() {
                    self.save(segments).await;
                }
                // On slow disks, keep the time spent syncing below about ten percent.
                let pause = self.job.config.checkpoint_interval.max(took * 10);
                self.next_checkpoint = StdInstant::now() + pause.min(Duration::from_secs(30));
            }
            Message::WriteFailed(error) => {
                self.write_failed = true;
                self.fail(error);
            }
            Message::WorkerDone(done) => self.worker_done(*done),
        }
    }

    async fn save(&mut self, segments: Vec<SegmentProgress>) {
        if let Err(error) = self.job.store.save_segments(self.job.id, segments).await {
            self.fail(error);
        }
    }

    fn worker_done(&mut self, done: WorkerDone) {
        self.map.release(done.lease);
        let slot = &mut self.slots[done.slot];
        if done.progressed {
            slot.failures = 0;
        }
        let SlotState::Busy(active) = std::mem::take(&mut slot.state) else {
            return;
        };
        let path = active.path;
        // Frees the place in the budget before anyone else asks for one.
        drop(active);
        self.disconnected(path, done.progressed);
        self.idle_connections
            .extend(done.connection.map(|c| (path, c)));
        if self.map.is_segment_complete(done.segment) {
            // In the end game another connection may still be fetching the same bytes.
            for active in self.active().filter(|a| a.lease.segment == done.segment) {
                active.stop.cancel();
            }
        }
        match done.ended {
            Ended::Finished => self.whole_done = !self.transfer.ranges,
            Ended::Stopped => {}
            Ended::Failed(_) if self.stopping => {}
            Ended::Failed(error) => {
                if !self.transfer.ranges {
                    // The server can only start from the beginning.
                    self.map = single_segment(self.transfer.total);
                }
                self.connection_failed(done.slot, path, error);
            }
        }
    }

    fn connection_failed(&mut self, index: usize, path: Path, error: Error) {
        let now = Instant::now();
        if self.job.is_offline(&error) {
            if !self.offline {
                tracing::warn!(id = self.job.id, %error, "waiting for the network");
                let _ = self
                    .job
                    .events
                    .send(Event::WaitingForNetwork { id: self.job.id });
            }
            self.offline = true;
            self.slots[index].state = SlotState::Cooling(now + OFFLINE_INTERVAL);
            return;
        }

        if self.reroute(path, &error) {
            return;
        }
        let working = self.busy() as u32;
        let here = self.sources.get(path.source).active();
        let pushed_back = matches!(reaction(&error), Reaction::Refused | Reaction::BackOff);
        if pushed_back && self.sources.usable() > 1 {
            // Only this server wants fewer connections.
            tracing::warn!(id = self.job.id, %error, here, "using a server less");
            self.sources.get_mut(path.source).item.limit = Some(here.max(1));
            if here > 0 {
                return;
            }
        }
        match reaction(&error) {
            Reaction::Stop => return self.fail(error),
            Reaction::Refused | Reaction::BackOff if working > 0 => {
                tracing::warn!(id = self.job.id, %error, working, "using fewer connections");
                self.controller.pushed_back(working, StdInstant::now());
                return;
            }
            Reaction::Refused => return self.fail(explain_refusal(error)),
            // Come back with this connection alone.
            Reaction::BackOff => self.controller.pushed_back(1, StdInstant::now()),
            Reaction::Retry => {}
        }

        let received = self.transfer.received.load(Ordering::Relaxed);
        let others_left = self
            .slots
            .iter()
            .enumerate()
            .any(|(i, s)| i != index && !matches!(s.state, SlotState::Idle));
        let slot = &mut self.slots[index];
        slot.failures += 1;
        if slot.failures == 1 {
            slot.received_then = received;
        }
        if slot.failures > self.job.config.retry.max_attempts {
            if others_left && received > slot.received_then {
                tracing::warn!(id = self.job.id, %error, "giving up on one connection");
                slot.failures = 0;
                self.controller.pushed_back(working, StdInstant::now());
            } else {
                self.fail(error);
            }
            return;
        }
        if slot.failures == 3 && working > 0 {
            // Repeated resets are a server's less polite way of refusing connections.
            self.controller.pushed_back(working, StdInstant::now());
        }
        let slot = &mut self.slots[index];
        let delay = self.job.announce_retry(&error, slot.failures);
        slot.state = SlotState::Cooling(now + delay);
    }

    fn tick(&mut self) {
        let now = StdInstant::now();
        let received = self.transfer.received.load(Ordering::Relaxed);
        self.bytes_per_second = self.speed.update(now, received);
        self.gateways.measure(now);
        self.sources.measure(now);
        for source in self.sources.iter_mut() {
            source.item.servers.measure(now);
        }
        if !self.stopping {
            self.update_gateways();
        }
        for slot in &mut self.slots {
            if let SlotState::Busy(active) = &mut slot.state {
                active.speed = active.meter.update(now, active.lease.position()) as f64;
            }
        }
        self.report_progress();
        self.count_traffic();
        let elapsed = now - std::mem::replace(&mut self.last_tick, now);
        if self.stopping {
            return;
        }

        // Behind a speed limit, more connections cannot help and slow ones are no surprise.
        let limited = self.transfer.limiters.iter().any(|l| l.is_binding(now));
        if !limited {
            let fastest = self.active().map(|a| a.speed).fold(0.0, f64::max);
            let (total, busy) = (self.bytes_per_second, self.busy());
            let saved = time_saved(elapsed, total, fastest, busy);
            self.job.stats.add_saved(saved);
        }
        if self.transfer.ranges {
            let active = if limited { 0 } else { self.busy() as u32 };
            let before = self.controller.limit();
            self.controller.update(now, received, active);
            if self.controller.limit() < before {
                self.stop_excess();
            }
            if !limited {
                self.replace_slow_connection(now);
            }
        }

        let due = now >= self.next_checkpoint;
        if due && self.transfer.ranges && self.checkpoint.is_none() {
            // The snapshot holds only bytes written before the sync. If the queue is
            // full, the next tick tries again.
            let snapshot = self.map.progress();
            if self.transfer.commands.try_send(Command::Sync).is_ok() {
                self.checkpoint = Some(snapshot);
            }
        }
    }

    /// Reconnects connections that stay far behind the others.
    fn replace_slow_connection(&mut self, now: StdInstant) {
        // A mirror or a phone may be slower than the rest without anything being wrong,
        // so only connections that go the same way are compared.
        let judged: Vec<(Path, f64)> = self
            .active()
            .filter(|a| now - a.since >= SLOW_MIN_AGE)
            .map(|a| (a.path, a.speed))
            .collect();
        let threshold_for = |path: Path| {
            let mut speeds: Vec<f64> = judged
                .iter()
                .filter(|(p, _)| p.source == path.source && p.gateway == path.gateway)
                .map(|&(_, speed)| speed)
                .collect();
            speeds.sort_by(f64::total_cmp);
            // With fewer there is no telling which one is unusual.
            (speeds.len() >= 3).then(|| speeds[speeds.len() / 2] * SLOW_FRACTION)
        };
        let ready = now >= self.next_replacement;
        let mut replaced = false;
        for slot in &mut self.slots {
            let SlotState::Busy(active) = &mut slot.state else {
                continue;
            };
            let threshold = threshold_for(active.path).unwrap_or(0.0);
            if now - active.since < SLOW_MIN_AGE || active.speed >= threshold {
                active.slow_since = None;
                continue;
            }
            let since = *active.slow_since.get_or_insert(now);
            // Reconnecting for the last moments of a segment is not worth it.
            if ready && now - since >= SLOW_PATIENCE && active.seconds_left() > 2.0 {
                tracing::info!(
                    id = self.job.id,
                    speed = active.speed,
                    threshold,
                    "replacing a slow connection"
                );
                active.stop.cancel();
                replaced = true;
            }
        }
        if replaced {
            // If replacing does not help, do it less and less often.
            self.replacements += 1;
            self.next_replacement = now + Duration::from_secs(2) * self.replacements.min(15);
        }
    }

    /// Tells the statistics how much came from which server.
    fn count_traffic(&mut self) {
        for source in self.sources.iter_mut() {
            let received = source.received.load(Ordering::Relaxed);
            // The first byte is only a mark that the server works.
            let new = received.saturating_sub(source.item.counted.max(1));
            if new > 0 {
                let host = source.item.source.host();
                self.job.stats.add_host(host, new);
            }
            source.item.counted = received;
        }
    }

    fn report_progress(&mut self) {
        let _ = self.job.events.send(Event::Progress(Progress {
            id: self.job.id,
            downloaded: self.map.bytes_written(),
            total: self.transfer.total,
            bytes_per_second: self.bytes_per_second,
            connections: self.busy(),
            segments: if self.transfer.ranges {
                self.map.progress()
            } else {
                Vec::new()
            },
            playable: self.is_playable(),
            interfaces: self.interface_shares(),
        }));
    }

    /// Whether a player would find enough of the beginning, and the index if it is at the
    /// end. An estimate: how much "enough" is depends on the file.
    fn is_playable(&self) -> bool {
        let Some(total) = self.transfer.total else {
            return false;
        };
        let head = (total / 50).clamp(2 * MB, 32 * MB).min(total);
        if !self.transfer.ranges {
            return self.map.bytes_written() >= if self.tail > 0 { total } else { head };
        }
        self.map.is_written(0, head) && self.map.is_written(total - self.tail, total)
    }

    fn interface_shares(&self) -> Vec<InterfaceShare> {
        self.gateways
            .iter()
            .filter(|&(i, e)| self.gateways.is_usable(i) || e.received.load(Ordering::Relaxed) > 1)
            .filter_map(|(_, e)| {
                Some(InterfaceShare {
                    name: e.item.interface.as_ref()?.name.clone(),
                    connections: e.active(),
                    received: e.received.load(Ordering::Relaxed),
                })
            })
            .collect()
    }

    /// Makes all progress durable and shuts the writer down.
    async fn conclude(mut self) -> Result<Option<u64>> {
        self.report_progress();
        self.count_traffic();
        let complete = self.is_complete();
        if !self.write_failed {
            // Fails only if the writer is gone, and then `recv` below returns `None`.
            let _ = self.transfer.commands.send(Command::Sync).await;
            // An earlier sync may still be running; ours is the last one.
            let mut outstanding = 1 + u32::from(self.checkpoint.take().is_some());
            while outstanding > 0 {
                match self.messages.recv().await {
                    Some(Message::Synced { .. }) => outstanding -= 1,
                    Some(Message::Written {
                        segment,
                        offset,
                        len,
                    }) => {
                        self.map.written(segment, offset, len);
                    }
                    Some(Message::WorkerDone(_)) => {}
                    Some(Message::WriteFailed(error)) => {
                        self.write_failed = true;
                        self.failure.get_or_insert(error);
                        break;
                    }
                    None => {
                        self.write_failed = true;
                        self.failure
                            .get_or_insert(Error::new(ErrorKind::Disk, "the file writer stopped"));
                        break;
                    }
                }
            }
        }
        if !self.write_failed && self.transfer.ranges {
            self.save(self.map.progress()).await;
        }
        // With several servers or interfaces the number says little about any one host.
        let simple = self.sources.usable() == 1 && self.gateways.usable() == 1;
        let learned = KnownHost {
            connections: self.controller.learned().filter(|_| simple),
            // Only if the download works without it, the interface was the problem.
            single_interface: self.known.single_interface || (self.interface_refused && complete),
        };
        let host = self
            .sources
            .iter()
            .next()
            .map(|(_, e)| e.item.source.host().to_owned())
            .unwrap_or_default();
        if learned != self.known
            && (learned.connections.is_some() || learned.single_interface)
            && let Err(error) = self.job.store.remember_host(&host, learned).await
        {
            // Only costs a few seconds of measuring next time.
            tracing::warn!(id = self.job.id, %error, "cannot remember the server");
        }

        // Ends the writer by dropping every command sender, then waits for it so that the
        // file is closed before anyone renames or deletes it.
        let size = self.map.bytes_written();
        self.workers.shutdown().await;
        let Self {
            transfer,
            writer,
            failure,
            ..
        } = self;
        let ranges = transfer.ranges;
        drop(transfer);
        let file = writer
            .await
            .map_err(|e| Error::new(ErrorKind::Disk, format!("the file writer crashed: {e}")))?;
        if let Some(error) = failure {
            return Err(error);
        }
        if !complete {
            return Ok(None);
        }
        if !ranges {
            // An earlier, longer attempt may have left data behind.
            file.set_len(size)
                .and_then(|()| file.sync_all())
                .map_err(|e| Error::disk("cannot complete the file", &e))?;
        }
        Ok(Some(size))
    }
}

/// How much of the end to fetch early. MP4 files often have their index there, without
/// which no player can start.
fn index_size(file_name: Option<&str>, total: u64) -> u64 {
    let extension = file_name
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase());
    match extension.as_deref() {
        Some("mp4" | "m4v" | "m4a" | "mov" | "3gp") => {
            (total / 100).clamp(2 * MB, 16 * MB).min(total)
        }
        _ => 0,
    }
}
