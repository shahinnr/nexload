//! Kills the real program in the middle of a download and resumes it.

use std::fs::File;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use nexload_testserver::{FileSpec, TestServer, first_mismatch};

const MB: u64 = 1 << 20;

fn nexload(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nexload-cli"));
    command
        .args(["--proxy", "direct", "--data-dir"])
        .arg(dir.join("data"))
        .args(args);
    command
}

async fn run(mut command: Command) -> Output {
    tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_download_resumes_byte_exact() {
    let server = TestServer::start().await;
    let mut spec = FileSpec::new(40 * MB + 321);
    spec.connection_bps = Some(MB);
    let url = server.add("/crash.bin", spec.clone());
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");

    let args = ["get", &url, "-o", out.to_str().unwrap()];
    let mut child = nexload(dir.path(), &args)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // Long enough for the two-second checkpoint to have happened more than once.
    while server.stats().body_bytes() < 34 * MB {
        assert!(
            child.try_wait().unwrap().is_none(),
            "ended before the crash"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!out.join("crash.bin").exists());

    let list = run(nexload(dir.path(), &["list"])).await;
    let list = String::from_utf8(list.stdout).unwrap();
    assert!(list.contains("paused"), "{list}");

    server.update("/crash.bin", |s| s.connection_bps = None);
    let before = server.stats().body_bytes();
    let resumed = run(nexload(dir.path(), &["resume", "1"])).await;
    assert!(resumed.status.success(), "{resumed:?}");

    let mut file = File::open(out.join("crash.bin")).unwrap();
    let mismatch = first_mismatch(&mut file, spec.seed, spec.size).unwrap();
    assert_eq!(mismatch, None);
    // At most a few seconds of work are repeated: 7 MB were missing at 8 MB/s.
    let sent = server.stats().body_bytes() - before;
    assert!(sent < 30 * MB, "{} MB were sent again", sent / MB);
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_are_reported() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let url = server.url("/missing");
    let out = dir.path().join("out");
    let output = run(nexload(
        dir.path(),
        &["get", &url, "-o", out.to_str().unwrap()],
    ))
    .await;
    assert!(!output.status.success());
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("404"), "{text}");
}
