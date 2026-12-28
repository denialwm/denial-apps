//! The open tabs, and the file they are kept in while the browser is closed.
//! A tab of the last time loads its page when it is first shown. An empty
//! tab, which shows the home, is a tab like any other but is not kept.

use std::fs::{DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use denial_look_gpui::say;
use gpui::{Image, ImageFormat, RenderImage, SharedString};
use serde_json::{Value, json};

use crate::engine::{List, Sharing};

/// A screen of ours. On a computer it is a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Settings,
    List(List),
}

#[derive(Clone)]
pub struct Tab {
    /// Positive for those opened here, negative for those a page opened.
    pub id: i64,
    /// Names its preview's file, the next time too.
    pub key: u64,
    /// It shows the home: it is empty, or Back went past its first page.
    pub at_home: bool,
    /// What it has for a home, if not that of an empty tab.
    pub screen: Option<Screen>,
    pub url: String,
    pub title: SharedString,
    /// The address as the bar shows it.
    pub host: SharedString,
    /// What comes after that in the address, if anything.
    pub path: SharedString,
    /// Its site's own icon, once the page said which.
    pub icon: Option<Arc<Image>>,
    pub secure: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub loading: bool,
    /// Nothing of it is kept.
    pub private: bool,
    /// It is an extension's popup, gone for good once closed.
    pub popup: bool,
    /// It is a web app's, and its page is another website's.
    pub outside: bool,
    /// It asks for the pages of a computer.
    pub desktop: bool,
    /// Its page is a bookmark.
    pub starred: bool,
    /// A video of its page is currently playing in Picture-in-Picture.
    pub pip: bool,
    /// Its page currently has an eligible video for Picture-in-Picture.
    pub pip_available: bool,
    /// How large its page is, in percent.
    pub zoom: u16,
    /// That is not the size most websites have.
    pub zoomed: bool,
    /// What it gets of the device.
    pub sharing: Option<Sharing>,
    /// Firefox has it. One of the last time, or one whose process died,
    /// has only its address.
    pub live: bool,
    /// The tab whose page opened it, to go back to.
    pub opener: Option<i64>,
    /// What it showed last, for its card.
    pub preview: Option<Arc<RenderImage>>,
}

/// What a tab looks like in a row of them.
#[derive(Clone, Default)]
pub struct Face {
    pub name: SharedString,
    pub host: SharedString,
    pub icon: Option<Arc<Image>>,
    pub at_home: bool,
    pub screen: Option<Screen>,
    pub private: bool,
    pub loading: bool,
    pub pip: bool,
    pub sharing: Option<Sharing>,
}

/// A site's icon, from the PNG Firefox makes of it.
pub fn site_icon(png: Vec<u8>) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::PNG, png))
}

/// A key no tab has had: the time, or one more where that is taken.
fn new_key() -> u64 {
    static LAST: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_micros() as u64);
    let mut last = LAST.lock().unwrap();
    *last = now.max(*last + 1);
    *last
}

impl Tab {
    pub fn new(id: i64, url: &str) -> Self {
        let mut tab = Self {
            id,
            key: new_key(),
            at_home: url.is_empty(),
            screen: None,
            url: String::new(),
            title: SharedString::default(),
            host: SharedString::default(),
            path: SharedString::default(),
            icon: None,
            secure: false,
            can_go_back: false,
            can_go_forward: false,
            loading: false,
            private: false,
            popup: false,
            outside: false,
            desktop: false,
            starred: false,
            pip: false,
            pip_available: false,
            zoom: 100,
            zoomed: false,
            sharing: None,
            live: false,
            opener: None,
            preview: None,
        };
        tab.go(url.to_owned());
        tab
    }

    /// It is at another address now.
    pub fn go(&mut self, url: String) {
        let (secure, host, path) = shown_address(&url);
        if self.host != host {
            self.icon = None;
        }
        self.secure = secure;
        self.host = host.into();
        self.path = path.into();
        self.url = url;
    }

    pub fn face(&self) -> Face {
        Face {
            name: self.name(),
            host: self.host.clone(),
            icon: self.icon.clone(),
            at_home: self.at_home,
            screen: self.shown_screen(),
            private: self.private,
            loading: self.loading,
            pip: self.pip,
            sharing: self.sharing,
        }
    }

    /// One of ours, with `screen` in it.
    pub fn of_screen(id: i64, screen: Screen) -> Self {
        Self {
            screen: Some(screen),
            ..Self::new(id, "")
        }
    }

    /// The screen of ours it shows now.
    pub fn shown_screen(&self) -> Option<Screen> {
        self.screen.filter(|_| self.at_home)
    }

    /// It shows the home of an empty tab.
    pub fn shows_home(&self) -> bool {
        self.at_home && self.screen.is_none()
    }

    /// Nothing was opened in it yet.
    pub fn is_empty(&self) -> bool {
        self.shows_home() && self.url.is_empty()
    }

    /// Its page's title, or where it is until the page has one.
    pub fn name(&self) -> SharedString {
        if let Some(screen) = self.shown_screen() {
            say(screen.choice().face().0)
        } else if self.at_home && self.private {
            say("Private tab")
        } else if self.at_home {
            say("New tab")
        } else if self.title.is_empty() {
            self.host.clone()
        } else {
            self.title.clone()
        }
    }
}

/// `$XDG_DATA_HOME/vector5`: Firefox's profile and the tabs.
pub fn data_directory() -> io::Result<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .map(|data| data.join("vector5"))
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

/// Takes over what the browser kept before it was called Vector5, the first
/// time it starts under that name.
pub fn adopt_old_data() -> io::Result<()> {
    let data = data_directory()?;
    let old = data.with_file_name("denial-browser");
    if data.exists() || !old.exists() {
        return Ok(());
    }
    std::fs::rename(old, data)
}

/// Makes the data directory one that only its user can enter, also one that is
/// there already: the cookies in it are as good as the user's passwords, and
/// Firefox leaves the mode of a directory it did not make.
pub fn keep_data_private() -> io::Result<()> {
    make_private(&data_directory()?)
}

fn make_private(directory: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    std::fs::set_permissions(directory, Permissions::from_mode(0o700))
}

/// The tabs of each window of the last time, numbered from 1.
pub fn load() -> Vec<Vec<Tab>> {
    let read = data_directory().and_then(|data| std::fs::read_to_string(data.join("tabs.json")));
    match read {
        Ok(text) => parse(&text),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("vector5: the last tabs: {error}");
            }
            Vec::new()
        }
    }
}

fn parse(text: &str) -> Vec<Vec<Tab>> {
    let saved: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
    // Until there could be several windows, the tabs of the one were not in a
    // list of their own.
    let windows = if saved.iter().all(Value::is_array) {
        saved
    } else {
        vec![Value::from(saved)]
    };
    let windows = windows.iter().filter_map(Value::as_array);
    windows
        .map(|tabs| parse_window(tabs))
        .filter(|tabs| !tabs.is_empty())
        .collect()
}

fn parse_window(tabs: &[Value]) -> Vec<Tab> {
    tabs.iter()
        .filter_map(|tab| {
            let (url, title) = (tab["url"].as_str()?, tab["title"].as_str()?);
            Some((url, title, &tab["key"], &tab["icon"]))
        })
        .zip(1..)
        .map(|((url, title, key, icon), id)| {
            let mut tab = Tab::new(id, url);
            tab.title = title.to_owned().into();
            tab.key = key.as_u64().unwrap_or(tab.key);
            tab.icon = icon
                .as_str()
                .and_then(|icon| STANDARD.decode(icon).ok())
                .map(site_icon);
            tab
        })
        .collect()
}

/// The tabs of a window as a new one has them the next time.
pub fn restored(tabs: &[Tab]) -> Vec<Tab> {
    parse(&saved([tabs])).pop().unwrap_or_default()
}

/// What `save` writes of the tabs of each window.
pub fn saved<'a>(windows: impl IntoIterator<Item = &'a [Tab]>) -> String {
    let windows: Vec<_> = windows.into_iter().map(saved_window).collect();
    Value::from(windows).to_string()
}

fn saved_window(tabs: &[Tab]) -> Value {
    let tabs: Vec<_> = tabs
        .iter()
        .filter(|tab| !tab.at_home && !tab.url.is_empty() && !tab.private && !tab.popup)
        .map(|tab| {
            let icon = tab.icon.as_ref().map(|icon| STANDARD.encode(icon.bytes()));
            json!({ "url": tab.url, "title": tab.title.as_ref(), "key": tab.key, "icon": icon })
        })
        .collect();
    Value::from(tabs)
}

pub fn save(text: &str) {
    if let Err(error) = write("tabs.json", text) {
        eprintln!("vector5: keeping the tabs: {error}");
    }
}

/// Puts a file of `data_directory` in the place of the one before, whole.
pub fn write(name: &str, text: &str) -> io::Result<()> {
    let data = data_directory()?;
    std::fs::create_dir_all(&data)?;
    let new = data.join(format!("{name}.new"));
    std::fs::write(&new, text)?;
    std::fs::rename(new, data.join(name))
}

/// Whether an address is encrypted, its host as the bar shows it, and what
/// comes after that.
fn shown_address(url: &str) -> (bool, String, String) {
    let secure = url.starts_with("https://");
    let Some((_, rest)) = url.split_once("://") else {
        return (false, url.to_owned(), String::new());
    };
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    // What stands before an @ is no part of where the page is from.
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() {
        return (false, url.to_owned(), String::new());
    }
    let host = host.strip_prefix("www.").unwrap_or(host);
    let path = if path == "/" { "" } else { path };
    (secure, host.to_owned(), path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_shows_the_host() {
        let shown = shown_address;
        assert_eq!(
            shown("https://www.google.com/search?q=a"),
            (true, "google.com".into(), "/search?q=a".into())
        );
        assert_eq!(
            shown("http://localhost:8080"),
            (false, "localhost:8080".into(), "".into())
        );
        assert_eq!(
            shown("https://google.com@evil.example/"),
            (true, "evil.example".into(), "".into())
        );
        assert_eq!(
            shown("about:config"),
            (false, "about:config".into(), "".into())
        );
        assert_eq!(shown("two words"), (false, "two words".into(), "".into()));
    }

    #[test]
    fn only_the_user_enters_the_data() {
        let root = std::env::temp_dir().join(format!("vector5-test-{}", std::process::id()));
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let (new, open) = (root.join("new"), root.join("open"));
        std::fs::create_dir_all(&open).unwrap();
        std::fs::set_permissions(&open, Permissions::from_mode(0o755)).unwrap();
        std::fs::write(open.join("tabs.json"), "[]").unwrap();
        make_private(&new).unwrap();
        make_private(&open).unwrap();
        let (modes, kept) = ([mode(&new), mode(&open)], open.join("tabs.json").exists());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(modes, [0o700, 0o700]);
        assert!(kept);
    }

    #[test]
    fn a_screen_is_the_home_of_its_tab() {
        let list = Screen::List(List::History);
        let mut tab = Tab::of_screen(1, list);
        assert_eq!((tab.name(), tab.is_empty()), ("History".into(), false));
        assert_eq!(tab.face().screen, Some(list));
        // A page opened from it, and Back to it.
        tab.go("https://a.b/".into());
        tab.at_home = false;
        assert_eq!((tab.name(), tab.shown_screen()), ("a.b".into(), None));
        tab.at_home = true;
        assert_eq!(tab.shown_screen(), Some(list));
        assert_eq!(saved([&[tab][..]]), "[[]]");
        assert!(Tab::new(1, "").is_empty());
    }

    #[test]
    fn tabs_come_back() {
        let mut first = Tab::new(7, "https://www.a.b/c");
        first.title = "A \"b\"".into();
        first.icon = Some(site_icon(vec![1, 2, 3]));
        let key = first.key;
        // One a page opened and never sent anywhere is not kept.
        let first = [first, Tab::new(-1, ""), Tab::new(9, "http://d/")];
        let other = [Tab::new(1, "http://e/")];
        let empty = [Tab::new(1, "")];
        let windows = parse(&saved([&first[..], &empty[..], &other[..]]));
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[1][0].name(), "e");
        let tabs = &windows[0];
        assert_eq!(tabs.len(), 2);
        assert_eq!((tabs[0].id, tabs[0].name()), (1, "A \"b\"".into()));
        assert_eq!((tabs[1].id, tabs[1].name()), (2, "d".into()));
        assert!(!tabs[0].live && !tabs[0].at_home);
        assert_eq!(tabs[0].key, key);
        assert_eq!(tabs[0].icon.as_ref().unwrap().bytes(), [1, 2, 3]);
        assert!(tabs[1].icon.is_none());
        assert_ne!(tabs[1].key, key);
        // As they were kept while there was one window.
        let old = saved_window(&first).to_string();
        assert_eq!(parse(&old).len(), 1);
        assert_eq!(parse(&old)[0][0].key, key);
        assert!(parse("broken").is_empty());
        assert!(parse("[]").is_empty());
    }
}
