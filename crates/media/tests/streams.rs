//! Whole downloads with the real programs, from streams that ffmpeg makes for the test.
//!
//! Needs `NEXLOAD_TOOLS`, a folder with `ffmpeg.exe`, `ffprobe.exe`, `yt-dlp.exe` and
//! `deno.exe` somewhere in it. Without it, these tests do nothing.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use nexload_engine::{
    AddDownload, Download, DownloadId, Engine, EngineConfig, ErrorKind, ProxySetting, State,
};
use nexload_media::{Components, Found, Kind, Media, MediaRunner, Page, inspect};
use nexload_testserver::{FileSpec, TestServer};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

fn find(folder: &Path, name: &str) -> Option<PathBuf> {
    if folder.join(name).is_file() {
        return Some(folder.join(name));
    }
    let entries = std::fs::read_dir(folder).ok()?;
    entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .find_map(|e| find(&e.path(), name))
}

fn tool(name: &str) -> PathBuf {
    let tools = std::env::var_os("NEXLOAD_TOOLS").expect("checked before");
    find(Path::new(&tools), name).unwrap_or_else(|| panic!("{name} is not in NEXLOAD_TOOLS"))
}

struct Bench {
    dir: TempDir,
    engine: Engine,
    components: Arc<Components>,
    server: TestServer,
}

impl Bench {
    async fn new() -> Option<Self> {
        if std::env::var_os("NEXLOAD_TOOLS").is_none() {
            eprintln!("skipped: NEXLOAD_TOOLS is not set");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("components");
        std::fs::create_dir_all(&folder).unwrap();
        let installed: Vec<String> = [
            ("ytdlp", "yt-dlp.exe"),
            ("ffmpeg", "ffmpeg.exe"),
            ("deno", "deno.exe"),
        ]
        .iter()
        .map(|(id, name)| {
            let path = serde_json::to_string(&tool(name)).unwrap();
            format!(r#""{id}": {{"version": "1", "program": {path}}}"#)
        })
        .collect();
        let state = format!(r#"{{"installed": {{{}}}}}"#, installed.join(","));
        std::fs::write(folder.join("components.json"), state).unwrap();
        let unpack = Arc::new(|_| panic!("nothing is installed here"));
        let components = Arc::new(Components::new(folder, unpack));
        assert!(components.missing().is_empty());

        let mut config = EngineConfig::new(dir.path().join("test.db"));
        config.proxy = ProxySetting::Direct;
        config.runner = Some(Arc::new(MediaRunner::new(components.clone())));
        Some(Self {
            engine: Engine::open(config).await.unwrap(),
            components,
            server: TestServer::start().await,
            dir,
        })
    }

    /// Runs ffmpeg in a folder of its own and puts everything it makes on the server.
    fn make(&self, name: &str, arguments: &str) {
        let folder = self.dir.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let subtitles = "WEBVTT\n\n00:00.500 --> 00:03.000\nسلام\n";
        std::fs::write(folder.join("fa.vtt"), subtitles).unwrap();
        std::fs::write(folder.join("key"), b"0123456789abcdef").unwrap();
        std::fs::write(folder.join("keyinfo"), "key\nkey\n").unwrap();
        let output = Command::new(tool("ffmpeg.exe"))
            .current_dir(&folder)
            .args(["-nostdin", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440"])
            .args(["-t", "8", "-pix_fmt", "yuv420p", "-g", "50"])
            // A bar stands for a space within an argument.
            .args(arguments.split_whitespace().map(|a| a.replace('|', " ")))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            self.serve(name, path.file_name().unwrap().to_str().unwrap(), &path);
        }
    }

    fn serve(&self, folder: &str, name: &str, path: &Path) {
        let body = std::fs::read(path).unwrap();
        self.server
            .add(&format!("/{folder}/{name}"), FileSpec::with_body(body));
    }

    fn put(&self, path: &str, body: &str) -> String {
        self.server
            .add(path, FileSpec::with_body(body.as_bytes().to_vec()))
    }

    async fn look(&self, url: &str) -> nexload_engine::Result<Media> {
        let page = Page {
            title: Some("Test".into()),
            found: vec![Found {
                url: url.into(),
                ..Found::default()
            }],
            ..Page::default()
        };
        inspect(&self.engine, &self.components, &page).await
    }

    async fn add(&self, media: &Media, choice: usize, subtitles: &[usize]) -> DownloadId {
        let order = media.order(choice, subtitles).unwrap();
        let id = self
            .engine
            .add(AddDownload {
                url: order.url,
                directory: self.dir.path().join("files"),
                file_name: order.file_name,
                plan: order.plan,
                headers: order.headers,
                ..AddDownload::default()
            })
            .await
            .unwrap();
        self.engine.start(id).await.unwrap();
        id
    }

    async fn finish(&self, id: DownloadId) -> Download {
        let wait = async {
            loop {
                let download = self.engine.get(id).await.unwrap();
                match download.state {
                    State::Completed => return download,
                    State::Failed => panic!("{:?}", download.error),
                    _ => sleep(Duration::from_millis(50)).await,
                }
            }
        };
        timeout(Duration::from_secs(120), wait).await.unwrap()
    }
}

/// Codecs and seconds of a file.
fn probe(path: &Path) -> (Vec<String>, f64) {
    let output = Command::new(tool("ffprobe.exe"))
        .args(["-v", "error", "-of", "csv=p=0"])
        .args(["-show_entries", "stream=codec_name:format=duration"])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success() && output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    let mut lines: Vec<String> = text.lines().map(|l| l.trim().to_owned()).collect();
    let seconds = lines.pop().unwrap().parse().unwrap();
    (lines, seconds)
}

fn path(download: &Download) -> PathBuf {
    download.path().expect("a finished download has a path")
}

const TWO_VIDEOS: &str = "-map 0:v -map 1:a -c:v libx264 -c:a aac -hls_time 2 \
     -hls_playlist_type vod";

#[tokio::test(flavor = "multi_thread")]
async fn hls_with_keys_becomes_one_file() {
    let Some(bench) = Bench::new().await else {
        return;
    };
    bench.make(
        "ts",
        &format!("{TWO_VIDEOS} -hls_key_info_file keyinfo list.m3u8"),
    );
    let media = bench
        .look(&bench.server.url("/ts/list.m3u8"))
        .await
        .unwrap();
    assert_eq!(media.seconds.map(f64::round), Some(8.0));
    let video = bench.add(&media, 0, &[]).await;
    let song = bench.add(&media, media.choices.len() - 1, &[]).await;

    let video = bench.finish(video).await;
    let (codecs, seconds) = probe(&path(&video));
    assert_eq!(codecs, ["h264", "aac"]);
    assert!((7.8..8.3).contains(&seconds), "{seconds}");
    assert_eq!(video.file_name.as_deref(), Some("Test.mp4"));

    let song = bench.finish(song).await;
    assert_eq!(song.file_name.as_deref(), Some("Test.mp3"));
    assert_eq!(probe(&path(&song)).0, ["mp3"]);

    // Nothing but the two files is left.
    let files = std::fs::read_dir(bench.dir.path().join("files")).unwrap();
    assert_eq!(files.count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn hls_with_separate_tracks() {
    let Some(bench) = Bench::new().await else {
        return;
    };
    bench.make(
        "f",
        "-map 0:v -map 1:a -c:v libx264 -c:a aac -f hls -hls_time 2 -hls_playlist_type vod \
         -hls_segment_type fmp4 -var_stream_map v:0,agroup:a,name:v|a:0,agroup:a,name:a \
         -master_pl_name ignored.m3u8 -hls_fmp4_init_filename init-%v.mp4 %v.m3u8",
    );
    bench.put(
        "/f/fa.m3u8",
        "#EXTM3U\n#EXT-X-TARGETDURATION:8\n#EXTINF:8,\nfa.vtt\n#EXT-X-ENDLIST\n",
    );
    let master = bench.put(
        "/f/master.m3u8",
        "#EXTM3U\n\
         #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"A\",DEFAULT=YES,URI=\"a.m3u8\"\n\
         #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"فارسی\",LANGUAGE=\"fa\",URI=\"fa.m3u8\"\n\
         #EXT-X-STREAM-INF:BANDWIDTH=300000,RESOLUTION=320x180,CODECS=\"avc1.1,mp4a.40.2\",AUDIO=\"a\",SUBTITLES=\"s\"\n\
         v.m3u8\n",
    );
    let media = bench.look(&master).await.unwrap();
    assert_eq!(media.choices[0].height, Some(180));
    let video = bench.add(&media, 0, &[0]).await;
    let sound = bench.add(&media, 1, &[]).await;
    let video = bench.finish(video).await;
    assert_eq!(probe(&path(&video)).0, ["h264", "aac", "mov_text"]);
    let sound = bench.finish(sound).await;
    assert_eq!(sound.file_name.as_deref(), Some("Test.m4a"));
    assert_eq!(probe(&path(&sound)).0, ["aac"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn dash_becomes_one_file() {
    let Some(bench) = Bench::new().await else {
        return;
    };
    bench.make(
        "d",
        "-map 0:v -map 1:a -c:v libx264 -c:a aac -f dash -seg_duration 2 manifest.mpd",
    );
    bench.make(
        "w",
        "-map 0:v -map 1:a -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -c:a libopus \
         -f dash -dash_segment_type webm -seg_duration 2 manifest.mpd",
    );
    for (name, expected) in [("d", ["h264", "aac"]), ("w", ["vp9", "opus"])] {
        let url = bench.server.url(&format!("/{name}/manifest.mpd"));
        let media = bench.look(&url).await.unwrap();
        assert_eq!(media.choices[0].kind, Kind::Video);
        let id = bench.add(&media, 0, &[]).await;
        let (codecs, seconds) = probe(&path(&bench.finish(id).await));
        assert_eq!(codecs, expected);
        assert!((7.8..8.3).contains(&seconds), "{seconds}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_stream_goes_on() {
    let Some(bench) = Bench::new().await else {
        return;
    };
    bench.make("ts", &format!("{TWO_VIDEOS} -b:v 2M list.m3u8"));
    let media = bench
        .look(&bench.server.url("/ts/list.m3u8"))
        .await
        .unwrap();
    for number in 0..4 {
        let slow = |f: &mut FileSpec| f.connection_bps = Some(100_000);
        bench.server.update(&format!("/ts/list{number}.ts"), slow);
    }
    let id = bench.add(&media, 0, &[]).await;
    let arrived = async {
        while bench.engine.get(id).await.unwrap().downloaded < 300_000 {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(Duration::from_secs(30), arrived).await.unwrap();
    bench.engine.pause(id).await.unwrap();
    let before = bench.server.stats().body_bytes();
    bench.engine.start(id).await.unwrap();
    let download = bench.finish(id).await;
    assert_eq!(probe(&path(&download)).0, ["h264", "aac"]);
    assert!(before > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_downloaded_is_said_before() {
    let Some(bench) = Bench::new().await else {
        return;
    };
    let list = |extra: &str, end: &str| {
        format!("#EXTM3U\n#EXT-X-TARGETDURATION:4\n{extra}#EXTINF:4,\na.ts\n{end}")
    };
    let locked = "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://1\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n";
    let locked = bench.put("/locked.m3u8", &list(locked, "#EXT-X-ENDLIST\n"));
    let live = bench.put("/live.m3u8", &list("", ""));
    let kind = |r: nexload_engine::Result<Media>| r.unwrap_err().kind;
    assert_eq!(kind(bench.look(&locked).await), ErrorKind::DrmProtected);
    assert_eq!(kind(bench.look(&live).await), ErrorKind::LiveStream);
    let text = bench.put("/x.txt", "hello");
    assert_eq!(kind(bench.look(&text).await), ErrorKind::MediaUnsupported);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_left_to_ytdlp() {
    let Some(bench) = Bench::new().await else {
        return;
    };
    bench.make("p", "-map 0:v -map 1:a -c:v libx264 -c:a aac film.mp4");
    let mut html = FileSpec::with_body(
        b"<html><title>A page</title><video src=\"p/film.mp4\"></video></html>".to_vec(),
    );
    html.content_type = Some("text/html".into());
    let url = bench.server.add("/page.html", html);
    let page = Page {
        url: Some(url),
        ..Page::default()
    };
    let media = inspect(&bench.engine, &bench.components, &page)
        .await
        .unwrap();
    assert!(media.title.contains("page"), "{}", media.title);
    let video = bench.add(&media, 0, &[]).await;
    let song = bench.add(&media, media.choices.len() - 1, &[]).await;
    let video = bench.finish(video).await;
    assert_eq!(probe(&path(&video)).0, ["h264", "aac"]);
    let song = bench.finish(song).await;
    assert_eq!(probe(&path(&song)).0, ["mp3"]);
}

/// Needs the internet: `cargo test -p nexload-media -- --ignored --nocapture youtube`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the internet"]
async fn youtube() {
    let Some(bench) = Bench::new().await else {
        return;
    };
    let page = Page {
        url: Some("https://www.youtube.com/watch?v=aqz-KE-bpKQ".into()),
        ..Page::default()
    };
    let media = inspect(&bench.engine, &bench.components, &page)
        .await
        .unwrap();
    eprintln!("{} ({:?} s)", media.title, media.seconds);
    for c in &media.choices {
        eprintln!(
            "{:?} {:?}p{:?} {:?} {} {:?} {}",
            c.kind, c.height, c.fps, c.codec, c.extension, c.size, c.estimated
        );
    }
    eprintln!("{:?}", media.subtitles);
    let small = media
        .choices
        .iter()
        .rposition(|c| c.kind == Kind::Video)
        .unwrap();
    let id = bench.add(&media, small, &[]).await;
    let download = bench.finish(id).await;
    let (codecs, seconds) = probe(&path(&download));
    eprintln!("{:?} {codecs:?} {seconds}", download.file_name);
    assert_eq!(codecs.len(), 2);
    assert!((seconds - media.seconds.unwrap()).abs() < 2.0);
}
