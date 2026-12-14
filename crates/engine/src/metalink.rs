//! Metalink files: lists of mirrors and checksums (RFC 5854, and the older version 3).

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

use crate::{Checksum, Error, ErrorKind, Result};

/// One file described by a Metalink document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetalinkFile {
    pub name: String,
    pub size: Option<u64>,
    /// Web addresses, best first.
    pub urls: Vec<String>,
    /// The strongest checksum of the whole file that we can verify.
    pub checksum: Option<Checksum>,
}

/// Reads all files of a Metalink document that have at least one web address.
pub fn parse_metalink(xml: &str) -> Result<Vec<MetalinkFile>> {
    let invalid = |why: String| Error::new(ErrorKind::InvalidInput, format!("Metalink: {why}"));
    let mut reader = Reader::from_str(xml);
    let mut files = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut file: Option<MetalinkFile> = None;
    // Lower is better, in both versions after conversion.
    let mut urls: Vec<(u32, String)> = Vec::new();
    let mut priority = u32::MAX;
    let mut hash_kind = String::new();
    let mut text = String::new();

    loop {
        let event = reader.read_event().map_err(|e| invalid(e.to_string()))?;
        match event {
            Event::Start(tag) => {
                let name = tag.local_name().as_ref().to_owned();
                let attribute = |wanted: &str| {
                    tag.attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == wanted)
                        .and_then(|a| {
                            Some(
                                a.normalized_value(XmlVersion::Implicit1_0)
                                    .ok()?
                                    .into_owned(),
                            )
                        })
                };
                match name.as_str() {
                    "file" => {
                        file = Some(MetalinkFile {
                            name: attribute("name").unwrap_or_default(),
                            ..MetalinkFile::default()
                        });
                        urls.clear();
                    }
                    "url" => {
                        let number = |name| attribute(name).and_then(|v| v.parse::<u32>().ok());
                        // Version 3 used "preference" from 0 to 100, higher being better.
                        priority = number("priority")
                            .or(number("preference").map(|p| 100 - p.min(100)))
                            .unwrap_or(u32::MAX);
                    }
                    "hash" => hash_kind = attribute("type").unwrap_or_default(),
                    _ => {}
                }
                path.push(name);
                text.clear();
            }
            Event::Text(part) => text.push_str(&part),
            Event::CData(part) => text.push_str(&part),
            Event::GeneralRef(entity) => match entity.resolve_char_ref().ok().flatten() {
                Some(c) => text.push(c),
                None => text.push_str(match &*entity {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    other => return Err(invalid(format!("unknown entity {other:?}"))),
                }),
            },
            Event::End(_) => {
                let name = path.pop().unwrap_or_default();
                let value = text.trim();
                // Hashes of single pieces do not describe the whole file.
                let in_pieces = path.iter().any(|p| p == "pieces");
                if let Some(current) = &mut file {
                    match name.as_str() {
                        "size" => current.size = value.parse().ok(),
                        "url" if value.starts_with("http://") || value.starts_with("https://") => {
                            urls.push((priority, value.to_owned()));
                        }
                        "hash" if !in_pieces => {
                            let sum = format!("{hash_kind}:{value}").parse::<Checksum>().ok();
                            if sum.as_ref().map(Checksum::strength)
                                > current.checksum.as_ref().map(Checksum::strength)
                            {
                                current.checksum = sum;
                            }
                        }
                        "file" => {
                            urls.sort_by_key(|(priority, _)| *priority);
                            current.urls = urls.drain(..).map(|(_, url)| url).collect();
                            files.extend(file.take().filter(|f| !f.urls.is_empty()));
                        }
                        _ => {}
                    }
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if files.is_empty() {
        return Err(invalid("it lists no web address".into()));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_4() {
        let sha256 = "ab".repeat(32);
        let files = parse_metalink(&format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <metalink xmlns="urn:ietf:params:xml:ns:metalink">
              <file name="example.iso">
                <size>14471447</size>
                <hash type="md5">{}</hash>
                <hash type="sha-256">{sha256}</hash>
                <pieces length="262144" type="sha-256"><hash>{}</hash></pieces>
                <url location="de" priority="2">http://second.example/a.iso?x=1&amp;y=2</url>
                <url location="fr" priority="1">https://first.example/a.iso</url>
                <url priority="1">ftp://old.example/a.iso</url>
                <metaurl mediatype="torrent">http://example/a.torrent</metaurl>
              </file>
            </metalink>"#,
            "cd".repeat(16),
            "ef".repeat(32),
        ))
        .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "example.iso");
        assert_eq!(files[0].size, Some(14_471_447));
        assert_eq!(
            files[0].urls,
            [
                "https://first.example/a.iso",
                "http://second.example/a.iso?x=1&y=2"
            ]
        );
        let sum = files[0].checksum.as_ref().unwrap().to_string();
        assert_eq!(sum, format!("sha256:{sha256}"));
    }

    #[test]
    fn version_3() {
        let files = parse_metalink(
            r#"<metalink version="3.0" xmlns="http://www.metalinker.org/"><files>
              <file name="a.zip"><resources>
                <url type="http" preference="10">http://slow/a.zip</url>
                <url type="http" preference="90">http://fast/a.zip</url>
              </resources></file>
              <file name="none"><resources><url type="ftp">ftp://x/y</url></resources></file>
            </files></metalink>"#,
        )
        .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].urls, ["http://fast/a.zip", "http://slow/a.zip"]);
    }

    #[test]
    fn other_documents_are_rejected() {
        for bad in ["", "<html></html>", "<a><b></a>", "not xml"] {
            assert!(parse_metalink(bad).is_err(), "{bad}");
        }
    }
}
