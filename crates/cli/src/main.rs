//! Command line front end for the engine, for debugging and benchmarks.

mod bench;

use std::io::{IsTerminal, Write, stdout};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use tokio::sync::broadcast::error::RecvError;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use vela_engine::{
    APP_NAME, AddDownload, Download, DownloadId, Engine, EngineConfig, Event, Progress, Proxy,
    ProxySetting, SegmentProgress, State,
};

#[derive(Parser)]
#[command(version, about = "Download files from the command line")]
struct Cli {
    /// Where the download list and logs are kept.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// "system", "direct", "http://host:port" or "socks5://host:port".
    #[arg(long, global = true, default_value = "system")]
    proxy: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download a file. Ctrl+C pauses it.
    Get {
        url: String,
        /// Folder to save to.
        #[arg(short, long, default_value = ".")]
        output: PathBuf,
        /// Use this file name instead of the server's suggestion.
        #[arg(short, long)]
        name: Option<String>,
        /// Number of connections. Found automatically if not given.
        #[arg(short, long)]
        connections: Option<u32>,
        /// Speed limit in bytes per second.
        #[arg(short = 'l', long)]
        speed_limit: Option<u64>,
        /// Extra request header, as "Name: value". Can be repeated.
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
    },
    /// Compare connection strategies on simulated servers. Takes several minutes.
    Bench {
        /// Folder for temporary files.
        #[arg(default_value = ".")]
        directory: PathBuf,
    },
    /// Show what the server says about a file.
    Probe { url: String },
    /// List all downloads.
    List,
    /// Continue a paused or failed download.
    Resume {
        id: DownloadId,
        #[arg(short, long)]
        connections: Option<u32>,
    },
    /// Discard progress and download again.
    Restart { id: DownloadId },
    /// Forget a download and delete its partial data. Completed files are kept.
    Remove { id: DownloadId },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => code,
        Err(error) => {
            tracing::error!("{error:#}");
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode> {
    let data_dir = match cli.data_dir {
        Some(path) => path,
        None => {
            let base = std::env::var_os("LOCALAPPDATA")
                .context("LOCALAPPDATA is not set; use --data-dir")?;
            Path::new(&base).join(APP_NAME).join("cli")
        }
    };
    let _logs = start_logging(&data_dir.join("logs"))?;
    let mut config = EngineConfig::new(data_dir.join("downloads.db"));
    config.proxy = match cli.proxy.as_str() {
        "system" => ProxySetting::System,
        "direct" => ProxySetting::Direct,
        address => ProxySetting::Manual(Proxy::parse(address)?),
    };
    if let Command::Bench { directory } = &cli.command {
        bench::run(directory).await?;
        return Ok(ExitCode::SUCCESS);
    }
    let engine = Engine::open(config).await?;

    match cli.command {
        Command::Bench { .. } => unreachable!("handled above"),
        Command::Get {
            url,
            output,
            name,
            connections,
            speed_limit,
            headers,
        } => {
            let headers = headers
                .iter()
                .map(|h| {
                    let (name, value) = h
                        .split_once(':')
                        .ok_or_else(|| anyhow!("header {h:?} has no colon"))?;
                    Ok((name.trim().to_owned(), value.trim().to_owned()))
                })
                .collect::<Result<_>>()?;
            let id = engine
                .add(AddDownload {
                    url,
                    directory: output,
                    file_name: name,
                    connections,
                    speed_limit,
                    headers,
                })
                .await?;
            follow(&engine, id, Action::Start).await
        }
        Command::Probe { url } => {
            let info = engine.probe(&url, &[]).await?;
            println!("name:       {}", info.file_name);
            println!("size:       {}", info.total.map_or("unknown".into(), size));
            println!("resumable:  {}", if info.resumable { "yes" } else { "no" });
            println!("type:       {}", info.content_type.unwrap_or_default());
            println!("final URL:  {}", info.url);
            Ok(ExitCode::SUCCESS)
        }
        Command::List => {
            for d in engine.list().await? {
                print_summary(&d);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Resume { id, connections } => {
            if connections.is_some() {
                engine.set_connections(id, connections).await?;
            }
            follow(&engine, id, Action::Start).await
        }
        Command::Restart { id } => follow(&engine, id, Action::Restart).await,
        Command::Remove { id } => {
            engine.cancel(id).await?;
            println!("removed {id}");
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Writes one log file per day and keeps a week of them.
fn start_logging(directory: &Path) -> Result<WorkerGuard> {
    std::fs::create_dir_all(directory)
        .with_context(|| format!("cannot create {}", directory.display()))?;
    let files = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("cli")
        .filename_suffix("log")
        .max_log_files(7)
        .build(directory)
        .with_context(|| format!("cannot write logs to {}", directory.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(files);
    let filter = tracing_subscriber::EnvFilter::try_from_env("VELA_LOG")
        .unwrap_or_else(|_| "info,vela_engine=debug".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .init();
    Ok(guard)
}

enum Action {
    Start,
    Restart,
}

/// Runs one download and shows its progress until it ends.
async fn follow(engine: &Engine, id: DownloadId, action: Action) -> Result<ExitCode> {
    let mut events = engine.subscribe();
    let started = Instant::now();
    match action {
        Action::Start => engine.start(id).await?,
        Action::Restart => engine.restart(id).await?,
    }
    let mut screen = Screen::new();
    let mut first = None;
    let state = loop {
        let event = tokio::select! {
            event = events.recv() => event,
            signal = tokio::signal::ctrl_c() => {
                signal?;
                screen.message("pausing...");
                engine.shutdown().await;
                break State::Paused;
            }
        };
        match event {
            Ok(Event::Progress(p)) if p.id == id => {
                first.get_or_insert(p.downloaded);
                screen.progress(&p);
            }
            Ok(Event::Prepared { .. }) => {
                let d = engine.get(id).await?;
                screen.message(&format!(
                    "[{id}] {} ({})",
                    d.file_name.unwrap_or_default(),
                    d.total.map_or("unknown size".into(), size)
                ));
                if d.resumable == Some(false) {
                    screen.message("the server does not support resuming or several connections");
                }
            }
            Ok(Event::Retrying { delay, error, .. }) => {
                screen.message(&format!("{error}; trying again in {delay:.1?}"));
            }
            Ok(Event::WaitingForNetwork { .. }) => screen.message("waiting for the network..."),
            Ok(Event::Restarted { .. }) => {
                screen.message("earlier progress is unusable, starting over");
            }
            // `restart` passes through other states before the download is active.
            Ok(Event::StateChanged { state, .. })
                if matches!(state, State::Completed | State::Failed | State::Paused) =>
            {
                break state;
            }
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => bail!("the engine stopped"),
        }
    };
    screen.finish();

    let download = engine.get(id).await?;
    match state {
        State::Completed => {
            let elapsed = started.elapsed().as_secs_f64();
            let received = download.downloaded - first.unwrap_or(0).min(download.downloaded);
            println!(
                "saved {} in {elapsed:.1} s ({}/s)",
                download.path().unwrap_or_default().display(),
                size((received as f64 / elapsed) as u64)
            );
            Ok(ExitCode::SUCCESS)
        }
        State::Failed => {
            let error = download.error.context("failed without a reason")?;
            bail!("{error} [{}]", error.kind.as_str())
        }
        _ => {
            println!(
                "paused at {}; continue with: vela-cli resume {id}",
                size(download.downloaded)
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Keeps one line at the bottom up to date. Prints sparsely if not on a terminal.
struct Screen {
    live: bool,
    last: Option<Instant>,
    width: usize,
}

impl Screen {
    fn new() -> Self {
        Self {
            live: stdout().is_terminal(),
            last: None,
            width: 0,
        }
    }

    fn progress(&mut self, p: &Progress) {
        let interval = Duration::from_millis(if self.live { 200 } else { 1000 });
        if self.last.is_some_and(|last| last.elapsed() < interval) {
            return;
        }
        self.last = Some(Instant::now());
        let mut line = String::new();
        if let Some(total) = p.total.filter(|&t| t > 0) {
            let percent = p.downloaded as f64 * 100.0 / total as f64;
            line += &format!("{} {percent:5.1}%  ", segment_bar(&p.segments, total, 40));
        }
        line += &format!(
            "{}  {}/s  {} conn",
            size(p.downloaded),
            size(p.bytes_per_second),
            p.connections
        );
        if let Some(left) = p.remaining_time() {
            line += &format!("  {} s left", left.as_secs());
        }
        if self.live {
            print!("\r{line:<width$}", width = self.width);
            self.width = line.chars().count();
            let _ = stdout().flush();
        } else {
            println!("{line}");
        }
    }

    fn message(&mut self, text: &str) {
        self.finish();
        println!("{text}");
    }

    fn finish(&mut self) {
        if self.width > 0 {
            print!("\r{:width$}\r", "", width = self.width);
            self.width = 0;
        }
    }
}

/// Draws which parts of the file are done.
fn segment_bar(segments: &[SegmentProgress], total: u64, cells: u64) -> String {
    (0..cells)
        .map(|i| {
            let (from, to) = (total * i / cells, (total * (i + 1) / cells).max(1));
            let done: u64 = segments
                .iter()
                .map(|s| s.written.min(to).saturating_sub(s.start.max(from)))
                .sum();
            match done {
                0 => '░',
                n if n >= to - from => '█',
                _ => '▒',
            }
        })
        .collect()
}

fn print_summary(d: &Download) {
    let progress = match d.total {
        Some(total) => format!("{} of {}", size(d.downloaded), size(total)),
        None => size(d.downloaded),
    };
    println!(
        "{:>4}  {:<9}  {progress:<24}  {}",
        d.id,
        d.state.as_str(),
        d.file_name.as_deref().unwrap_or(&d.url)
    );
    if let Some(error) = &d.error {
        println!("      {error}");
    }
}

fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if value < 1024.0 {
            return match unit {
                "B" => format!("{bytes} B"),
                _ => format!("{value:.1} {unit}"),
            };
        }
        value /= 1024.0;
    }
    format!("{value:.1} TB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_readable() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(5 << 40), "5.0 TB");
    }

    #[test]
    fn bar_shows_finished_parts() {
        let part = |start, written, end| SegmentProgress {
            start,
            written,
            end,
            active: true,
        };
        let bar = segment_bar(&[part(0, 25, 50), part(50, 75, 100)], 100, 10);
        assert_eq!(bar, "██▒░░██▒░░");
    }
}
