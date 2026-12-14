//! Translations for what the system shows: tray menu, notifications, error boxes.
//!
//! The files in `app/locales` are shared with the user interface.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// Follows Windows.
    #[default]
    System,
    En,
    Fa,
}

type Texts = HashMap<String, String>;

fn load(json: &str) -> Texts {
    serde_json::from_str(json).expect("the locale files are valid, which a test checks")
}

static ENGLISH: LazyLock<Texts> = LazyLock::new(|| load(include_str!("../../locales/en.json")));
static PERSIAN: LazyLock<Texts> = LazyLock::new(|| load(include_str!("../../locales/fa.json")));

impl Language {
    /// The language to show: never `System`.
    pub fn resolve(self) -> Self {
        match self {
            Self::System if crate::native::system_is_persian() => Self::Fa,
            Self::System => Self::En,
            chosen => chosen,
        }
    }

    pub fn text(self, key: &str) -> String {
        let texts = match self.resolve() {
            Self::Fa => &PERSIAN,
            _ => &ENGLISH,
        };
        texts.get(key).cloned().unwrap_or_else(|| {
            tracing::error!(key, "missing translation");
            key.to_owned()
        })
    }

    /// Like `text`, replacing `{name}` in the translation.
    pub fn format(self, key: &str, name: &str, value: &str) -> String {
        self.text(key).replace(&format!("{{{name}}}"), value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split('{')
            .skip(1)
            .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
            .collect()
    }

    #[test]
    fn both_languages_say_the_same_things() {
        let keys = |texts: &Texts| texts.keys().cloned().collect::<BTreeSet<_>>();
        assert_eq!(keys(&ENGLISH), keys(&PERSIAN));
        for (key, text) in ENGLISH.iter() {
            assert!(!PERSIAN[key].trim().is_empty(), "{key}");
            assert_eq!(placeholders(text), placeholders(&PERSIAN[key]), "{key}");
        }
    }

    #[test]
    fn formatting_replaces_names() {
        let text = Language::En.format("tray.speed", "speed", "5 MB/s");
        assert!(text.contains("5 MB/s"), "{text}");
    }
}
