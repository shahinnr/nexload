//! Translations for what the system shows: tray menu, notifications, error boxes.
//!
//! The files in `app/locales` are shared with the user interface.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

type Texts = HashMap<String, String>;

/// Each language with its code, and the number that Windows has for it (without the country).
macro_rules! languages {
    ($($name:ident $code:literal $windows:literal,)*) => {
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Language {
            /// Follows Windows.
            #[default]
            System,
            $($name,)*
        }

        impl Language {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name,)*];

            /// The language to show: never `System`.
            pub fn resolve(self) -> Self {
                match self {
                    Self::System => match crate::native::system_language() {
                        $($windows => Self::$name,)*
                        _ => Self::En,
                    },
                    chosen => chosen,
                }
            }

            /// The code of the language to show, such as "en".
            pub fn code(self) -> &'static str {
                match self.resolve() {
                    $(Self::$name => $code,)*
                    Self::System => unreachable!("it was resolved"),
                }
            }

            /// Read when they are needed, because nobody uses more than one or two.
            fn texts(self) -> &'static Texts {
                match self.resolve() {
                    $(Self::$name => {
                        static TEXTS: LazyLock<Texts> = LazyLock::new(|| {
                            load(include_str!(concat!("../../locales/", $code, ".json")))
                        });
                        &TEXTS
                    })*
                    Self::System => unreachable!("it was resolved"),
                }
            }
        }
    };
}

languages! {
    En "en" 0x09,
    Fa "fa" 0x29,
    Ar "ar" 0x01,
    De "de" 0x07,
    Es "es" 0x0a,
    Fr "fr" 0x0c,
    Hi "hi" 0x39,
    Pt "pt" 0x16,
    Ru "ru" 0x19,
    Zh "zh" 0x04,
}

fn load(json: &str) -> Texts {
    serde_json::from_str(json).expect("the locale files are valid, which a test checks")
}

impl Language {
    pub fn text(self, key: &str) -> String {
        self.texts().get(key).cloned().unwrap_or_else(|| {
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
    fn all_languages_say_the_same_things() {
        let english = Language::En.texts();
        for language in Language::ALL {
            let texts = language.texts();
            for (key, text) in english {
                let translated = texts.get(key).map_or("", |t| t.trim());
                assert!(!translated.is_empty(), "{language:?} {key}");
                // "One" is also the form for 21 in some languages, so it may have the number.
                if !key.ends_with(".one") {
                    let same = placeholders(text) == placeholders(translated);
                    assert!(same, "{language:?} {key}");
                }
            }
        }
    }

    #[test]
    fn the_page_calls_languages_by_the_same_names() {
        for language in Language::ALL {
            let name = serde_json::to_value(language).unwrap();
            assert_eq!(name, language.code());
        }
    }

    #[test]
    fn formatting_replaces_names() {
        let text = Language::En.format("tray.speed", "speed", "5 MB/s");
        assert!(text.contains("5 MB/s"), "{text}");
    }
}
