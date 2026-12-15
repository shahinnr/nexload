//! Decides who finds out what a page has to offer.

use nexload_engine::{Engine, Error, ErrorKind, Result};

use crate::components::{Component, Components};
use crate::{Choice, Headers, Kind, Media, Source, streams, ytdlp};

/// Sites where the addresses that a browser sees are of no use, because the pieces cannot
/// be fetched again or belong to a player that does more than a playlist says.
const SITES: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "youtube-nocookie.com",
    "instagram.com",
    "facebook.com",
    "fb.watch",
    "twitter.com",
    "x.com",
    "tiktok.com",
    "vimeo.com",
    "dailymotion.com",
    "twitch.tv",
    "soundcloud.com",
    "reddit.com",
    "bilibili.com",
    "aparat.com",
];

/// At most this many files are looked at. Pages with more show previews, not films.
const MOST_FILES: usize = 8;

/// What the browser or the user has to say.
#[derive(Debug, Clone, Default)]
pub struct Page {
    pub url: Option<String>,
    pub title: Option<String>,
    /// How long the video is that the user means. Pages may have several, and
    /// advertisements besides.
    pub seconds: Option<f64>,
    /// For requests to the page itself.
    pub headers: Headers,
    /// What the browser has seen the page load.
    pub found: Vec<Found>,
}

#[derive(Debug, Clone, Default)]
pub struct Found {
    pub url: String,
    pub headers: Headers,
    /// If the browser shows it already.
    pub height: Option<u32>,
}

/// Whether yt-dlp has to be asked first.
fn is_known_site(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    SITES.iter().any(|site| {
        host.strip_suffix(site)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

/// Finds out which qualities a page has.
pub async fn inspect(engine: &Engine, components: &Components, page: &Page) -> Result<Media> {
    let known = page.url.as_deref().is_some_and(is_known_site);
    let mut failure = None;
    if !known {
        match look_at_found(engine, components, page).await {
            Ok(Some(media)) => return Ok(media),
            Ok(None) => {}
            Err(error) if is_final(&error) => return Err(error),
            Err(error) => {
                tracing::info!(%error, "what the browser found is of no use");
                failure = Some(error);
            }
        }
    }
    let Some(url) = &page.url else {
        return Err(failure.unwrap_or_else(nothing));
    };
    let error = match ytdlp::inspect(engine, components, url, &page.headers).await {
        Ok(mut media) => {
            if media.title.trim().is_empty() {
                media.title = page.title.clone().unwrap_or_default();
            }
            return Ok(media);
        }
        Err(error) => error,
    };
    if known
        && error.kind == ErrorKind::MediaUnsupported
        && let Some(media) = look_at_found(engine, components, page).await?
    {
        return Ok(media);
    }
    // "Unsupported" says less than what went wrong before.
    Err(match failure {
        Some(first) if error.kind == ErrorKind::MediaUnsupported => first,
        _ => error,
    })
}

fn nothing() -> Error {
    Error::new(ErrorKind::MediaUnsupported, "there is no video here")
}

/// Nobody else can help with these.
fn is_final(error: &Error) -> bool {
    matches!(
        error.kind,
        ErrorKind::DrmProtected | ErrorKind::LiveStream | ErrorKind::ComponentMissing
    )
}

async fn look_at_found(
    engine: &Engine,
    components: &Components,
    page: &Page,
) -> Result<Option<Media>> {
    let mut failure: Option<Error> = None;
    let mut files = Vec::new();
    let mut other = None;
    for found in page.found.iter().take(MOST_FILES) {
        match engine.probe(&found.url, &found.headers).await {
            Ok(file) => match kind_of(&file.file_name, file.content_type.as_deref()) {
                Some(FileKind::List) => {
                    // Say at once what is missing, not after the user has chosen.
                    components.path(Component::Ffmpeg)?;
                    let seen =
                        streams::inspect(engine, &found.url, &found.headers, found.height).await;
                    match seen {
                        Ok(stream) => {
                            let fits = is_as_long(stream.seconds, page.seconds);
                            let media = Media {
                                title: page.title.clone().unwrap_or_default(),
                                seconds: stream.seconds,
                                choices: stream.choices,
                                subtitles: stream.subtitles,
                            };
                            if fits {
                                return Ok(Some(media));
                            }
                            other.get_or_insert(media);
                        }
                        // Other lists may be advertisements, so look at all of them.
                        Err(error) => failure = failure.filter(is_final).or(Some(error)),
                    }
                }
                Some(FileKind::Media(kind)) => files.push(file_choice(found, kind, &file)),
                None => {}
            },
            Err(error) => failure = failure.filter(is_final).or(Some(error)),
        }
    }
    if files.is_empty() && other.is_some() {
        return Ok(other);
    }
    if files.is_empty() {
        return failure.map_or(Ok(None), Err);
    }
    files.sort_by_key(|c| (c.kind == Kind::Audio, std::cmp::Reverse(c.size)));
    Ok(Some(Media {
        title: page.title.clone().unwrap_or_default(),
        seconds: None,
        choices: files,
        subtitles: Vec::new(),
    }))
}

/// Whether these can be the same video, as far as anybody knows.
fn is_as_long(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) if b.is_finite() => (a - b).abs() <= 3.0 + b * 0.02,
        _ => true,
    }
}

enum FileKind {
    List,
    Media(Kind),
}

fn kind_of(name: &str, content_type: Option<&str>) -> Option<FileKind> {
    let content_type = content_type.unwrap_or_default().to_ascii_lowercase();
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    let extension = extension.to_ascii_lowercase();
    if content_type.contains("mpegurl")
        || content_type.contains("dash+xml")
        || matches!(extension.as_str(), "m3u8" | "mpd")
    {
        return Some(FileKind::List);
    }
    if content_type.starts_with("video/") {
        return Some(FileKind::Media(Kind::Video));
    }
    if content_type.starts_with("audio/") {
        return Some(FileKind::Media(Kind::Audio));
    }
    if content_type.starts_with("text/") {
        return None;
    }
    match extension.as_str() {
        "mp4" | "webm" | "mkv" | "mov" | "m4v" | "avi" | "flv" | "ts" | "ogv" => {
            Some(FileKind::Media(Kind::Video))
        }
        "mp3" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" | "wav" | "weba" => {
            Some(FileKind::Media(Kind::Audio))
        }
        _ => None,
    }
}

fn file_choice(found: &Found, kind: Kind, file: &nexload_engine::FileInfo) -> Choice {
    let extension = file.file_name.rsplit_once('.').map_or("", |(_, e)| e);
    Choice {
        kind,
        height: found.height.filter(|_| kind == Kind::Video),
        fps: None,
        bitrate: None,
        codec: None,
        extension: extension.to_owned(),
        size: file.total,
        estimated: false,
        subtitles: false,
        name: Some(file.file_name.clone()),
        source: Source::File(found.url.clone()),
        headers: found.headers.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_are_recognized() {
        for url in [
            "https://www.youtube.com/watch?v=1",
            "https://youtu.be/1",
            "https://x.com/a/status/1",
        ] {
            assert!(is_known_site(url), "{url}");
        }
        for url in ["https://notyoutube.com/", "https://max.com/", "x"] {
            assert!(!is_known_site(url), "{url}");
        }
    }

    #[test]
    fn lengths_tell_videos_apart() {
        assert!(is_as_long(Some(600.0), Some(604.0)));
        assert!(!is_as_long(Some(15.0), Some(604.0)));
        assert!(is_as_long(Some(15.0), None));
        assert!(is_as_long(Some(15.0), Some(f64::INFINITY)));
    }

    #[test]
    fn kinds_of_files() {
        let kind = |name, content_type| match kind_of(name, content_type) {
            Some(FileKind::List) => "list",
            Some(FileKind::Media(Kind::Video)) => "video",
            Some(FileKind::Media(Kind::Audio)) => "audio",
            None => "",
        };
        assert_eq!(kind("a", Some("application/vnd.apple.mpegURL")), "list");
        assert_eq!(kind("a.mpd", Some("text/plain")), "list");
        assert_eq!(kind("a.bin", Some("video/mp4")), "video");
        assert_eq!(kind("a.webm", Some("application/octet-stream")), "video");
        assert_eq!(kind("a.MP3", None), "audio");
        assert_eq!(kind("a.mp4", Some("text/html")), "");
        assert_eq!(kind("a.zip", None), "");
    }
}
