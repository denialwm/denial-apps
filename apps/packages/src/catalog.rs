//! The apps the repositories hold, from the distribution's AppStream
//! catalog (`archlinux-appstream-data`): their names, summaries,
//! descriptions, keywords and icons, by package. Without the catalog every
//! package still shows, by its name, on a tile of its own.
//!
//! The catalog is a few compressed XML files; what Packages keeps of them
//! is cached as JSON in `~/.cache/denial-packages`, read again only when a
//! file changes.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use denial_look::words::{self, Language};
use flate2::read::GzDecoder;
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

/// Where catalogs are installed: the current folder, then the old one.
const ROOTS: [&str; 2] = ["/usr/share/swcatalog", "/usr/share/app-info"];
/// The icon size taken, in pixels, then the others in order.
const ICON_SIZES: [&str; 3] = ["128x128", "64x64", "48x48"];
/// Bumped when what the cache keeps changes.
const CACHE_VERSION: u32 = 3;
/// Markup inside a description's paragraphs.
const INLINE: [&[u8]; 2] = [b"em", b"code"];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub package: String,
    pub name: String,
    pub summary: String,
    /// Paragraphs, a list item as a paragraph starting with "• ".
    pub description: Vec<String>,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    pub icon: Option<PathBuf>,
    pub homepage: String,
    /// The app's own color for a dark backdrop, as `0xRRGGBB`: its
    /// primary branding color for the dark scheme, else the one it has.
    pub brand: Option<u32>,
}

#[derive(Default)]
pub struct Catalog {
    apps: Vec<App>,
    by_package: HashMap<String, usize>,
}

#[derive(Serialize, Deserialize)]
struct Cache {
    version: u32,
    language: String,
    files: Vec<(PathBuf, u64)>,
    apps: Vec<App>,
}

impl Catalog {
    /// The installed catalog, from the cache while its files are the same.
    pub fn load() -> Catalog {
        let files = catalog_files();
        if files.is_empty() {
            return Catalog::default();
        }
        let language = language_tag();
        let stamps: Vec<(PathBuf, u64)> = files
            .iter()
            .map(|file| (file.clone(), stamp(file)))
            .collect();
        let cache_file = cache_file();
        let cached = cache_file
            .as_ref()
            .and_then(|file| fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice::<Cache>(&bytes).ok())
            .filter(|cache| {
                cache.version == CACHE_VERSION
                    && cache.language == language
                    && cache.files == stamps
            });
        let apps = match cached {
            Some(cache) => cache.apps,
            None => {
                let apps: Vec<App> = files
                    .iter()
                    .flat_map(|file| read_file(file, &language))
                    .collect();
                if let Some(file) = &cache_file {
                    let cache = Cache {
                        version: CACHE_VERSION,
                        language,
                        files: stamps,
                        apps,
                    };
                    if let Some(dir) = file.parent() {
                        let _ = fs::create_dir_all(dir);
                    }
                    if let Ok(bytes) = serde_json::to_vec(&cache) {
                        let new = file.with_extension("new");
                        if fs::write(&new, bytes).is_ok() {
                            let _ = fs::rename(&new, file);
                        }
                    }
                    cache.apps
                } else {
                    apps
                }
            }
        };
        Catalog::from_apps(apps)
    }

    pub(crate) fn from_apps(apps: Vec<App>) -> Catalog {
        let mut by_package = HashMap::new();
        for (ix, app) in apps.iter().enumerate() {
            by_package.entry(app.package.clone()).or_insert(ix);
        }
        Catalog { apps, by_package }
    }

    /// Every app, once each by its package, in the catalog's order.
    pub fn apps(&self) -> impl Iterator<Item = &App> {
        self.apps
            .iter()
            .enumerate()
            .filter(|(ix, app)| self.by_package.get(&app.package) == Some(ix))
            .map(|(_, app)| app)
    }

    /// The app a package is, when it is one.
    pub fn app(&self, package: &str) -> Option<&App> {
        self.by_package.get(package).map(|&ix| &self.apps[ix])
    }

    /// The packages of the apps whose name, keywords or summary hold the
    /// query, best first.
    pub fn search(&self, query: &str) -> Vec<String> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u8, &App)> = self
            .apps
            .iter()
            .filter_map(|app| {
                let name = app.name.to_lowercase();
                let rank = if name == query {
                    0
                } else if name.starts_with(&query) {
                    1
                } else if name.contains(&query) {
                    2
                } else if app
                    .keywords
                    .iter()
                    .any(|k| k.to_lowercase().contains(&query))
                {
                    3
                } else if app.summary.to_lowercase().contains(&query) {
                    4
                } else {
                    return None;
                };
                Some((rank, app))
            })
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        let mut seen = std::collections::HashSet::new();
        hits.into_iter()
            .filter(|(_, app)| seen.insert(app.package.clone()))
            .map(|(_, app)| app.package.clone())
            .collect()
    }
}

fn catalog_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = ROOTS
        .iter()
        .filter_map(|root| fs::read_dir(Path::new(root).join("xml")).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
        .filter(|path| {
            let name = path.to_string_lossy();
            name.ends_with(".xml.gz") || name.ends_with(".xml")
        })
        .collect();
    files.sort();
    files
}

fn stamp(file: &Path) -> u64 {
    fs::metadata(file)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs())
}

fn cache_file() -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(cache.join("denial-packages/catalog.json"))
}

/// The catalog's language tag for the app's language; empty for English,
/// which is untagged.
fn language_tag() -> String {
    match words::language() {
        Language::Chinese => "zh".into(),
        Language::English => String::new(),
    }
}

/// Whether text tagged `lang` is for `wanted`: untagged text is English,
/// and "zh" takes "zh_CN" and "zh-Hans".
fn fits(lang: Option<&str>, wanted: &str) -> bool {
    match lang {
        None => wanted.is_empty(),
        Some(lang) => {
            !wanted.is_empty()
                && (lang == wanted
                    || lang.starts_with(&format!("{wanted}_"))
                    || lang.starts_with(&format!("{wanted}-")))
        }
    }
}

fn read_file(path: &Path, language: &str) -> Vec<App> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let root = path
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new("/"))
        .to_path_buf();
    if path.extension().is_some_and(|extension| extension == "gz") {
        read(BufReader::new(GzDecoder::new(file)), &root, language)
    } else {
        read(BufReader::new(file), &root, language)
    }
}

/// What one component's elements say while it is read.
#[derive(Default)]
struct Reading {
    app: App,
    kind_wanted: bool,
    /// Untagged name and summary, kept when no translation comes.
    english_name: String,
    english_summary: String,
    translated_name: String,
    translated_summary: String,
    paragraphs: Vec<String>,
    translated_paragraphs: Vec<String>,
    cached_icons: Vec<(String, String)>,
    origin: String,
    /// Primary branding colors: for the dark scheme, and any other.
    brand_dark: Option<u32>,
    brand_other: Option<u32>,
}

/// Reads a collection: `desktop-application` and `console-application`
/// components that name their package.
fn read<R: std::io::BufRead>(source: R, root: &Path, language: &str) -> Vec<App> {
    let mut reader = Reader::from_reader(source);
    // Untrimmed: text around an entity or an inline element keeps its
    // spaces; each element's text is trimmed once it ends.
    let mut buf = Vec::new();
    let mut apps = Vec::new();
    let mut origin = String::new();
    let mut component: Option<Reading> = None;
    // The open elements inside the component, with their xml:lang.
    let mut path: Vec<(Vec<u8>, Option<String>)> = Vec::new();
    let mut text = String::new();
    let mut icon_attrs: (String, String) = (String::new(), String::new());
    // A branding color's type and scheme.
    let mut color_attrs: (String, String) = (String::new(), String::new());
    loop {
        buf.clear();
        let event = match reader.read_event_into(&mut buf) {
            Ok(event) => event,
            Err(_) => break,
        };
        match event {
            Event::Eof => break,
            Event::Start(start) => {
                let name = start.name().as_ref().to_vec();
                let lang = attribute(&start, b"xml:lang");
                match name.as_slice() {
                    b"components" => origin = attribute(&start, b"origin").unwrap_or_default(),
                    b"component" => {
                        let kind = attribute(&start, b"type").unwrap_or_default();
                        component = Some(Reading {
                            kind_wanted: kind == "desktop-application"
                                || kind == "desktop"
                                || kind == "console-application",
                            origin: origin.clone(),
                            ..Reading::default()
                        });
                        path.clear();
                        continue;
                    }
                    b"color" => {
                        color_attrs = (
                            attribute(&start, b"type").unwrap_or_default(),
                            attribute(&start, b"scheme_preference").unwrap_or_default(),
                        );
                    }
                    b"icon" => {
                        let kind = attribute(&start, b"type").unwrap_or_default();
                        let size = format!(
                            "{}x{}",
                            attribute(&start, b"width").unwrap_or_default(),
                            attribute(&start, b"height").unwrap_or_default()
                        );
                        icon_attrs = (kind, size);
                    }
                    _ => {}
                }
                // Inline markup in a paragraph stays part of its text.
                if INLINE.contains(&name.as_slice()) {
                    continue;
                }
                if component.is_some() {
                    path.push((name, lang));
                    text.clear();
                }
            }
            Event::Text(chunk) => {
                if let Ok(chunk) = chunk.decode() {
                    text.push_str(&chunk);
                }
            }
            Event::GeneralRef(reference) => {
                if let Ok(Some(c)) = reference.resolve_char_ref() {
                    text.push(c);
                } else if let Ok(name) = reference.decode()
                    && let Some(resolved) = quick_xml::escape::resolve_predefined_entity(&name)
                {
                    text.push_str(resolved);
                }
            }
            Event::CData(data) => {
                if let Ok(data) = data.decode() {
                    text.push_str(&data);
                }
            }
            Event::End(end) => {
                let name = end.name().as_ref().to_vec();
                if INLINE.contains(&name.as_slice()) {
                    continue;
                }
                if name == b"component" {
                    if let Some(reading) = component.take()
                        && let Some(app) = finish(reading, root, language)
                    {
                        apps.push(app);
                    }
                    continue;
                }
                let Some(reading) = component.as_mut() else {
                    continue;
                };
                let Some((_, lang)) = path.pop() else {
                    continue;
                };
                let parent = path.last().map(|(name, _)| name.as_slice());
                // XML wraps long text across indented lines: one space between
                // words, as it reads.
                let value = text.split_whitespace().collect::<Vec<_>>().join(" ");
                text.clear();
                let lang = lang.as_deref();
                match (name.as_slice(), parent) {
                    (b"id", None) => reading.app.id = value,
                    (b"pkgname", None) => reading.app.package = value,
                    (b"name", None) => {
                        if lang.is_none() {
                            reading.english_name = value;
                        } else if fits(lang, language) {
                            reading.translated_name = value;
                        }
                    }
                    (b"summary", None) => {
                        if lang.is_none() {
                            reading.english_summary = value;
                        } else if fits(lang, language) {
                            reading.translated_summary = value;
                        }
                    }
                    (b"p", Some(b"description")) | (b"li", Some(b"ul" | b"ol")) => {
                        let line = if name == b"li" {
                            format!("• {value}")
                        } else {
                            value
                        };
                        // A list item carries its own lang or its list's.
                        let lang = lang
                            .or_else(|| path.iter().rev().find_map(|(_, lang)| lang.as_deref()));
                        if lang.is_none() {
                            reading.paragraphs.push(line);
                        } else if fits(lang, language) {
                            reading.translated_paragraphs.push(line);
                        }
                    }
                    (b"keyword", Some(b"keywords")) if lang.is_none() || fits(lang, language) => {
                        reading.app.keywords.push(value)
                    }
                    (b"category", Some(b"categories")) => reading.app.categories.push(value),
                    (b"icon", None) if icon_attrs.0 == "cached" => {
                        reading.cached_icons.push((icon_attrs.1.clone(), value))
                    }
                    (b"url", None) if reading.app.homepage.is_empty() => {
                        reading.app.homepage = value
                    }
                    (b"color", Some(b"branding")) if color_attrs.0 == "primary" => {
                        let rgb = hex_color(&value);
                        if color_attrs.1 == "dark" {
                            reading.brand_dark = rgb;
                        } else if reading.brand_other.is_none() {
                            reading.brand_other = rgb;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    apps
}

fn finish(reading: Reading, root: &Path, language: &str) -> Option<App> {
    if !reading.kind_wanted || reading.app.package.is_empty() {
        return None;
    }
    let mut app = reading.app;
    app.name = if reading.translated_name.is_empty() {
        reading.english_name
    } else {
        reading.translated_name
    };
    app.summary = if reading.translated_summary.is_empty() {
        reading.english_summary
    } else {
        reading.translated_summary
    };
    app.description = if language.is_empty() || reading.translated_paragraphs.is_empty() {
        reading.paragraphs
    } else {
        reading.translated_paragraphs
    };
    if app.name.is_empty() {
        app.name = app.package.clone();
    }
    app.brand = reading.brand_dark.or(reading.brand_other);
    app.icon = ICON_SIZES.iter().find_map(|size| {
        let (_, file) = reading.cached_icons.iter().find(|(s, _)| s == size)?;
        let path = root
            .join("icons")
            .join(&reading.origin)
            .join(size)
            .join(file);
        path.exists().then_some(path)
    });
    Some(app)
}

/// `#rrggbb` as `0xRRGGBB`.
fn hex_color(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn attribute(start: &quick_xml::events::BytesStart, name: &[u8]) -> Option<String> {
    start
        .try_get_attribute(name)
        .ok()
        .flatten()
        .and_then(|attribute| {
            attribute
                .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, start.decoder())
                .ok()
                .map(|value| value.into_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<components version="0.16" origin="archlinux-arch-extra">
  <component type="desktop-application">
    <id>org.mozilla.firefox</id>
    <name>Firefox</name>
    <name xml:lang="zh_CN">火狐</name>
    <summary>Fast &amp; private web browser</summary>
    <description>
      <p>Browse the <em>whole</em>
         web.</p>
      <p xml:lang="de">Im Netz surfen.</p>
      <ul><li>Tabs</li><li>Add-ons</li></ul>
    </description>
    <pkgname>firefox</pkgname>
    <categories><category>Network</category></categories>
    <keywords><keyword>internet</keyword><keyword xml:lang="de">Netz</keyword></keywords>
    <icon type="stock">firefox</icon>
    <icon type="cached" width="64" height="64">firefox_firefox.png</icon>
    <url type="homepage">https://www.mozilla.org</url>
    <branding>
      <color type="primary" scheme_preference="light">#ff9500</color>
      <color type="primary" scheme_preference="dark">#20123a</color>
    </branding>
  </component>
  <component type="font">
    <id>org.example.font</id>
    <name>A font</name>
    <pkgname>ttf-example</pkgname>
  </component>
  <component type="desktop-application">
    <id>org.example.nopackage</id>
    <name>No package</name>
  </component>
</components>"#;

    #[test]
    fn reads_apps_with_their_package() {
        let apps = read(SAMPLE.as_bytes(), Path::new("/nonexistent"), "");
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(app.package, "firefox");
        assert_eq!(app.name, "Firefox");
        assert_eq!(app.summary, "Fast & private web browser");
        assert_eq!(
            app.description,
            vec!["Browse the whole web.", "• Tabs", "• Add-ons"]
        );
        assert_eq!(app.keywords, vec!["internet"]);
        assert_eq!(app.categories, vec!["Network"]);
        assert_eq!(app.homepage, "https://www.mozilla.org");
        assert_eq!(app.brand, Some(0x20123A));
        // The icon file is not on this machine.
        assert_eq!(app.icon, None);
    }

    #[test]
    fn takes_the_translation_when_there_is_one() {
        let apps = read(SAMPLE.as_bytes(), Path::new("/nonexistent"), "zh");
        assert_eq!(apps[0].name, "火狐");
        // No Chinese summary: the English one stays.
        assert_eq!(apps[0].summary, "Fast & private web browser");
    }

    #[test]
    fn finds_cached_icons() {
        let root = std::env::temp_dir().join(format!("packages-catalog-{}", std::process::id()));
        let dir = root.join("icons/archlinux-arch-extra/64x64");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("firefox_firefox.png"), b"png").unwrap();
        let apps = read(SAMPLE.as_bytes(), &root, "");
        assert_eq!(apps[0].icon, Some(dir.join("firefox_firefox.png")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn search_ranks_names_before_keywords() {
        let app = |package: &str, name: &str, keywords: &[&str]| App {
            package: package.into(),
            name: name.into(),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            ..App::default()
        };
        let catalog = Catalog::from_apps(vec![
            app("chromium", "Chromium", &["browser", "web"]),
            app("firefox", "Firefox", &["browser", "internet"]),
            app("webcord", "WebCord", &[]),
        ]);
        assert_eq!(catalog.search("web"), vec!["webcord", "chromium"]);
        assert_eq!(catalog.search("firefox"), vec!["firefox"]);
        assert_eq!(catalog.search("BROWSER"), vec!["chromium", "firefox"]);
    }
}
