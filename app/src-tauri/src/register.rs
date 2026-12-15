//! Tells browsers where our native host is: a key in the registry for each browser, which
//! leads to a small file.
//!
//! The installer calls this through [`ADD`] and [`REMOVE`]. The program also does it at every
//! start, so that a copy without an installer works, and one that was moved.

use std::io;
use std::path::{Path, PathBuf};

use nexload_engine::APP_NAME;
use nexload_ipc::{Browser, CHROMIUM_EXTENSIONS, FIREFOX_EXTENSIONS, HOST_NAME};
use serde_json::json;

use crate::native;

/// Arguments of the program for the installer and the uninstaller.
pub const ADD: &str = "--register-browsers";
pub const REMOVE: &str = "--unregister-browsers";

/// Next to our own program.
const HOST: &str = "nexload-native-host.exe";

const BROWSERS: [Browser; 3] = [Browser::Chrome, Browser::Edge, Browser::Firefox];

/// All browsers we support, and whether they are installed.
pub fn browsers() -> impl Iterator<Item = (Browser, bool)> {
    BROWSERS.into_iter().map(|browser| {
        let program = match browser {
            Browser::Chrome => "chrome.exe",
            Browser::Edge => "msedge.exe",
            Browser::Firefox => "firefox.exe",
        };
        (browser, native::is_installed(program))
    })
}

fn key(browser: Browser) -> String {
    let browser = match browser {
        Browser::Chrome => "Google\\Chrome",
        Browser::Edge => "Microsoft\\Edge",
        Browser::Firefox => "Mozilla",
    };
    format!("Software\\{browser}\\NativeMessagingHosts\\{HOST_NAME}")
}

fn is_chromium(browser: Browser) -> bool {
    browser != Browser::Firefox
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
        let browsers = BROWSERS.into_iter();
        for browser in browsers.filter(|&b| is_chromium(b) == chromium) {
            native::set_registry_default(&key(browser), &file.to_string_lossy())?;
        }
    }
    Ok(())
}

pub fn remove(data_dir: &Path) -> io::Result<()> {
    for browser in BROWSERS {
        native::delete_registry_key(&key(browser))?;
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
    let folder = beside_us("extension")?.join(match is_chromium(browser) {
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
