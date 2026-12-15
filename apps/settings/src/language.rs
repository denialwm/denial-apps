//! The phone's language. Denial's shell and the native apps take it from
//! Denial's settings document, `localization.locale`; the apps Denial
//! starts get it as `LANG`, from Denial's application environment; the
//! system keeps it through systemd's localed, for the next session.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;
use zbus::Connection;

use crate::denial::{KeyboardLayout, KeyboardSettings};

/// Maximum number of suggestion languages active at once (matches `deniald`).
pub const MAX_PREDICTION_LANGUAGES: usize = 8;

/// An XKB layout choice offered in Settings -> Language and keyboard.
/// Matches the arrangements Denial's on-screen keyboard draws in
/// `osk_layouts.dart`.
#[derive(Clone, Copy)]
pub struct KeyboardLayoutChoice {
    pub layout: &'static str,
    pub variant: &'static str,
    pub name: &'static str,
    pub detail: &'static str,
}

pub const KEYBOARD_LAYOUTS: &[KeyboardLayoutChoice] = &[
    KeyboardLayoutChoice {
        layout: "us",
        variant: "",
        name: "English (US)",
        detail: "QWERTY (us)",
    },
    KeyboardLayoutChoice {
        layout: "gb",
        variant: "",
        name: "English (UK)",
        detail: "QWERTY (gb)",
    },
    KeyboardLayoutChoice {
        layout: "us",
        variant: "dvorak",
        name: "English (US, Dvorak)",
        detail: "Dvorak (us:dvorak)",
    },
    KeyboardLayoutChoice {
        layout: "us",
        variant: "colemak",
        name: "English (US, Colemak)",
        detail: "Colemak (us:colemak)",
    },
    KeyboardLayoutChoice {
        layout: "it",
        variant: "",
        name: "Italiano",
        detail: "QWERTY (it)",
    },
    KeyboardLayoutChoice {
        layout: "de",
        variant: "",
        name: "Deutsch",
        detail: "QWERTZ (de)",
    },
    KeyboardLayoutChoice {
        layout: "fr",
        variant: "",
        name: "Français",
        detail: "AZERTY (fr)",
    },
    KeyboardLayoutChoice {
        layout: "es",
        variant: "",
        name: "Español",
        detail: "QWERTY (es)",
    },
    KeyboardLayoutChoice {
        layout: "pt",
        variant: "",
        name: "Português",
        detail: "QWERTY (pt)",
    },
    KeyboardLayoutChoice {
        layout: "br",
        variant: "",
        name: "Português (Brasil)",
        detail: "QWERTY (br)",
    },
    KeyboardLayoutChoice {
        layout: "nl",
        variant: "",
        name: "Nederlands",
        detail: "QWERTY (nl)",
    },
    KeyboardLayoutChoice {
        layout: "ch",
        variant: "",
        name: "Deutsch (Schweiz)",
        detail: "QWERTZ (ch)",
    },
    KeyboardLayoutChoice {
        layout: "ch",
        variant: "fr",
        name: "Français (Suisse)",
        detail: "QWERTZ (ch:fr)",
    },
    KeyboardLayoutChoice {
        layout: "se",
        variant: "",
        name: "Svenska",
        detail: "QWERTY (se)",
    },
    KeyboardLayoutChoice {
        layout: "fi",
        variant: "",
        name: "Suomi",
        detail: "QWERTY (fi)",
    },
    KeyboardLayoutChoice {
        layout: "no",
        variant: "",
        name: "Norsk",
        detail: "QWERTY (no)",
    },
    KeyboardLayoutChoice {
        layout: "dk",
        variant: "",
        name: "Dansk",
        detail: "QWERTY (dk)",
    },
    KeyboardLayoutChoice {
        layout: "is",
        variant: "",
        name: "Íslenska",
        detail: "QWERTY (is)",
    },
    KeyboardLayoutChoice {
        layout: "ee",
        variant: "",
        name: "Eesti",
        detail: "QWERTY (ee)",
    },
    KeyboardLayoutChoice {
        layout: "pl",
        variant: "",
        name: "Polski",
        detail: "QWERTY (pl)",
    },
    KeyboardLayoutChoice {
        layout: "ro",
        variant: "",
        name: "Română",
        detail: "QWERTY (ro)",
    },
    KeyboardLayoutChoice {
        layout: "lt",
        variant: "",
        name: "Lietuvių",
        detail: "QWERTY (lt)",
    },
    KeyboardLayoutChoice {
        layout: "lv",
        variant: "",
        name: "Latviešu",
        detail: "QWERTY (lv)",
    },
    KeyboardLayoutChoice {
        layout: "cz",
        variant: "",
        name: "Čeština",
        detail: "QWERTZ (cz)",
    },
    KeyboardLayoutChoice {
        layout: "cz",
        variant: "qwerty",
        name: "Čeština (QWERTY)",
        detail: "QWERTY (cz:qwerty)",
    },
    KeyboardLayoutChoice {
        layout: "sk",
        variant: "",
        name: "Slovenčina",
        detail: "QWERTZ (sk)",
    },
    KeyboardLayoutChoice {
        layout: "sk",
        variant: "qwerty",
        name: "Slovenčina (QWERTY)",
        detail: "QWERTY (sk:qwerty)",
    },
    KeyboardLayoutChoice {
        layout: "hu",
        variant: "",
        name: "Magyar",
        detail: "QWERTZ (hu)",
    },
    KeyboardLayoutChoice {
        layout: "hr",
        variant: "",
        name: "Hrvatski",
        detail: "QWERTZ (hr)",
    },
    KeyboardLayoutChoice {
        layout: "si",
        variant: "",
        name: "Slovenščina",
        detail: "QWERTZ (si)",
    },
    KeyboardLayoutChoice {
        layout: "rs",
        variant: "",
        name: "Српски",
        detail: "Cyrillic (rs)",
    },
    KeyboardLayoutChoice {
        layout: "rs",
        variant: "latin",
        name: "Srpski (Latin)",
        detail: "QWERTZ (rs:latin)",
    },
    KeyboardLayoutChoice {
        layout: "tr",
        variant: "",
        name: "Türkçe",
        detail: "QWERTY (tr)",
    },
    KeyboardLayoutChoice {
        layout: "tr",
        variant: "f",
        name: "Türkçe (F)",
        detail: "F-keyboard (tr:f)",
    },
    KeyboardLayoutChoice {
        layout: "ru",
        variant: "",
        name: "Русский",
        detail: "ЙЦУКЕН (ru)",
    },
    KeyboardLayoutChoice {
        layout: "ua",
        variant: "",
        name: "Українська",
        detail: "ЙЦУКЕН (ua)",
    },
    KeyboardLayoutChoice {
        layout: "by",
        variant: "",
        name: "Беларуская",
        detail: "ЙЦУКЕН (by)",
    },
    KeyboardLayoutChoice {
        layout: "bg",
        variant: "",
        name: "Български",
        detail: "BDS (bg)",
    },
    KeyboardLayoutChoice {
        layout: "gr",
        variant: "",
        name: "Ελληνικά",
        detail: "Greek (gr)",
    },
    KeyboardLayoutChoice {
        layout: "il",
        variant: "",
        name: "עברית",
        detail: "Hebrew (il)",
    },
    KeyboardLayoutChoice {
        layout: "ara",
        variant: "",
        name: "العربية",
        detail: "Arabic (ara)",
    },
];

/// Display name for an XKB `(layout, variant)` pair.
pub fn keyboard_layout_name(layout: &str, variant: &str) -> String {
    if let Some(choice) = KEYBOARD_LAYOUTS
        .iter()
        .find(|choice| choice.layout == layout && choice.variant == variant)
    {
        return choice.name.to_owned();
    }
    if variant.is_empty() {
        layout.to_owned()
    } else {
        format!("{layout}:{variant}")
    }
}

/// Whether `choice` matches the user's search query.
pub fn keyboard_layout_matches(choice: &KeyboardLayoutChoice, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {}",
        choice.name, choice.detail, choice.layout, choice.variant
    )
    .to_lowercase();
    query.split_whitespace().all(|term| haystack.contains(term))
}

/// Reads the first configured XKB `(layout, variant)` from `keyboard.layouts`,
/// defaulting to US QWERTY.
pub fn active_keyboard_layout(layouts: Option<&Value>) -> (String, String) {
    let Some(first) = layouts
        .and_then(Value::as_array)
        .and_then(|list| list.first())
    else {
        return ("us".to_owned(), String::new());
    };
    let layout = first
        .get("layout")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("us")
        .to_owned();
    let variant = first
        .get("variant")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    (layout, variant)
}

/// Sets `(layout, variant)` as the active layout (index 0) while preserving any
/// secondary physical layouts configured on desktop.
pub fn apply_keyboard_layout_choice(current: &mut KeyboardSettings, layout: &str, variant: &str) {
    if let Some(pos) = current
        .layouts
        .iter()
        .position(|entry| entry.layout == layout && entry.variant == variant)
    {
        let chosen = current.layouts.remove(pos);
        current.layouts.insert(0, chosen);
        return;
    }
    let chosen = KeyboardLayout {
        layout: layout.to_owned(),
        variant: variant.to_owned(),
        display_name: String::new(),
    };
    if current.layouts.is_empty() {
        current.layouts.push(chosen);
    } else {
        current.layouts[0] = chosen;
    }
}

const DICTIONARY_DIRECTORY: &str = "denial/dictionaries";
const DICTIONARY_SUFFIX: &str = ".words.gz";
const ENGLISH: &str = "en";

/// The languages in the order the Language row offers them, each named in
/// itself there.
pub struct Language {
    /// The word Denial keeps it as.
    pub denial: &'static str,
    pub locale: &'static str,
}

pub const LANGUAGES: [Language; 2] = [
    Language {
        denial: "english",
        locale: "en_US.UTF-8",
    },
    Language {
        denial: "simplifiedChinese",
        locale: "zh_CN.UTF-8",
    },
];

/// Native display name for a suggestion dictionary language code.
pub fn prediction_language_name(code: &str) -> &str {
    match code {
        "en" => "English",
        "de" => "Deutsch",
        "es" => "Español",
        "fr" => "Français",
        "it" => "Italiano",
        "nl" => "Nederlands",
        "pt" => "Português",
        "ca" => "Català",
        "cs" => "Čeština",
        "da" => "Dansk",
        "fi" => "Suomi",
        "hr" => "Hrvatski",
        "hu" => "Magyar",
        "nb" | "no" => "Norsk",
        "pl" => "Polski",
        "ro" => "Română",
        "sk" => "Slovenčina",
        "sl" => "Slovenščina",
        "sv" => "Svenska",
        "tr" => "Türkçe",
        _ => code,
    }
}

/// Suggestion languages available on this machine, English first (built into
/// Denial) followed by installed dictionaries sorted by display name.
pub fn prediction_languages() -> Vec<String> {
    let mut found = BTreeSet::new();
    found.insert(ENGLISH.to_owned());
    for dir in dictionary_directories() {
        scan_dictionary_dir(&dir, &mut found);
    }
    order_prediction_languages(found)
}

/// Enabled suggestion languages parsed from `osk.predictionLanguages`,
/// defaulting to English when the setting is absent.
pub fn selected_prediction_languages(value: Option<&Value>) -> Vec<String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return vec![ENGLISH.to_owned()];
    };
    let mut languages = Vec::new();
    for item in items {
        let Some(raw) = item.as_str() else {
            continue;
        };
        let code = raw.to_ascii_lowercase();
        if is_language_code(&code) && !languages.contains(&code) {
            languages.push(code);
            if languages.len() >= MAX_PREDICTION_LANGUAGES {
                break;
            }
        }
    }
    languages
}

fn order_prediction_languages(mut found: BTreeSet<String>) -> Vec<String> {
    let mut ordered = Vec::with_capacity(found.len());
    if found.remove(ENGLISH) {
        ordered.push(ENGLISH.to_owned());
    }
    let mut rest: Vec<String> = found.into_iter().collect();
    rest.sort_by(|a, b| {
        prediction_language_name(a)
            .cmp(prediction_language_name(b))
            .then_with(|| a.cmp(b))
    });
    ordered.extend(rest);
    ordered
}

fn dictionary_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(home).join(DICTIONARY_DIRECTORY));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(
            PathBuf::from(home)
                .join(".local/share")
                .join(DICTIONARY_DIRECTORY),
        );
    }
    let data_dirs = std::env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for dir in std::env::split_paths(&data_dirs) {
        if !dir.as_os_str().is_empty() {
            dirs.push(dir.join(DICTIONARY_DIRECTORY));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(share) = exe.parent().and_then(Path::parent).map(|p| p.join("share"))
    {
        dirs.push(share.join(DICTIONARY_DIRECTORY));
    }
    dirs
}

fn scan_dictionary_dir(dir: &Path, found: &mut BTreeSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(DICTIONARY_SUFFIX) else {
            continue;
        };
        let code = stem.to_ascii_lowercase();
        if is_language_code(&code) {
            found.insert(code);
        }
    }
}

fn is_language_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 16
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Sets the system's language. Denial's polkit agent asks for a password
/// where the phone's rules do not allow the change outright.
pub async fn set_system(locale: &str) -> Result<(), String> {
    let bus = Connection::system()
        .await
        .map_err(|error| error.to_string())?;
    bus.call_method(
        Some("org.freedesktop.locale1"),
        "/org/freedesktop/locale1",
        Some("org.freedesktop.locale1"),
        "SetLocale",
        &(vec![format!("LANG={locale}")], true),
    )
    .await
    .map(drop)
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selected_prediction_languages_defaults_and_preserves_empty() {
        assert_eq!(selected_prediction_languages(None), vec!["en"]);
        let empty = json!([]);
        assert!(selected_prediction_languages(Some(&empty)).is_empty());
        let mixed = json!(["IT", "en", "it", "bad/code", "de"]);
        assert_eq!(
            selected_prediction_languages(Some(&mixed)),
            vec!["it", "en", "de"]
        );
    }

    #[test]
    fn order_places_english_first_then_sorted_native_names() {
        let set: BTreeSet<String> = ["pt", "de", "en", "it", "fr", "es", "nl"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(
            order_prediction_languages(set),
            vec!["en", "de", "es", "fr", "it", "nl", "pt"]
        );
    }

    #[test]
    fn apply_keyboard_layout_choice_replaces_active_or_promotes_existing() {
        let mut single = KeyboardSettings::default();
        apply_keyboard_layout_choice(&mut single, "it", "");
        assert_eq!(single.layouts.len(), 1);
        assert_eq!(single.layouts[0].layout, "it");
        assert_eq!(single.layouts[0].variant, "");

        let mut multi = KeyboardSettings {
            layouts: vec![
                KeyboardLayout {
                    layout: "us".into(),
                    variant: String::new(),
                    display_name: String::new(),
                },
                KeyboardLayout {
                    layout: "de".into(),
                    variant: String::new(),
                    display_name: String::new(),
                },
            ],
            ..KeyboardSettings::default()
        };
        apply_keyboard_layout_choice(&mut multi, "de", "");
        assert_eq!(
            multi
                .layouts
                .iter()
                .map(|l| l.layout.as_str())
                .collect::<Vec<_>>(),
            vec!["de", "us"]
        );
        apply_keyboard_layout_choice(&mut multi, "fr", "");
        assert_eq!(
            multi
                .layouts
                .iter()
                .map(|l| l.layout.as_str())
                .collect::<Vec<_>>(),
            vec!["fr", "us"]
        );
    }
}
