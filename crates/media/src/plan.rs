//! What is stored with a download, so that it can go on after a restart.

use nexload_engine::{Error, ErrorKind, Result};
use serde::{Deserialize, Serialize};

use crate::Subtitle;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Plan {
    pub origin: Origin,
    pub output: Output,
    /// Expected bytes of everything together.
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Origin {
    /// One playlist per track.
    Hls { tracks: Vec<Track> },
    /// Tracks of one manifest, by their id.
    Dash {
        manifest: String,
        tracks: Vec<Track>,
    },
    /// A page that yt-dlp knows.
    Site(Site),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Track {
    pub role: Role,
    /// The address of the playlist, or the id in the manifest.
    pub at: String,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    /// Possibly with sound.
    Video,
    Audio,
    Subtitle,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Site {
    pub page: String,
    pub formats: Vec<Format>,
    /// For finding something similar if the formats have changed.
    pub height: Option<u32>,
    pub subtitles: Vec<String>,
    pub automatic_subtitles: bool,
    /// Without being logged in, the site refuses.
    pub cookies: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Format {
    pub id: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Output {
    Mp4,
    Mkv,
    /// Sound as it is, in a file that suits it.
    M4a,
    Opus,
    /// Converted.
    Mp3,
}

impl Output {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::M4a => "m4a",
            Self::Opus => "opus",
            Self::Mp3 => "mp3",
        }
    }

    pub fn is_video(self) -> bool {
        matches!(self, Self::Mp4 | Self::Mkv)
    }
}

impl Plan {
    pub fn parse(json: &str) -> Result<Self> {
        serde_json::from_str(json)
            .map_err(|e| Error::new(ErrorKind::InvalidState, format!("damaged plan: {e}")))
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("plans consist of plain values")
    }

    pub fn add_subtitles(&mut self, chosen: &[Subtitle]) {
        match &mut self.origin {
            Origin::Hls { tracks } | Origin::Dash { tracks, .. } => {
                tracks.extend(chosen.iter().filter_map(|s| {
                    Some(Track {
                        role: Role::Subtitle,
                        at: s.url.clone()?,
                        language: Some(s.language.clone()),
                    })
                }));
            }
            Origin::Site(site) => {
                site.subtitles = chosen.iter().map(|s| s.language.clone()).collect();
                site.automatic_subtitles = chosen.iter().any(|s| s.automatic);
            }
        }
    }
}
