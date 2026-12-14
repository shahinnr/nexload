//! Finding web addresses in text, for adding many at once and for the clipboard.

use std::collections::HashSet;

use url::Url;

use crate::error::{UiError, UiResult};

/// Most links that one text or pattern may stand for.
pub const MOST: usize = 10_000;
const LONGEST: usize = 8192;

/// The text as a web address, if it is nothing else.
pub fn single(text: &str) -> Option<&str> {
    let text = text.trim();
    if text.len() > LONGEST || text.contains(char::is_whitespace) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then_some(text)
}

/// All web addresses in a text, each once, in their order. Patterns such as
/// `file[001-100].zip` and `part-[a-f].rar` stand for many addresses.
pub fn find(text: &str) -> UiResult<Vec<String>> {
    let mut found = Vec::new();
    let mut known = HashSet::new();
    let words = text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''));
    for word in words {
        let Some(start) = ["http://", "https://"]
            .iter()
            .filter_map(|scheme| word.to_ascii_lowercase().find(scheme))
            .min()
        else {
            continue;
        };
        for link in expand(without_punctuation(&word[start..]))? {
            if single(&link).is_some() && known.insert(link.clone()) {
                found.push(link);
            }
            if found.len() > MOST {
                return Err(too_many());
            }
        }
    }
    Ok(found)
}

/// The sentence around a link is not part of it.
fn without_punctuation(link: &str) -> &str {
    let marks = [',', ';', '.', '!'];
    let link = link.trim_end_matches(marks);
    match link.strip_suffix(')') {
        Some(inner) if !inner.contains('(') => inner.trim_end_matches(marks),
        _ => link,
    }
}

fn too_many() -> UiError {
    UiError {
        kind: "too_many_links",
        message: format!("at most {MOST} links can be added at once"),
    }
}

/// Replaces the ranges in square brackets by each of their values.
fn expand(pattern: &str) -> UiResult<Vec<String>> {
    let mut links = vec![String::new()];
    let mut rest = pattern;
    while let Some((before, range, after)) = next_range(rest) {
        let values = range.values();
        if links.len().saturating_mul(values.len()) > MOST {
            return Err(too_many());
        }
        links = links
            .iter()
            .flat_map(|link| values.iter().map(move |v| format!("{link}{before}{v}")))
            .collect();
        rest = after;
    }
    for link in &mut links {
        link.push_str(rest);
    }
    Ok(links)
}

enum Range {
    /// First, last, and the number of digits to fill up with zeros.
    Numbers(u64, u64, usize),
    Letters(char, char),
}

impl Range {
    fn parse(text: &str) -> Option<Self> {
        let (first, last) = text.split_once('-')?;
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        if digits(first) && digits(last) {
            let width = if first.starts_with('0') {
                first.len()
            } else {
                0
            };
            let (first, last) = (first.parse().ok()?, last.parse().ok()?);
            return (first <= last).then_some(Self::Numbers(first, last, width));
        }
        let letter = |t: &str| {
            let mut chars = t.chars();
            chars
                .next()
                .filter(|c| c.is_ascii_alphabetic() && chars.next().is_none())
        };
        let (first, last) = (letter(first)?, letter(last)?);
        let same_case = first.is_ascii_lowercase() == last.is_ascii_lowercase();
        (first <= last && same_case).then_some(Self::Letters(first, last))
    }

    fn values(&self) -> Vec<String> {
        match *self {
            // One more than allowed is enough to notice that there are too many.
            Self::Numbers(first, last, width) => (first..=last)
                .take(MOST + 1)
                .map(|n| format!("{n:0width$}"))
                .collect(),
            Self::Letters(first, last) => (first..=last).map(String::from).collect(),
        }
    }
}

/// Splits at the first range. Other brackets, as in IPv6 addresses, are left alone.
fn next_range(text: &str) -> Option<(&str, Range, &str)> {
    let mut from = 0;
    while let Some(open) = text[from..].find('[').map(|i| from + i) {
        let close = open + text[open..].find(']')?;
        if let Some(range) = Range::parse(&text[open + 1..close]) {
            return Some((&text[..open], range, &text[close + 1..]));
        }
        from = open + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_count() {
        for good in ["https://a.b/c?d=e", " http://a.b \n"] {
            assert_eq!(single(good), Some(good.trim()));
        }
        for bad in [
            "",
            "hunter2",
            "file:///C:/x",
            "https://a b",
            "see https://a.b",
            "https:",
        ] {
            assert_eq!(single(bad), None, "{bad}");
        }
    }

    #[test]
    fn links_are_found_in_any_text() {
        let text = "1. https://a/x.zip, سلام\r\n<a href=\"HTTP://b/y\">https://a/x.zip</a>\nftp://c";
        assert_eq!(find(text).unwrap(), ["https://a/x.zip", "HTTP://b/y"]);
        assert!(find("nothing here").unwrap().is_empty());
        let sentence = "Get it (from http://a/b.zip). Or http://a/c_(1), or http://a/d.zip.";
        assert_eq!(
            find(sentence).unwrap(),
            ["http://a/b.zip", "http://a/c_(1)", "http://a/d.zip"]
        );
    }

    #[test]
    fn patterns_stand_for_many_links() {
        let links = find("http://h/f[008-011].zip").unwrap();
        let expected = ["008", "009", "010", "011"].map(|n| format!("http://h/f{n}.zip"));
        assert_eq!(links, expected);
        assert_eq!(
            find("http://h/[a-b][9-10]").unwrap(),
            ["http://h/a9", "http://h/a10", "http://h/b9", "http://h/b10"]
        );
        // Not ranges.
        for same in [
            "http://[::1]/a",
            "http://h/a[b]",
            "http://h/[9-1]",
            "http://h/[a-Z]",
        ] {
            assert_eq!(find(same).unwrap(), [same]);
        }
    }

    #[test]
    fn a_small_pattern_cannot_ask_for_everything() {
        assert_eq!(find("http://h/[1-10000]").unwrap().len(), MOST);
        for huge in [
            "http://h/[1-10001]",
            "http://h/[0-18446744073709551615]",
            "http://h/[1-999][1-999][1-999]",
            "http://h/[1-6000] http://i/[1-6000]",
        ] {
            assert_eq!(find(huge).unwrap_err().kind, "too_many_links", "{huge}");
        }
    }
}
