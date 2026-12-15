//! Compares connection strategies on simulated servers.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use nexload_engine::{AddDownload, Engine, EngineConfig, Event, ProxySetting, State};
use nexload_testserver::{FileSpec, TestServer, first_mismatch};
use tokio::sync::broadcast::error::RecvError;

const MB: u64 = 1_000_000;

struct Scenario {
    name: &'static str,
    size: u64,
    total_bps: Option<u64>,
    shape: fn(&mut FileSpec),
}

/// Every server answers after 50 ms, like one on the same continent.
const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "Server limits each connection to 2 MB/s",
        size: 300 * MB,
        total_bps: None,
        shape: |s| s.connection_bps = Some(2 * MB),
    },
    Scenario {
        name: "Line limited to 20 MB/s, nothing else",
        size: 200 * MB,
        total_bps: Some(20 * MB),
        shape: |_| {},
    },
    Scenario {
        name: "3 MB/s per connection on a 20 MB/s line",
        size: 200 * MB,
        total_bps: Some(20 * MB),
        shape: |s| s.connection_bps = Some(3 * MB),
    },
    Scenario {
        name: "2 MB/s each, more than 4 get status 429",
        size: 100 * MB,
        total_bps: None,
        shape: |s| {
            s.connection_bps = Some(2 * MB);
            s.max_parallel = Some(4);
        },
    },
    Scenario {
        name: "2 MB/s each, cut off after every 5 MB",
        size: 150 * MB,
        total_bps: None,
        shape: |s| {
            s.connection_bps = Some(2 * MB);
            s.disconnect_after = Some(5 * MB);
        },
    },
    Scenario {
        name: "2 MB/s each, 3 connections crawl at 50 KB/s",
        size: 150 * MB,
        total_bps: None,
        shape: |s| {
            s.connection_bps = Some(2 * MB);
            s.slow_bps = Some(50_000);
            s.slow_left = 3;
        },
    },
];

const STRATEGIES: [(&str, Option<u32>); 4] = [
    ("1 connection", Some(1)),
    ("Fixed 8", Some(8)),
    ("Fixed 16", Some(16)),
    ("Adaptive", None),
];

/// A measurement is given up after this long.
const TOO_LONG: Duration = Duration::from_secs(180);

/// Runs the scenarios whose name contains `filter` and prints a Markdown table. Files go
/// to a folder in `directory`.
pub async fn run(directory: &Path, filter: &str) -> Result<()> {
    print!("| Scenario | Size |");
    for (name, _) in STRATEGIES {
        print!(" {name} |");
    }
    println!();
    println!("|---|---|{}", "---|".repeat(STRATEGIES.len()));
    for scenario in SCENARIOS.iter().filter(|s| s.name.contains(filter)) {
        print!("| {} | {} MB |", scenario.name, scenario.size / MB);
        for (_, connections) in STRATEGIES {
            let result = measure(scenario, connections, directory).await?;
            match result.time {
                Some(time) => print!(" {:.1} s", time.as_secs_f64()),
                None => print!(" over {} s", TOO_LONG.as_secs()),
            }
            print!(" ({} conn) |", result.peak);
            std::io::Write::flush(&mut std::io::stdout())?;
        }
        println!();
    }
    Ok(())
}

struct Measurement {
    /// `None` if it took too long.
    time: Option<Duration>,
    /// Most parallel transfers the server saw.
    peak: usize,
}

async fn measure(
    scenario: &Scenario,
    connections: Option<u32>,
    directory: &Path,
) -> Result<Measurement> {
    let server = TestServer::bind(0, scenario.total_bps, false).await?;
    let mut spec = FileSpec::new(scenario.size);
    spec.latency = Duration::from_millis(50);
    (scenario.shape)(&mut spec);
    let url = server.add("/bench.bin", spec.clone());

    // A new folder and database each time, so that nothing is remembered.
    let directory = directory.join(format!("nexload-bench-{}", unique_id()));
    let mut config = EngineConfig::new(directory.join("bench.db"));
    config.proxy = ProxySetting::Direct;
    let engine = Engine::open(config).await?;
    let id = engine
        .add(AddDownload {
            url,
            directory: directory.clone(),
            connections,
            ..AddDownload::default()
        })
        .await?;
    let mut events = engine.subscribe();
    let begin = Instant::now();
    engine.start(id).await?;
    let finished = async {
        loop {
            match events.recv().await {
                Ok(Event::StateChanged { state, error, .. }) => match state {
                    State::Completed => return Ok(begin.elapsed()),
                    State::Active => {}
                    _ => bail!("{}: {error:?}", scenario.name),
                },
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => bail!("the engine stopped"),
            }
        }
    };
    let time = match tokio::time::timeout(TOO_LONG, finished).await {
        Ok(time) => Some(time?),
        Err(_) => None,
    };
    if time.is_some() {
        let path = engine.get(id).await?.path().context("no file name")?;
        let wrong = first_mismatch(&mut std::fs::File::open(path)?, spec.seed, spec.size)?;
        if let Some(offset) = wrong {
            bail!("{}: the file is wrong at byte {offset}", scenario.name);
        }
    }
    let peak = server.stats().peak_parallel();
    engine.shutdown().await;
    drop(engine);
    // The database closes in the background; the folder cannot be deleted before that.
    for _ in 0..100 {
        if std::fs::remove_dir_all(&directory).is_ok() {
            return Ok(Measurement { time, peak });
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    bail!("cannot delete {}", directory.display())
}

/// Distinguishes the folders of one or several benchmark runs.
fn unique_id() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}
