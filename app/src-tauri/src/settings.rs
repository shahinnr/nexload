//! What the user can change, and how it takes effect.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use nexload_engine::platform::{NativePlatform, Platform};
use nexload_engine::{
    DataCap, DnsSetting, Engine, FolderRule, MAX_CONNECTIONS, MeteredRule, NetworkSettings, Proxy,
    ProxySetting,
};
use nexload_ipc::{BypassKey, is_host};
use serde::{Deserialize, Serialize};

use crate::after::After;
use crate::error::{UiError, UiResult};
use crate::text::Language;

/// Name under which the settings are saved.
const NAME: &str = "settings";
/// Marks a value that only this Windows user can read.
const PROTECTED: &str = "protected:";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn for_window(self) -> Option<tauri::Theme> {
        match self {
            Self::System => None,
            Self::Light => Some(tauri::Theme::Light),
            Self::Dark => Some(tauri::Theme::Dark),
        }
    }
}

/// What is behind the texts of a window. Windows 10 has only the first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Background {
    Solid,
    /// A little of the wallpaper.
    #[default]
    Mica,
    /// Everything behind the window, blurred.
    Glass,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    System,
    Direct,
    Manual,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeteredMode {
    #[default]
    Normal,
    Avoid,
    Limit,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cap {
    pub session: Option<u64>,
    pub day: Option<u64>,
    pub month: Option<u64>,
}

/// A kind of file with its own folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    /// Never shown. The page knows translated names for the ids below.
    pub id: String,
    /// Chosen by the user.
    pub name: Option<String>,
    /// Without the dot. The first category with an extension gets the file.
    pub extensions: Vec<String>,
    /// Below the download folder, unless it is a full path.
    pub folder: PathBuf,
}

/// Files of all other types.
pub const OTHER: &str = "other";

fn default_categories() -> Vec<Category> {
    let category = |id: &str, folder: &str, extensions: &str| Category {
        id: id.into(),
        name: None,
        extensions: extensions.split(' ').map(str::to_owned).collect(),
        folder: folder.into(),
    };
    vec![
        category(
            "compressed",
            "Compressed",
            "zip rar 7z tar gz tgz bz2 xz txz zst cab lzh arj",
        ),
        category(
            "documents",
            "Documents",
            "pdf doc docx xls xlsx ppt pptx odt ods odp txt rtf md csv epub mobi azw3 djvu",
        ),
        category(
            "music",
            "Music",
            "mp3 flac wav aac m4a ogg opus wma aiff ape",
        ),
        category(
            "video",
            "Video",
            "mp4 mkv webm avi mov wmv flv m4v mpg mpeg ts 3gp",
        ),
        category(
            "programs",
            "Programs",
            "exe msi msix appx apk iso img dmg deb rpm jar bat ps1",
        ),
        Category {
            id: OTHER.into(),
            name: None,
            extensions: Vec::new(),
            folder: PathBuf::new(),
        },
    ]
}

/// Which downloads the extension takes from browsers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaughtFiles {
    /// All types that belong to a category.
    #[default]
    Categories,
    All,
    /// Those in `types`.
    Types,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BrowserSettings {
    pub capture: bool,
    /// Show the small window first instead of starting at once.
    pub ask: bool,
    pub files: CaughtFiles,
    /// Without the dot.
    pub types: Vec<String>,
    /// Bytes.
    pub min_size: u64,
    /// Sites to leave alone, including their subdomains.
    pub excluded: Vec<String>,
    pub bypass_key: BypassKey,
    /// Show a button next to videos in web pages.
    pub video_button: bool,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            capture: true,
            ask: true,
            files: CaughtFiles::default(),
            types: Vec::new(),
            min_size: 0,
            excluded: Vec::new(),
            bypass_key: BypassKey::default(),
            video_button: true,
        }
    }
}

/// Saved as JSON. Missing values get their default, so that older files keep working.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub language: Language,
    pub theme: Theme,
    /// The name of a colour that the page knows, or one such as "#6750a4".
    pub color: String,
    /// Give the background some of the colour as well.
    pub tint: bool,
    pub background: Background,
    /// How much shines through glass, in percent.
    pub transparency: u8,
    /// The user has been through the introduction, or skipped it.
    pub welcomed: bool,
    /// Look for new versions of the program every day.
    pub check_updates: bool,
    pub download_folder: PathBuf,
    pub close_to_tray: bool,
    /// Continue what was active when the program ended.
    pub resume_on_start: bool,
    pub notify_completed: bool,
    pub notify_failed: bool,
    /// System-wide shortcut that opens the small window for adding a link.
    pub quick_add_hotkey: Option<String>,
    /// `None` finds the best number automatically.
    pub connections: Option<u32>,
    pub max_per_host: u32,
    pub max_total: u32,
    pub proxy_mode: ProxyMode,
    /// May contain a password, so it is encrypted when saved.
    pub proxy_url: String,
    /// "system" or the address of a DNS-over-HTTPS service.
    pub dns: String,
    pub bonding: bool,
    pub mix_vpn: bool,
    pub metered: MeteredMode,
    /// Bytes per second.
    pub metered_limit: u64,
    /// Data caps by network interface.
    pub caps: HashMap<String, Cap>,
    pub limit_speed: bool,
    /// Bytes per second. Kept while the limit is off.
    pub speed_limit: u64,
    pub smart_mode: bool,
    /// The last one is for files that fit no other.
    pub categories: Vec<Category>,
    /// Put each file into the folder of its category.
    pub sort_by_type: bool,
    /// For all downloads that do not say otherwise.
    pub after: After,
    /// Offer to download links that the user copies.
    pub watch_clipboard: bool,
    pub browser: BrowserSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::default(),
            theme: Theme::default(),
            color: "indigo".into(),
            tint: false,
            background: Background::default(),
            transparency: 80,
            welcomed: false,
            check_updates: true,
            download_folder: PathBuf::new(),
            close_to_tray: true,
            resume_on_start: true,
            notify_completed: true,
            notify_failed: true,
            quick_add_hotkey: Some("Ctrl+Shift+D".into()),
            connections: None,
            max_per_host: 16,
            max_total: 64,
            proxy_mode: ProxyMode::default(),
            proxy_url: String::new(),
            dns: "system".into(),
            bonding: false,
            mix_vpn: false,
            metered: MeteredMode::default(),
            metered_limit: 1 << 20,
            caps: HashMap::new(),
            limit_speed: false,
            speed_limit: 5 << 20,
            smart_mode: false,
            categories: default_categories(),
            sort_by_type: true,
            after: After::default(),
            watch_clipboard: false,
            browser: BrowserSettings::default(),
        }
    }
}

impl Settings {
    /// Reads the saved settings. Anything unreadable is reported and replaced by defaults,
    /// because the program must start in any case.
    pub async fn load(engine: &Engine, default_folder: &Path) -> Self {
        let mut settings = match engine.setting(NAME).await {
            Ok(Some(json)) => serde_json::from_str(&json).unwrap_or_else(|error| {
                tracing::error!(%error, "the saved settings are damaged; using defaults");
                Self::default()
            }),
            Ok(None) => Self::default(),
            Err(error) => {
                tracing::error!(%error, "cannot read the settings; using defaults");
                Self::default()
            }
        };
        if settings.download_folder.as_os_str().is_empty() {
            settings.download_folder = default_folder.to_owned();
        }
        settings.proxy_url = reveal(&settings.proxy_url).unwrap_or_else(|error| {
            tracing::error!(%error, "cannot decrypt the saved proxy address");
            settings.proxy_mode = ProxyMode::System;
            String::new()
        });
        settings
    }

    pub async fn save(&self, engine: &Engine) -> UiResult<()> {
        let mut saved = self.clone();
        saved.proxy_url = conceal(&self.proxy_url)
            .map_err(|e| UiError::internal(format!("cannot encrypt the proxy address: {e}")))?;
        let json = serde_json::to_string(&saved).map_err(UiError::internal)?;
        Ok(engine.save_setting(NAME, json).await?)
    }

    /// Makes the engine follow these settings. Changes nothing if they are invalid.
    pub fn apply(&self, engine: &Engine) -> UiResult<()> {
        if !self.download_folder.is_absolute() {
            return Err(UiError::input("the download folder needs a full path"));
        }
        if self
            .connections
            .is_some_and(|n| !(1..=MAX_CONNECTIONS).contains(&n))
            || !(1..=MAX_CONNECTIONS).contains(&self.max_per_host)
            || self.max_total == 0
        {
            return Err(UiError::input("the number of connections is out of range"));
        }
        self.check_categories()?;
        if !is_color(&self.color) || self.transparency > 100 {
            return Err(UiError::input("not a colour or transparency"));
        }
        if !self.browser.excluded.iter().all(|site| is_host(site)) {
            return Err(UiError::input("not the name of a site"));
        }
        if self.browser.types.iter().any(|t| is_no_type(t)) {
            return Err(UiError::input("not a file type"));
        }
        let proxy = match self.proxy_mode {
            ProxyMode::System => ProxySetting::System,
            ProxyMode::Direct => ProxySetting::Direct,
            ProxyMode::Manual => ProxySetting::Manual(Proxy::parse(self.proxy_url.trim())?),
        };
        let dns = match self.dns.trim() {
            "system" | "" => DnsSetting::System,
            service => DnsSetting::Https(service.to_owned()),
        };
        engine.set_route(proxy, dns)?;
        engine.set_connection_limits(self.max_total, self.max_per_host)?;
        engine.set_global_speed_limit(self.active_limit());
        engine.set_smart_mode(self.smart_mode);
        let rules = self.categories.iter().map(|category| FolderRule {
            extensions: category.extensions.clone(),
            directory: self.folder_of(category),
        });
        engine.set_folder_rules(rules.collect());
        engine.set_network(NetworkSettings {
            bonding: self.bonding,
            mix_vpn: self.mix_vpn,
            metered: match self.metered {
                MeteredMode::Normal => MeteredRule::Normal,
                MeteredMode::Avoid => MeteredRule::Avoid,
                MeteredMode::Limit => MeteredRule::Limit(self.metered_limit.max(1)),
            },
            caps: self
                .caps
                .iter()
                .map(|(id, cap)| {
                    let cap = DataCap {
                        session: cap.session,
                        day: cap.day,
                        month: cap.month,
                    };
                    (id.clone(), cap)
                })
                .collect(),
        });
        Ok(())
    }

    fn check_categories(&self) -> UiResult<()> {
        let wrong = || UiError::input("the categories are not valid");
        let mut ids: Vec<&str> = self.categories.iter().map(|c| c.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != self.categories.len()
            || self.categories.last().is_none_or(|c| c.id != OTHER)
        {
            return Err(wrong());
        }
        for category in &self.categories {
            let nameless = category.name.as_ref().is_some_and(|n| n.trim().is_empty());
            if nameless || category.extensions.iter().any(|e| is_no_type(e)) {
                return Err(wrong());
            }
        }
        Ok(())
    }

    /// The category whose types include this file's. "Other" is not one of them.
    pub fn category_of(&self, file_name: &str) -> Option<&Category> {
        let extension = Path::new(file_name).extension()?.to_str()?;
        self.categories.iter().find(|category| {
            let mut extensions = category.extensions.iter();
            extensions.any(|e| e.eq_ignore_ascii_case(extension))
        })
    }

    pub fn category(&self, id: &str) -> Option<&Category> {
        self.categories.iter().find(|c| c.id == id)
    }

    pub fn folder_of(&self, category: &Category) -> PathBuf {
        if category.folder.as_os_str().is_empty() {
            return self.download_folder.clone();
        }
        self.download_folder.join(&category.folder)
    }

    pub fn active_limit(&self) -> Option<u64> {
        self.limit_speed.then_some(self.speed_limit.max(1))
    }
}

fn is_color(color: &str) -> bool {
    match color.strip_prefix('#') {
        Some(digits) => digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()),
        None => !color.is_empty() && color.bytes().all(|b| b.is_ascii_lowercase()),
    }
}

fn is_no_type(extension: &str) -> bool {
    extension.is_empty() || extension.contains(['.', '/', '\\', ' ']) || extension.len() > 20
}

fn conceal(text: &str) -> std::io::Result<String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let hidden = NativePlatform.protect(text.as_bytes())?;
    Ok(format!("{PROTECTED}{}", BASE64_STANDARD.encode(hidden)))
}

fn reveal(saved: &str) -> Result<String, Box<dyn std::error::Error>> {
    let Some(hidden) = saved.strip_prefix(PROTECTED) else {
        return Ok(saved.to_owned());
    };
    let text = NativePlatform.unprotect(&BASE64_STANDARD.decode(hidden)?)?;
    Ok(String::from_utf8(text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn settings_survive_and_hide_passwords() {
        let dir = std::env::temp_dir().join(format!("nexload-settings-{}", std::process::id()));
        let database = dir.join("test.db");
        let engine = Engine::open(nexload_engine::EngineConfig::new(&database))
            .await
            .unwrap();
        let folder = Path::new("C:\\Downloads");
        let mut settings = Settings::load(&engine, folder).await;
        assert_eq!(settings.download_folder, folder);
        settings.proxy_mode = ProxyMode::Manual;
        settings.proxy_url = "http://me:hunter2@proxy:8080".into();
        settings.theme = Theme::Dark;
        settings.apply(&engine).unwrap();
        settings.save(&engine).await.unwrap();
        let saved = engine.setting(NAME).await.unwrap().unwrap();
        assert!(!saved.contains("hunter2"));
        assert!(settings == Settings::load(&engine, folder).await);

        // A file from an older version, without most of the values.
        let old = "{\"theme\":\"light\"}".to_owned();
        engine.save_setting(NAME, old).await.unwrap();
        let loaded = Settings::load(&engine, folder).await;
        assert!(loaded.theme == Theme::Light && loaded.max_per_host == 16);

        for break_it in [
            |s: &mut Settings| s.proxy_url = "nonsense".into(),
            |s: &mut Settings| s.dns = "http://not-encrypted/".into(),
            |s: &mut Settings| s.max_per_host = 1000,
            |s: &mut Settings| s.download_folder = "relative".into(),
            |s: &mut Settings| s.categories.clear(),
            |s: &mut Settings| s.categories[0].id = s.categories[1].id.clone(),
            |s: &mut Settings| s.categories[0].extensions = vec!["a.b".into()],
            |s: &mut Settings| s.browser.types = vec![".zip".into()],
            |s: &mut Settings| s.browser.excluded = vec!["https://a.b/".into()],
        ] {
            let mut wrong = settings.clone();
            break_it(&mut wrong);
            assert!(wrong.apply(&engine).is_err());
        }
        let video = settings.category_of("A film.MKV").unwrap();
        assert_eq!(video.id, "video");
        assert_eq!(settings.folder_of(video), folder.join("Video"));
        assert!(settings.category_of("page.html").is_none());
        engine.shutdown().await;
        drop(engine);
        let _ = std::fs::remove_dir_all(dir);
    }
}
