//! The programs that do the special work: yt-dlp, ffmpeg and Deno.
//!
//! They are large and change often, so they are not part of the installer. When somebody
//! first wants a video, they are fetched from where their makers publish them, compared
//! with the published checksum, and kept in a folder of their own.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nexload_engine::{Checksum, Engine, Error, ErrorKind, Result};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::process::{Family, command, last_words};

/// Where releases are described.
const RELEASES: &str = "https://api.github.com";
/// What is installed, and what could be.
const STATE: &str = "components.json";
/// Where new versions are prepared.
const WORK: &str = "new";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Component {
    /// Knows how sites hide their videos.
    YtDlp,
    /// Joins picture and sound, and converts.
    Ffmpeg,
    /// Runs JavaScript for yt-dlp.
    Deno,
}

/// What has to be known about a component.
struct Facts {
    name: &'static str,
    repository: &'static str,
    /// Endings of the archives that fit, the preferred one first.
    archives: &'static [&'static str],
    program: &'static str,
    version_argument: &'static str,
}

impl Component {
    pub const ALL: [Self; 3] = [Self::YtDlp, Self::Ffmpeg, Self::Deno];

    fn facts(self) -> Facts {
        match self {
            // The single file would unpack itself for every call and start a second
            // process, so take the folder.
            Self::YtDlp => Facts {
                name: "yt-dlp",
                repository: "yt-dlp/yt-dlp",
                archives: &["yt-dlp_win.zip"],
                program: "yt-dlp.exe",
                version_argument: "--version",
            },
            // ffmpeg itself publishes no programs. Its download page leads to these. Not
            // every Windows 10 can unpack the smaller 7z.
            Self::Ffmpeg => Facts {
                name: "ffmpeg",
                repository: "GyanD/codexffmpeg",
                archives: &["-essentials_build.7z", "-essentials_build.zip"],
                program: "ffmpeg.exe",
                version_argument: "-version",
            },
            Self::Deno => Facts {
                name: "deno",
                repository: "denoland/deno",
                archives: &["deno-x86_64-pc-windows-msvc.zip"],
                program: "deno.exe",
                version_argument: "--version",
            },
        }
    }

    pub fn name(self) -> &'static str {
        self.facts().name
    }
}

/// Unpacks an archive into a new folder and returns it. Done by whoever can.
pub type Unpack =
    Arc<dyn Fn(PathBuf) -> Pin<Box<dyn Future<Output = Result<PathBuf>> + Send>> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentState {
    pub id: Component,
    pub name: &'static str,
    /// `None` if it is not installed.
    pub version: Option<String>,
    /// A newer version that can be installed.
    pub update: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct InstallProgress {
    pub component: Component,
    /// Counted from 0.
    pub step: usize,
    pub steps: usize,
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Installed {
    version: String,
    /// The program, below the folder of all components.
    program: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    installed: BTreeMap<Component, Installed>,
    latest: BTreeMap<Component, String>,
    /// Seconds since the Unix epoch.
    checked_at: u64,
}

pub struct Components {
    folder: PathBuf,
    releases: String,
    unpack: Unpack,
    state: Mutex<State>,
    installing: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for Components {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Components")
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// `sha256:` and the checksum.
    digest: Option<String>,
}

fn disk(e: std::io::Error) -> Error {
    Error::new(ErrorKind::Disk, format!("cannot install a component: {e}"))
}

fn failed(why: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::ComponentFailed, why.to_string())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Components {
    /// `folder` belongs to the components alone.
    pub fn new(folder: PathBuf, unpack: Unpack) -> Self {
        Self::with_releases(folder, unpack, RELEASES)
    }

    /// Like [`new`](Self::new), but looks for releases elsewhere.
    pub fn with_releases(folder: PathBuf, unpack: Unpack, releases: &str) -> Self {
        let state: State = match std::fs::read(folder.join(STATE)) {
            Ok(json) => serde_json::from_slice(&json).unwrap_or_else(|error| {
                tracing::error!(%error, "the list of components is damaged");
                State::default()
            }),
            Err(_) => State::default(),
        };
        let components = Self {
            folder,
            releases: releases.into(),
            unpack,
            state: Mutex::new(state),
            installing: tokio::sync::Mutex::default(),
        };
        components.tidy();
        components
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Deletes versions that were still in use when a newer one came.
    fn tidy(&self) {
        let state = self.state().clone();
        for component in Component::ALL {
            let Ok(versions) = std::fs::read_dir(self.folder.join(component.name())) else {
                continue;
            };
            let current = state.installed.get(&component).map(|i| i.version.clone());
            for entry in versions.flatten() {
                if entry.file_name().to_str() != current.as_deref()
                    && let Err(error) = std::fs::remove_dir_all(entry.path())
                {
                    tracing::debug!(%error, "an old component cannot be deleted yet");
                }
            }
        }
    }

    /// The program of a component. An error if it is not there.
    pub fn path(&self, component: Component) -> Result<PathBuf> {
        let installed = self.state().installed.get(&component).cloned();
        let path = installed.map(|i| self.folder.join(i.program));
        path.filter(|p| p.is_file()).ok_or_else(|| {
            Error::new(
                ErrorKind::ComponentMissing,
                format!("{} is not installed", component.name()),
            )
        })
    }

    /// Where the components may keep what they like.
    pub(crate) fn cache(&self) -> PathBuf {
        self.folder.join("cache")
    }

    pub fn states(&self) -> Vec<ComponentState> {
        let state = self.state().clone();
        Component::ALL
            .into_iter()
            .map(|id| {
                let version = self
                    .path(id)
                    .ok()
                    .and_then(|_| Some(state.installed.get(&id)?.version.clone()));
                let latest = state.latest.get(&id).cloned();
                ComponentState {
                    id,
                    name: id.name(),
                    update: latest.filter(|l| version.as_ref().is_some_and(|v| v != l)),
                    version,
                }
            })
            .collect()
    }

    /// Components that are not there.
    pub fn missing(&self) -> Vec<Component> {
        let missing = |c: &Component| self.path(*c).is_err();
        Component::ALL.into_iter().filter(missing).collect()
    }

    /// How long ago somebody asked for new versions.
    pub fn checked(&self) -> Duration {
        Duration::from_secs(now().saturating_sub(self.state().checked_at))
    }

    fn save(&self, state: &State) -> Result<()> {
        std::fs::create_dir_all(&self.folder).map_err(disk)?;
        let json = serde_json::to_vec_pretty(state).map_err(failed)?;
        // Never leaves half a file behind.
        let new = self.folder.join("components.new");
        std::fs::write(&new, json).map_err(disk)?;
        std::fs::rename(new, self.folder.join(STATE)).map_err(disk)
    }

    async fn release(&self, engine: &Engine, component: Component) -> Result<Release> {
        let url = format!(
            "{}/repos/{}/releases/latest",
            self.releases,
            component.facts().repository
        );
        let headers = vec![("Accept".into(), "application/vnd.github+json".into())];
        let answer = engine.read(&url, &headers, 8 << 20).await?;
        serde_json::from_slice(&answer.body)
            .map_err(|e| failed(format!("unreadable list of releases: {e}")))
    }

    /// Looks for newer versions of what is installed.
    pub async fn check(&self, engine: &Engine) -> Result<()> {
        let installed: Vec<Component> = self.state().installed.keys().copied().collect();
        for component in installed {
            let release = self.release(engine, component).await?;
            self.state().latest.insert(component, release.tag_name);
        }
        let state = {
            let mut state = self.state();
            state.checked_at = now();
            state.clone()
        };
        self.save(&state)
    }

    /// Installs or updates components, one after the other.
    pub async fn install(
        &self,
        engine: &Engine,
        components: &[Component],
        mut observe: impl FnMut(InstallProgress) + Send,
    ) -> Result<()> {
        let _guard = self.installing.lock().await;
        for (step, &component) in components.iter().enumerate() {
            let release = self.release(engine, component).await?;
            let current = self.state().installed.get(&component).cloned();
            let is_current = current.is_some_and(|c| c.version == release.tag_name)
                && self.path(component).is_ok();
            if !is_current {
                self.install_one(engine, component, &release, &mut |downloaded, total| {
                    observe(InstallProgress {
                        component,
                        step,
                        steps: components.len(),
                        downloaded,
                        total,
                    });
                })
                .await?;
                tracing::info!(
                    name = component.name(),
                    version = release.tag_name,
                    "installed"
                );
            }
        }
        Ok(())
    }

    async fn install_one(
        &self,
        engine: &Engine,
        component: Component,
        release: &Release,
        observe: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<()> {
        let facts = component.facts();
        let version = &release.tag_name;
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
        if version.is_empty() || version.starts_with('.') || !version.chars().all(plain) {
            return Err(failed(format!("unusable version {version:?}")));
        }
        let mut result = Err(failed(format!("no release of {} fits", facts.name)));
        for ending in facts.archives {
            let Some(asset) = release.assets.iter().find(|a| a.name.ends_with(ending)) else {
                continue;
            };
            let work = self.folder.join(WORK).join(facts.name);
            result = self
                .prepare(engine, component, asset, &work, &mut *observe)
                .await;
            if let Ok((unpacked, program)) = &result {
                let target = self.folder.join(facts.name).join(version);
                if target.exists() {
                    std::fs::remove_dir_all(&target).map_err(disk)?;
                }
                std::fs::create_dir_all(self.folder.join(facts.name)).map_err(disk)?;
                std::fs::rename(unpacked, &target).map_err(disk)?;
                let state = {
                    let mut state = self.state();
                    let program = Path::new(facts.name).join(version).join(program);
                    state.installed.insert(
                        component,
                        Installed {
                            version: version.clone(),
                            program,
                        },
                    );
                    state.latest.insert(component, version.clone());
                    if state.checked_at == 0 {
                        state.checked_at = now();
                    }
                    state.clone()
                };
                self.save(&state)?;
            }
            if let Err(error) = std::fs::remove_dir_all(&work) {
                tracing::warn!(%error, "cannot delete the archive of a component");
            }
            match &result {
                // Perhaps this Windows cannot unpack that kind.
                Err(error) if error.kind == ErrorKind::InvalidArchive => {
                    tracing::warn!(%error, "trying another archive");
                }
                _ => break,
            }
        }
        result?;
        self.tidy();
        Ok(())
    }

    /// Fetches, checks, unpacks and tries a component. Returns its folder, and the program
    /// in there.
    async fn prepare(
        &self,
        engine: &Engine,
        component: Component,
        asset: &Asset,
        work: &Path,
        observe: &mut (dyn FnMut(u64, Option<u64>) + Send),
    ) -> Result<(PathBuf, PathBuf)> {
        let checksum: Checksum = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .ok_or_else(|| failed("the release has no checksum"))?
            .parse()?;
        // Pieces of another version must not get mixed in.
        match std::fs::remove_dir_all(work) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(disk(e)),
            _ => std::fs::create_dir_all(work).map_err(disk)?,
        }
        let whole = engine
            .fetch_file(&asset.browser_download_url, work, observe)
            .await?;
        let archive = whole.clone();
        let matches = tokio::task::spawn_blocking(move || checksum.matches(&archive))
            .await
            .map_err(failed)?
            .map_err(disk)?;
        if !matches {
            return Err(Error::new(
                ErrorKind::ChecksumMismatch,
                format!("{} does not have the published checksum", asset.name),
            ));
        }
        // Our own name with the right ending, not one from the network.
        let ending = match asset.name.ends_with(".7z") {
            true => "archive.7z",
            false => "archive.zip",
        };
        let archive = work.join(ending);
        std::fs::rename(&whole, &archive).map_err(disk)?;
        let unpacked = (self.unpack)(archive).await?;

        let facts = component.facts();
        let program = find(&unpacked, facts.program, 3)
            .ok_or_else(|| failed(format!("{} is not in the archive", facts.program)))?;
        if component == Component::Ffmpeg {
            // A player of 100 MB that nobody uses.
            let _ = std::fs::remove_file(program.with_file_name("ffplay.exe"));
        }
        try_out(&program, facts.version_argument).await?;
        let inside = program.strip_prefix(&unpacked).map_err(failed)?.to_owned();
        Ok((unpacked, inside))
    }
}

/// A program that does not even tell its version is of no use.
async fn try_out(program: &Path, argument: &str) -> Result<()> {
    let start = |e: std::io::Error| failed(format!("{} does not start: {e}", program.display()));
    let family = Family::start(command(program).arg(argument)).map_err(start)?;
    let Family { child, .. } = family;
    // Virus scanners look at new programs for a while.
    let output = timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .map_err(|_| failed(format!("{} does not answer", program.display())))?
        .map_err(start)?;
    if !output.status.success() {
        return Err(failed(last_words(&output.stderr)));
    }
    Ok(())
}

fn find(folder: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let direct = folder.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(folder).ok()?;
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .find_map(|e| find(&e.path(), name, depth - 1))
}
