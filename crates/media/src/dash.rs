//! DASH manifests (ISO/IEC 23009-1): one XML document that describes all qualities and how
//! the addresses of their pieces are made.

use nexload_engine::{Error, ErrorKind, Result};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use url::Url;

use crate::hls::Part;

/// More pieces than this are a broken manifest, not a video.
const MOST_PIECES: u64 = 200_000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Manifest {
    pub seconds: Option<f64>,
    pub tracks: Vec<Track>,
    /// A broadcast.
    pub live: bool,
    /// Something in it is copy-protected. Those tracks are not in the list.
    pub drm: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: String,
    /// `video`, `audio` or `text`.
    pub kind: String,
    /// The type of the pieces, such as `video/mp4`.
    pub mime: String,
    pub codecs: String,
    pub language: Option<String>,
    /// Bits per second.
    pub bandwidth: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub data: Data,
}

/// Where the data of a track is.
#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    /// Joined in this order they are a playable file. With the seconds of each.
    Pieces(Vec<(Part, f64)>),
    /// One ordinary file.
    File(String),
}

fn invalid(why: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::MediaUnsupported, format!("DASH manifest: {why}"))
}

/// An XML element.
#[derive(Debug, Clone, Default)]
struct Node {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn get(&self, name: &str) -> Option<&str> {
        let found = self.attributes.iter().find(|(n, _)| n == name);
        found.map(|(_, value)| value.as_str())
    }

    fn number(&self, name: &str) -> Option<u64> {
        self.get(name)?.parse().ok()
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name == name)
    }

    fn first(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }
}

fn read_tag(tag: &BytesStart<'_>) -> Result<Node> {
    let mut node = Node {
        name: tag.local_name().as_ref().to_owned(),
        ..Node::default()
    };
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(invalid)?;
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(invalid)?;
        let name = attribute.key.local_name().as_ref().to_owned();
        node.attributes.push((name, value.into_owned()));
    }
    Ok(node)
}

fn read_xml(xml: &str) -> Result<Node> {
    let mut reader = Reader::from_str(xml);
    // The first one stands for the document.
    let mut open = vec![Node::default()];
    loop {
        let event = reader.read_event().map_err(invalid)?;
        let last = open.last_mut().expect("the document is never closed");
        match event {
            Event::Start(tag) => {
                if open.len() > 50 {
                    return Err(invalid("too deep"));
                }
                open.push(read_tag(&tag)?);
            }
            Event::Empty(tag) => last.children.push(read_tag(&tag)?),
            Event::Text(text) => last.text.push_str(&text),
            Event::GeneralRef(entity) => last.text.push_str(match &*entity {
                "amp" => "&",
                "lt" => "<",
                "gt" => ">",
                "quot" => "\"",
                "apos" => "'",
                _ => return Err(invalid("unknown entity")),
            }),
            Event::End(_) if open.len() > 1 => {
                let node = open.pop().expect("more than one");
                let parent = open.last_mut().expect("the document is never closed");
                parent.children.push(node);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let document = open.swap_remove(0);
    let root = document.children.into_iter().find(|c| c.name == "MPD");
    root.ok_or_else(|| invalid("not a manifest"))
}

/// Reads a manifest that was found at `base`.
pub fn parse(xml: &str, base: &str) -> Result<Manifest> {
    let base = Url::parse(base).map_err(invalid)?;
    let root = read_xml(xml)?;
    let mut manifest = Manifest {
        seconds: root.get("mediaPresentationDuration").and_then(seconds),
        live: root.get("type") == Some("dynamic"),
        ..Manifest::default()
    };
    if manifest.live {
        return Ok(manifest);
    }
    let base = below(&base, &root)?;
    let mut periods = root.all("Period");
    let period = periods.next().ok_or_else(|| invalid("no content"))?;
    if periods.next().is_some() {
        return Err(invalid("several periods are not supported"));
    }
    if manifest.seconds.is_none() {
        manifest.seconds = period.get("duration").and_then(seconds);
    }
    let base = below(&base, period)?;
    for set in period.all("AdaptationSet") {
        let base = below(&base, set)?;
        for representation in set.all("Representation") {
            if set.first("ContentProtection").is_some()
                || representation.first("ContentProtection").is_some()
            {
                manifest.drm = true;
                continue;
            }
            let levels = [period, set, representation];
            if let Some(track) = read_track(&levels, &base, manifest.seconds)? {
                manifest.tracks.push(track);
            }
        }
    }
    Ok(manifest)
}

/// Applies the `BaseURL` of an element.
fn below(base: &Url, node: &Node) -> Result<Url> {
    match node.first("BaseURL") {
        Some(inner) => join(base, inner.text.trim()),
        None => Ok(base.clone()),
    }
}

fn join(base: &Url, address: &str) -> Result<Url> {
    let url = base.join(address).map_err(invalid)?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        // Never let a manifest lead to files on this computer.
        other => Err(invalid(format!("unsupported address type {other:?}"))),
    }
}

/// `levels` are the period, the set and the representation. Inner ones count more.
fn read_track(levels: &[&Node; 3], base: &Url, total: Option<f64>) -> Result<Option<Track>> {
    let [_, set, representation] = levels;
    let either = |name: &str| representation.get(name).or_else(|| set.get(name));
    let mime = either("mimeType").unwrap_or_default().to_owned();
    let codecs = either("codecs").unwrap_or_default().to_owned();
    let kind = match either("contentType") {
        Some(kind) => kind.to_owned(),
        None if codecs.starts_with("stpp") || codecs.starts_with("wvtt") => "text".into(),
        None => mime.split('/').next().unwrap_or_default().to_owned(),
    };
    let id = representation.get("id").unwrap_or_default().to_owned();
    let bandwidth = representation.number("bandwidth").unwrap_or(0);
    let base = below(base, representation)?;
    let Some(data) = read_data(levels, &base, &id, bandwidth, total)? else {
        return Ok(None);
    };
    Ok(Some(Track {
        kind,
        mime,
        codecs,
        language: either("lang").map(str::to_owned),
        bandwidth,
        width: either("width").and_then(|w| w.parse().ok()),
        height: either("height").and_then(|h| h.parse().ok()),
        fps: either("frameRate").and_then(fraction),
        id,
        data,
    }))
}

fn read_data(
    levels: &[&Node; 3],
    base: &Url,
    id: &str,
    bandwidth: u64,
    total: Option<f64>,
) -> Result<Option<Data>> {
    let with = |name: &'static str| -> Vec<&Node> {
        levels.iter().rev().filter_map(|n| n.first(name)).collect()
    };
    let templates = with("SegmentTemplate");
    if !templates.is_empty() {
        let pieces = from_template(&templates, base, id, bandwidth, total)?;
        return Ok(Some(Data::Pieces(pieces)));
    }
    let lists = with("SegmentList");
    if let Some(list) = lists.first() {
        let mut pieces = Vec::new();
        let start = lists.iter().find_map(|l| l.first("Initialization"));
        if let Some(start) = start {
            pieces.push((read_part(start, base, "sourceURL", "range")?, 0.0));
        }
        let length = length_of(&lists);
        for piece in list.all("SegmentURL") {
            pieces.push((read_part(piece, base, "media", "mediaRange")?, length));
        }
        return Ok(Some(Data::Pieces(pieces)));
    }
    let is_file = levels[2].first("BaseURL").is_some() || !with("SegmentBase").is_empty();
    Ok(is_file.then(|| Data::File(base.to_string())))
}

fn read_part(node: &Node, base: &Url, url: &str, range: &str) -> Result<Part> {
    let url = match node.get(url) {
        Some(url) => join(base, url)?,
        None => base.clone(),
    };
    let range = node.get(range).map(|text| {
        let (start, end) = text.split_once('-').ok_or_else(|| invalid("bad range"))?;
        let start: u64 = start.parse().map_err(invalid)?;
        let end: u64 = end.parse().map_err(invalid)?;
        if end < start || end == u64::MAX {
            return Err(invalid("bad range"));
        }
        Ok((start, end + 1))
    });
    Ok(Part {
        url: url.into(),
        range: range.transpose()?,
    })
}

/// Seconds per piece, if they are all the same.
fn length_of(nodes: &[&Node]) -> f64 {
    let value = |name| nodes.iter().find_map(|n| n.number(name));
    let scale = value("timescale").unwrap_or(1).max(1);
    value("duration").unwrap_or(0) as f64 / scale as f64
}

fn from_template(
    templates: &[&Node],
    base: &Url,
    id: &str,
    bandwidth: u64,
    total: Option<f64>,
) -> Result<Vec<(Part, f64)>> {
    let text = |name| templates.iter().find_map(|t| t.get(name));
    let number = |name| templates.iter().find_map(|t| t.number(name));
    let scale = number("timescale").unwrap_or(1).max(1) as f64;
    let part = |template: &str, number: u64, time: u64| -> Result<Part> {
        let address = fill(template, id, bandwidth, number, time)?;
        Ok(Part {
            url: join(base, &address)?.into(),
            range: None,
        })
    };
    let mut pieces = Vec::new();
    if let Some(start) = text("initialization") {
        pieces.push((part(start, 0, 0)?, 0.0));
    }
    let media = text("media").ok_or_else(|| invalid("no addresses"))?;
    let mut next = number("startNumber").unwrap_or(1);
    let timeline = templates.iter().find_map(|t| t.first("SegmentTimeline"));
    let Some(timeline) = timeline else {
        let length = length_of(templates);
        let total = total.ok_or_else(|| invalid("no duration"))?;
        if length <= 0.0 {
            return Err(invalid("no duration of pieces"));
        }
        // Rounding must not ask for one piece too many.
        let count = (total / length - 1e-6).ceil().max(1.0) as u64;
        check_count(count)?;
        for step in 0..count {
            let time = (step as f64 * length * scale).round() as u64;
            pieces.push((part(media, next.saturating_add(step), time)?, length));
        }
        return Ok(pieces);
    };
    let mut time: u64 = 0;
    let runs: Vec<&Node> = timeline.all("S").collect();
    for (position, run) in runs.iter().enumerate() {
        time = run.number("t").unwrap_or(time);
        let length = run.number("d").filter(|&d| d > 0);
        let length = length.ok_or_else(|| invalid("a piece without duration"))?;
        let repeats: i64 = run.get("r").and_then(|r| r.parse().ok()).unwrap_or(0);
        let count = if repeats < 0 {
            // Until the next run or the end.
            let following = runs.get(position + 1).and_then(|r| r.number("t"));
            let end = following.or(total.map(|t| (t * scale) as u64));
            let end = end.ok_or_else(|| invalid("no duration"))?;
            end.saturating_sub(time).div_ceil(length)
        } else {
            (repeats as u64).saturating_add(1)
        };
        check_count(count.saturating_add(pieces.len() as u64))?;
        for _ in 0..count {
            pieces.push((part(media, next, time)?, length as f64 / scale));
            next = next.saturating_add(1);
            time = time.saturating_add(length);
        }
    }
    Ok(pieces)
}

fn check_count(count: u64) -> Result<()> {
    if count > MOST_PIECES {
        return Err(invalid("too many pieces"));
    }
    Ok(())
}

/// Puts values into an address like `$RepresentationID$/$Number%05d$.m4s`.
fn fill(template: &str, id: &str, bandwidth: u64, number: u64, time: u64) -> Result<String> {
    let mut address = String::new();
    let mut parts = template.split('$');
    address.push_str(parts.next().unwrap_or_default());
    while let Some(name) = parts.next() {
        let (name, format) = name.split_once('%').unwrap_or((name, ""));
        let digits = format.trim_end_matches('d').trim_start_matches('0');
        let width = digits.parse::<usize>().unwrap_or(1).min(20);
        match name {
            "" => address.push('$'),
            "RepresentationID" => address.push_str(id),
            "Bandwidth" => address.push_str(&format!("{bandwidth:0width$}")),
            "Number" => address.push_str(&format!("{number:0width$}")),
            "Time" => address.push_str(&format!("{time:0width$}")),
            other => return Err(invalid(format!("unknown placeholder {other:?}"))),
        }
        address.push_str(parts.next().ok_or_else(|| invalid("a lonely $"))?);
    }
    Ok(address)
}

/// Reads durations like `PT1H2M3.5S`.
fn seconds(text: &str) -> Option<f64> {
    let (days, time) = text.strip_prefix('P')?.split_once('T')?;
    let mut total = match days.strip_suffix('D') {
        Some(days) => days.parse::<f64>().ok()? * 86400.0,
        None => 0.0,
    };
    let mut number = String::new();
    for c in time.chars() {
        let unit = match c {
            'H' => 3600.0,
            'M' => 60.0,
            'S' => 1.0,
            _ => {
                number.push(c);
                continue;
            }
        };
        total += std::mem::take(&mut number).parse::<f64>().ok()? * unit;
    }
    Some(total)
}

/// Reads `30` and `30000/1001`.
fn fraction(text: &str) -> Option<f64> {
    match text.split_once('/') {
        Some((a, b)) => Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?),
        None => text.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://a.example/m/manifest.mpd";

    fn urls(track: &Track) -> Vec<&str> {
        match &track.data {
            Data::Pieces(pieces) => pieces.iter().map(|(p, _)| p.url.as_str()).collect(),
            Data::File(url) => vec![url],
        }
    }

    #[test]
    fn templates_with_numbers() {
        let xml = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT12.0S">
 <BaseURL>video/</BaseURL>
 <Period>
  <AdaptationSet mimeType="video/mp4" frameRate="30000/1001">
   <SegmentTemplate timescale="1000" duration="4000" startNumber="0"
     initialization="$RepresentationID$/init.mp4" media="$RepresentationID$/$Number%03d$.m4s?a=1&amp;b=2"/>
   <Representation id="hd" codecs="avc1.640028" width="1920" height="1080" bandwidth="4000000"/>
   <Representation id="sd" codecs="avc1.64001f" width="640" height="360" bandwidth="800000"/>
  </AdaptationSet>
 </Period>
</MPD>"#;
        let manifest = parse(xml, BASE).unwrap();
        assert_eq!(manifest.seconds, Some(12.0));
        assert_eq!(manifest.tracks.len(), 2);
        let hd = &manifest.tracks[0];
        assert_eq!((hd.kind.as_str(), hd.height), ("video", Some(1080)));
        assert!((hd.fps.unwrap() - 29.97).abs() < 0.01);
        assert_eq!(
            urls(hd),
            [
                "https://a.example/m/video/hd/init.mp4",
                "https://a.example/m/video/hd/000.m4s?a=1&b=2",
                "https://a.example/m/video/hd/001.m4s?a=1&b=2",
                "https://a.example/m/video/hd/002.m4s?a=1&b=2",
            ]
        );
    }

    #[test]
    fn timelines() {
        let xml = r#"<MPD mediaPresentationDuration="PT0H0M10S"><Period>
  <AdaptationSet contentType="audio" lang="en">
   <Representation id="a" bandwidth="128000" mimeType="audio/mp4" codecs="mp4a.40.2">
    <SegmentTemplate timescale="10" initialization="i" media="$Time$">
     <SegmentTimeline><S t="5" d="20" r="1"/><S d="10"/><S d="25" r="-1"/></SegmentTimeline>
    </SegmentTemplate>
   </Representation>
  </AdaptationSet></Period></MPD>"#;
        let manifest = parse(xml, "https://a.example/").unwrap();
        let track = &manifest.tracks[0];
        assert_eq!(track.language.as_deref(), Some("en"));
        let names: Vec<_> = urls(track)
            .iter()
            .map(|u| u.trim_start_matches("https://a.example/"))
            .collect();
        assert_eq!(names, ["i", "5", "25", "45", "55", "80"]);
    }

    #[test]
    fn lists_and_single_files() {
        let xml = r#"<MPD><Period duration="PT4S">
  <AdaptationSet mimeType="video/webm"><Representation id="1" bandwidth="1">
    <BaseURL>one.webm?a=1&amp;b=2</BaseURL><SegmentBase indexRange="200-400"/></Representation></AdaptationSet>
  <AdaptationSet mimeType="video/mp4"><Representation id="2" bandwidth="1">
    <SegmentList duration="2"><Initialization sourceURL="all.mp4" range="0-99"/>
     <SegmentURL media="all.mp4" mediaRange="100-199"/></SegmentList></Representation></AdaptationSet>
 </Period></MPD>"#;
        let manifest = parse(xml, BASE).unwrap();
        assert_eq!(
            manifest.tracks[0].data,
            Data::File("https://a.example/m/one.webm?a=1&b=2".into())
        );
        let Data::Pieces(pieces) = &manifest.tracks[1].data else {
            panic!("pieces were expected");
        };
        assert_eq!(pieces[0].0.range, Some((0, 100)));
        assert_eq!(pieces[1].0.range, Some((100, 200)));
        assert_eq!(pieces[1].1, 2.0);
    }

    #[test]
    fn protected_and_live_content() {
        let xml = r#"<MPD mediaPresentationDuration="PT4S"><Period>
  <AdaptationSet mimeType="video/mp4"><ContentProtection schemeIdUri="urn:uuid:edef8ba9"/>
   <Representation id="1" bandwidth="1"><BaseURL>a.mp4</BaseURL></Representation></AdaptationSet>
 </Period></MPD>"#;
        let manifest = parse(xml, BASE).unwrap();
        assert!(manifest.drm && manifest.tracks.is_empty());
        assert!(parse(r#"<MPD type="dynamic"/>"#, BASE).unwrap().live);
        assert!(parse("<html></html>", BASE).is_err());
        assert!(parse("#EXTM3U", BASE).is_err());
    }

    #[test]
    fn placeholders() {
        let filled = fill("$$a-$Bandwidth$-$Number%04d$", "x", 5, 12, 0).unwrap();
        assert_eq!(filled, "$a-5-0012");
        assert!(fill("$Number", "x", 5, 12, 0).is_err());
        assert!(fill("$Other$", "x", 5, 12, 0).is_err());
        assert_eq!(seconds("P1DT1H1M1.5S"), Some(90061.5));
    }
}
