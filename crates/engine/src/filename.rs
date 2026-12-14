//! Choosing a safe Windows filename for a download.
//!
//! The rules are applied on every platform, so a file can always be copied to Windows.

use std::path::PathBuf;

use percent_encoding::percent_decode_str;
use url::Url;

/// Longest name we produce, in UTF-16 units. NTFS allows 255; the rest is left for the
/// temporary suffix and for numbering duplicates.
const MAX_LENGTH: usize = 235;

const FALLBACK: &str = "download";

/// Picks a filename from `Content-Disposition`, then the URL, then the MIME type.
pub fn choose(disposition: Option<&[u8]>, url: &Url, content_type: Option<&str>) -> String {
    if let Some(name) = disposition.and_then(from_content_disposition) {
        return name;
    }
    let extension = content_type.and_then(extension_for);
    let name = from_url(url).unwrap_or_else(|| FALLBACK.to_owned());
    match extension {
        Some(extension) if !has_extension(&name) => sanitize(&format!("{name}.{extension}")),
        _ => name,
    }
}

fn has_extension(name: &str) -> bool {
    split_extension(name).1.len() > 1
}

/// Splits into stem and extension; the extension includes its dot.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        // Anything longer is more likely part of a title than an extension.
        Some(dot) if dot > 0 && name.len() - dot <= 16 => name.split_at(dot),
        _ => (name, ""),
    }
}

fn from_url(url: &Url) -> Option<String> {
    let last = url.path_segments()?.rfind(|s| !s.is_empty())?;
    let name = percent_decode_str(last).decode_utf8_lossy();
    usable(&name)
}

/// Sanitizes a name; `None` when nothing meaningful is left.
fn usable(name: &str) -> Option<String> {
    name.chars()
        .any(char::is_alphanumeric)
        .then(|| sanitize(name))
}

/// Reads the filename from a `Content-Disposition` value (RFC 6266, RFC 5987).
pub fn from_content_disposition(value: &[u8]) -> Option<String> {
    // The header is nominally ASCII, but servers do send raw UTF-8 or Latin-1.
    let value = match std::str::from_utf8(value) {
        Ok(text) => text.to_owned(),
        Err(_) => value.iter().map(|&b| char::from(b)).collect(),
    };
    let parameters = parameters(&value);
    let find = |wanted: &str| {
        parameters
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.as_str())
    };
    let extended = find("filename*").and_then(decode_extended);
    let name = extended.or_else(|| {
        let plain = find("filename")?;
        // Not standard, but common, and browsers decode it too.
        Some(match percent_decode_str(plain).decode_utf8() {
            Ok(decoded) => decoded.into_owned(),
            Err(_) => plain.to_owned(),
        })
    })?;
    // Never let a server choose a directory.
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    usable(last)
}

/// Splits `type; a=b; c="d"` into lower-case names and unquoted values.
fn parameters(value: &str) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quoted = false;
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            // Only these two can be escaped; other backslashes come from Windows paths.
            '\\' if quoted && matches!(chars.peek(), Some('"' | '\\')) => part.extend(chars.next()),
            ';' if !quoted => parts.push(std::mem::take(&mut part)),
            _ => part.push(c),
        }
    }
    parts.push(part);
    parts
        .iter()
        .filter_map(|part| part.split_once('='))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect()
}

/// Decodes `charset'language'percent-encoded`.
fn decode_extended(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let charset = parts.next()?;
    let _language = parts.next()?;
    let bytes: Vec<u8> = percent_decode_str(parts.next()?).collect();
    if charset.eq_ignore_ascii_case("utf-8") {
        String::from_utf8(bytes).ok()
    } else if charset.eq_ignore_ascii_case("iso-8859-1") {
        Some(bytes.into_iter().map(char::from).collect())
    } else {
        None
    }
}

/// Makes `name` valid as a single Windows path component.
pub fn sanitize(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            // Direction overrides can disguise an extension ("exe.gpj" shown as "jpg.exe").
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // Windows silently drops trailing dots and spaces.
    let trimmed = replaced.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return FALLBACK.to_owned();
    }
    // Check for reserved names last, because shortening can expose one.
    let name = shorten(trimmed);
    if is_reserved(&name) {
        format!("_{name}")
    } else {
        name
    }
}

/// Device names stay reserved whatever extension follows them.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let Some(number) = stem.strip_prefix("COM").or(stem.strip_prefix("LPT")) else {
        return false;
    };
    let mut chars = number.chars();
    matches!(chars.next(), Some('0'..='9' | '¹' | '²' | '³')) && chars.next().is_none()
}

fn shorten(name: &str) -> String {
    let length = |s: &str| s.encode_utf16().count();
    if length(name) <= MAX_LENGTH {
        return name.to_owned();
    }
    let (stem, extension) = split_extension(name);
    let mut left = MAX_LENGTH - length(extension);
    let stem: String = stem
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    format!("{}{extension}", stem.trim_end_matches(['.', ' ']))
}

/// Where a file from an archive belongs below the target folder, safe whatever the archive
/// calls it. `None` if nothing is left of the name.
pub fn safe_path(name: &str) -> Option<PathBuf> {
    let path: PathBuf = name
        .split(['/', '\\'])
        .filter(|part| !matches!(*part, "" | "." | ".."))
        .map(sanitize)
        .collect();
    (!path.as_os_str().is_empty()).then_some(path)
}

/// `name.ext`, `name (1).ext`, `name (2).ext`, and so on.
pub fn numbered(name: &str, number: u32) -> String {
    if number == 0 {
        return name.to_owned();
    }
    let (stem, extension) = split_extension(name);
    format!("{stem} ({number}){extension}")
}

fn extension_for(content_type: &str) -> Option<&'static str> {
    let mime = content_type.split(';').next()?.trim().to_ascii_lowercase();
    Some(match mime.as_str() {
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/x-7z-compressed" => "7z",
        "application/vnd.rar" | "application/x-rar-compressed" => "rar",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-tar" => "tar",
        "application/pdf" => "pdf",
        "application/json" => "json",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.ms-excel" => "xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/epub+zip" => "epub",
        "application/vnd.android.package-archive" => "apk",
        "application/x-msdownload" | "application/vnd.microsoft.portable-executable" => "exe",
        "application/x-msi" => "msi",
        "application/x-iso9660-image" => "iso",
        "text/html" => "html",
        "text/plain" => "txt",
        "text/csv" => "csv",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/wav" | "audio/x-wav" => "wav",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "video/quicktime" => "mov",
        "video/x-msvideo" => "avi",
        "video/mp2t" => "ts",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn disposition(value: &str) -> Option<String> {
        from_content_disposition(value.as_bytes())
    }

    #[test]
    fn reads_content_disposition() {
        let cases = [
            ("attachment; filename=plain.zip", "plain.zip"),
            (r#"attachment; filename="with space.zip""#, "with space.zip"),
            (r#"attachment; filename="semi;colon.zip""#, "semi;colon.zip"),
            (r#"attachment; filename="say \"hi\".txt""#, "say _hi_.txt"),
            ("attachment; FileName = a.txt", "a.txt"),
            (
                "attachment; filename*=UTF-8''%D8%B3%D9%84%D8%A7%D9%85.pdf",
                "سلام.pdf",
            ),
            ("attachment; filename*=UTF-8''a%27b.txt", "a'b.txt"),
            (
                "attachment; filename*=iso-8859-1'en'%A3.txt; filename=1.txt",
                "£.txt",
            ),
            (
                r#"attachment; filename="fallback.txt"; filename*=UTF-8''real.txt"#,
                "real.txt",
            ),
            ("attachment; filename*=bogus; filename=ok.txt", "ok.txt"),
            (r#"attachment; filename="my%20file.txt""#, "my file.txt"),
            ("attachment; filename=سلام.txt", "سلام.txt"),
            (r#"attachment; filename="..\..\evil.exe""#, "evil.exe"),
            (r#"attachment; filename="../../evil.exe""#, "evil.exe"),
            (
                "attachment; filename*=UTF-8''..%2F..%5Cevil.exe",
                "evil.exe",
            ),
            (r#"attachment; filename="C:\dir\file.txt""#, "file.txt"),
        ];
        for (header, expected) in cases {
            assert_eq!(disposition(header).as_deref(), Some(expected), "{header}");
        }
        assert_eq!(disposition("attachment"), None);
        assert_eq!(disposition(r#"attachment; filename="""#), None);
        assert_eq!(disposition(r#"attachment; filename="..""#), None);
        let latin1 = b"attachment; filename=caf\xe9.txt";
        assert_eq!(
            from_content_disposition(latin1).as_deref(),
            Some("café.txt")
        );
    }

    #[test]
    fn falls_back_to_url_then_mime_type() {
        let choose = |url: &str, mime| choose(None, &Url::parse(url).unwrap(), mime);
        assert_eq!(choose("http://h/a/b.zip?x=1#f", None), "b.zip");
        assert_eq!(choose("http://h/a%20b.zip", None), "a b.zip");
        assert_eq!(choose("http://h/a%2Fb.zip", None), "a_b.zip");
        assert_eq!(choose("http://h/dir/", None), "dir");
        assert_eq!(choose("http://h/", None), "download");
        assert_eq!(
            choose("http://h/", Some("application/pdf; charset=x")),
            "download.pdf"
        );
        assert_eq!(choose("http://h/get", Some("video/mp4")), "get.mp4");
        assert_eq!(choose("http://h/a.bin", Some("video/mp4")), "a.bin");
        assert_eq!(
            choose("http://h/get", Some("application/octet-stream")),
            "get"
        );
    }

    #[test]
    fn sanitizes_for_windows() {
        let cases = [
            ("a<b>c:d\"e/f\\g|h?i*j", "a_b_c_d_e_f_g_h_i_j"),
            ("trailing. . ", "trailing"),
            ("tab\there", "tab_here"),
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("Com1.tar.gz", "_Com1.tar.gz"),
            ("com10.txt", "com10.txt"),
            ("LPT²", "_LPT²"),
            ("console.txt", "console.txt"),
            ("", "download"),
            ("...", "download"),
            ("photo\u{202E}gpj.exe", "photo_gpj.exe"),
        ];
        for (input, expected) in cases {
            assert_eq!(sanitize(input), expected, "{input:?}");
        }
    }

    #[test]
    fn long_names_keep_their_extension() {
        let name = sanitize(&format!("{}.mp4", "ن".repeat(400)));
        assert_eq!(name.encode_utf16().count(), MAX_LENGTH);
        assert!(name.ends_with(".mp4"));
        // Shortening must not leave a device name behind.
        let padded = format!("CON{}x", " ".repeat(400));
        assert_eq!(sanitize(&padded), "_CON");
    }

    #[test]
    fn numbers_go_before_the_extension() {
        assert_eq!(numbered("a.zip", 0), "a.zip");
        assert_eq!(numbered("a.zip", 2), "a (2).zip");
        assert_eq!(numbered("README", 1), "README (1)");
        assert_eq!(numbered(".bashrc", 1), ".bashrc (1)");
    }

    proptest! {
        #[test]
        fn sanitized_names_are_always_valid(name in any::<String>()) {
            let clean = sanitize(&name);
            prop_assert!(!clean.is_empty());
            prop_assert!(clean.encode_utf16().count() <= MAX_LENGTH + 1);
            prop_assert!(!clean.ends_with(['.', ' ']));
            prop_assert!(!clean.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*', '\0']));
            prop_assert!(!is_reserved(&clean));
        }

        #[test]
        fn header_parser_never_panics(value in any::<Vec<u8>>()) {
            let _ = from_content_disposition(&value);
        }
    }
}
