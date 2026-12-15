//! What the browser extension, the native host and the app say to each other.
//!
//! The extension sends a [`Request`] as JSON to the native host over its standard input.
//! The host checks it and passes it on to the app through a named pipe. The [`Reply`] comes
//! back the same way. Both legs use the framing that browsers prescribe, see [`frame`].
//!
//! The TypeScript side of these types is in `extension/src/messages.ts`.

pub mod frame;
#[cfg(windows)]
pub mod pipe;

use serde::{Deserialize, Serialize};

/// Raised when old and new programs no longer understand each other.
pub const VERSION: u32 = 1;

/// The name under which browsers know the native host.
pub const HOST_NAME: &str = "app.nexload.host";

/// Extensions for Chrome and its relatives that may talk to us. The first one is fixed by the
/// `key` in the extension's manifest and is for loading it by hand. Stores assign their own
/// IDs, which belong here as soon as they are known: testers of the stores need them.
pub const CHROMIUM_EXTENSIONS: &[&str] = &["amfcefnlgleeahjnlidoebhhdmhnaala"];
pub const FIREFOX_EXTENSIONS: &[&str] = &["extension@nexload.app"];

/// Environment variable that names another folder for all data, for tests and for running a
/// second copy, which then also has a pipe of its own.
pub const DATA_DIR: &str = "NEXLOAD_DATA_DIR";

/// Starts the app without a window.
pub const HIDDEN: &str = "--hidden";

/// Largest message from an extension.
pub const LARGEST: usize = 16 << 20;
/// Most links in one message.
pub const MOST_LINKS: usize = 1000;
const LONGEST_URL: usize = 64 << 10;
const LONGEST_HEADER: usize = 64 << 10;
const LONGEST_NAME: usize = 1000;
/// Most files in one [`MediaPage`].
const MOST_MEDIA: usize = 50;

/// The extension cannot tell all browsers apart, so the native host corrects what it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Browser {
    Chrome,
    Edge,
    Firefox,
    Brave,
    Opera,
    Vivaldi,
}

impl Browser {
    pub const ALL: [Self; 6] = [
        Self::Chrome,
        Self::Edge,
        Self::Firefox,
        Self::Brave,
        Self::Opera,
        Self::Vivaldi,
    ];

    /// The name of its program.
    pub fn program(self) -> &'static str {
        match self {
            Self::Chrome => "chrome.exe",
            Self::Edge => "msedge.exe",
            Self::Firefox => "firefox.exe",
            Self::Brave => "brave.exe",
            Self::Opera => "opera.exe",
            Self::Vivaldi => "vivaldi.exe",
        }
    }

    /// Whether it takes the extension for Chrome.
    pub fn is_chromium(self) -> bool {
        self != Self::Firefox
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub version: u32,
    pub browser: Browser,
    /// Start the app if it is not running.
    #[serde(default)]
    pub wake: bool,
    #[serde(flatten)]
    pub ask: Ask,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Ask {
    /// Only wants the [`Status`].
    Hello { extension: String },
    /// The browser is about to download this. Is it what the app is waiting for?
    Expecting { file: FileHint },
    /// The user wants this, so any problem is worth showing.
    Download { link: Link },
    /// The browser has begun this download, and goes on unless the answer is
    /// [`Answer::Done`].
    TakeOver { link: Link },
    /// Links that the user picked from a page.
    Batch {
        links: Vec<Link>,
        queue: Option<i64>,
    },
    /// The user wants a video from a page and will choose its quality in the app.
    Media { media: MediaPage },
    /// Adds a site to those that the extension leaves alone, or removes it.
    ExcludeSite { site: String, excluded: bool },
    /// Shows the main window.
    Open,
}

/// What a browser knows about a file before downloading it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHint {
    pub name: Option<String>,
    pub size: Option<u64>,
}

/// Something to download, with all that the browser would send along.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    /// What the user clicked first, and where redirects led last, if that is different.
    pub addresses: Vec<Address>,
    /// The page with the link.
    pub page: Option<String>,
    /// What the browser tells the server about that page, which is often less.
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
    #[serde(flatten)]
    pub file: FileHint,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    pub url: String,
    pub cookies: Option<String>,
    pub authorization: Option<String>,
}

/// A page with videos or sound.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaPage {
    /// Missing if the user has chosen one of the files.
    pub page: Option<Address>,
    pub title: Option<String>,
    pub user_agent: Option<String>,
    /// As in the header `Accept-Language`.
    pub languages: Option<String>,
    /// How long the video is that the user means.
    pub seconds: Option<f64>,
    /// What the browser has loaded for the page, the most likely one first.
    pub found: Vec<MediaFile>,
}

/// A file or a playlist.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaFile {
    #[serde(flatten)]
    pub address: Address,
    pub referrer: Option<String>,
    /// As in the header of that name, if the browser sent it.
    pub origin: Option<String>,
    /// Lines of the picture in the browser.
    pub height: Option<u32>,
}

impl std::fmt::Debug for MediaPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MediaPage({} files)", self.found.len())
    }
}

// Written by hand, so that no log ever contains a cookie.
impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Link({} addresses)", self.addresses.len())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub version: u32,
    /// Missing if the app was not reached.
    pub status: Option<Status>,
    #[serde(flatten)]
    pub answer: Answer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "camelCase")]
pub enum Answer {
    Done,
    /// To [`Ask::Batch`]. Links that are in the list already are skipped.
    Added {
        added: usize,
        skipped: usize,
    },
    /// To [`Ask::Expecting`].
    Expected {
        expected: bool,
    },
    /// To [`Ask::TakeOver`]: the file is not to be had outside of the browser.
    Declined,
    Failed {
        reason: Failure,
        /// Technical, in English.
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Failure {
    NotRunning,
    /// The extension is older than the app.
    OldExtension,
    /// The app is older than the extension.
    OldApp,
    Invalid,
    Internal,
}

/// What the extension needs to know about the app. Comes with every reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub app: String,
    /// The code of a language, such as "en".
    pub language: String,
    pub rules: Rules,
    pub queues: Vec<QueueName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueName {
    pub id: i64,
    /// Empty for the main queue.
    pub name: String,
}

/// Which downloads the extension takes from the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rules {
    pub enabled: bool,
    /// Without the dot. `None` means all.
    pub types: Option<Vec<String>>,
    /// Bytes. Files of unknown size count as large enough.
    pub min_size: u64,
    /// Host names, each including its subdomains.
    pub excluded: Vec<String>,
    pub bypass_key: BypassKey,
    /// Show a button next to videos.
    pub video_button: bool,
    /// Groups of file types, for choosing among many links.
    pub categories: Vec<Category>,
}

/// Held while clicking a link, it leaves the download to the browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BypassKey {
    #[default]
    Alt,
    Ctrl,
    Shift,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    /// Missing for those with a translated name.
    pub name: Option<String>,
    pub types: Vec<String>,
}

impl Reply {
    pub fn failed(reason: Failure, message: impl ToString) -> Self {
        Self {
            version: VERSION,
            status: None,
            answer: Answer::Failed {
                reason,
                message: message.to_string(),
            },
        }
    }
}

impl Request {
    /// Reads a message and checks everything in it. Fails with the reply to send.
    pub fn parse(json: &[u8]) -> Result<Self, Box<Reply>> {
        let invalid = |why: String| Box::new(Reply::failed(Failure::Invalid, why));
        // The rest of a message from another version may look different.
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }
        let Versioned { version } =
            serde_json::from_slice(json).map_err(|e| invalid(e.to_string()))?;
        if version != VERSION {
            let reason = match version < VERSION {
                true => Failure::OldExtension,
                false => Failure::OldApp,
            };
            let message = format!("the extension speaks version {version}, the app {VERSION}");
            return Err(Box::new(Reply::failed(reason, message)));
        }
        let request: Self = serde_json::from_slice(json).map_err(|e| invalid(e.to_string()))?;
        request.ask.check().map_err(|e| invalid(e.to_owned()))?;
        Ok(request)
    }
}

impl Ask {
    fn check(&self) -> Result<(), &'static str> {
        match self {
            Self::Hello { extension } if extension.len() > 100 => Err("the version is too long"),
            Self::Hello { .. } | Self::Open => Ok(()),
            Self::Expecting { file } => file.check(),
            Self::Download { link } | Self::TakeOver { link } => link.check(),
            Self::Batch { links, .. } => {
                if links.is_empty() || links.len() > MOST_LINKS {
                    return Err("wrong number of links");
                }
                links.iter().try_for_each(Link::check)
            }
            Self::Media { media } => media.check(),
            Self::ExcludeSite { site, .. } => match is_host(site) {
                true => Ok(()),
                false => Err("not the name of a site"),
            },
        }
    }
}

impl FileHint {
    fn check(&self) -> Result<(), &'static str> {
        match &self.name {
            Some(name) if name.len() > LONGEST_NAME || name.contains(char::is_control) => {
                Err("the file name is not valid")
            }
            _ => Ok(()),
        }
    }
}

impl Link {
    fn check(&self) -> Result<(), &'static str> {
        self.file.check()?;
        if !(1..=2).contains(&self.addresses.len()) {
            return Err("wrong number of addresses");
        }
        let addresses = self.addresses.iter().map(|a| &a.url);
        if !addresses
            .chain(&self.page)
            .chain(&self.referrer)
            .all(|url| is_web_address(url))
        {
            return Err("not a web address");
        }
        let secrets = self.addresses.iter();
        let secrets = secrets.flat_map(|a| [&a.cookies, &a.authorization]);
        check_headers(secrets.chain([&self.user_agent]).flatten())
    }
}

impl MediaPage {
    fn check(&self) -> Result<(), &'static str> {
        if self.page.is_none() && self.found.is_empty() || self.found.len() > MOST_MEDIA {
            return Err("wrong number of files");
        }
        let bad_title = |t: &String| t.len() > LONGEST_NAME || t.contains(char::is_control);
        if self.title.as_ref().is_some_and(bad_title) {
            return Err("the title is not valid");
        }
        let files = self.found.iter();
        let links = files.clone().flat_map(|f| [&f.referrer, &f.origin]);
        let addresses = || files.clone().map(|f| &f.address).chain(&self.page);
        if !addresses()
            .map(|a| &a.url)
            .chain(links.flatten())
            .all(|url| is_web_address(url))
        {
            return Err("not a web address");
        }
        let secrets = addresses().flat_map(|a| [&a.cookies, &a.authorization]);
        check_headers(secrets.chain([&self.user_agent, &self.languages]).flatten())
    }
}

fn check_headers<'a>(mut headers: impl Iterator<Item = &'a String>) -> Result<(), &'static str> {
    match headers.any(|h| h.len() > LONGEST_HEADER || h.contains(char::is_control)) {
        true => Err("a header is not valid"),
        false => Ok(()),
    }
}

/// The app parses addresses properly. This keeps out everything that is none.
fn is_web_address(text: &str) -> bool {
    let scheme = |s: &str| {
        text.get(..s.len())
            .is_some_and(|t| t.eq_ignore_ascii_case(s))
    };
    text.len() <= LONGEST_URL
        && (scheme("http://") || scheme("https://"))
        && !text.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// Whether this is a host name or an IP address, without a port.
pub fn is_host(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 253
        && !text.starts_with('.')
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(json: &str) -> Option<Failure> {
        match Request::parse(json.as_bytes()) {
            Ok(_) => None,
            Err(reply) => match reply.answer {
                Answer::Failed { reason, .. } => Some(reason),
                _ => panic!("not a failure"),
            },
        }
    }

    fn download(link: &str) -> String {
        format!(r#"{{"version":1,"browser":"chrome","ask":"download","link":{link}}}"#)
    }

    #[test]
    fn good_messages_are_understood() {
        let link = r#"{"addresses":[{"url":"https://a.b/c?d","cookies":"x=1; y=سلام"}],
            "page":"https://a.b/","name":"c.zip","size":5,"extra":"ignored"}"#;
        let request = Request::parse(download(link).as_bytes()).unwrap();
        let Ask::Download { link } = &request.ask else {
            panic!("{request:?}")
        };
        assert!(!request.wake && link.file.size == Some(5) && link.user_agent.is_none());
        assert_eq!(link.addresses[0].cookies.as_deref(), Some("x=1; y=سلام"));
        assert!(!format!("{request:?}").contains("x=1"));
        // The host passes on what it has understood.
        let again = serde_json::to_vec(&request).unwrap();
        assert!(Request::parse(&again).is_ok());
        for good in [
            r#"{"version":1,"browser":"firefox","wake":true,"ask":"hello","extension":"1.0"}"#,
            r#"{"version":1,"browser":"edge","ask":"open"}"#,
            r#"{"version":1,"browser":"edge","ask":"expecting","file":{"name":"a","size":null}}"#,
            r#"{"version":1,"browser":"edge","ask":"excludeSite","site":"a.b","excluded":true}"#,
            r#"{"version":1,"browser":"edge","ask":"media","media":{"page":{"url":"https://a/"},
                "title":"فیلم","seconds":1.5,"found":[{"url":"https://b/c.m3u8","height":720}]}}"#,
        ] {
            assert_eq!(problem(good), None, "{good}");
        }
    }

    #[test]
    fn bad_messages_are_refused() {
        use Failure::{Invalid, OldApp, OldExtension};
        let exclude = |site: &str| {
            format!(
                r#"{{"version":1,"browser":"edge","ask":"excludeSite","site":"{site}","excluded":true}}"#
            )
        };
        for (json, reason) in [
            ("", Invalid),
            ("[]", Invalid),
            (r#"{"version":0}"#, OldExtension),
            (r#"{"version":2,"ask":"something new"}"#, OldApp),
            (
                r#"{"version":1,"browser":"chrome","ask":"format"}"#,
                Invalid,
            ),
            (r#"{"version":1,"browser":"lynx","ask":"open"}"#, Invalid),
            (&exclude("a/b"), Invalid),
            (&exclude(""), Invalid),
            (
                r#"{"version":1,"browser":"edge","ask":"batch","links":[]}"#,
                Invalid,
            ),
        ] {
            assert_eq!(problem(json), Some(reason), "{json}");
        }
        for media in [
            r#"{"found":[]}"#,
            r#"{"found":[{"url":"blob:https://a/1"}]}"#,
            r#"{"found":[{"url":"https://a/1","referrer":"file:///C:/x"}]}"#,
            r#"{"page":{"url":"https://a/","cookies":"a\r\nHost: b"},"found":[]}"#,
        ] {
            let json = format!(r#"{{"version":1,"browser":"edge","ask":"media","media":{media}}}"#);
            assert_eq!(problem(&json), Some(Invalid), "{media}");
        }
        for link in [
            r#"{"addresses":[]}"#,
            r#"{"addresses":[{"url":"file:///C:/x"}]}"#,
            r#"{"addresses":[{"url":"https://a b"}]}"#,
            r#"{"addresses":[{"url":"https://a"}],"page":"javascript:1"}"#,
            r#"{"addresses":[{"url":"https://a","cookies":"a\r\nHost: b"}]}"#,
            r#"{"addresses":[{"url":"https://a"}],"name":"a\u0000b"}"#,
        ] {
            assert_eq!(problem(&download(link)), Some(Invalid), "{link}");
        }
    }
}
