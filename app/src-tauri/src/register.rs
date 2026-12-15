//! Tells browsers where our native host is: a key in the registry for each browser, which
//! leads to a small file.
//!
//! The installer calls this through [`ADD`] and [`REMOVE`]. The program also does it at every
//! start, so that a copy without an installer works, and one that was moved.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use nexload_engine::APP_NAME;
use nexload_ipc::{Browser, CHROMIUM_EXTENSIONS, FIREFOX_EXTENSIONS, HOST_NAME};
use serde_json::json;

use crate::native;

/// Arguments of the program for the installer and the uninstaller.
pub const ADD: &str = "--register-browsers";
pub const REMOVE: &str = "--unregister-browsers";

/// Next to our own program.
const HOST: &str = "nexload-native-host.exe";

/// IDs of the extension in the stores. Fill one in when its page is public: from then on, the
/// list of browsers leads there instead of to the folder for loading it by hand.
const CHROME_STORE: Option<&str> = None;
const EDGE_STORE: Option<&str> = None;
const FIREFOX_STORE: Option<&str> = None;

/// Where browsers look for native hosts, and whether they expect the manifest for Chromium.
/// Brave, Opera and Vivaldi look where Chrome does. Some versions have a place of their own.
const PLACES: [(&str, bool); 6] = [
    ("Google\\Chrome", true),
    ("Chromium", true),
    ("Microsoft\\Edge", true),
    ("BraveSoftware\\Brave-Browser", true),
    ("Vivaldi", true),
    ("Mozilla", false),
];

/// All browsers we support, and whether they are installed.
pub fn browsers() -> impl Iterator<Item = (Browser, bool)> {
    let installed = |browser: Browser| native::installed_program(browser.program()).is_some();
    Browser::ALL
        .into_iter()
        .map(move |browser| (browser, installed(browser)))
}

fn key(place: &str) -> String {
    format!("Software\\{place}\\NativeMessagingHosts\\{HOST_NAME}")
}

/// The page of the extension in the browser's store, if it is there.
pub fn store_page(browser: Browser) -> Option<String> {
    let chrome = || CHROME_STORE.map(|id| format!("https://chromewebstore.google.com/detail/{id}"));
    match browser {
        // Edge also takes extensions from Chrome's store.
        Browser::Edge => EDGE_STORE
            .map(|id| format!("https://microsoftedge.microsoft.com/addons/detail/{id}"))
            .or_else(chrome),
        Browser::Firefox => {
            FIREFOX_STORE.map(|id| format!("https://addons.mozilla.org/firefox/addon/{id}/"))
        }
        Browser::Chrome | Browser::Brave | Browser::Opera | Browser::Vivaldi => chrome(),
    }
}

/// Opens that page in the browser that it is for, whichever one is the default.
pub fn open_store(browser: Browser) -> io::Result<()> {
    let missing = |what| io::Error::new(io::ErrorKind::NotFound, what);
    let page = store_page(browser).ok_or_else(|| missing("the extension is not in the store"))?;
    let program = native::installed_program(browser.program())
        .ok_or_else(|| missing("the browser is not installed"))?;
    Command::new(program).arg(page).spawn().map(drop)
}

/// Introduces the native host to all browsers. Those that are not installed yet find it
/// there later.
pub fn add(data_dir: &Path) -> io::Result<()> {
    let host = beside_us(HOST)?;
    if !host.is_file() {
        let why = format!("{} is missing", host.display());
        return Err(io::Error::new(io::ErrorKind::NotFound, why));
    }
    let folder = folder(data_dir);
    std::fs::create_dir_all(&folder)?;
    for (name, chromium) in [("chromium.json", true), ("firefox.json", false)] {
        let file = folder.join(name);
        let content = manifest(&host, chromium);
        // Usually nothing has changed since the last start.
        if std::fs::read(&file).ok().as_deref() != Some(content.as_bytes()) {
            std::fs::write(&file, content)?;
        }
        for (place, _) in PLACES.into_iter().filter(|place| place.1 == chromium) {
            native::set_registry_default(&key(place), &file.to_string_lossy())?;
        }
    }
    Ok(())
}

pub fn remove(data_dir: &Path) -> io::Result<()> {
    for (place, _) in PLACES {
        native::delete_registry_key(&key(place))?;
    }
    match std::fs::remove_dir_all(folder(data_dir)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("native-host")
}

fn manifest(host: &Path, chromium: bool) -> String {
    let mut manifest = json!({
        "name": HOST_NAME,
        "description": format!("Passes downloads to {APP_NAME}"),
        "path": host,
        "type": "stdio",
    });
    if chromium {
        let origins = CHROMIUM_EXTENSIONS.iter();
        let origins: Vec<_> = origins
            .map(|id| format!("chrome-extension://{id}/"))
            .collect();
        manifest["allowed_origins"] = json!(origins);
    } else {
        manifest["allowed_extensions"] = json!(FIREFOX_EXTENSIONS);
    }
    format!("{manifest:#}\n")
}

/// The unpacked extension that comes with the program.
pub fn extension_folder(browser: Browser) -> io::Result<PathBuf> {
    let folder = beside_us("extension")?.join(match browser.is_chromium() {
        true => "chromium",
        false => "firefox",
    });
    match folder.join("manifest.json").is_file() {
        true => Ok(folder),
        false => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("there is no extension in {}", folder.display()),
        )),
    }
}

fn beside_us(name: &str) -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_from_stores_may_talk_to_us() {
        let mut ids = [CHROME_STORE, EDGE_STORE].into_iter().flatten();
        assert!(ids.all(|id| CHROMIUM_EXTENSIONS.contains(&id)));
    }

    #[test]
    fn installed_programs_are_found() {
        // Windows brings it along.
        let edge = native::installed_program("MSEDGE.exe").unwrap();
        assert!(edge.is_absolute(), "{}", edge.display());
        assert_eq!(native::installed_program("no such browser.exe"), None);
    }

    #[test]
    fn manifests_allow_only_our_extensions() {
        let host = Path::new("C:\\a folder\\host.exe");
        let read = |chromium| -> serde_json::Value {
            serde_json::from_str(&manifest(host, chromium)).unwrap()
        };
        let chromium = read(true);
        assert_eq!(chromium["path"], "C:\\a folder\\host.exe");
        let origins = chromium["allowed_origins"].as_array().unwrap();
        assert_eq!(origins.len(), CHROMIUM_EXTENSIONS.len());
        assert!(origins[0].as_str().unwrap().ends_with('/'));
        assert!(chromium.get("allowed_extensions").is_none());
        let firefox = read(false);
        assert_eq!(firefox["allowed_extensions"][0], FIREFOX_EXTENSIONS[0]);
        assert!(firefox.get("allowed_origins").is_none());
    }
}
