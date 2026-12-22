//! The open tabs, and the file they are kept in while the browser is closed.
//! A tab of the last time loads its page when it is first shown.

use std::io;
use std::path::PathBuf;

use gpui::SharedString;
use serde_json::{Value, json};

pub struct Tab {
    /// Positive for those opened here, negative for those a page opened.
    pub id: i64,
    pub url: String,
    pub title: SharedString,
    /// The address as the bar shows it.
    pub host: SharedString,
    pub secure: bool,
    pub can_go_back: bool,
    pub loading: bool,
    /// Firefox has it. One of the last time, or one whose process died,
    /// has only its address.
    pub live: bool,
    /// The tab whose page opened it, to go back to.
    pub opener: Option<i64>,
}

impl Tab {
    pub fn new(id: i64, url: &str) -> Self {
        let mut tab = Self {
            id,
            url: String::new(),
            title: SharedString::default(),
            host: SharedString::default(),
            secure: false,
            can_go_back: false,
            loading: false,
            live: false,
            opener: None,
        };
        tab.go(url.to_owned());
        tab
    }

    /// It is at another address now.
    pub fn go(&mut self, url: String) {
        let (secure, host) = shown_address(&url);
        self.secure = secure;
        self.host = host.into();
        self.url = url;
    }

    /// Its page's title, or where it is until the page has one.
    pub fn name(&self) -> SharedString {
        if self.title.is_empty() {
            self.host.clone()
        } else {
            self.title.clone()
        }
    }
}

/// `$XDG_DATA_HOME/denial-browser`: Firefox's profile and the tabs.
pub fn data_directory() -> io::Result<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .map(|data| data.join("denial-browser"))
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

/// The tabs of the last time, numbered from 1.
pub fn load() -> Vec<Tab> {
    let read = data_directory().and_then(|data| std::fs::read_to_string(data.join("tabs.json")));
    match read {
        Ok(text) => parse(&text),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("browser: the last tabs: {error}");
            }
            Vec::new()
        }
    }
}

fn parse(text: &str) -> Vec<Tab> {
    let saved: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
    saved
        .iter()
        .filter_map(|tab| Some((tab["url"].as_str()?, tab["title"].as_str()?)))
        .zip(1..)
        .map(|((url, title), id)| Tab {
            title: title.to_owned().into(),
            ..Tab::new(id, url)
        })
        .collect()
}

/// What `save` writes of `tabs`.
pub fn saved(tabs: &[Tab]) -> String {
    let tabs: Vec<_> = tabs
        .iter()
        .filter(|tab| !tab.url.is_empty())
        .map(|tab| json!({ "url": tab.url, "title": tab.title.as_ref() }))
        .collect();
    Value::from(tabs).to_string()
}

pub fn save(text: &str) {
    let write = || {
        let data = data_directory()?;
        std::fs::create_dir_all(&data)?;
        let new = data.join("tabs.json.new");
        std::fs::write(&new, text)?;
        std::fs::rename(new, data.join("tabs.json"))
    };
    if let Err(error) = write() {
        eprintln!("browser: keeping the tabs: {error}");
    }
}

/// Whether an address is encrypted, and its host as the bar shows it.
fn shown_address(url: &str) -> (bool, String) {
    let secure = url.starts_with("https://");
    let Some((_, rest)) = url.split_once("://") else {
        return (false, url.to_owned());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // What stands before an @ is no part of where the page is from.
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() {
        return (false, url.to_owned());
    }
    let host = host.strip_prefix("www.").unwrap_or(host);
    (secure, host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_shows_the_host() {
        let shown = shown_address;
        assert_eq!(
            shown("https://www.google.com/search?q=a"),
            (true, "google.com".into())
        );
        assert_eq!(
            shown("http://localhost:8080"),
            (false, "localhost:8080".into())
        );
        assert_eq!(
            shown("https://google.com@evil.example/"),
            (true, "evil.example".into())
        );
        assert_eq!(shown("about:config"), (false, "about:config".into()));
        assert_eq!(shown("two words"), (false, "two words".into()));
    }

    #[test]
    fn tabs_come_back() {
        let mut first = Tab::new(7, "https://www.a.b/c");
        first.title = "A \"b\"".into();
        // One a page opened and never sent anywhere is not kept.
        let tabs = parse(&saved(&[first, Tab::new(-1, ""), Tab::new(9, "http://d/")]));
        assert_eq!(tabs.len(), 2);
        assert_eq!((tabs[0].id, tabs[0].name()), (1, "A \"b\"".into()));
        assert_eq!((tabs[1].id, tabs[1].name()), (2, "d".into()));
        assert!(!tabs[0].live);
        assert!(parse("broken").is_empty());
    }
}
