//! The shortcuts on the home: sites the person chooses. They are kept in a file
//! once something about them is changed; until then they are the ones here,
//! whose icons this program carries.

use std::io;
use std::rc::Rc;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{Image, ImageFormat, SharedString};
use serde_json::{Value, json};

use crate::tabs::{data_directory, site_icon, write};

const FILE: &str = "shortcuts.json";
/// How many there can be: as many as fit on a phone.
pub const MOST: usize = 16;

#[derive(Clone)]
pub struct Site {
    /// Tells it from the others while the browser runs.
    pub key: u64,
    pub name: SharedString,
    pub url: SharedString,
    pub icon: Option<SiteIcon>,
}

#[derive(Clone)]
pub struct SiteIcon {
    pub image: Arc<Image>,
    /// It is a shape of its own, not a whole tile.
    pub inset: bool,
    /// This program has it, so no file needs it.
    carried: bool,
}

impl SiteIcon {
    pub fn new(png: Vec<u8>, inset: bool) -> Self {
        Self {
            image: site_icon(png),
            inset,
            carried: false,
        }
    }
}

impl Site {
    pub fn new(name: &str, url: String) -> Self {
        static KEYS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let host = plain(host(&url));
        Self {
            key: KEYS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            name: if name.is_empty() { host } else { name }.to_owned().into(),
            icon: carried(host),
            url: url.into(),
        }
    }

    /// Whether `at` is this site's host.
    pub fn is_at(&self, at: &str) -> bool {
        plain(host(&self.url)) == plain(at)
    }
}

/// The host of an address, with its port.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or_default()
}

/// A host without what only says that it is a website, or a phone's.
fn plain(host: &str) -> &str {
    let host = host.strip_prefix("m.").unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host)
}

/// The address someone typed, whole, or none if it is none.
pub fn address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let (scheme, rest) = match typed.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_lowercase()), rest),
        None => (None, typed),
    };
    let host = host(rest);
    let name = host.split(':').next().unwrap_or_default();
    let here = name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok();
    if typed.contains(char::is_whitespace) || name.is_empty() || !(here || name.contains('.')) {
        return None;
    }
    let scheme = match scheme.as_deref() {
        Some(scheme @ ("http" | "https")) => scheme,
        Some(_) => return None,
        // What is at home seldom has a certificate.
        None if here => "http",
        None => "https",
    };
    let slash = if host.len() == rest.len() { "/" } else { "" };
    Some(format!("{scheme}://{rest}{slash}"))
}

/// The icon this program carries for a host.
fn carried(host: &str) -> Option<SiteIcon> {
    macro_rules! icons {
        ($($host:literal $file:literal $inset:literal),* $(,)?) => {
            [$((
                $host,
                SiteIcon {
                    image: Arc::new(Image::from_bytes(
                        ImageFormat::PNG,
                        include_bytes!(concat!("../sites/", $file, ".png")).to_vec(),
                    )),
                    inset: $inset,
                    carried: true,
                },
            )),*]
        };
    }
    thread_local! {
        static ICONS: [(&'static str, SiteIcon); 8] = icons![
            "google.com" "google" false,
            "youtube.com" "youtube" false,
            "wikipedia.org" "wikipedia" false,
            "reddit.com" "reddit" true,
            "duckduckgo.com" "duckduckgo" true,
            "amazon.com" "amazon" false,
            "facebook.com" "facebook" true,
            "ebay.com" "ebay" false,
        ];
    }
    ICONS.with(|icons| {
        icons
            .iter()
            .find(|(at, _)| *at == host)
            .map(|(_, icon)| icon.clone())
    })
}

/// The icon of the site at `host`: a shortcut's, or one carried here.
pub fn icon_at(sites: &[Site], host: &str) -> Option<SiteIcon> {
    sites
        .iter()
        .find(|site| site.icon.is_some() && site.is_at(host))
        .and_then(|site| site.icon.clone())
        .or_else(|| carried(plain(host)))
}

fn first() -> Vec<Site> {
    [
        ("Google", "https://www.google.com/"),
        ("YouTube", "https://m.youtube.com/"),
        ("Wikipedia", "https://www.wikipedia.org/"),
        ("Reddit", "https://www.reddit.com/"),
        ("DuckDuckGo", "https://duckduckgo.com/"),
        ("Amazon", "https://www.amazon.com/"),
        ("Facebook", "https://m.facebook.com/"),
        ("eBay", "https://www.ebay.com/"),
    ]
    .map(|(name, url)| Site::new(name, url.into()))
    .into()
}

pub fn load() -> Rc<[Site]> {
    let kept = data_directory().and_then(|data| std::fs::read_to_string(data.join(FILE)));
    let sites = match kept {
        Ok(text) => parse(&text),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("vector5: the shortcuts: {error}");
            }
            None
        }
    };
    sites.unwrap_or_else(first).into()
}

/// Writes them down. `text` is of `saved`.
pub fn save(text: &str) {
    if let Err(error) = write(FILE, text) {
        eprintln!("vector5: keeping the shortcuts: {error}");
    }
}

pub fn saved(sites: &[Site]) -> String {
    let sites: Vec<_> = sites
        .iter()
        .map(|site| {
            let own = site.icon.as_ref().filter(|icon| !icon.carried);
            json!({
                "name": site.name.as_ref(),
                "url": site.url.as_ref(),
                "icon": own.map(|icon| STANDARD.encode(icon.image.bytes())),
                "inset": own.map(|icon| icon.inset),
            })
        })
        .collect();
    Value::from(sites).to_string()
}

fn parse(text: &str) -> Option<Vec<Site>> {
    let kept: Value = serde_json::from_str(text).ok()?;
    let sites = kept.as_array()?.iter().filter_map(|kept| {
        let mut site = Site::new(kept["name"].as_str()?, address(kept["url"].as_str()?)?);
        if let Some(png) = kept["icon"]
            .as_str()
            .and_then(|png| STANDARD.decode(png).ok())
        {
            site.icon = Some(SiteIcon::new(png, kept["inset"] != false));
        }
        Some(site)
    });
    Some(sites.take(MOST).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_has_its_sites_icon() {
        let sites = first();
        let at = |host| {
            sites
                .iter()
                .find(|site| site.is_at(host))
                .map(|site| site.name.to_string())
        };
        assert_eq!(at("google.com").as_deref(), Some("Google"));
        assert_eq!(at("m.youtube.com").as_deref(), Some("YouTube"));
        assert_eq!(at("youtube.com").as_deref(), Some("YouTube"));
        assert_eq!(at("notgoogle.com"), None);
        assert_eq!(at(""), None);
        // Also once the shortcut is gone.
        assert!(icon_at(&[], "www.google.com").is_some());
        assert!(icon_at(&[], "example.org").is_none());
    }

    #[test]
    fn an_address_is_made_whole() {
        let is = |typed| address(typed).unwrap_or_default();
        assert_eq!(is(" claude.com "), "https://claude.com/");
        assert_eq!(is("example.org/a?b"), "https://example.org/a?b");
        assert_eq!(is("HTTP://example.org"), "http://example.org/");
        assert_eq!(is("192.168.1.1:8080"), "http://192.168.1.1:8080/");
        assert_eq!(is("localhost:3000/x"), "http://localhost:3000/x");
        for none in [
            "",
            "claude",
            "red pandas.com",
            "file:///etc",
            "https://",
            "about:config",
        ] {
            assert_eq!(address(none), None, "{none}");
        }
    }

    #[test]
    fn they_come_back_as_they_were() {
        let mut sites = first();
        sites.swap(0, 1);
        let mut own = Site::new("", "https://www.example.org/a".into());
        own.icon = Some(SiteIcon::new(vec![1, 2, 3], false));
        sites.push(own);
        let back = parse(&saved(&sites)).unwrap();
        assert_eq!(back.len(), 9);
        assert_eq!(back[0].name, "YouTube");
        assert!(back[0].icon.as_ref().unwrap().carried);
        assert_eq!(back[8].name, "example.org");
        let icon = back[8].icon.as_ref().unwrap();
        assert_eq!((icon.image.bytes(), icon.inset), (&[1, 2, 3][..], false));
        assert_eq!(parse("[]").unwrap().len(), 0);
        assert!(parse("broken").is_none());
    }
}
