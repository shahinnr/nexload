//! Carries out plans: fetches all pieces of all tracks and has ffmpeg join them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nexload_engine::{
    Error, ErrorKind, Piece, PiecesProgress, Result, Runner, RunnerFuture, SegmentProgress, Task,
    TaskProgress, split,
};

use crate::components::{Component, Components};
use crate::dash::{self, Data};
use crate::ffmpeg::{self, Input, InputData};
use crate::hls::{self, Part, Pieces, Playlist, Segment};
use crate::plan::{Origin, Plan, Role, Track};
use crate::streams::{LIST_LIMIT, check, drm};
use crate::ytdlp;

/// Holds everything that was fetched for a track, to notice if it became another one.
const CONTENTS: &str = "contents.txt";
/// Sound has about this many bytes per second, as long as nothing better is known.
const TYPICAL_SOUND: f64 = 16_000.0;

#[derive(Debug)]
pub struct MediaRunner {
    components: Arc<Components>,
}

impl MediaRunner {
    pub fn new(components: Arc<Components>) -> Self {
        Self { components }
    }
}

impl Runner for MediaRunner {
    fn run<'a>(&'a self, task: &'a Task) -> RunnerFuture<'a> {
        Box::pin(async move {
            let plan = Plan::parse(&task.plan)?;
            let (tracks, manifest) = match &plan.origin {
                Origin::Site(site) => {
                    return ytdlp::download(&self.components, task, site, &plan).await;
                }
                Origin::Hls { tracks } => (tracks, None),
                Origin::Dash { manifest, tracks } => (tracks, Some(manifest)),
            };
            let ffmpeg = self.components.path(Component::Ffmpeg)?;
            if let Some(size) = plan.size {
                // The pieces and the file made from them exist at the same time.
                task.check_space(size.saturating_mul(2).saturating_sub(used(&task.folder)))?;
            }
            let loaded = match manifest {
                Some(manifest) => load_dash(task, manifest, tracks).await?,
                None => load_hls(task, tracks).await?,
            };
            let meter = Meter::new(&loaded, plan.size);
            let pieces: Vec<Piece> = loaded.iter().flat_map(|t| t.pieces.clone()).collect();
            task.fetch(&pieces, |progress| task.report(meter.measure(progress)))
                .await?;
            task.assembling();
            let inputs: Vec<Input> = loaded.into_iter().map(|t| t.input).collect();
            ffmpeg::join(&ffmpeg, &inputs, plan.output, &task.folder).await
        })
    }
}

/// Bytes in a folder and those below it.
fn used(folder: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(m) if m.is_dir() => used(&entry.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// A track whose pieces are known.
struct Loaded {
    role: Role,
    pieces: Vec<Piece>,
    /// Seconds of each piece, or another measure of their size. 0 for keys and the like.
    weights: Vec<f64>,
    input: Input,
}

fn disk(e: std::io::Error) -> Error {
    Error::new(
        ErrorKind::Disk,
        format!("cannot save a part of the video: {e}"),
    )
}

/// Makes sure that the folder holds only pieces of this very track.
fn claim(folder: &Path, contents: &str) -> Result<()> {
    let note = folder.join(CONTENTS);
    if std::fs::read_to_string(&note).is_ok_and(|old| old == contents) {
        return Ok(());
    }
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(disk(e)),
        _ => {}
    }
    std::fs::create_dir_all(folder).map_err(disk)?;
    std::fs::write(note, contents).map_err(disk)
}

/// Describes a piece without what changes every time, such as signatures in the address.
fn describe(part: &Part) -> String {
    let path = url::Url::parse(&part.url).map_or_else(|_| String::new(), |u| u.path().to_owned());
    format!("{path} {:?}\n", part.range)
}

fn piece(part: &Part, path: PathBuf) -> Piece {
    Piece {
        url: part.url.clone(),
        range: part.range,
        path,
    }
}

async fn load_hls(task: &Task, tracks: &[Track]) -> Result<Vec<Loaded>> {
    let mut loaded = Vec::new();
    for (number, track) in tracks.iter().enumerate() {
        let document = task.read(&track.at, LIST_LIMIT).await?;
        let text = String::from_utf8_lossy(&document.body);
        let Playlist::Pieces(list) = hls::parse(&text, &document.url)? else {
            return Err(Error::new(
                ErrorKind::MediaUnsupported,
                "the playlist is another one than before",
            ));
        };
        check(&list)?;
        loaded.push(prepare_playlist(task, number, track, &list)?);
    }
    Ok(loaded)
}

/// Writes a playlist for ffmpeg and says which files it needs.
fn prepare_playlist(task: &Task, number: usize, track: &Track, list: &Pieces) -> Result<Loaded> {
    // Relative to the folder of the task, which is where ffmpeg runs.
    let name = format!("t{number}");
    let folder = task.folder.join(&name);
    let all = list.maps.iter().chain(list.pieces.iter().map(|p| &p.part));
    claim(&folder, &all.map(describe).collect::<String>())?;

    let mut pieces = Vec::new();
    let mut weights = Vec::new();
    for (n, key) in list.keys.iter().enumerate() {
        let part = Part {
            url: key.url.clone(),
            range: None,
        };
        pieces.push(piece(&part, folder.join(format!("k{n}"))));
        weights.push(0.0);
    }
    for (n, map) in list.maps.iter().enumerate() {
        pieces.push(piece(map, folder.join(format!("m{n}"))));
        weights.push(0.0);
    }
    for (n, segment) in list.pieces.iter().enumerate() {
        pieces.push(piece(&segment.part, folder.join(format!("p{n}"))));
        weights.push(segment.seconds);
    }
    let local = hls::local_playlist(
        list,
        |n| format!("p{n}"),
        |n| format!("k{n}"),
        |n| format!("m{n}"),
    );
    let playlist = "list.m3u8";
    std::fs::write(folder.join(playlist), local).map_err(disk)?;
    Ok(Loaded {
        role: track.role,
        pieces,
        weights,
        input: Input {
            role: track.role,
            language: track.language.clone(),
            data: InputData::Playlist(PathBuf::from(format!("{name}/{playlist}"))),
        },
    })
}

async fn load_dash(task: &Task, manifest: &str, tracks: &[Track]) -> Result<Vec<Loaded>> {
    let document = task.read(manifest, LIST_LIMIT).await?;
    let text = String::from_utf8_lossy(&document.body);
    let manifest = dash::parse(&text, &document.url)?;
    let mut loaded = Vec::new();
    for (number, track) in tracks.iter().enumerate() {
        let Some(found) = manifest.tracks.iter().find(|t| t.id == track.at) else {
            return Err(match manifest.drm {
                true => drm(),
                false => Error::new(
                    ErrorKind::MediaUnavailable,
                    "the server does not offer this quality any more",
                ),
            });
        };
        loaded.push(match &found.data {
            Data::Pieces(pieces) if found.mime.ends_with("/mp4") => {
                prepare_playlist(task, number, track, &as_playlist(pieces))?
            }
            Data::Pieces(pieces) => prepare_list(task, number, track, pieces)?,
            Data::File(url) => {
                let file = task.probe(url).await?;
                let ranges = match file.total {
                    Some(total) if file.resumable => split(total),
                    _ => vec![None],
                };
                let parts: Vec<(Part, f64)> = ranges
                    .into_iter()
                    .map(|range| {
                        let url = file.url.clone();
                        let length = range.map_or(1.0, |(start, end)| (end - start) as f64);
                        (Part { url, range }, length)
                    })
                    .collect();
                prepare_list(task, number, track, &parts)?
            }
        });
    }
    Ok(loaded)
}

/// DASH and HLS use the same kind of MP4 pieces, and ffmpeg reads them one by one from a
/// playlist, while it would open all files of a plain list at once.
fn as_playlist(pieces: &[(Part, f64)]) -> Pieces {
    let has_start = pieces.first().is_some_and(|(_, seconds)| *seconds == 0.0);
    let (maps, rest) = pieces.split_at(usize::from(has_start));
    Pieces {
        maps: maps.iter().map(|(part, _)| part.clone()).collect(),
        pieces: rest
            .iter()
            .map(|(part, seconds)| Segment {
                part: part.clone(),
                seconds: *seconds,
                map: has_start.then_some(0),
                ..Segment::default()
            })
            .collect(),
        ended: true,
        ..Pieces::default()
    }
}

/// Pieces that are one file when they are joined.
fn prepare_list(
    task: &Task,
    number: usize,
    track: &Track,
    parts: &[(Part, f64)],
) -> Result<Loaded> {
    let name = format!("t{number}");
    let folder = task.folder.join(&name);
    claim(
        &folder,
        &parts.iter().map(|(p, _)| describe(p)).collect::<String>(),
    )?;
    let names = (0..parts.len()).map(|n| format!("{name}/p{n}\n"));
    std::fs::write(folder.join("list.txt"), names.collect::<String>()).map_err(disk)?;
    Ok(Loaded {
        role: track.role,
        pieces: parts
            .iter()
            .enumerate()
            .map(|(n, (part, _))| piece(part, folder.join(format!("p{n}"))))
            .collect(),
        weights: parts.iter().map(|(_, weight)| *weight).collect(),
        input: Input {
            role: track.role,
            language: track.language.clone(),
            data: InputData::Pieces(PathBuf::from(format!("{name}/list.txt"))),
        },
    })
}

/// Estimates the size of a stream, which no server tells, from the pieces that are there.
struct Meter {
    /// Role, first piece and number of pieces of each track.
    tracks: Vec<(Role, usize, usize)>,
    weights: Vec<f64>,
    expected: Option<u64>,
}

impl Meter {
    fn new(loaded: &[Loaded], expected: Option<u64>) -> Self {
        let mut tracks = Vec::new();
        let mut weights = Vec::new();
        for track in loaded {
            tracks.push((track.role, weights.len(), track.weights.len()));
            weights.extend(&track.weights);
        }
        Self {
            tracks,
            weights,
            expected,
        }
    }

    fn measure(&self, progress: &PiecesProgress) -> TaskProgress {
        // The expected size of every piece.
        let mut sizes = vec![0.0; self.weights.len()];
        let mut known = true;
        for &(role, first, count) in &self.tracks {
            let range = first..first + count;
            let all: f64 = self.weights[range.clone()].iter().sum();
            let (mut bytes, mut done) = (0, 0.0);
            for n in range.clone() {
                if let Some(size) = progress.done[n] {
                    bytes += size;
                    done += self.weights[n];
                }
            }
            let rate = if done > 0.0 {
                bytes as f64 / done
            } else {
                match (role, self.expected) {
                    (Role::Video, Some(size)) if all > 0.0 => size as f64 / all,
                    (Role::Video, _) => {
                        known = false;
                        0.0
                    }
                    (Role::Audio, _) => TYPICAL_SOUND,
                    (Role::Subtitle, _) => 0.0,
                }
            };
            for n in range {
                sizes[n] = match progress.done[n] {
                    Some(size) => size as f64,
                    None => rate * self.weights[n],
                };
            }
        }
        for &(n, arrived, size) in &progress.active {
            sizes[n] = size.map_or(sizes[n].max(arrived as f64), |s| s as f64);
        }

        let mut segments: Vec<SegmentProgress> = Vec::new();
        let mut active = progress.active.iter().peekable();
        let mut at = 0.0;
        for (n, size) in sizes.iter().enumerate() {
            let start = at as u64;
            at += size;
            let end = at as u64;
            let mut segment = SegmentProgress {
                start,
                written: if progress.done[n].is_some() {
                    end
                } else {
                    start
                },
                end,
                active: false,
            };
            if let Some((_, arrived, _)) = active.next_if(|(number, ..)| *number == n) {
                segment.written = (start + arrived).min(end);
                segment.active = true;
                segments.push(segment);
                continue;
            }
            // Pieces in the same state are shown as one.
            let full = |s: &SegmentProgress| s.written == s.end;
            match segments.last_mut() {
                Some(last) if !last.active && full(last) == full(&segment) => {
                    last.end = segment.end;
                    if full(&segment) {
                        last.written = segment.end;
                    }
                }
                _ => segments.push(segment),
            }
        }
        TaskProgress {
            downloaded: progress.downloaded,
            total: known.then_some((at as u64).max(progress.downloaded)),
            bytes_per_second: progress.bytes_per_second,
            connections: progress.connections,
            segments: if known { segments } else { Vec::new() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meter(tracks: &[(Role, &[f64])], expected: Option<u64>) -> Meter {
        let mut all = Vec::new();
        let mut weights: Vec<f64> = Vec::new();
        for (role, list) in tracks {
            all.push((*role, weights.len(), list.len()));
            weights.extend(*list);
        }
        Meter {
            tracks: all,
            weights,
            expected,
        }
    }

    #[test]
    fn sizes_are_estimated_from_what_is_there() {
        let meter = meter(
            &[
                (Role::Video, &[0.0, 10.0, 10.0, 10.0, 10.0]),
                (Role::Audio, &[20.0, 20.0]),
            ],
            None,
        );
        let mut progress = PiecesProgress {
            done: vec![None; 7],
            ..PiecesProgress::default()
        };
        assert_eq!(meter.measure(&progress).total, None);

        progress.done[0] = Some(0);
        progress.done[1] = Some(1000);
        progress.done[2] = Some(3000);
        progress.active = vec![(4, 500, Some(2500))];
        progress.downloaded = 4500;
        let seen = meter.measure(&progress);
        assert_eq!(seen.total, Some(4000 + 2000 + 2500 + 40 * 16_000));
        let parts: Vec<_> = seen
            .segments
            .iter()
            .map(|s| (s.start, s.written, s.end, s.active))
            .collect();
        assert_eq!(
            parts,
            [
                (0, 4000, 4000, false),
                (4000, 4000, 6000, false),
                (6000, 6500, 8500, true),
                (8500, 8500, 648_500, false),
            ]
        );
    }

    #[test]
    fn pieces_of_another_track_are_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("t0");
        claim(&folder, "a").unwrap();
        std::fs::write(folder.join("p0"), "x").unwrap();
        claim(&folder, "a").unwrap();
        assert!(folder.join("p0").exists());
        claim(&folder, "b").unwrap();
        assert!(!folder.join("p0").exists());
        let part = |url: &str| Part {
            url: url.into(),
            range: None,
        };
        assert_eq!(
            describe(&part("https://a/x.ts?sig=1")),
            describe(&part("https://b/x.ts?sig=2"))
        );
    }
}
