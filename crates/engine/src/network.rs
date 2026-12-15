//! Which network interfaces downloads may use, and how much went through each.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::limits::SpeedLimiter;
use crate::platform::{Date, InterfaceKind, NetworkInterface, Platform};
use crate::store::Store;
use crate::{Error, ErrorKind, Result};

/// Rules for using network interfaces. Can be changed at any time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkSettings {
    /// Use all internet connections at once instead of only the system's preferred one.
    pub bonding: bool,
    /// Also combine VPN and direct connections. Off by default, because it sends part of
    /// the traffic around the VPN.
    pub mix_vpn: bool,
    pub metered: MeteredRule,
    /// Data caps by interface ID.
    pub caps: HashMap<String, DataCap>,
}

/// What to do with connections that Windows reports as metered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MeteredRule {
    #[default]
    Normal,
    /// Do not use them. Downloads pause if there is nothing else.
    Avoid,
    /// Use them with at most this many bytes per second each.
    Limit(u64),
}

/// Most bytes to use on one interface. `None` means no limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DataCap {
    /// Since the engine was opened.
    pub session: Option<u64>,
    pub day: Option<u64>,
    pub month: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub session: u64,
    pub day: u64,
    pub month: u64,
}

impl DataCap {
    /// Bytes left before the first limit is reached, or `None` if unlimited.
    pub fn remaining(&self, used: &Usage) -> Option<u64> {
        [
            (self.session, used.session),
            (self.day, used.day),
            (self.month, used.month),
        ]
        .into_iter()
        .filter_map(|(cap, used)| Some(cap?.saturating_sub(used)))
        .min()
    }
}

/// An interface together with what it was used for, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceStatus {
    pub interface: NetworkInterface,
    pub used: Usage,
    /// Bytes left under the data cap.
    pub remaining: Option<u64>,
}

/// The interfaces a download may use now, the preferred one first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    /// Empty if the system could not list its interfaces; connections are then made
    /// without choosing one.
    pub interfaces: Vec<NetworkInterface>,
    /// The first interface is not the system's own choice. If it is, connections are not
    /// tied to it, so that everything the system knows about routes still applies.
    pub bind_first: bool,
}

impl Selection {
    /// The interface to tie the only or first connection to, if necessary.
    pub fn first(&self) -> Option<NetworkInterface> {
        let first = self.interfaces.first();
        first.filter(|_| self.bind_first).cloned()
    }
}

/// Applies the rules. Fails if they exclude every interface.
///
/// `all` has the system's preferred interface first.
fn select(
    all: &[NetworkInterface],
    settings: &NetworkSettings,
    used: impl Fn(&str) -> Usage,
) -> Result<Selection> {
    let Some(preferred) = all.first() else {
        return Ok(Selection {
            interfaces: Vec::new(),
            bind_first: false,
        });
    };
    let vpn = |i: &NetworkInterface| i.kind == InterfaceKind::Vpn;
    let mut reason = None;
    let mut allowed = Vec::new();
    for interface in all {
        // Leaving a VPN would reveal the real address; entering one is just as unexpected.
        if !settings.mix_vpn && vpn(interface) != vpn(preferred) {
            continue;
        }
        let name = &interface.name;
        let cap = settings.caps.get(&interface.id).copied();
        if cap.unwrap_or_default().remaining(&used(&interface.id)) == Some(0) {
            reason = Some(Error::new(
                ErrorKind::DataCapReached,
                format!("the data cap of {name:?} is used up"),
            ));
        } else if interface.metered && settings.metered == MeteredRule::Avoid {
            reason = Some(Error::new(
                ErrorKind::MeteredConnection,
                format!("{name:?} is a metered connection"),
            ));
        } else {
            allowed.push(interface.clone());
        }
    }
    if allowed.is_empty() {
        return Err(
            reason.unwrap_or_else(|| Error::new(ErrorKind::Network, "no usable network interface"))
        );
    }
    if !settings.bonding {
        allowed.truncate(1);
    }
    Ok(Selection {
        bind_first: allowed[0].id != preferred.id,
        interfaces: allowed,
    })
}

#[derive(Debug, Default)]
struct Counter {
    total: Arc<AtomicU64>,
    /// Part of `total` that is in the database already.
    stored: u64,
    /// From the database, for the current day and month.
    day: u64,
    month: u64,
}

#[derive(Debug)]
struct State {
    interfaces: Vec<NetworkInterface>,
    settings: NetworkSettings,
    counters: HashMap<String, Counter>,
    limiters: HashMap<String, Arc<SpeedLimiter>>,
    today: Date,
    /// Names of interfaces that are not in the database yet.
    new_names: Vec<(String, String)>,
}

/// Shared by all downloads of an engine.
#[derive(Debug)]
pub(crate) struct Network {
    platform: Arc<dyn Platform>,
    state: Mutex<State>,
}

impl Network {
    pub async fn new(platform: Arc<dyn Platform>, store: &Store) -> Result<Self> {
        let today = platform.local_time().date;
        let counters = store
            .traffic(today)
            .await?
            .into_iter()
            .map(|(id, day, month)| {
                let counter = Counter {
                    day,
                    month,
                    ..Counter::default()
                };
                (id, counter)
            })
            .collect();
        let network = Self {
            platform,
            state: Mutex::new(State {
                interfaces: Vec::new(),
                settings: NetworkSettings::default(),
                counters,
                limiters: HashMap::new(),
                today,
                new_names: Vec::new(),
            }),
        };
        network.refresh();
        Ok(network)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Looks for interfaces that appeared or disappeared. Blocks briefly.
    pub fn refresh(&self) {
        match self.platform.interfaces() {
            Ok(interfaces) => {
                let mut state = self.lock();
                if state.interfaces != interfaces {
                    let names: Vec<&str> = interfaces.iter().map(|i| i.name.as_str()).collect();
                    tracing::info!(?names, "network interfaces");
                    let named = interfaces.iter().map(|i| (i.id.clone(), i.name.clone()));
                    state.new_names = named.collect();
                    state.interfaces = interfaces;
                    state.apply_metered_rule();
                }
            }
            Err(error) => tracing::warn!(%error, "cannot list network interfaces"),
        }
    }

    pub fn configure(&self, settings: NetworkSettings) {
        let mut state = self.lock();
        state.settings = settings;
        state.apply_metered_rule();
    }

    pub fn selection(&self) -> Result<Selection> {
        let state = self.lock();
        select(&state.interfaces, &state.settings, |id| state.used(id))
    }

    pub fn status(&self) -> Vec<InterfaceStatus> {
        let state = self.lock();
        state
            .interfaces
            .iter()
            .map(|interface| {
                let used = state.used(&interface.id);
                let cap = state.settings.caps.get(&interface.id);
                InterfaceStatus {
                    interface: interface.clone(),
                    used,
                    remaining: cap.and_then(|cap| cap.remaining(&used)),
                }
            })
            .collect()
    }

    /// The byte counter of the interface that owns a local address.
    pub fn counter_for(&self, local: IpAddr) -> Option<Arc<AtomicU64>> {
        let mut state = self.lock();
        let id = state.interface_with(local)?.id.clone();
        Some(state.counters.entry(id).or_default().total.clone())
    }

    /// The speed limiter of the interface that owns a local address.
    pub fn limiter_for(&self, local: IpAddr) -> Option<Arc<SpeedLimiter>> {
        let mut state = self.lock();
        let id = state.interface_with(local)?.id.clone();
        let limiter = state
            .limiters
            .entry(id)
            .or_insert_with(|| SpeedLimiter::new(None))
            .clone();
        state.apply_metered_rule();
        Some(limiter)
    }

    /// Moves new traffic to the database and notices the start of a new day.
    pub async fn save(&self, store: &Store) -> Result<()> {
        let now = self.platform.local_time().date;
        let (day, changes, names) = {
            let mut state = self.lock();
            let names = std::mem::take(&mut state.new_names);
            // Traffic since the last save counts for the day it was saved on before.
            let day = state.today;
            let mut changes = Vec::new();
            for (id, counter) in &mut state.counters {
                let total = counter.total.load(Ordering::Relaxed);
                let new = total - counter.stored;
                if new > 0 {
                    counter.stored = total;
                    counter.day += new;
                    counter.month += new;
                    changes.push((id.clone(), new));
                }
            }
            if now != day {
                let same_month = (now.year, now.month) == (day.year, day.month);
                for counter in state.counters.values_mut() {
                    counter.day = 0;
                    if !same_month {
                        counter.month = 0;
                    }
                }
                state.today = now;
            }
            (day, changes, names)
        };
        if !names.is_empty() {
            store.name_interfaces(names).await?;
        }
        if changes.is_empty() {
            return Ok(());
        }
        store.add_traffic(day, changes).await
    }
}

impl State {
    fn interface_with(&self, local: IpAddr) -> Option<&NetworkInterface> {
        self.interfaces.iter().find(|i| i.has_address(local))
    }

    fn used(&self, id: &str) -> Usage {
        let Some(counter) = self.counters.get(id) else {
            return Usage::default();
        };
        let session = counter.total.load(Ordering::Relaxed);
        let unsaved = session - counter.stored;
        Usage {
            session,
            day: counter.day + unsaved,
            month: counter.month + unsaved,
        }
    }

    fn apply_metered_rule(&self) {
        for (id, limiter) in &self.limiters {
            let metered = self.interfaces.iter().any(|i| i.id == *id && i.metered);
            limiter.set_rate(match self.settings.metered {
                MeteredRule::Limit(rate) if metered => Some(rate),
                _ => None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::DateTime;

    fn interface(id: &str, kind: InterfaceKind, metered: bool) -> NetworkInterface {
        NetworkInterface {
            id: id.into(),
            name: id.into(),
            index: 1,
            ipv4: Some([127, 0, 0, 1].into()),
            ipv6: None,
            kind,
            metered,
        }
    }

    fn ids(result: &Result<Selection>) -> Vec<&str> {
        let selection = result.as_ref().unwrap();
        selection.interfaces.iter().map(|i| i.id.as_str()).collect()
    }

    fn unused(_: &str) -> Usage {
        Usage::default()
    }

    #[test]
    fn only_the_preferred_interface_unless_bonding() {
        let all = [
            interface("lan", InterfaceKind::Ethernet, false),
            interface("wifi", InterfaceKind::Wifi, false),
        ];
        let mut settings = NetworkSettings::default();
        let chosen = select(&all, &settings, unused);
        assert_eq!(ids(&chosen), ["lan"]);
        assert!(!chosen.unwrap().bind_first);
        settings.bonding = true;
        let chosen = select(&all, &settings, unused);
        assert_eq!(ids(&chosen), ["lan", "wifi"]);
        assert!(!chosen.unwrap().bind_first);
        assert!(
            select(&[], &settings, unused)
                .unwrap()
                .interfaces
                .is_empty()
        );
    }

    #[test]
    fn vpn_and_direct_connections_are_not_mixed() {
        let lan = interface("lan", InterfaceKind::Ethernet, false);
        let vpn = interface("vpn", InterfaceKind::Vpn, false);
        let mut settings = NetworkSettings {
            bonding: true,
            ..NetworkSettings::default()
        };
        let vpn_first = [vpn.clone(), lan.clone()];
        assert_eq!(ids(&select(&vpn_first, &settings, unused)), ["vpn"]);
        let lan_first = [lan, vpn];
        assert_eq!(ids(&select(&lan_first, &settings, unused)), ["lan"]);
        settings.mix_vpn = true;
        assert_eq!(ids(&select(&vpn_first, &settings, unused)), ["vpn", "lan"]);
    }

    #[test]
    fn caps_move_traffic_elsewhere_or_stop_it() {
        let all = [
            interface("phone", InterfaceKind::Mobile, false),
            interface("wifi", InterfaceKind::Wifi, false),
        ];
        let cap = DataCap {
            day: Some(100),
            ..DataCap::default()
        };
        let mut settings = NetworkSettings::default();
        settings.caps.insert("phone".into(), cap);
        let used = |id: &str| Usage {
            day: if id == "phone" { 100 } else { 0 },
            ..Usage::default()
        };
        let chosen = select(&all, &settings, used);
        assert_eq!(ids(&chosen), ["wifi"]);
        assert!(
            chosen.unwrap().first().is_some(),
            "the system would choose the phone"
        );
        let error = select(&all[..1], &settings, used).unwrap_err();
        assert_eq!(error.kind, ErrorKind::DataCapReached);
    }

    #[test]
    fn metered_connections_can_be_avoided() {
        let all = [
            interface("phone", InterfaceKind::Mobile, true),
            interface("wifi", InterfaceKind::Wifi, false),
        ];
        let settings = NetworkSettings {
            metered: MeteredRule::Avoid,
            ..NetworkSettings::default()
        };
        assert_eq!(ids(&select(&all, &settings, unused)), ["wifi"]);
        let error = select(&all[..1], &settings, unused).unwrap_err();
        assert_eq!(error.kind, ErrorKind::MeteredConnection);
    }

    #[test]
    fn the_tightest_cap_counts() {
        let cap = DataCap {
            session: None,
            day: Some(100),
            month: Some(1000),
        };
        let used = |day, month| Usage {
            session: 5000,
            day,
            month,
        };
        assert_eq!(cap.remaining(&used(40, 500)), Some(60));
        assert_eq!(cap.remaining(&used(40, 990)), Some(10));
        assert_eq!(cap.remaining(&used(140, 0)), Some(0));
        assert_eq!(DataCap::default().remaining(&used(1, 1)), None);
    }

    #[derive(Debug)]
    struct Calendar(Mutex<Date>);

    impl Platform for Calendar {
        fn allocate(&self, _: &std::fs::File, _: u64) -> std::io::Result<()> {
            unimplemented!()
        }
        fn free_space(&self, _: &std::path::Path) -> std::io::Result<u64> {
            unimplemented!()
        }
        fn write_at(&self, _: &std::fs::File, _: &[u8], _: u64) -> std::io::Result<()> {
            unimplemented!()
        }
        fn rename_new(&self, _: &std::path::Path, _: &std::path::Path) -> std::io::Result<()> {
            unimplemented!()
        }
        fn mark_from_internet(&self, _: &std::path::Path) -> std::io::Result<()> {
            unimplemented!()
        }
        fn is_online(&self) -> bool {
            true
        }
        fn system_proxy(&self) -> Option<crate::SystemProxy> {
            None
        }
        fn scripted_proxy(&self, _: &str) -> std::io::Result<Option<Vec<String>>> {
            Ok(None)
        }
        fn interfaces(&self) -> std::io::Result<Vec<NetworkInterface>> {
            Ok(vec![interface("lan", InterfaceKind::Ethernet, false)])
        }
        fn bind_to_interface(
            &self,
            _: &tokio::net::TcpSocket,
            _: &NetworkInterface,
            _: bool,
        ) -> std::io::Result<()> {
            unimplemented!()
        }
        fn received_bytes(&self) -> Option<u64> {
            None
        }
        fn protect(&self, _: &[u8]) -> std::io::Result<Vec<u8>> {
            unreachable!()
        }
        fn unprotect(&self, _: &[u8]) -> std::io::Result<Vec<u8>> {
            unreachable!()
        }
        fn local_time(&self) -> DateTime {
            DateTime {
                date: *self.0.lock().unwrap(),
                hour: 12,
                minute: 0,
            }
        }
    }

    #[tokio::test]
    async fn traffic_is_counted_per_day_and_month_and_survives_restarts() {
        let date = |month, day| Date {
            year: 2026,
            month,
            day,
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).await.unwrap();
        let platform = Arc::new(Calendar(Mutex::new(date(3, 30))));
        let network = Network::new(platform.clone(), &store).await.unwrap();
        let counter = network.counter_for([127, 0, 0, 1].into()).unwrap();
        assert!(network.counter_for([10, 9, 9, 9].into()).is_none());
        let used = |network: &Network| {
            let used = network.status()[0].used;
            (used.session, used.day, used.month)
        };

        counter.fetch_add(100, Ordering::Relaxed);
        assert_eq!(used(&network), (100, 100, 100), "counts before saving too");
        network.save(&store).await.unwrap();
        assert_eq!(used(&network), (100, 100, 100));

        *platform.0.lock().unwrap() = date(3, 31);
        network.save(&store).await.unwrap();
        counter.fetch_add(10, Ordering::Relaxed);
        network.save(&store).await.unwrap();
        assert_eq!(used(&network), (110, 10, 110));
        let reopened = Network::new(platform.clone(), &store).await.unwrap();
        assert_eq!(used(&reopened), (0, 10, 110));

        *platform.0.lock().unwrap() = date(4, 1);
        network.save(&store).await.unwrap();
        assert_eq!(used(&network), (110, 0, 0));
        let reopened = Network::new(platform, &store).await.unwrap();
        assert_eq!(used(&reopened), (0, 0, 0));
    }
}
