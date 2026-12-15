//! HLS and DASH streams on sites that need no special treatment.

use nexload_engine::{Engine, Error, ErrorKind, Result};

use crate::dash::{self, Manifest};
use crate::hls::{self, Master, Pieces, Playlist, Variant};
use crate::plan::{Origin, Output, Plan, Role, Track};
use crate::{Choice, Headers, Kind, Source, Subtitle, codec_name, container_for};

/// Lists are text. Even those of a whole day have no more than this.
pub(crate) const LIST_LIMIT: usize = 16 << 20;

/// What a stream has to offer.
#[derive(Debug, Default)]
pub(crate) struct Stream {
    pub seconds: Option<f64>,
    pub choices: Vec<Choice>,
    pub subtitles: Vec<Subtitle>,
}

pub(crate) fn drm() -> Error {
    Error::new(
        ErrorKind::DrmProtected,
        "this video is copy-protected and cannot be downloaded",
    )
}

pub(crate) fn live() -> Error {
    Error::new(
        ErrorKind::LiveStream,
        "this is a live broadcast; it can be downloaded once it has ended",
    )
}

/// Looks at a list. `height` is that of the playing video, if it is known.
pub(crate) async fn inspect(
    engine: &Engine,
    url: &str,
    headers: &Headers,
    height: Option<u32>,
) -> Result<Stream> {
    let document = engine.read(url, headers, LIST_LIMIT).await?;
    let text = String::from_utf8_lossy(&document.body);
    if text.contains("<MPD") {
        let manifest = dash::parse(&text, &document.url)?;
        return offer_dash(&manifest, url, headers);
    }
    let master = match hls::parse(&text, &document.url)? {
        Playlist::Master(master) => master,
        Playlist::Pieces(pieces) => {
            check(&pieces)?;
            return Ok(offer_single(&pieces, url, headers, height));
        }
    };
    if master.drm {
        return Err(drm());
    }
    // One quality stands for all of them.
    let sample = &master.variants[0].url;
    let document = engine.read(sample, headers, LIST_LIMIT).await?;
    let text = String::from_utf8_lossy(&document.body);
    let Playlist::Pieces(pieces) = hls::parse(&text, &document.url)? else {
        return Err(Error::new(
            ErrorKind::MediaUnsupported,
            "the playlist leads to another list of qualities",
        ));
    };
    check(&pieces)?;
    Ok(offer_hls(&master, pieces.seconds(), url, headers))
}

pub(crate) fn check(pieces: &Pieces) -> Result<()> {
    if pieces.drm {
        return Err(drm());
    }
    if !pieces.ended {
        return Err(live());
    }
    Ok(())
}

fn choice(kind: Kind, url: &str, headers: &Headers, origin: Origin, output: Output) -> Choice {
    Choice {
        kind,
        height: None,
        fps: None,
        bitrate: None,
        codec: None,
        extension: output.extension().into(),
        size: None,
        estimated: true,
        subtitles: output.is_video(),
        name: None,
        source: Source::Plan {
            url: url.into(),
            plan: Plan {
                origin,
                output,
                size: None,
            },
        },
        headers: headers.clone(),
    }
}

impl Choice {
    fn with_size(mut self, size: Option<u64>) -> Self {
        self.size = size.filter(|&s| s > 0);
        if let Source::Plan { plan, .. } = &mut self.source {
            plan.size = self.size;
        }
        self
    }
}

fn track(role: Role, at: &str) -> Track {
    Track {
        role,
        at: at.into(),
        language: None,
    }
}

fn hls_from(tracks: Vec<Track>) -> Origin {
    Origin::Hls { tracks }
}

/// A playlist without qualities. What is in it shows when it is there.
fn offer_single(pieces: &Pieces, url: &str, headers: &Headers, height: Option<u32>) -> Stream {
    let new =
        |kind, role, output| choice(kind, url, headers, hls_from(vec![track(role, url)]), output);
    Stream {
        seconds: Some(pieces.seconds()),
        choices: vec![
            Choice {
                height,
                ..new(Kind::Video, Role::Video, Output::Mp4)
            },
            new(Kind::Audio, Role::Audio, Output::M4a),
            new(Kind::Audio, Role::Audio, Output::Mp3),
        ],
        subtitles: Vec::new(),
    }
}

/// Whether a variant has sound only.
fn is_sound(variant: &Variant) -> bool {
    let sound = |c: &String| {
        matches!(
            codec_name(c),
            Some("AAC" | "Opus" | "Vorbis" | "MP3" | "AC-3" | "E-AC-3" | "FLAC")
        )
    };
    variant.height.is_none() && !variant.codecs.is_empty() && variant.codecs.iter().all(sound)
}

/// Lower is better: what plays on most devices comes first.
pub(crate) fn codec_rank(codec: Option<&str>) -> u32 {
    match codec {
        Some("H.264") => 0,
        None => 1,
        Some("AV1") => 2,
        Some("HEVC") => 3,
        Some("VP9") => 4,
        Some(_) => 5,
    }
}

fn offer_hls(master: &Master, seconds: f64, url: &str, headers: &Headers) -> Stream {
    let video_codec = |v: &Variant| {
        let names = v.codecs.iter().filter_map(|c| codec_name(c));
        names.into_iter().find(|n| codec_rank(Some(n)) < 5)
    };
    let mut videos: Vec<&Variant> = master.variants.iter().filter(|v| !is_sound(v)).collect();
    videos.sort_by_key(|v| {
        (
            std::cmp::Reverse(v.height),
            codec_rank(video_codec(v)),
            std::cmp::Reverse(v.bandwidth),
        )
    });
    // One per height. Without heights, the bit rates are all there is to choose from.
    videos.dedup_by(|b, a| b.height.is_some() && a.height == b.height || a.url == b.url);

    let sound_of = |variant: &Variant| {
        let group = variant.audio.as_ref()?;
        let mut renditions = master
            .renditions
            .iter()
            .filter(|r| r.kind == "AUDIO" && r.group == *group);
        let first = renditions.clone().next();
        renditions.find(|r| r.default).or(first)?.url.as_deref()
    };
    let mut choices = Vec::new();
    for variant in &videos {
        let mut tracks = vec![track(Role::Video, &variant.url)];
        if let Some(sound) = sound_of(variant) {
            tracks.push(track(Role::Audio, sound));
        }
        let output = container_for(variant.codecs.iter().map(String::as_str));
        let size = (variant.bandwidth as f64 / 8.0 * seconds) as u64;
        choices.push(
            Choice {
                height: variant.height,
                fps: variant.fps.map(|f| f.round() as u32),
                bitrate: Some(variant.bandwidth).filter(|&b| b > 0 && variant.height.is_none()),
                codec: video_codec(variant).map(str::to_owned),
                ..choice(Kind::Video, url, headers, hls_from(tracks), output)
            }
            .with_size(Some(size)),
        );
    }

    // Sound on its own, or taken out of the smallest video.
    let alone = master.variants.iter().filter(|v| is_sound(v));
    let alone = alone.max_by_key(|v| v.bandwidth);
    let best_sound = videos.first().and_then(|v| sound_of(v));
    let sound = alone.map(|v| v.url.as_str()).or(best_sound);
    let sound = sound.or_else(|| Some(videos.last()?.url.as_str()));
    if let Some(sound) = sound {
        for output in [Output::M4a, Output::Mp3] {
            let from = hls_from(vec![track(Role::Audio, sound)]);
            let size = alone.map(|v| (v.bandwidth as f64 / 8.0 * seconds) as u64);
            choices.push(Choice {
                bitrate: alone.map(|v| v.bandwidth),
                ..choice(Kind::Audio, url, headers, from, output).with_size(size)
            });
        }
    }

    let mut subtitles: Vec<Subtitle> = Vec::new();
    for r in &master.renditions {
        let Some(list) = r.url.as_ref().filter(|_| r.kind == "SUBTITLES") else {
            continue;
        };
        let language = r.language.clone().unwrap_or_else(|| r.name.clone());
        let name = Some(r.name.clone());
        if !subtitles
            .iter()
            .any(|s| s.language == language && s.name == name)
        {
            subtitles.push(Subtitle {
                language,
                name,
                automatic: false,
                url: Some(list.clone()),
            });
        }
    }
    Stream {
        seconds: Some(seconds),
        choices,
        subtitles,
    }
}

fn offer_dash(manifest: &Manifest, url: &str, headers: &Headers) -> Result<Stream> {
    if manifest.live {
        return Err(live());
    }
    let of_kind = |kind: &'static str| manifest.tracks.iter().filter(move |t| t.kind == kind);
    if manifest.drm && of_kind("video").next().is_none() {
        return Err(drm());
    }
    let size = |bandwidth: u64| {
        let seconds = manifest.seconds?;
        Some((bandwidth as f64 / 8.0 * seconds) as u64)
    };
    let from = |tracks: Vec<Track>| Origin::Dash {
        manifest: url.into(),
        tracks,
    };
    // The first language is the main one.
    let language = of_kind("audio").next().and_then(|t| t.language.as_ref());
    let sound = of_kind("audio")
        .filter(|t| t.language.as_ref() == language)
        .max_by_key(|t| (codec_name(&t.codecs) == Some("AAC"), t.bandwidth));

    let mut videos: Vec<&dash::Track> = of_kind("video").collect();
    videos.sort_by_key(|t| {
        (
            std::cmp::Reverse(t.height),
            codec_rank(codec_name(&t.codecs)),
            std::cmp::Reverse(t.bandwidth),
        )
    });
    videos.dedup_by(|b, a| b.height.is_some() && a.height == b.height);
    let mut choices = Vec::new();
    for video in videos {
        let mut tracks = vec![track(Role::Video, &video.id)];
        tracks.extend(sound.map(|s| track(Role::Audio, &s.id)));
        let codecs = [Some(video), sound].into_iter().flatten();
        let output = container_for(codecs.map(|t| t.codecs.as_str()));
        let bandwidth = video.bandwidth + sound.map_or(0, |s| s.bandwidth);
        choices.push(
            Choice {
                height: video.height,
                fps: video.fps.map(|f| f.round() as u32),
                codec: codec_name(&video.codecs).map(str::to_owned),
                ..choice(Kind::Video, url, headers, from(tracks), output)
            }
            .with_size(size(bandwidth)),
        );
    }
    if let Some(sound) = sound {
        let original = match codec_name(&sound.codecs) {
            Some("Opus") => Output::Opus,
            _ => Output::M4a,
        };
        for output in [original, Output::Mp3] {
            let tracks = from(vec![track(Role::Audio, &sound.id)]);
            choices.push(
                Choice {
                    bitrate: Some(sound.bandwidth).filter(|&b| b > 0),
                    codec: (output == original)
                        .then(|| codec_name(&sound.codecs).map(str::to_owned))
                        .flatten(),
                    ..choice(Kind::Audio, url, headers, tracks, output)
                }
                .with_size(size(sound.bandwidth)),
            );
        }
    }
    if choices.is_empty() {
        return Err(Error::new(
            ErrorKind::MediaUnsupported,
            "the manifest has neither videos nor sound",
        ));
    }
    let subtitles = of_kind("text").filter(|t| t.mime == "text/vtt");
    Ok(Stream {
        seconds: manifest.seconds,
        choices,
        subtitles: subtitles
            .map(|t| Subtitle {
                language: t.language.clone().unwrap_or_else(|| t.id.clone()),
                name: None,
                automatic: false,
                url: Some(t.id.clone()),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://a.example/master.m3u8";

    fn tracks(choice: &Choice) -> Vec<(Role, String)> {
        let Source::Plan { plan, .. } = &choice.source else {
            panic!("a plan was expected");
        };
        let tracks = match &plan.origin {
            Origin::Hls { tracks } | Origin::Dash { tracks, .. } => tracks,
            Origin::Site(_) => panic!("a stream was expected"),
        };
        tracks.iter().map(|t| (t.role, t.at.clone())).collect()
    }

    #[test]
    fn hls_qualities() {
        let text = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="B",URI="b.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="A",DEFAULT=YES,URI="a.m3u8"
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="s",NAME="Persian",LANGUAGE="fa",URI="fa.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS="avc1.1,mp4a.40.2",AUDIO="a"
360.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720,CODECS="hvc1.1,mp4a.40.2",AUDIO="a"
720-hevc.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=4000000,RESOLUTION=1280x720,CODECS="avc1.1,mp4a.40.2",AUDIO="a"
720.m3u8
"#;
        let Playlist::Master(master) = hls::parse(text, BASE).unwrap() else {
            unreachable!();
        };
        let stream = offer_hls(&master, 80.0, BASE, &Vec::new());
        let heights: Vec<_> = stream.choices.iter().map(|c| (c.kind, c.height)).collect();
        assert_eq!(
            heights,
            [
                (Kind::Video, Some(720)),
                (Kind::Video, Some(360)),
                (Kind::Audio, None),
                (Kind::Audio, None)
            ]
        );
        let best = &stream.choices[0];
        assert_eq!(best.codec.as_deref(), Some("H.264"));
        assert_eq!(best.size, Some(40_000_000));
        let at = |name: &str| format!("https://a.example/{name}.m3u8");
        assert_eq!(
            tracks(best),
            [(Role::Video, at("720")), (Role::Audio, at("a"))]
        );
        assert_eq!(tracks(&stream.choices[3]), [(Role::Audio, at("a"))]);
        assert_eq!(stream.choices[3].extension, "mp3");
        assert_eq!(stream.subtitles[0].language, "fa");
    }

    #[test]
    fn sound_from_the_smallest_video() {
        let text = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000000\nbig.m3u8\n\
                    #EXT-X-STREAM-INF:BANDWIDTH=500000\nsmall.m3u8\n";
        let Playlist::Master(master) = hls::parse(text, BASE).unwrap() else {
            unreachable!();
        };
        let stream = offer_hls(&master, 10.0, BASE, &Vec::new());
        assert_eq!(stream.choices.len(), 4);
        assert_eq!(stream.choices[0].bitrate, Some(2_000_000));
        assert_eq!(tracks(&stream.choices[2])[0].0, Role::Audio);
        assert!(tracks(&stream.choices[2])[0].1.ends_with("small.m3u8"));
    }

    #[test]
    fn dash_qualities() {
        let file = |id: &str, kind: &str, codecs: &str, height: &str, bandwidth: u32| {
            format!(
                r#"<AdaptationSet mimeType="{kind}/mp4"><Representation id="{id}" codecs="{codecs}"
                {height} bandwidth="{bandwidth}"><BaseURL>{id}.mp4</BaseURL></Representation></AdaptationSet>"#
            )
        };
        let xml = format!(
            r#"<MPD mediaPresentationDuration="PT8S"><Period>{}{}{}{}</Period></MPD>"#,
            file("v1", "video", "vp09.00", r#"height="1080""#, 2_000_000),
            file("v2", "video", "avc1.64", r#"height="1080""#, 3_000_000),
            file("a1", "audio", "mp4a.40.2", "", 64_000),
            file("a2", "audio", "mp4a.40.2", "", 128_000),
        );
        let manifest = dash::parse(&xml, BASE).unwrap();
        let stream = offer_dash(&manifest, BASE, &Vec::new()).unwrap();
        assert_eq!(stream.choices.len(), 3);
        assert_eq!(
            tracks(&stream.choices[0]),
            [(Role::Video, "v2".into()), (Role::Audio, "a2".into())]
        );
        assert_eq!(stream.choices[0].size, Some(3_128_000));
        assert_eq!(stream.choices[1].extension, "m4a");
    }
}
