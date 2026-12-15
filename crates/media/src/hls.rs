//! HLS playlists (RFC 8216): lists of qualities, and lists of the pieces of one quality.

use std::fmt::Write;

use nexload_engine::{Error, ErrorKind, Result};
use url::Url;

/// What a playlist can be.
#[derive(Debug, Clone, PartialEq)]
pub enum Playlist {
    Master(Master),
    Pieces(Pieces),
}

/// The qualities of a video.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Master {
    pub variants: Vec<Variant>,
    pub renditions: Vec<Rendition>,
    pub drm: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Variant {
    pub url: String,
    /// Bits per second, on average if known.
    pub bandwidth: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub codecs: Vec<String>,
    pub audio: Option<String>,
    pub subtitles: Option<String>,
}

/// Sound or subtitles that go with several variants.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rendition {
    pub kind: String,
    pub group: String,
    pub name: String,
    pub language: Option<String>,
    pub default: bool,
    /// `None` if it is part of the video.
    pub url: Option<String>,
}

/// The files that one track consists of.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pieces {
    pub pieces: Vec<Segment>,
    pub keys: Vec<Key>,
    pub maps: Vec<Part>,
    /// Number of the first piece. Decryption depends on it.
    pub sequence: u64,
    /// No more pieces will be added.
    pub ended: bool,
    pub drm: bool,
}

/// A file or a range of one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub url: String,
    pub range: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Segment {
    pub part: Part,
    pub seconds: f64,
    /// The time line starts anew here.
    pub discontinuity: bool,
    /// Positions in `keys` and `maps`.
    pub key: Option<usize>,
    pub map: Option<usize>,
}

/// AES-128 with a key that every player may fetch. That is encryption for transport, not
/// copy protection, whose keys only locked-down players get.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub url: String,
    pub iv: Option<String>,
}

impl Pieces {
    pub fn seconds(&self) -> f64 {
        self.pieces.iter().map(|p| p.seconds).sum()
    }
}

fn invalid(why: &str) -> Error {
    Error::new(ErrorKind::MediaUnsupported, format!("HLS playlist: {why}"))
}

/// Reads a playlist that was found at `base`.
pub fn parse(text: &str, base: &str) -> Result<Playlist> {
    let base = Url::parse(base).map_err(|e| invalid(&e.to_string()))?;
    let text = text.trim_start_matches('\u{feff}');
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(invalid("not a playlist"));
    }
    if text.contains("#EXT-X-STREAM-INF") {
        Ok(Playlist::Master(parse_master(text, &base)?))
    } else {
        Ok(Playlist::Pieces(parse_pieces(text, &base)?))
    }
}

fn parse_master(text: &str, base: &Url) -> Result<Master> {
    let mut master = Master::default();
    let mut next: Option<Variant> = None;
    for line in text.lines().map(str::trim) {
        if let Some(list) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let a = Attributes::parse(list);
            let (width, height) = match a.get("RESOLUTION").and_then(|r| r.split_once(['x', 'X'])) {
                Some((w, h)) => (w.parse().ok(), h.parse().ok()),
                None => (None, None),
            };
            next = Some(Variant {
                url: String::new(),
                bandwidth: a
                    .number("AVERAGE-BANDWIDTH")
                    .or_else(|| a.number("BANDWIDTH"))
                    .unwrap_or(0),
                width,
                height,
                fps: a.get("FRAME-RATE").and_then(|f| f.parse().ok()),
                codecs: a
                    .get("CODECS")
                    .map(|c| c.split(',').map(|c| c.trim().to_owned()).collect())
                    .unwrap_or_default(),
                audio: a.get("AUDIO").map(str::to_owned),
                subtitles: a.get("SUBTITLES").map(str::to_owned),
            });
        } else if let Some(list) = line.strip_prefix("#EXT-X-MEDIA:") {
            let a = Attributes::parse(list);
            master.renditions.push(Rendition {
                kind: a.get("TYPE").unwrap_or_default().to_owned(),
                group: a.get("GROUP-ID").unwrap_or_default().to_owned(),
                name: a.get("NAME").unwrap_or_default().to_owned(),
                language: a.get("LANGUAGE").map(str::to_owned),
                default: a.get("DEFAULT") == Some("YES"),
                url: a.get("URI").map(|u| resolve(base, u)).transpose()?,
            });
        } else if let Some(list) = line.strip_prefix("#EXT-X-SESSION-KEY:") {
            master.drm |= is_drm(&Attributes::parse(list));
        } else if !line.is_empty()
            && !line.starts_with('#')
            && let Some(mut variant) = next.take()
        {
            variant.url = resolve(base, line)?;
            master.variants.push(variant);
        }
    }
    if master.variants.is_empty() {
        return Err(invalid("no qualities"));
    }
    Ok(master)
}

fn parse_pieces(text: &str, base: &Url) -> Result<Pieces> {
    let mut list = Pieces::default();
    let mut next = Segment::default();
    let mut range: Option<(u64, Option<u64>)> = None;
    // A range without a start goes on where the last one of the same file ended.
    let mut last: (String, u64) = Default::default();
    let (mut key, mut map) = (None, None);
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let seconds = info.split(',').next().unwrap_or_default();
            next.seconds = seconds.trim().parse().unwrap_or(0.0);
        } else if let Some(text) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = Some(parse_range(text)?);
        } else if line == "#EXT-X-DISCONTINUITY" {
            next.discontinuity = true;
        } else if line == "#EXT-X-ENDLIST" || line == "#EXT-X-PLAYLIST-TYPE:VOD" {
            // Some servers forget to mark the end, but say that it is no broadcast.
            list.ended = true;
        } else if let Some(number) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            list.sequence = number.trim().parse().unwrap_or(0);
        } else if let Some(attributes) = line.strip_prefix("#EXT-X-KEY:") {
            let a = Attributes::parse(attributes);
            key = None;
            if is_drm(&a) {
                list.drm = true;
            } else if a.get("METHOD") != Some("NONE")
                && let Some(url) = a.get("URI")
            {
                let new = Key {
                    url: resolve(base, url)?,
                    iv: a.get("IV").map(str::to_owned),
                };
                key = Some(position_of(&mut list.keys, new));
            }
        } else if let Some(attributes) = line.strip_prefix("#EXT-X-MAP:") {
            let a = Attributes::parse(attributes);
            let url = a.get("URI").ok_or_else(|| invalid("a map without URI"))?;
            let range = a.get("BYTERANGE").map(parse_range).transpose()?;
            let new = Part {
                url: resolve(base, url)?,
                range: range.map(|(length, start)| {
                    let start = start.unwrap_or(0);
                    (start, start.saturating_add(length))
                }),
            };
            map = Some(position_of(&mut list.maps, new));
        } else if !line.is_empty() && !line.starts_with('#') {
            let url = resolve(base, line)?;
            let range = range.take().map(|(length, start)| {
                let follows = if last.0 == url { last.1 } else { 0 };
                let start = start.unwrap_or(follows);
                (start, start.saturating_add(length))
            });
            last = (url.clone(), range.map_or(0, |r| r.1));
            next.part = Part { url, range };
            (next.key, next.map) = (key, map);
            list.pieces.push(std::mem::take(&mut next));
        }
    }
    if list.pieces.is_empty() && list.ended {
        return Err(invalid("no pieces"));
    }
    Ok(list)
}

fn position_of<T: PartialEq>(list: &mut Vec<T>, item: T) -> usize {
    match list.iter().position(|other| *other == item) {
        Some(position) => position,
        None => {
            list.push(item);
            list.len() - 1
        }
    }
}

/// Reads `length[@start]`.
fn parse_range(text: &str) -> Result<(u64, Option<u64>)> {
    let (length, start) = match text.trim().split_once('@') {
        Some((length, start)) => (length, Some(start)),
        None => (text.trim(), None),
    };
    let number = |t: &str| t.parse::<u64>().map_err(|_| invalid("bad range"));
    let length = number(length)?;
    if length == 0 {
        return Err(invalid("empty range"));
    }
    Ok((length, start.map(number).transpose()?))
}

fn is_drm(key: &Attributes) -> bool {
    let plain_format = key
        .get("KEYFORMAT")
        .is_none_or(|f| f.eq_ignore_ascii_case("identity"));
    match key.get("METHOD") {
        Some("NONE") => false,
        Some("AES-128") => !plain_format || key.get("URI").is_some_and(|u| u.starts_with("skd:")),
        _ => true,
    }
}

fn resolve(base: &Url, address: &str) -> Result<String> {
    let url = base.join(address).map_err(|e| invalid(&e.to_string()))?;
    match url.scheme() {
        "http" | "https" => Ok(url.into()),
        // Never let a playlist lead to files on this computer.
        other => Err(invalid(&format!("unsupported address type {other:?}"))),
    }
}

/// A list like `A=1,B="x,y"`.
struct Attributes(Vec<(String, String)>);

impl Attributes {
    fn parse(mut text: &str) -> Self {
        let mut list = Vec::new();
        while let Some((name, rest)) = text.split_once('=') {
            let (value, rest) = match rest.strip_prefix('"') {
                Some(quoted) => {
                    let (value, rest) = quoted.split_once('"').unwrap_or((quoted, ""));
                    (value, rest.split_once(',').map_or("", |(_, rest)| rest))
                }
                None => rest.split_once(',').unwrap_or((rest, "")),
            };
            list.push((name.trim().to_owned(), value.trim().to_owned()));
            text = rest;
        }
        Self(list)
    }

    fn get(&self, name: &str) -> Option<&str> {
        let found = self.0.iter().find(|(n, _)| n == name);
        found.map(|(_, value)| value.as_str())
    }

    fn number(&self, name: &str) -> Option<u64> {
        self.get(name)?.parse().ok()
    }
}

/// The same playlist with files on this computer, which ffmpeg then puts together. It
/// knows about encryption, discontinuities and everything else.
///
/// The functions name the file of a piece, key or map by its position.
pub fn local_playlist(
    list: &Pieces,
    piece: impl Fn(usize) -> String,
    key: impl Fn(usize) -> String,
    map: impl Fn(usize) -> String,
) -> String {
    let longest = list.pieces.iter().map(|p| p.seconds).fold(1.0, f64::max);
    let mut text = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:{}\n\
         #EXT-X-MEDIA-SEQUENCE:{}\n",
        longest.ceil() as u64,
        list.sequence
    );
    let (mut current_key, mut current_map) = (None, None);
    for (number, p) in list.pieces.iter().enumerate() {
        if p.discontinuity {
            text.push_str("#EXT-X-DISCONTINUITY\n");
        }
        // Writing to a string cannot fail.
        if p.key != current_key {
            let _ = match p.key {
                Some(k) => {
                    let iv = list.keys[k].iv.as_ref();
                    let iv = iv.map_or_else(String::new, |iv| format!(",IV={iv}"));
                    writeln!(text, "#EXT-X-KEY:METHOD=AES-128,URI=\"{}\"{iv}", key(k))
                }
                None => writeln!(text, "#EXT-X-KEY:METHOD=NONE"),
            };
            current_key = p.key;
        }
        if p.map != current_map {
            if let Some(m) = p.map {
                let _ = writeln!(text, "#EXT-X-MAP:URI=\"{}\"", map(m));
            }
            current_map = p.map;
        }
        let _ = writeln!(text, "#EXTINF:{:.6},\n{}", p.seconds, piece(number));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://cdn.example/v/index.m3u8?t=1";

    fn pieces(text: &str) -> Pieces {
        match parse(text, BASE).unwrap() {
            Playlist::Pieces(p) => p,
            Playlist::Master(_) => panic!("a list of pieces was expected"),
        }
    }

    #[test]
    fn qualities_are_read() {
        let text = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="English, main",LANGUAGE="en",DEFAULT=YES,URI="a/en.m3u8"
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="s",NAME="فارسی",LANGUAGE="fa",URI="s/fa.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=900000,AVERAGE-BANDWIDTH=800000,RESOLUTION=640x360,CODECS="avc1.4d401e,mp4a.40.2",AUDIO="a",SUBTITLES="s"
360/index.m3u8

#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,FRAME-RATE=59.940
https://other.example/1080.m3u8
"#;
        let Playlist::Master(master) = parse(text, BASE).unwrap() else {
            panic!("qualities were expected");
        };
        assert!(!master.drm);
        let [small, large] = &master.variants[..] else {
            panic!("{master:?}");
        };
        assert_eq!(small.url, "https://cdn.example/v/360/index.m3u8");
        assert_eq!((small.bandwidth, small.height), (800_000, Some(360)));
        assert_eq!(small.codecs, ["avc1.4d401e", "mp4a.40.2"]);
        assert_eq!(small.audio.as_deref(), Some("a"));
        assert_eq!(large.url, "https://other.example/1080.m3u8");
        assert_eq!(large.fps, Some(59.94));
        assert_eq!(master.renditions[0].name, "English, main");
        assert!(master.renditions[0].default);
        assert_eq!(master.renditions[1].name, "فارسی");
    }

    #[test]
    fn pieces_with_keys_ranges_and_maps() {
        let list = pieces(
            r#"#EXTM3U
#EXT-X-TARGETDURATION:6
#EXT-X-MEDIA-SEQUENCE:7
#EXT-X-MAP:URI="init.mp4",BYTERANGE="600@0"
#EXT-X-KEY:METHOD=AES-128,URI="key",IV=0x01
#EXTINF:6.0,
#EXT-X-BYTERANGE:1000@600
all.mp4
#EXTINF:5.5,title
#EXT-X-BYTERANGE:500
all.mp4
#EXT-X-KEY:METHOD=NONE
#EXT-X-DISCONTINUITY
#EXTINF:1,
last.ts
#EXT-X-ENDLIST
"#,
        );
        assert!(list.ended && !list.drm);
        assert_eq!((list.sequence, list.seconds()), (7, 12.5));
        assert_eq!(list.maps[0].range, Some((0, 600)));
        let ranges: Vec<_> = list.pieces.iter().map(|p| p.part.range).collect();
        assert_eq!(ranges, [Some((600, 1600)), Some((1600, 2100)), None]);
        assert_eq!(list.pieces[2].key, None);
        assert!(list.pieces[2].discontinuity);

        let name = |prefix: &'static str| move |n: usize| format!("{prefix}{n}");
        let local = local_playlist(&list, name("p"), name("k"), name("m"));
        let again = match parse(&local, "http://local/").unwrap() {
            Playlist::Pieces(p) => p,
            Playlist::Master(_) => unreachable!(),
        };
        assert_eq!(again.pieces.len(), 3);
        assert_eq!(again.sequence, 7);
        assert_eq!(again.keys[0].iv.as_deref(), Some("0x01"));
        assert_eq!(again.pieces[1].part.url, "http://local/p1");
        assert_eq!((again.pieces[1].key, again.pieces[2].key), (Some(0), None));
        assert!(again.pieces[2].discontinuity);
    }

    #[test]
    fn copy_protection_is_recognized() {
        let with_key = |key: &str| {
            let text = format!("#EXTM3U\n#EXT-X-KEY:{key}\n#EXTINF:1,\na.ts\n#EXT-X-ENDLIST");
            pieces(&text).drm
        };
        assert!(!with_key("METHOD=NONE"));
        assert!(!with_key("METHOD=AES-128,URI=\"k\""));
        assert!(!with_key("METHOD=AES-128,URI=\"k\",KEYFORMAT=\"identity\""));
        for drm in [
            "METHOD=SAMPLE-AES,URI=\"skd://x\",KEYFORMAT=\"com.apple.streamingkeydelivery\"",
            "METHOD=SAMPLE-AES-CTR,URI=\"data:x\"",
            "METHOD=AES-128,URI=\"k\",KEYFORMAT=\"com.microsoft.playready\"",
            "METHOD=AES-128,URI=\"skd://x\"",
        ] {
            assert!(with_key(drm), "{drm}");
        }
    }

    #[test]
    fn broadcasts_and_nonsense() {
        assert!(!pieces("#EXTM3U\n#EXTINF:1,\na.ts\n").ended);
        assert!(parse("<html>", BASE).is_err());
        assert!(parse("#EXTM3U\n#EXT-X-ENDLIST", BASE).is_err());
        let local = "#EXTM3U\n#EXTINF:1,\nfile:///C:/secret\n#EXT-X-ENDLIST";
        assert!(parse(local, BASE).is_err(), "no files of this computer");
    }
}
