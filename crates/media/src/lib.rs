//! Videos and sound from web pages.
//!
//! [`inspect`] finds out which qualities there are. The user picks one, [`Media::order`]
//! turns that into a download with a plan, and [`MediaRunner`] carries the plan out when the
//! engine asks for it. Three other programs help, see [`Components`]; they are fetched when
//! somebody needs them.

mod components;
pub mod dash;
mod ffmpeg;
pub mod hls;
mod inspect;
mod plan;
mod process;
mod runner;
mod streams;
mod ytdlp;

use nexload_engine::{Error, ErrorKind, Result, filename};
use serde::Serialize;

pub use components::{Component, ComponentState, Components, InstallProgress, Unpack};
pub use inspect::{Found, Page, inspect};
pub use runner::MediaRunner;

use plan::{Output, Plan};

/// Request headers.
pub type Headers = Vec<(String, String)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Video,
    Audio,
}

/// What a page or stream has to offer.
#[derive(Debug, Clone, Serialize)]
pub struct Media {
    pub title: String,
    pub seconds: Option<f64>,
    /// Best first, videos before sound.
    pub choices: Vec<Choice>,
    pub subtitles: Vec<Subtitle>,
}

/// One quality.
#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub kind: Kind,
    /// Lines of the picture, as in "1080p".
    pub height: Option<u32>,
    pub fps: Option<u32>,
    /// Bits per second. Only for sound.
    pub bitrate: Option<u64>,
    /// Name of the format, such as "H.264".
    pub codec: Option<String>,
    /// Ending of the file, without the dot.
    pub extension: String,
    /// Bytes.
    pub size: Option<u64>,
    /// `size` is only an estimate.
    pub estimated: bool,
    /// Subtitles can be put into the file.
    pub subtitles: bool,
    /// The file's own name, for ordinary files.
    pub name: Option<String>,
    #[serde(skip)]
    pub(crate) source: Source,
    #[serde(skip)]
    pub(crate) headers: Headers,
}

#[derive(Debug, Clone)]
pub(crate) enum Source {
    /// An ordinary file, for which the engine needs no help.
    File(String),
    Plan {
        url: String,
        plan: Plan,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct Subtitle {
    /// A code such as `en`.
    pub language: String,
    pub name: Option<String>,
    /// Made by speech recognition.
    pub automatic: bool,
    #[serde(skip)]
    pub(crate) url: Option<String>,
}

/// Everything the engine needs to know for a download.
#[derive(Debug, Clone)]
pub struct Order {
    pub url: String,
    pub headers: Headers,
    /// `None` leaves it to the server.
    pub file_name: Option<String>,
    pub plan: Option<String>,
}

impl Media {
    /// Makes a download from the user's choice. The numbers are positions in the lists.
    pub fn order(&self, choice: usize, subtitles: &[usize]) -> Result<Order> {
        let missing = || Error::new(ErrorKind::InvalidInput, "there is no such quality");
        let choice = self.choices.get(choice).ok_or_else(missing)?;
        let mut chosen = Vec::new();
        for &number in subtitles {
            chosen.push(self.subtitles.get(number).ok_or_else(missing)?.clone());
        }
        let headers = choice.headers.clone();
        match &choice.source {
            Source::File(url) => Ok(Order {
                url: url.clone(),
                headers,
                file_name: choice.name.clone(),
                plan: None,
            }),
            Source::Plan { url, plan } => {
                let mut plan = plan.clone();
                if choice.subtitles {
                    plan.add_subtitles(&chosen);
                }
                Ok(Order {
                    url: url.clone(),
                    headers,
                    file_name: Some(self.file_name(&choice.extension)),
                    plan: Some(plan.to_json()),
                })
            }
        }
    }

    fn file_name(&self, extension: &str) -> String {
        let title = match self.title.trim() {
            "" => "video",
            title => title,
        };
        // Names may have 255 characters, but long ones are a nuisance everywhere else.
        let short: String = title.chars().take(120).collect();
        filename::sanitize(&format!("{}.{extension}", short.trim()))
    }
}

/// A readable name for a codec in the notation of RFC 6381.
pub(crate) fn codec_name(codec: &str) -> Option<&'static str> {
    let family = codec.split('.').next().unwrap_or_default();
    Some(match family.to_ascii_lowercase().as_str() {
        "avc1" | "avc3" | "h264" => "H.264",
        "hvc1" | "hev1" | "hevc" | "h265" | "dvh1" | "dvhe" => "HEVC",
        "av01" | "av1" => "AV1",
        "vp09" | "vp9" => "VP9",
        "vp08" | "vp8" => "VP8",
        "mp4a" | "aac" => "AAC",
        "opus" => "Opus",
        "vorbis" => "Vorbis",
        "mp3" => "MP3",
        "ac-3" | "ac3" => "AC-3",
        "ec-3" | "eac3" => "E-AC-3",
        "flac" => "FLAC",
        _ => return None,
    })
}

/// The file type that fits these codecs: MP4 plays everywhere, but cannot hold everything.
pub(crate) fn container_for<'a>(codecs: impl IntoIterator<Item = &'a str>) -> Output {
    let fits = codecs
        .into_iter()
        .all(|c| !matches!(codec_name(c), Some("VP8" | "Vorbis")));
    if fits { Output::Mp4 } else { Output::Mkv }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_files() {
        let media = |title: &str| Media {
            title: title.into(),
            seconds: None,
            choices: Vec::new(),
            subtitles: Vec::new(),
        };
        assert_eq!(media("فیلم: ۱").file_name("mp4"), "فیلم_ ۱.mp4");
        assert_eq!(media("  ").file_name("mp3"), "video.mp3");
        assert_eq!(media(&"x".repeat(400)).file_name("mp4").len(), 124);
        assert!(media("a").order(0, &[]).is_err());
    }

    #[test]
    fn containers() {
        let for_codecs = |codecs: &[&str]| container_for(codecs.iter().copied());
        assert_eq!(for_codecs(&["avc1.4d401e", "mp4a.40.2"]), Output::Mp4);
        assert_eq!(for_codecs(&["vp09.00.10.08", "opus"]), Output::Mp4);
        assert_eq!(for_codecs(&["vp8", "vorbis"]), Output::Mkv);
        assert_eq!(for_codecs(&[]), Output::Mp4);
    }
}
