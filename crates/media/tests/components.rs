//! Installing and updating the helper programs, from a pretended GitHub.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nexload_engine::{Engine, EngineConfig, ErrorKind, ProxySetting};
use nexload_media::{Component, Components, Unpack};
use nexload_testserver::{FileSpec, TestServer};
use tempfile::TempDir;

struct Bench {
    dir: TempDir,
    engine: Engine,
    server: TestServer,
}

/// Every Windows has this program, and it answers to `--version`.
fn program() -> Vec<u8> {
    std::fs::read(r"C:\Windows\System32\curl.exe").unwrap()
}

/// Pretends that the archive is the program.
fn unpack() -> Unpack {
    Arc::new(|archive: PathBuf| {
        Box::pin(async move {
            if archive.extension().is_some_and(|e| e == "7z") {
                return Err(nexload_engine::Error::new(
                    ErrorKind::InvalidArchive,
                    "no 7z",
                ));
            }
            let folder = archive.with_extension("");
            std::fs::create_dir_all(folder.join("bin")).unwrap();
            for name in ["yt-dlp.exe", "ffmpeg.exe"] {
                std::fs::copy(&archive, folder.join("bin").join(name)).unwrap();
            }
            Ok(folder)
        })
    })
}

fn sha256(body: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x");
    std::fs::write(&path, body).unwrap();
    let output = std::process::Command::new("certutil")
        .args(["-hashfile".as_ref(), path.as_os_str(), "SHA256".as_ref()])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines().nth(1).unwrap().replace(' ', "")
}

impl Bench {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut config = EngineConfig::new(dir.path().join("test.db"));
        config.proxy = ProxySetting::Direct;
        Self {
            engine: Engine::open(config).await.unwrap(),
            server: TestServer::start().await,
            dir,
        }
    }

    fn components(&self) -> Components {
        let folder = self.dir.path().join("components");
        Components::with_releases(folder, unpack(), &self.server.url(""))
    }

    fn release(&self, repository: &str, version: &str, assets: &[(&str, Option<String>)]) {
        let assets: Vec<String> = assets
            .iter()
            .map(|(name, digest)| {
                let url = self
                    .server
                    .add(&format!("/{name}"), FileSpec::with_body(program()));
                let digest = digest.as_ref().map(|d| format!("sha256:{d}"));
                let digest = serde_json::to_string(&digest).unwrap();
                format!(
                    r#"{{"name": "{name}", "browser_download_url": "{url}", "digest": {digest}}}"#
                )
            })
            .collect();
        let list = assets.join(",");
        let json = format!(r#"{{"tag_name": "{version}", "assets": [{list}]}}"#);
        self.server.add(
            &format!("/repos/{repository}/releases/latest"),
            FileSpec::with_body(json.into_bytes()),
        );
    }
}

fn folders(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn installs_and_updates() {
    let bench = Bench::new().await;
    let components = bench.components();
    let missing = components.path(Component::YtDlp).unwrap_err();
    assert_eq!(missing.kind, ErrorKind::ComponentMissing);
    assert_eq!(components.missing().len(), 3);

    let right = sha256(&program());
    let assets = [
        ("yt-dlp_win_arm64.zip", None),
        ("yt-dlp_win.zip", Some(right.clone())),
    ];
    bench.release("yt-dlp/yt-dlp", "2026.01.01", &assets);
    let mut seen = Vec::new();
    components
        .install(&bench.engine, &[Component::YtDlp], |p| seen.push(p))
        .await
        .unwrap();
    let last = seen.last().unwrap();
    assert_eq!(last.total, Some(program().len() as u64));
    assert!(components.path(Component::YtDlp).unwrap().is_file());
    assert_eq!(components.missing(), [Component::Ffmpeg, Component::Deno]);

    // Known again after a restart.
    drop(components);
    let components = bench.components();
    assert_eq!(
        components.states()[0].version.as_deref(),
        Some("2026.01.01")
    );
    assert_eq!(components.states()[0].update, None);

    bench.release("yt-dlp/yt-dlp", "2026.02.02", &assets);
    components.check(&bench.engine).await.unwrap();
    assert_eq!(components.states()[0].update.as_deref(), Some("2026.02.02"));
    assert!(components.checked().as_secs() < 60);
    components
        .install(&bench.engine, &[Component::YtDlp], |_| {})
        .await
        .unwrap();
    assert_eq!(components.states()[0].update, None);
    let folder = bench.dir.path().join("components");
    assert_eq!(folders(&folder.join("yt-dlp")), ["2026.02.02"]);
    assert!(folders(&folder.join("new")).is_empty());
}

#[tokio::test]
async fn nothing_is_installed_without_the_right_checksum() {
    let bench = Bench::new().await;
    let components = bench.components();
    for (digest, kind) in [
        (Some("0".repeat(64)), ErrorKind::ChecksumMismatch),
        (None, ErrorKind::ComponentFailed),
    ] {
        bench.release("yt-dlp/yt-dlp", "1", &[("yt-dlp_win.zip", digest)]);
        let error = components
            .install(&bench.engine, &[Component::YtDlp], |_| {})
            .await
            .unwrap_err();
        assert_eq!(error.kind, kind, "{error}");
        assert!(components.path(Component::YtDlp).is_err());
    }
}

#[tokio::test]
async fn the_other_archive_is_tried() {
    let bench = Bench::new().await;
    let components = bench.components();
    // curl does not know `-version`, but ignores the rest after `-V`.
    let right = sha256(&program());
    bench.release(
        "GyanD/codexffmpeg",
        "../9",
        &[("ffmpeg-9-essentials_build.zip", Some(right.clone()))],
    );
    let install = components.install(&bench.engine, &[Component::Ffmpeg], |_| {});
    let error = install.await.unwrap_err();
    assert!(error.message.contains("unusable version"), "{error}");

    bench.release(
        "GyanD/codexffmpeg",
        "9",
        &[
            ("ffmpeg-9-essentials_build.7z", Some(right.clone())),
            ("ffmpeg-9-essentials_build.zip", Some(right)),
        ],
    );
    let install = components.install(&bench.engine, &[Component::Ffmpeg], |_| {});
    let error = install.await.unwrap_err();
    // The program from the second archive was started, and is no ffmpeg.
    assert_eq!(error.kind, ErrorKind::ComponentFailed, "{error}");
    assert!(components.path(Component::Ffmpeg).is_err());
}
