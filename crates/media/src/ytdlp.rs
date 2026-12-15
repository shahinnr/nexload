//! Sites that hide their videos, by way of yt-dlp.
//!
//! The sites change often and yt-dlp with them, so its answers are read with tolerance:
//! whatever is missing or strange is left out instead of being an error.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nexload_engine::{Engine, Error, ErrorKind, Proxy, ProxyKind, Result, Task, TaskProgress};
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::time::{interval, timeout};

use crate::components::{Component, Components};
use crate::plan::{Format, Origin, Output, Plan, Site};
use crate::process::{Family, command, joined, last_words};
use crate::streams::{codec_rank, drm, live};
use crate::{Choice, Headers, Kind, Media, Source, Subtitle, codec_name, container_for};

/// Finding out about a video involves several requests and a JavaScript engine.
const PATIENCE: Duration = Duration::from_secs(90);
/// How often a running yt-dlp is compared with the settings.
const LOOK: Duration = Duration::from_secs(1);
/// The speed limit must have settled for this long before yt-dlp is started anew with it.
const SETTLED: Duration = Duration::from_secs(4);
const COOKIES: &str = "cookies.txt";
/// Marks lines that we asked for.
const MARK: &str = "NEXLOAD";

fn failed(why: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::ComponentFailed, format!("yt-dlp: {why}"))
}

fn header<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    let found = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
    found.map(|(_, value)| value.as_str())
}

fn proxy_text(proxy: Option<&Proxy>) -> String {
    let Some(proxy) = proxy else {
        // Means "none" to yt-dlp, instead of looking for one itself.
        return String::new();
    };
    let scheme = match proxy.kind {
        ProxyKind::Http => "http",
        ProxyKind::Socks5 => "socks5h",
    };
    let host = match proxy.host.contains(':') {
        true => format!("[{}]", proxy.host),
        false => proxy.host.clone(),
    };
    let Ok(mut url) = url::Url::parse(&format!("http://{host}:{}", proxy.port)) else {
        return String::new();
    };
    if let Some((user, password)) = &proxy.credentials {
        // Cannot fail for an address with a host.
        let _ = url.set_username(user);
        let _ = url.set_password(Some(password));
    }
    let text = url.as_str().trim_end_matches('/');
    text.replacen("http", scheme, 1)
}

/// What every call has in common.
fn base_command(
    components: &Components,
    headers: &Headers,
    proxy: Option<&Proxy>,
    source: Option<std::net::IpAddr>,
) -> Result<Command> {
    let mut command = command(&components.path(Component::YtDlp)?);
    let ffmpeg = components.path(Component::Ffmpeg)?;
    command
        .args(["--ignore-config", "--no-playlist", "--encoding", "utf-8"])
        .args(["--color", "never", "--socket-timeout", "20"])
        // A page with many videos gives us the first one.
        .args(["--playlist-items", "1"])
        .arg("--ffmpeg-location")
        .arg(ffmpeg.parent().unwrap_or(&ffmpeg))
        .arg("--cache-dir")
        .arg(components.cache())
        .arg("--proxy")
        .arg(proxy_text(proxy));
    // Only YouTube needs it, so do without if it is missing.
    if let Ok(deno) = components.path(Component::Deno) {
        command
            .arg("--js-runtimes")
            .arg(joined("deno:", deno))
            // Deno would keep its own cache in the user's profile.
            .env("DENO_DIR", components.cache().join("deno"));
    }
    if let Some(source) = source {
        command.arg("--source-address").arg(source.to_string());
    }
    if let Some(language) = header(headers, "Accept-Language") {
        command.arg("--add-headers");
        command.arg(format!("Accept-Language:{language}"));
    }
    Ok(command)
}

/// Writes cookies in the form that yt-dlp reads. Dropping it deletes the file.
struct CookieFile(PathBuf);

impl CookieFile {
    fn write(folder: &Path, page: &str, cookies: &str) -> Result<Self> {
        let path = folder.join(COOKIES);
        let written = std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&path, cookie_text(page, cookies)));
        // Deletes even a file that was only written in part.
        let file = Self(path);
        written.map_err(|e| Error::new(ErrorKind::Disk, format!("cannot pass cookies on: {e}")))?;
        Ok(file)
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::error!(%error, "cannot delete a file with cookies");
        }
    }
}

fn cookie_text(page: &str, cookies: &str) -> String {
    let url = url::Url::parse(page).ok();
    let host = url.as_ref().and_then(|u| u.host_str()).unwrap_or_default();
    // Sites use several hosts, such as `www` and `m`.
    let site = host.strip_prefix("www.").unwrap_or(host);
    let secure = url.as_ref().is_some_and(|u| u.scheme() == "https");
    let mut text = String::from("# Netscape HTTP Cookie File\n");
    for cookie in cookies.split(';') {
        let Some((name, value)) = cookie.trim().split_once('=') else {
            continue;
        };
        if [name, value].iter().any(|t| t.contains(['\t', '\n', '\r'])) {
            continue;
        }
        let secure = if secure { "TRUE" } else { "FALSE" };
        text.push_str(&format!(".{site}\tTRUE\t/\t{secure}\t0\t{name}\t{value}\n"));
    }
    text
}

/// Finds out what a page has. Cookies are only used if the site insists.
pub(crate) async fn inspect(
    engine: &Engine,
    components: &Components,
    page: &str,
    headers: &Headers,
) -> Result<Media> {
    let first = ask(engine, components, page, headers, false).await;
    let cookies = match first {
        Err(error)
            if error.kind == ErrorKind::LoginNeeded && header(headers, "Cookie").is_some() =>
        {
            true
        }
        other => return read(&other?, page, headers, false),
    };
    read(
        &ask(engine, components, page, headers, cookies).await?,
        page,
        headers,
        cookies,
    )
}

async fn ask(
    engine: &Engine,
    components: &Components,
    page: &str,
    headers: &Headers,
    with_cookies: bool,
) -> Result<Vec<u8>> {
    let proxy = engine.proxy(page).await?;
    let mut command = base_command(
        components,
        headers,
        proxy.as_ref(),
        engine.source_address()?,
    )?;
    let mut _cookies = None;
    if let Some(cookies) = header(headers, "Cookie").filter(|_| with_cookies) {
        // Each call needs its own, as there can be several at once.
        static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder = components.cache().join(format!("call-{call}"));
        let file = CookieFile::write(&folder, page, cookies)?;
        command.arg("--cookies").arg(&file.0);
        _cookies = Some(file);
    }
    command.args(["--dump-single-json", "--"]).arg(page);
    let family = Family::start(&mut command).map_err(failed)?;
    let Family { child, .. } = family;
    let output = timeout(PATIENCE, child.wait_with_output())
        .await
        .map_err(|_| Error::new(ErrorKind::Timeout, "the site did not answer in time"))?
        .map_err(failed)?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    Err(explain(&last_words(&output.stderr)))
}

/// Finds the reason in what yt-dlp says. There are no codes, only sentences.
fn explain(words: &str) -> Error {
    let text = words.to_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|p| text.contains(p));
    let kind = if has(&["drm"]) {
        ErrorKind::DrmProtected
    } else if has(&[
        "unsupported url",
        "no video formats found",
        "no media found",
    ]) {
        ErrorKind::MediaUnsupported
    } else if has(&[
        "sign in",
        "log in",
        "login",
        "logged in",
        "logged-in",
        "cookies",
        "members-only",
        "subscribers only",
        "private video",
        "account",
    ]) {
        ErrorKind::LoginNeeded
    } else if has(&[
        "live event will begin",
        "premieres in",
        "is live",
        "livestream",
    ]) {
        ErrorKind::LiveStream
    } else if has(&[
        "unavailable",
        "not available",
        "removed",
        "does not exist",
        "http error 404",
        "http error 410",
        "geo",
        "your country",
        "copyright",
    ]) {
        ErrorKind::MediaUnavailable
    } else if has(&["no space left"]) {
        ErrorKind::DiskFull
    } else if has(&[
        "timed out",
        "getaddrinfo",
        "connection",
        "unable to download webpage",
        "urlopen error",
        "failed to resolve",
    ]) {
        ErrorKind::Network
    } else {
        ErrorKind::ComponentFailed
    };
    Error::new(kind, format!("yt-dlp: {words}"))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Info {
    title: Option<String>,
    duration: Option<f64>,
    is_live: Option<bool>,
    live_status: Option<String>,
    language: Option<String>,
    formats: Vec<Value>,
    subtitles: Option<HashMap<String, Value>>,
    automatic_captions: Option<HashMap<String, Value>>,
    entries: Vec<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct RawFormat {
    format_id: String,
    ext: String,
    vcodec: Option<String>,
    acodec: Option<String>,
    height: Option<f64>,
    fps: Option<f64>,
    tbr: Option<f64>,
    abr: Option<f64>,
    filesize: Option<f64>,
    filesize_approx: Option<f64>,
    protocol: Option<String>,
    language: Option<String>,
    language_preference: Option<f64>,
    audio_channels: Option<f64>,
    dynamic_range: Option<String>,
    has_drm: Option<Value>,
    format_note: Option<String>,
}

/// Bit rate of sound in kbit/s.
const USUAL_SOUND: f64 = 128.0;

impl RawFormat {
    /// `None` if there is certainly no picture.
    fn has_video(&self) -> bool {
        match self.vcodec.as_deref() {
            Some("none") => false,
            Some(_) => true,
            // Not said. Sizes and endings give it away.
            None => {
                self.height.is_some()
                    || matches!(self.ext.as_str(), "mp4" | "webm" | "mkv" | "flv" | "mov")
            }
        }
    }

    fn has_audio(&self) -> bool {
        self.acodec.as_deref() != Some("none")
    }

    fn size(&self, seconds: Option<f64>) -> (Option<u64>, bool) {
        if let Some(size) = self.filesize {
            return (Some(size as u64), false);
        }
        // Some sites do not say it for sound. It is small next to a picture, so that a
        // usual value is better than no size at all.
        let rate = self.tbr.or((!self.has_video()).then_some(USUAL_SOUND));
        let from_rate = || Some(rate? * 1000.0 / 8.0 * seconds?);
        let size = self.filesize_approx.or_else(from_rate);
        (size.filter(|&s| s > 0.0).map(|s| s as u64), true)
    }

    /// Whether it may hold anything, even what does not fit into MP4.
    fn is_mystery(&self) -> bool {
        let unknown = self.vcodec.is_none() || self.acodec.is_none();
        unknown && matches!(self.ext.as_str(), "webm" | "mkv" | "flv" | "avi" | "ogv")
    }

    fn is_direct(&self) -> bool {
        let protocol = self.protocol.as_deref().unwrap_or_default();
        protocol.starts_with("http") && !protocol.contains("dash")
    }

    fn is_drm(&self) -> bool {
        self.has_drm.as_ref().and_then(Value::as_bool) == Some(true)
    }
}

/// Turns yt-dlp's answer into a short list.
fn read(json: &[u8], page: &str, headers: &Headers, cookies: bool) -> Result<Media> {
    let value: Value = serde_json::from_slice(json).map_err(failed)?;
    let mut info: Info = serde_json::from_value(value).map_err(failed)?;
    let entries = std::mem::take(&mut info.entries);
    let info = match entries.into_iter().find(|e| !e.is_null()) {
        Some(first) => serde_json::from_value(first).map_err(failed)?,
        None => info,
    };
    let status = info.live_status.as_deref().unwrap_or_default();
    if info.is_live == Some(true) || matches!(status, "is_live" | "is_upcoming") {
        return Err(live());
    }
    let all: Vec<RawFormat> = info
        .formats
        .into_iter()
        .filter_map(|f| serde_json::from_value(f).ok())
        .collect();
    let some_drm = all.iter().any(RawFormat::is_drm);
    let formats: Vec<RawFormat> = all
        .into_iter()
        .filter(|f| !f.is_drm() && f.ext != "mhtml" && (f.has_video() || f.has_audio()))
        .filter(|f| {
            // The same sound with fewer differences between loud and quiet.
            let note = f.format_note.as_deref().unwrap_or_default();
            !note.contains("DRC")
        })
        .collect();
    if formats.is_empty() {
        return Err(match some_drm {
            true => drm(),
            false => Error::new(ErrorKind::MediaUnsupported, "yt-dlp found no video here"),
        });
    }

    let builder = Builder {
        page,
        headers: if cookies {
            headers.clone()
        } else {
            let public = headers.iter().filter(|(n, _)| !is_secret(n));
            public.cloned().collect()
        },
        seconds: info.duration,
        cookies,
    };
    let sound = best_sound(&formats, info.language.as_deref());
    let mut choices = builder.videos(&formats, sound);
    choices.extend(builder.sounds(sound, choices.last(), &formats));

    let mut subtitles = Vec::new();
    let plain = |language: &String| {
        // Reaches a command line, and some sites list comments or thumbnails as subtitles.
        let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
        language.chars().all(fits) && !["live_chat", "rechat", "danmaku"].contains(&&**language)
    };
    for (language, list) in info.subtitles.unwrap_or_default() {
        if plain(&language) {
            let name = list.pointer("/0/name").and_then(Value::as_str);
            subtitles.push(Subtitle {
                name: name.map(str::to_owned),
                language,
                automatic: false,
                url: None,
            });
        }
    }
    if subtitles.is_empty() {
        // Only what was spoken. Sites can also translate that into 150 languages.
        let spoken = info.language.unwrap_or_default();
        let captions = info.automatic_captions.unwrap_or_default();
        let mut found = captions.keys().filter(|l| plain(l));
        let original = found.clone().find(|l| l.ends_with("-orig"));
        if let Some(language) = original.or_else(|| found.find(|l| **l == spoken)) {
            subtitles.push(Subtitle {
                name: None,
                language: language.clone(),
                automatic: true,
                url: None,
            });
        }
    }
    subtitles.sort_by(|a, b| a.language.cmp(&b.language));
    Ok(Media {
        title: info.title.unwrap_or_default(),
        seconds: info.duration,
        choices,
        subtitles,
    })
}

fn is_secret(header: &str) -> bool {
    header.eq_ignore_ascii_case("cookie") || header.eq_ignore_ascii_case("authorization")
}

/// The sound that goes with all videos.
fn best_sound<'a>(formats: &'a [RawFormat], language: Option<&str>) -> Option<&'a RawFormat> {
    let sounds = formats.iter().filter(|f| !f.has_video() && f.has_audio());
    sounds.max_by(|a, b| {
        let score = |f: &RawFormat| {
            (
                (f.language_preference.unwrap_or(0.0) * 100.0) as i64,
                language.is_some() && f.language.as_deref() == language,
                // Stereo AAC plays everywhere.
                f.audio_channels.unwrap_or(2.0) <= 2.0,
                f.acodec.as_deref().and_then(codec_name) == Some("AAC"),
                f.is_direct(),
                (f.abr.or(f.tbr).unwrap_or(0.0) * 10.0) as i64,
            )
        };
        score(a).cmp(&score(b))
    })
}

struct Builder<'a> {
    page: &'a str,
    headers: Headers,
    seconds: Option<f64>,
    cookies: bool,
}

impl Builder<'_> {
    fn choice(&self, kind: Kind, parts: &[&RawFormat], output: Output) -> Choice {
        let sizes: Vec<_> = parts.iter().map(|f| f.size(self.seconds)).collect();
        let size = sizes.iter().map(|(size, _)| *size).sum::<Option<u64>>();
        let height = parts[0].height.filter(|_| kind == Kind::Video);
        let height = height.map(|h| h as u32).filter(|&h| h > 0);
        let site = Site {
            page: self.page.into(),
            formats: parts
                .iter()
                .zip(&sizes)
                .map(|(format, (size, _))| Format {
                    id: format.format_id.clone(),
                    size: *size,
                })
                .collect(),
            height,
            cookies: self.cookies,
            ..Site::default()
        };
        Choice {
            kind,
            height,
            fps: None,
            bitrate: None,
            codec: None,
            extension: output.extension().into(),
            size,
            estimated: sizes.iter().any(|(_, estimated)| *estimated),
            subtitles: output.is_video(),
            name: None,
            source: Source::Plan {
                url: self.page.into(),
                plan: Plan {
                    origin: Origin::Site(site),
                    output,
                    size,
                },
            },
            headers: self.headers.clone(),
        }
    }

    /// The best video for every height.
    fn videos(&self, formats: &[RawFormat], sound: Option<&RawFormat>) -> Vec<Choice> {
        let mut videos: Vec<&RawFormat> = formats.iter().filter(|f| f.has_video()).collect();
        let codec = |f: &RawFormat| f.vcodec.as_deref().and_then(codec_name);
        videos.sort_by_key(|f| {
            (
                -(f.height.unwrap_or(0.0) as i64),
                f.dynamic_range.as_deref().is_some_and(|r| r != "SDR"),
                -i64::from(f.fps.unwrap_or(0.0) > 40.0),
                codec_rank(codec(f)),
                !f.is_direct(),
                f.has_audio() && sound.is_some(),
                -((f.tbr.unwrap_or(0.0) * 10.0) as i64),
            )
        });
        videos.dedup_by(|b, a| a.height == b.height);
        videos
            .into_iter()
            .map(|video| {
                let mut parts = vec![video];
                parts.extend(sound.filter(|_| video.acodec.as_deref() == Some("none")));
                let codecs = parts.iter().flat_map(|f| [&f.vcodec, &f.acodec]);
                let output = match parts.iter().any(|f| f.is_mystery()) {
                    true => Output::Mkv,
                    false => container_for(codecs.flatten().map(String::as_str)),
                };
                Choice {
                    fps: video.fps.map(|f| f.round() as u32).filter(|&f| f > 0),
                    codec: codec(video).map(str::to_owned),
                    ..self.choice(Kind::Video, &parts, output)
                }
            })
            .collect()
    }

    /// The sound alone, as it is and as MP3.
    fn sounds(
        &self,
        sound: Option<&RawFormat>,
        smallest: Option<&Choice>,
        formats: &[RawFormat],
    ) -> Vec<Choice> {
        // Without separate sound, it is taken out of the smallest video that has any.
        let smallest = smallest.and_then(|c| match &c.source {
            Source::Plan { plan, .. } => match &plan.origin {
                Origin::Site(site) => site.formats.first(),
                _ => None,
            },
            Source::File(_) => None,
        });
        let smallest = smallest.and_then(|s| formats.iter().find(|f| f.format_id == s.id));
        let Some(sound) = sound.or(smallest.filter(|f| f.has_audio())) else {
            return Vec::new();
        };
        let codec = sound.acodec.as_deref().and_then(codec_name);
        let original = match codec {
            Some("Opus") => Output::Opus,
            Some("MP3") => Output::Mp3,
            None if sound.ext == "mp3" => Output::Mp3,
            _ => Output::M4a,
        };
        let rate = sound.abr.filter(|&r| r > 0.0);
        let rate = rate.or(sound.tbr.filter(|_| !sound.has_video()));
        let mut outputs = vec![original, Output::Mp3];
        outputs.dedup();
        outputs
            .into_iter()
            .map(|output| {
                let choice = self.choice(Kind::Audio, &[sound], output);
                Choice {
                    bitrate: rate.map(|r| (r * 1000.0) as u64),
                    codec: codec.filter(|_| output == original).map(str::to_owned),
                    // Nobody knows how large it is after converting.
                    estimated: choice.estimated || output != original,
                    ..choice
                }
            })
            .collect()
    }
}

/// How to name the wanted formats, and something similar in case they are gone.
fn selector(site: &Site, output: Output) -> String {
    let plain = |id: &str| {
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let mut options = Vec::new();
    if site.formats.iter().all(|f| plain(&f.id)) {
        let ids: Vec<&str> = site.formats.iter().map(|f| f.id.as_str()).collect();
        options.push(ids.join("+"));
    }
    if output.is_video() {
        if let Some(height) = site.height {
            options.push(format!("bv*[height<={height}]+ba"));
            options.push(format!("b[height<={height}]"));
        }
        options.push("bv*+ba".into());
    } else {
        options.push("ba".into());
    }
    options.push("b".into());
    options.join("/")
}

fn download_arguments(site: &Site, output: Output, limit: Option<u64>) -> Vec<OsString> {
    let mut list: Vec<OsString> = Vec::new();
    let mut add = |arguments: &[&str]| list.extend(arguments.iter().map(OsString::from));
    add(&["--newline", "--progress", "--no-mtime", "--continue"]);
    add(&["--no-warnings", "--concurrent-fragments", "8"]);
    add(&["--progress-delta", "0.2"]);
    add(&[
        "--progress-template",
        &format!(
            "download:{MARK}|%(info.format_id)s|%(progress.downloaded_bytes)s|\
             %(progress.total_bytes)s|%(progress.total_bytes_estimate)s"
        ),
    ]);
    add(&[
        "--progress-template",
        &format!("postprocess:{MARK}-JOIN|%(progress.status)s"),
    ]);
    add(&["--output", "media.%(ext)s", "--format"]);
    add(&[&selector(site, output)]);
    if let Some(limit) = limit {
        add(&["--limit-rate", &limit.max(1).to_string()]);
    }
    match output {
        Output::Mp4 | Output::Mkv => {
            let container = output.extension();
            add(&[
                "--merge-output-format",
                container,
                "--remux-video",
                container,
            ]);
        }
        Output::M4a | Output::Opus => {
            add(&["--extract-audio", "--audio-format", output.extension()]);
        }
        Output::Mp3 => {
            add(&["--extract-audio", "--audio-format", "mp3"]);
            add(&["--audio-quality", "2"]);
        }
    }
    if output.is_video() && !site.subtitles.is_empty() {
        add(&["--embed-subs", "--write-subs", "--sub-langs"]);
        add(&[&site.subtitles.join(",")]);
        if site.automatic_subtitles {
            add(&["--write-auto-subs"]);
        }
    }
    list
}

/// Downloads with yt-dlp and returns the file.
pub(crate) async fn download(
    components: &Components,
    task: &Task,
    site: &Site,
    plan: &Plan,
) -> Result<PathBuf> {
    if let Some(size) = plan.size {
        // Picture and sound exist twice while they are being joined.
        task.check_space(size)?;
    }
    let host = url::Url::parse(&site.page).ok();
    let host = host
        .as_ref()
        .and_then(|u| u.host_str())
        .unwrap_or_default()
        .to_owned();
    let mut progress = Parts::new(site, plan.size);
    let mut failures = 0;
    loop {
        match run(components, task, site, plan, &host, &mut progress).await {
            Ok(Ended::Complete) => break,
            Ok(Ended::NewLimit) => {}
            Err(error) if error.kind == ErrorKind::Network && failures < 5 => {
                failures += 1;
                let delay = Duration::from_secs(2 << failures);
                tracing::warn!(%error, ?delay, "yt-dlp failed, will retry");
                task.retrying(delay, error);
                tokio::time::sleep(delay).await;
            }
            Err(error) => return Err(error),
        }
    }
    find_result(&task.folder, plan.output)
}

fn find_result(folder: &Path, output: Output) -> Result<PathBuf> {
    let expected = folder.join(format!("media.{}", output.extension()));
    if expected.is_file() {
        return Ok(expected);
    }
    Err(failed("the finished file is missing"))
}

enum Ended {
    Complete,
    /// Stopped in order to start again with another speed limit.
    NewLimit,
}

async fn run(
    components: &Components,
    task: &Task,
    site: &Site,
    plan: &Plan,
    host: &str,
    progress: &mut Parts,
) -> Result<Ended> {
    let proxy = task.proxy(&site.page).await?;
    let source = task.source_address()?;
    let mut command = base_command(components, &task.headers, proxy.as_ref(), source)?;
    let mut _cookies = None;
    if let Some(cookies) = header(&task.headers, "Cookie").filter(|_| site.cookies) {
        let file = CookieFile::write(&task.folder, &site.page, cookies)?;
        command.arg("--cookies").arg(&file.0);
        _cookies = Some(file);
    }
    let limit = task.speed_limit();
    command
        .args(download_arguments(site, plan.output, limit))
        .arg("--paths")
        .arg(&task.folder)
        .arg("--")
        .arg(&site.page);
    let mut family = Family::start(&mut command).map_err(failed)?;
    let child = &mut family.child;
    let (Some(output), Some(mut errors)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(failed("no output"));
    };
    // Read on the side, so that a full pipe never stops the program.
    let complaints = tokio::spawn(async move {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text).await;
        text
    });
    let mut lines = BufReader::new(output).split(b'\n');
    let mut look = interval(LOOK);
    let mut changed: Option<Instant> = None;
    let mut joining = false;
    loop {
        tokio::select! {
            line = lines.next_segment() => {
                let Some(line) = line.map_err(failed)? else { break };
                let line = String::from_utf8_lossy(&line);
                let line = line.trim();
                if line.starts_with(&format!("{MARK}-JOIN|")) {
                    if !joining {
                        joining = true;
                        task.assembling();
                    }
                } else if let Some(news) = line.strip_prefix(&format!("{MARK}|")) {
                    joining = false;
                    let new = progress.update(news);
                    task.count(host, new);
                    task.report(progress.report());
                }
            }
            _ = look.tick() => {
                // Fails if a data cap has been reached in the meantime.
                task.source_address()?;
                if joining || task.speed_limit() == limit {
                    changed = None;
                } else if changed.get_or_insert_with(Instant::now).elapsed() >= SETTLED {
                    return Ok(Ended::NewLimit);
                }
            }
        }
    }
    let status = family.child.wait().await.map_err(failed)?;
    if status.success() {
        return Ok(Ended::Complete);
    }
    let words = last_words(&complaints.await.unwrap_or_default());
    tracing::error!(words, %status, "yt-dlp failed");
    Err(explain(&words))
}

/// Adds up the files that yt-dlp fetches one after the other.
struct Parts {
    /// By format: what has arrived and how much there is.
    files: Vec<(String, u64, Option<u64>)>,
    expected: Option<u64>,
    started: Instant,
    /// The last few seconds, for the speed.
    samples: std::collections::VecDeque<(Instant, u64)>,
    counted: u64,
}

impl Parts {
    fn new(site: &Site, expected: Option<u64>) -> Self {
        Self {
            files: site
                .formats
                .iter()
                .map(|f| (f.id.clone(), 0, f.size))
                .collect(),
            expected,
            started: Instant::now(),
            samples: Default::default(),
            counted: 0,
        }
    }

    /// Reads a line of progress and returns how many bytes are new.
    fn update(&mut self, line: &str) -> u64 {
        let mut parts = line.split('|');
        let id = parts.next().unwrap_or_default();
        let mut number = || {
            let text = parts.next()?;
            text.parse::<f64>().ok().map(|n| n as u64)
        };
        let (Some(arrived), exact, estimate) = (number(), number(), number()) else {
            return 0;
        };
        let position = match self.files.iter().position(|(known, ..)| known == id) {
            Some(position) => position,
            None => {
                self.files.push((id.to_owned(), 0, None));
                self.files.len() - 1
            }
        };
        let file = &mut self.files[position];
        let new = arrived.saturating_sub(file.1);
        // The first news after a pause tell what was there already.
        let is_old = file.1 == 0 && self.started.elapsed() < Duration::from_millis(50);
        file.1 = arrived.max(file.1);
        file.2 = exact.or(estimate).or(file.2);
        if is_old {
            return 0;
        }
        self.counted += new;
        let now = Instant::now();
        self.samples.push_back((now, self.counted));
        while self.samples.len() > 2 && now - self.samples[1].0 >= Duration::from_secs(3) {
            self.samples.pop_front();
        }
        new
    }

    fn report(&self) -> TaskProgress {
        let downloaded: u64 = self.files.iter().map(|f| f.1).sum();
        let total: Option<u64> = self.files.iter().map(|f| f.2).sum();
        let speed = match (self.samples.front(), self.samples.back()) {
            (Some((t0, b0)), Some((t1, b1))) if t1 > t0 => {
                (b1 - b0) as f64 / (*t1 - *t0).as_secs_f64()
            }
            _ => 0.0,
        };
        TaskProgress {
            downloaded,
            total: total.or(self.expected).map(|t| t.max(downloaded)),
            bytes_per_second: speed as u64,
            connections: 1,
            segments: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer() -> Value {
        serde_json::json!({
            "title": "A film", "duration": 100, "language": "en", "surprise": [1],
            "formats": [
                {"format_id": "sb0", "ext": "mhtml", "vcodec": "none", "acodec": "none"},
                {"format_id": "139-drc", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.5",
                 "abr": 200, "protocol": "https", "format_note": "low, DRC"},
                {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2",
                 "abr": 129.5, "filesize": 1000, "protocol": "https", "audio_channels": 2},
                {"format_id": "251", "ext": "webm", "vcodec": "none", "acodec": "opus",
                 "abr": 160, "filesize": 1200, "protocol": "https", "audio_channels": 2},
                {"format_id": "258", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2",
                 "abr": 387, "filesize": 4000, "protocol": "https", "audio_channels": 6},
                {"format_id": "18", "ext": "mp4", "vcodec": "avc1.42", "acodec": "mp4a.40.2",
                 "height": 360, "tbr": 80, "protocol": "https"},
                {"format_id": "136", "ext": "mp4", "vcodec": "avc1.4d", "acodec": "none",
                 "height": 720, "fps": 30, "filesize": 5000, "protocol": "https"},
                {"format_id": "311", "ext": "mp4", "vcodec": "avc1.4d", "acodec": "none",
                 "height": 720, "fps": 60, "tbr": 9000, "protocol": "m3u8_native"},
                {"format_id": "298", "ext": "mp4", "vcodec": "avc1.4d", "acodec": "none",
                 "height": 720, "fps": 60, "filesize": 9000, "protocol": "https"},
                {"format_id": "315", "ext": "webm", "vcodec": "vp9", "acodec": "none",
                 "height": 2160, "fps": 60, "filesize": 90000, "protocol": "https"},
                {"format_id": "401", "ext": "mp4", "vcodec": "av01.0", "acodec": "none",
                 "height": 2160, "fps": 60, "filesize": 70000, "protocol": "https"},
                {"format_id": "odd", "height": "tall"}
            ],
            "subtitles": {"live_chat": [{}], "fa": [{"name": "Persian"}], "a;b": [{}]},
            "automatic_captions": {"en-orig": [{}], "de": [{}]}
        })
    }

    fn site(choice: &Choice) -> &Site {
        match &choice.source {
            Source::Plan { plan, .. } => match &plan.origin {
                Origin::Site(site) => site,
                _ => panic!("a site was expected"),
            },
            Source::File(_) => panic!("a plan was expected"),
        }
    }

    fn read_value(value: &Value) -> Result<Media> {
        let headers = vec![
            ("Cookie".to_owned(), "a=1".to_owned()),
            ("User-Agent".to_owned(), "x".to_owned()),
        ];
        read(
            &serde_json::to_vec(value).unwrap(),
            "https://v.example/1",
            &headers,
            false,
        )
    }

    #[test]
    fn a_short_list_is_made() {
        let media = read_value(&answer()).unwrap();
        let list: Vec<_> = media
            .choices
            .iter()
            .map(|c| {
                let ids: Vec<_> = site(c).formats.iter().map(|f| f.id.as_str()).collect();
                (c.height, ids.join("+"), c.extension.as_str(), c.size)
            })
            .collect();
        assert_eq!(
            list,
            [
                (Some(2160), "401+140".into(), "mp4", Some(71_000)),
                (Some(720), "298+140".into(), "mp4", Some(10_000)),
                (Some(360), "18".into(), "mp4", Some(1_000_000)),
                (None, "140".into(), "m4a", Some(1000)),
                (None, "140".into(), "mp3", Some(1000)),
            ]
        );
        assert_eq!(media.choices[1].fps, Some(60));
        assert!(media.choices[2].estimated && !media.choices[1].estimated);
        assert_eq!(media.choices[0].headers.len(), 1, "no cookies without need");
        let languages: Vec<_> = media
            .subtitles
            .iter()
            .map(|s| s.language.as_str())
            .collect();
        assert_eq!(languages, ["fa"]);

        let order = media.order(0, &[0]).unwrap();
        assert_eq!(order.file_name.as_deref(), Some("A film.mp4"));
        let plan = Plan::parse(&order.plan.unwrap()).unwrap();
        let Origin::Site(site) = &plan.origin else {
            panic!("a site was expected");
        };
        assert_eq!(site.subtitles, ["fa"]);
        assert!(!site.automatic_subtitles);
        assert_eq!(
            selector(site, plan.output),
            "401+140/bv*[height<=2160]+ba/b[height<=2160]/bv*+ba/b"
        );
    }

    #[test]
    fn sites_that_say_little() {
        let media = read_value(
            &serde_json::json!({"title": "a", "duration": 80.0, "formats": [
                {"format_id": "s", "ext": "mp4", "vcodec": "none", "protocol": "m3u8_native"},
                {"format_id": "v", "ext": "mp4", "height": 720, "vcodec": "avc1", "acodec": "none",
                 "tbr": 1000.0, "protocol": "m3u8_native"},
                {"format_id": "w", "ext": "webm", "height": 2250, "protocol": "https"},
            ]}),
        )
        .unwrap();
        let [original, stream, sound, ..] = &media.choices[..] else {
            panic!("{:?}", media.choices)
        };
        // Nobody knows what is in it, and not everything fits into MP4.
        assert_eq!((original.extension.as_str(), original.size), ("mkv", None));
        assert_eq!((stream.size, stream.estimated), (Some(11_280_000), true));
        assert_eq!(sound.size, Some(1_280_000));
    }

    #[test]
    fn what_cannot_be_downloaded() {
        let kind = |value: Value| read_value(&value).unwrap_err().kind;
        assert_eq!(
            kind(serde_json::json!({"is_live": true})),
            ErrorKind::LiveStream
        );
        let locked = serde_json::json!({"formats": [
            {"format_id": "1", "ext": "mp4", "vcodec": "avc1", "has_drm": true}]});
        assert_eq!(kind(locked), ErrorKind::DrmProtected);
        assert_eq!(kind(serde_json::json!({})), ErrorKind::MediaUnsupported);
    }

    #[test]
    fn the_first_of_several_videos() {
        let media = read_value(&serde_json::json!({
            "_type": "playlist", "title": "List", "entries": [null, answer()]}));
        assert_eq!(media.unwrap().title, "A film");
    }

    #[test]
    fn reasons_are_understood() {
        for (words, kind) in [
            (
                "ERROR: Unsupported URL: https://a/",
                ErrorKind::MediaUnsupported,
            ),
            (
                "ERROR: [youtube] x: Sign in to confirm you're not a bot",
                ErrorKind::LoginNeeded,
            ),
            (
                "ERROR: [youtube] x: Video unavailable. Removed",
                ErrorKind::MediaUnavailable,
            ),
            (
                "ERROR: [x] This video is DRM protected",
                ErrorKind::DrmProtected,
            ),
            (
                "ERROR: Unable to download webpage: <urlopen error timed out>",
                ErrorKind::Network,
            ),
            ("ERROR: something new", ErrorKind::ComponentFailed),
        ] {
            assert_eq!(explain(words).kind, kind, "{words}");
        }
    }

    #[test]
    fn progress_adds_up() {
        let site = Site {
            formats: ["v", "a"]
                .map(|id| Format {
                    id: id.into(),
                    size: Some(100),
                })
                .to_vec(),
            ..Site::default()
        };
        let mut parts = Parts::new(&site, Some(200));
        parts.started -= Duration::from_secs(1);
        assert_eq!(parts.update("v|40|NA|120.0"), 40);
        assert_eq!(parts.update("v|50|110|NA"), 10);
        assert_eq!(parts.update("nonsense"), 0);
        let seen = parts.report();
        assert_eq!((seen.downloaded, seen.total), (50, Some(210)));
        parts.update("a|100|100|NA");
        assert_eq!(parts.report().downloaded, 150);
    }

    #[test]
    fn cookies_and_proxies_are_passed_on() {
        let text = cookie_text("https://www.v.example/x", "a=1; b=x=y; bad; c=1\t2");
        assert_eq!(
            text,
            "# Netscape HTTP Cookie File\n.v.example\tTRUE\t/\tTRUE\t0\ta\t1\n\
             .v.example\tTRUE\t/\tTRUE\t0\tb\tx=y\n"
        );
        let proxy = Proxy::parse("socks5://me:p%40ss@10.0.0.1:1080").unwrap();
        assert_eq!(
            proxy_text(Some(&proxy)),
            "socks5h://me:p%40ss@10.0.0.1:1080"
        );
        assert_eq!(proxy_text(None), "");
    }
}
