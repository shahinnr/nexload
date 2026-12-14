//! Where the bytes of a download come from.
//!
//! Workers only know a [`Source`]: something that delivers a range of the file. HTTP is
//! the only kind so far. Another protocol would become a second kind of source in this
//! module, without changes to segments, limits, or the writer.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::BodyExt;
use hyper::header::{self, HeaderMap};
use url::Url;

use crate::http::{
    Connection, Fetch, HttpClient, RemoteFile, Response, Route, Validators, check_response, stalled,
};
use crate::{Error, ErrorKind, Result};

/// One address that delivers the file, or an archive that contains it.
#[derive(Debug)]
pub(crate) struct Source {
    pub http: Arc<HttpClient>,
    /// The address the user gave. Secrets belong to this one only.
    pub given: Url,
    /// The address after redirects, used for requests.
    pub url: Url,
    pub headers: HeaderMap,
    /// Size of everything behind the address, which for an archive is more than we want.
    pub total: Option<u64>,
    pub validators: Validators,
    /// Where our file starts behind the address. Zero except inside archives.
    pub offset: u64,
}

impl Source {
    pub fn new(
        http: Arc<HttpClient>,
        given: Url,
        headers: HeaderMap,
        file: &RemoteFile,
        offset: u64,
    ) -> Self {
        Self {
            http,
            given,
            url: file.url.clone(),
            headers,
            total: file.total,
            validators: file.validators.clone(),
            offset,
        }
    }

    pub fn host(&self) -> &str {
        self.url.host_str().unwrap_or_default()
    }

    /// Starts delivering `range`, or the whole file if `None`. The response was checked,
    /// so its body can be trusted to hold exactly that part of the expected file.
    pub async fn open(
        &self,
        range: Option<(u64, u64)>,
        route: &Route,
        connection: Option<Connection>,
    ) -> Result<Response> {
        let range = range.map(|(start, end)| (start + self.offset, end + self.offset));
        let fetch = Fetch {
            url: &self.url,
            credentials_for: &self.given,
            headers: &self.headers,
            range,
            if_range: self.validators.if_range(),
            route,
        };
        let response = self.http.fetch(&fetch, connection).await?;
        check_response(&response.head, range, self.total, &self.validators)?;
        Ok(response)
    }

    /// Reads a small range into memory.
    pub async fn read(&self, start: u64, end: u64, route: &Route) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        while (data.len() as u64) < end - start {
            let range = Some((start + data.len() as u64, end));
            let mut response = self.open(range, route, None).await?;
            let before = data.len();
            while let Some(frame) = stalled(Duration::from_secs(30), response.body.frame()).await? {
                let frame = frame.map_err(|e| Error::network("connection lost", &e))?;
                if let Some(piece) = frame.data_ref() {
                    data.extend_from_slice(piece);
                }
            }
            if data.len() == before {
                return Err(Error::new(
                    ErrorKind::Network,
                    "the server ended the transfer early",
                ));
            }
        }
        data.truncate((end - start) as usize);
        Ok(data)
    }

    /// Checks a response that the probe already started.
    pub fn check_whole(&self, response: &Response) -> Result<()> {
        check_response(&response.head, None, self.total, &self.validators)
    }
}

/// The headers a mirror may see. Cookies, tokens and the address of the page were meant
/// for the original server, so strangers only get what says nothing about the user.
pub(crate) fn headers_for_mirror(headers: &HeaderMap, original: &Url, mirror: &Url) -> HeaderMap {
    if original.origin() == mirror.origin() {
        return headers.clone();
    }
    let harmless = [header::USER_AGENT, header::ACCEPT, header::ACCEPT_LANGUAGE];
    headers
        .iter()
        .filter(|(name, _)| harmless.contains(name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Decides whether a file on another server is the one we are downloading.
///
/// ETags are only meaningful on one server, so different ones prove nothing here. Equal
/// size alone is not enough: two builds of a program can have the same length.
pub(crate) fn check_same_file(
    expected: (Option<u64>, &Validators),
    found: &RemoteFile,
    has_checksum: bool,
) -> Result<()> {
    let (total, validators) = expected;
    let reject = |why: &str| Err(Error::new(ErrorKind::RemoteChanged, why));
    if total.is_none() || found.total != total {
        return reject("the other address has a file of a different size");
    }
    let equal = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => Some(a == b),
        _ => None,
    };
    let other = &found.validators;
    let same_etag = equal(&validators.etag, &other.etag) == Some(true);
    let same_date = equal(&validators.last_modified, &other.last_modified);
    if same_etag || same_date == Some(true) || has_checksum {
        // A known checksum settles the question at the end, whatever the dates say.
        return Ok(());
    }
    match same_date {
        Some(false) => reject("the other address has a file with a different date"),
        _ => reject("nothing but the size shows that the other address has the same file"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn mirrors_learn_nothing_private() {
        let headers = crate::http::parse_headers(&[
            ("Cookie".into(), "session=1".into()),
            ("X-Api-Key".into(), "secret".into()),
            ("Referer".into(), "https://a/private".into()),
            ("User-Agent".into(), "Browser".into()),
        ])
        .unwrap();
        let home = url("https://a/file");
        assert_eq!(
            headers_for_mirror(&headers, &home, &url("https://a/copy")),
            headers
        );
        for other in ["https://b/file", "http://a/file", "https://a:444/file"] {
            let seen = headers_for_mirror(&headers, &home, &url(other));
            assert_eq!(seen.len(), 1, "{other}");
            assert!(seen.contains_key(header::USER_AGENT));
        }
    }

    #[test]
    fn same_file_needs_evidence() {
        let with = |etag: Option<&str>, date: Option<&str>| Validators {
            etag: etag.map(str::to_owned),
            last_modified: date.map(str::to_owned),
        };
        let check = |ours: Validators, total, theirs: Validators, checksum| {
            let found = RemoteFile {
                url: url("https://b/"),
                total: Some(total),
                ranges: true,
                validators: theirs,
                disposition: None,
                content_type: None,
            };
            check_same_file((Some(5), &ours), &found, checksum).is_ok()
        };
        assert!(check(
            with(Some("x"), None),
            5,
            with(Some("x"), None),
            false
        ));
        assert!(!check(
            with(Some("x"), None),
            6,
            with(Some("x"), None),
            true
        ));
        let (monday, friday) = (with(Some("x"), Some("mon")), with(Some("y"), Some("fri")));
        assert!(check(
            monday.clone(),
            5,
            with(Some("y"), Some("mon")),
            false
        ));
        assert!(!check(monday.clone(), 5, friday.clone(), false));
        assert!(check(monday.clone(), 5, friday, true));
        assert!(!check(monday, 5, with(None, None), false));
    }
}
