//! Downloads that a browser has passed on and that the user has not decided about yet.
//!
//! They stay here, with their cookies, and the small window only gets to see a number, an
//! address and a name.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nexload_engine::{Engine, FileInfo};
use nexload_ipc::{Address, Link};
use serde::Serialize;

use crate::error::{UiError, UiResult};

pub type HandoffId = u64;
type Headers = Vec<(String, String)>;

#[derive(Debug, Default)]
pub struct Handoffs {
    last: AtomicU64,
    waiting: Mutex<VecDeque<Arc<Handoff>>>,
}

#[derive(Debug)]
pub struct Handoff {
    pub id: HandoffId,
    link: Link,
    found: Mutex<Option<Found>>,
    /// A window has asked the user about it.
    shown: AtomicBool,
}

/// The address that works outside of the browser too.
#[derive(Debug, Clone)]
pub struct Found {
    pub url: String,
    pub headers: Headers,
    /// `None` if the server was not reached.
    pub file: Option<FileInfo>,
    /// The best name for the file, if the browser or the server knew one.
    pub name: Option<String>,
}

/// What the small window may know.
#[derive(Debug, Clone, Serialize)]
pub struct HandoffView {
    id: HandoffId,
    url: String,
    name: Option<String>,
    size: Option<u64>,
    /// How many more there are.
    more: usize,
}

impl Handoffs {
    pub fn create(&self, link: Link) -> Arc<Handoff> {
        Arc::new(Handoff {
            id: self.last.fetch_add(1, Ordering::Relaxed) + 1,
            link,
            found: Mutex::default(),
            shown: AtomicBool::new(false),
        })
    }

    /// Lines up for the user's decision.
    pub fn push(&self, handoff: Arc<Handoff>) {
        lock(&self.waiting).push_back(handoff);
    }

    pub fn get(&self, id: HandoffId) -> UiResult<Arc<Handoff>> {
        let waiting = lock(&self.waiting);
        let found = waiting.iter().find(|h| h.id == id).cloned();
        found.ok_or_else(|| UiError::internal("this link from the browser is gone"))
    }

    /// The one to ask the user about now.
    pub fn show_first(&self) -> Option<HandoffView> {
        let waiting = lock(&self.waiting);
        let first = waiting.front()?;
        first.shown.store(true, Ordering::Relaxed);
        Some(HandoffView {
            id: first.id,
            url: first.link.addresses.first()?.url.clone(),
            name: first.link.file.name.clone(),
            size: first.link.file.size,
            more: waiting.len() - 1,
        })
    }

    /// Forgets one after the user has decided. Returns whether there are more.
    pub fn finish(&self, id: HandoffId) -> bool {
        let mut waiting = lock(&self.waiting);
        waiting.retain(|h| h.id != id);
        !waiting.is_empty()
    }

    /// The window is gone, and with it the one that it showed. Returns whether there are
    /// more.
    pub fn window_closed(&self) -> bool {
        let mut waiting = lock(&self.waiting);
        waiting.retain(|h| !h.shown.load(Ordering::Relaxed));
        !waiting.is_empty()
    }
}

impl Handoff {
    /// The page with the link.
    pub fn page(&self) -> Option<&str> {
        self.link.page.as_deref()
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    /// Looks for the address to download from.
    ///
    /// What the user clicked is better than where it led: such a link usually still works
    /// tomorrow, while the last address often expires soon. But some can be used only once,
    /// which the browser has done.
    pub async fn find(&self, engine: &Engine) -> UiResult<Found> {
        if let Some(found) = lock(&self.found).clone() {
            return Ok(found);
        }
        let mut failure = UiError::new(
            "browser_only",
            "the server sends something else than it sent to the browser",
        );
        for address in &self.link.addresses {
            let headers = headers(&self.link, address);
            match engine.probe(&address.url, &headers).await {
                Ok(file) if is_expected(&self.link, &file) => {
                    let name = self.link.file.name.as_deref();
                    let found = Found {
                        name: Some(best_name(name, &file.file_name)),
                        url: address.url.clone(),
                        headers,
                        file: Some(file),
                    };
                    *lock(&self.found) = Some(found.clone());
                    return Ok(found);
                }
                Ok(_) => tracing::info!("the server gives something else than to the browser"),
                Err(error) => {
                    tracing::info!(%error, "an address from the browser does not work");
                    failure = error.into();
                }
            }
        }
        Err(failure)
    }

    /// What [`find`](Self::find) found, or the last address if it found nothing. The user
    /// may want to try anyway.
    pub fn source(&self) -> Found {
        lock(&self.found).clone().unwrap_or_else(|| {
            let address = self.link.addresses.last().expect("checked on arrival");
            Found {
                url: address.url.clone(),
                headers: headers(&self.link, address),
                file: None,
                name: self.link.file.name.clone(),
            }
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the browser would have sent along with a request for this address.
pub fn headers(link: &Link, address: &Address) -> Headers {
    [
        ("Cookie", &address.cookies),
        ("Authorization", &address.authorization),
        ("Referer", &link.referrer),
        ("User-Agent", &link.user_agent),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name.to_owned(), value.clone()?)))
    .collect()
}

/// Servers answer with a page instead of the file if they do not recognize the user.
fn is_expected(link: &Link, file: &FileInfo) -> bool {
    if let (Some(expected), Some(size)) = (link.file.size, file.total) {
        return expected == size;
    }
    let is_page = file
        .content_type
        .as_ref()
        .is_some_and(|t| t.starts_with("text/html"));
    let wants_page = link.file.name.as_ref().is_none_or(|name| {
        let name = name.to_ascii_lowercase();
        name.ends_with(".html") || name.ends_with(".htm")
    });
    wants_page || !is_page
}

/// Browsers know names that the server does not, from the page or from an earlier request.
/// But they also replace characters, or add a number because there is such a file already.
fn best_name(browser: Option<&str>, server: &str) -> String {
    match browser {
        Some(name) if !is_same_name(name, server) => name.to_owned(),
        _ => server.to_owned(),
    }
}

/// Whether two names differ only in what programs change on their own.
pub fn is_same_name(a: &str, b: &str) -> bool {
    essence(a) == essence(b)
}

fn essence(name: &str) -> String {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let numbered = stem
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('('))
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let stem = numbered.map_or(stem, |(stem, _)| stem);
    let letters = |text: &str| -> String {
        let kept = text.chars().filter(|c| c.is_alphanumeric());
        kept.flat_map(char::to_lowercase).collect()
    };
    format!("{}.{}", letters(stem), letters(extension))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexload_ipc::FileHint;

    fn link(name: Option<&str>, size: Option<u64>) -> Link {
        let address = |url: &str| Address {
            url: url.into(),
            cookies: Some(format!("at={url}")),
            authorization: None,
        };
        Link {
            addresses: vec![address("http://a/"), address("http://b/")],
            page: Some("http://page/".into()),
            referrer: Some("http://ref/".into()),
            user_agent: None,
            file: FileHint {
                name: name.map(Into::into),
                size,
            },
        }
    }

    #[test]
    fn the_better_name_wins() {
        for (browser, server, best) in [
            (None, "a.zip", "a.zip"),
            (Some("a (1).zip"), "a.zip", "a.zip"),
            (Some("a(12).zip"), "a.zip", "a.zip"),
            (Some("a_b.zip"), "a b.zip", "a b.zip"),
            (Some("Report.pdf"), "get.php", "Report.pdf"),
            (Some("فیلم ۱.mp4"), "video.mp4", "فیلم ۱.mp4"),
            (Some("a (b).zip"), "a.zip", "a (b).zip"),
        ] {
            assert_eq!(best_name(browser, server), best);
        }
    }

    #[test]
    fn pages_are_not_files() {
        let file = |total, content_type: &str| FileInfo {
            url: "http://a/".into(),
            file_name: "a".into(),
            total,
            resumable: true,
            content_type: Some(content_type.into()),
        };
        let page = file(None, "text/html; charset=utf-8");
        assert!(!is_expected(&link(Some("a.zip"), None), &page));
        assert!(is_expected(&link(Some("a.HTML"), None), &page));
        let zip = link(Some("a.zip"), Some(5));
        assert!(is_expected(&zip, &file(Some(5), "text/html")));
        assert!(!is_expected(&zip, &file(Some(6), "application/zip")));
        assert!(is_expected(&zip, &file(None, "application/zip")));
    }

    #[test]
    fn every_address_keeps_its_own_cookies() {
        let link = link(None, None);
        let sent = headers(&link, &link.addresses[1]);
        let expected = [("Cookie", "at=http://b/"), ("Referer", "http://ref/")];
        assert_eq!(sent, expected.map(|(n, v)| (n.to_owned(), v.to_owned())));
    }

    #[test]
    fn one_after_the_other() {
        let handoffs = Handoffs::default();
        assert!(handoffs.show_first().is_none());
        for _ in 0..3 {
            handoffs.push(handoffs.create(link(None, None)));
        }
        let first = handoffs.show_first().unwrap();
        assert_eq!((first.id, first.more), (1, 2));
        assert!(handoffs.finish(1));
        assert!(handoffs.get(1).is_err() && handoffs.get(2).is_ok());
        assert_eq!(handoffs.show_first().unwrap().id, 2);
        assert!(handoffs.window_closed(), "the third was never shown");
        assert_eq!(handoffs.show_first().unwrap().id, 3);
        assert!(!handoffs.window_closed());
    }
}
