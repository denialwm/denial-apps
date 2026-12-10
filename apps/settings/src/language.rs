//! The phone's language. Denial's shell and the native apps take it from
//! Denial's settings document, `localization.locale`; the apps Denial
//! starts get it as `LANG`, from Denial's application environment; the
//! system keeps it through systemd's localed, for the next session.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;
use zbus::Connection;

/// Maximum number of suggestion languages active at once (matches `deniald`).
pub const MAX_PREDICTION_LANGUAGES: usize = 8;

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
}
