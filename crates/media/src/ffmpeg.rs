//! Puts tracks together with ffmpeg.

use std::path::{Path, PathBuf};

use nexload_engine::{Error, ErrorKind, Result};

use crate::plan::{Output, Role};
use crate::process::{Family, command, last_words};

/// A complete track on this disk.
#[derive(Debug, Clone)]
pub(crate) struct Input {
    pub role: Role,
    pub language: Option<String>,
    pub data: InputData,
}

#[derive(Debug, Clone)]
pub(crate) enum InputData {
    /// An HLS playlist whose pieces are files next to it.
    Playlist(PathBuf),
    /// A list of files that are one file in pieces.
    Pieces(PathBuf),
}

/// Makes one file from the tracks and returns its path.
pub(crate) async fn join(
    ffmpeg: &Path,
    inputs: &[Input],
    output: Output,
    folder: &Path,
) -> Result<PathBuf> {
    let target = folder.join(format!("joined.{}", output.extension()));
    let mut command = command(ffmpeg);
    command
        .current_dir(folder)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    for input in inputs {
        // Nothing here may lead to the network or to other files by way of a playlist: the
        // allowed protocols are all local, and we wrote the playlist ourselves.
        match &input.data {
            InputData::Playlist(path) => command
                .args(["-protocol_whitelist", "file,crypto,data"])
                .args(["-allowed_extensions", "ALL", "-extension_picky", "0"])
                .args(["-f", "hls", "-i"])
                .arg(path),
            InputData::Pieces(list) => command
                .args(["-protocol_whitelist", "file,concat,concatf", "-i"])
                .arg(crate::process::joined("concatf:", list)),
        };
    }
    command.args(arguments(inputs, output));
    command.arg(&target);

    let start = |e: std::io::Error| {
        let why = format!("ffmpeg does not start: {e}");
        Error::new(ErrorKind::ComponentFailed, why)
    };
    let family = Family::start(&mut command).map_err(start)?;
    // `_job` has to live until ffmpeg is done.
    let Family { child, .. } = family;
    let result = child.wait_with_output().await.map_err(start)?;
    if result.status.success() && target.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(target);
    }
    let words = last_words(&result.stderr);
    tracing::error!(words, status = %result.status, "ffmpeg failed");
    let kind = match words.contains("No space left on device") {
        true => ErrorKind::DiskFull,
        false => ErrorKind::ComponentFailed,
    };
    Err(Error::new(kind, format!("ffmpeg: {words}")))
}

/// What to do with the inputs.
fn arguments(inputs: &[Input], output: Output) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    let mut add = |arguments: &[&str]| list.extend(arguments.iter().map(|&a| a.to_owned()));
    if output.is_video() {
        let has_sound = inputs.iter().any(|i| i.role == Role::Audio);
        let mut subtitles = 0;
        for (number, input) in inputs.iter().enumerate() {
            match input.role {
                Role::Video => {
                    add(&["-map", &format!("{number}:v:0")]);
                    if !has_sound {
                        // There may be none at all.
                        add(&["-map", &format!("{number}:a:0?")]);
                    }
                }
                Role::Audio => add(&["-map", &format!("{number}:a:0")]),
                Role::Subtitle => {
                    add(&["-map", &format!("{number}:s:0")]);
                    if let Some(language) = &input.language {
                        add(&[
                            &format!("-metadata:s:s:{subtitles}"),
                            &format!("language={language}"),
                        ]);
                    }
                    subtitles += 1;
                }
            }
        }
        add(&["-c", "copy"]);
        if subtitles > 0 {
            let format = if output == Output::Mp4 {
                "mov_text"
            } else {
                "srt"
            };
            add(&["-c:s", format]);
        }
    } else {
        add(&["-map", "0:a:0", "-vn"]);
        match output {
            Output::Mp3 => add(&["-c:a", "libmp3lame", "-q:a", "2"]),
            _ => add(&["-c:a", "copy"]),
        }
    }
    if matches!(output, Output::Mp4 | Output::M4a) {
        // The index comes first, so that players and web pages can start at once.
        add(&["-movflags", "+faststart"]);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(role: Role) -> Input {
        Input {
            role,
            language: Some("fa".into()),
            data: InputData::Playlist("x".into()),
        }
    }

    #[test]
    fn tracks_are_chosen() {
        let all = [Role::Video, Role::Audio, Role::Subtitle].map(input);
        assert_eq!(
            arguments(&all, Output::Mp4).join(" "),
            "-map 0:v:0 -map 1:a:0 -map 2:s:0 -metadata:s:s:0 language=fa -c copy \
             -c:s mov_text -movflags +faststart"
        );
        assert_eq!(
            arguments(&all[..1], Output::Mkv).join(" "),
            "-map 0:v:0 -map 0:a:0? -c copy"
        );
        assert_eq!(
            arguments(&all[..1], Output::Mp3).join(" "),
            "-map 0:a:0 -vn -c:a libmp3lame -q:a 2"
        );
    }
}
