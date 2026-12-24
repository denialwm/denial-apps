//! Websites that are apps: each has an entry of its own among the system's
//! apps, which starts Vector5 with `--app=ID`, and a window without the bar.
//! What Vector5 knows of one is in `web-apps` in its data directory.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Image, SharedString};
use serde_json::{Value, json};

use crate::instance;
use crate::tabs::{data_directory, site_icon};

pub struct WebApp {
    pub id: String,
    pub name: SharedString,
    /// Where it starts.
    pub url: String,
    pub icon: Option<Arc<Image>>,
}

/// The app's window and entry have this name, by which the system knows that
/// they go together.
pub fn app_id(id: &str) -> String {
    format!("{}.{id}", instance::NAME)
}

/// An app that was added. An `id` from outside is part of a path here.
pub fn load(id: &str) -> io::Result<WebApp> {
    let kept = kept(id)?;
    let text = std::fs::read_to_string(kept.with_added_extension("json"))?;
    let (name, url) = parse(&text).ok_or_else(|| io::Error::other("it is damaged"))?;
    Ok(WebApp {
        id: id.to_owned(),
        name: name.into(),
        url,
        icon: std::fs::read(kept.with_added_extension("png"))
            .ok()
            .map(site_icon),
    })
}

fn parse(text: &str) -> Option<(String, String)> {
    let saved: Value = serde_json::from_str(text).ok()?;
    let text = |name: &str| Some(saved[name].as_str()?.to_owned());
    Some((text("name")?, text("url")?))
}

/// Adds an app, or changes the one that starts at `url`. Returns its ID.
pub fn add(name: &str, url: &str, png: &[u8]) -> io::Result<String> {
    let id = id(url);
    let kept = kept(&id)?;
    let icon = kept.with_added_extension("png");
    let program = std::env::current_exe()?;
    // One that was updated while it runs.
    let program = program.to_string_lossy();
    let program = program.strip_suffix(" (deleted)").unwrap_or(&program);
    put(&icon, png)?;
    let saved = json!({ "name": name, "url": url }).to_string();
    put(&kept.with_added_extension("json"), saved.as_bytes())?;
    // The system shows it from here on.
    put(
        &entry_path(&id)?,
        entry(&id, name, program, &icon.to_string_lossy()).as_bytes(),
    )?;
    Ok(id)
}

/// Takes an app away again. What its website keeps is the browser's.
pub fn remove(id: &str) -> io::Result<()> {
    let kept = kept(id)?;
    for path in [
        entry_path(id)?,
        kept.with_added_extension("json"),
        kept.with_added_extension("png"),
    ] {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Where an app's files are, without their extensions.
fn kept(id: &str) -> io::Result<PathBuf> {
    let known = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-');
    if id.is_empty() || !id.bytes().all(known) {
        return Err(io::Error::other(format!("{id:?} is no app")));
    }
    Ok(data_directory()?.join("web-apps").join(id))
}

fn entry_path(id: &str) -> io::Result<PathBuf> {
    let data = data_directory()?;
    let entry = format!("applications/{}.desktop", app_id(id));
    Ok(data.with_file_name(entry))
}

/// Puts a file in the place of the one before, whole.
fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    let new = path.with_added_extension("new");
    std::fs::write(&new, bytes)?;
    std::fs::rename(new, path)
}

/// The app that starts at `url` has the same ID each time: its host, to tell
/// it by, and a number of the whole address.
fn id(url: &str) -> String {
    let url = url.split('#').next().unwrap_or_default();
    let host = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = host.split(['/', '?']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default();
    let host: String = host
        .strip_prefix("www.")
        .unwrap_or(host)
        .chars()
        .map(|char| match char.to_ascii_lowercase() {
            char @ ('a'..='z' | '0'..='9') => char,
            _ => '-',
        })
        .take(40)
        .collect();
    // FNV-1a, which stays the same from build to build.
    let number = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{host}-{:08x}", number as u32)
}

/// Its entry among the system's apps.
fn entry(id: &str, name: &str, program: &str, icon: &str) -> String {
    let app_id = app_id(id);
    let name = text(name);
    let exec = text(&argument(program));
    let program = text(program);
    let icon = text(icon);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Exec={exec} --app={id}\n\
         TryExec={program}\n\
         Icon={icon}\n\
         Terminal=false\n\
         Categories=Network;\n\
         StartupNotify=true\n\
         StartupWMClass={app_id}\n\
         Actions=remove;\n\
         \n\
         [Desktop Action remove]\n\
         Name=Remove\n\
         Name[zh]=移除\n\
         Exec={exec} --remove-app={id}\n"
    )
}

/// `value` as a value of an entry: one line, whatever is in it.
fn text(value: &str) -> String {
    let line: String = value
        .chars()
        .map(|char| if char.is_control() { ' ' } else { char })
        .collect();
    line.trim().replace('\\', "\\\\")
}

/// `value` as one argument of a command.
fn argument(value: &str) -> String {
    let mut quoted = String::from("\"");
    for char in value.chars() {
        match char {
            '"' | '`' | '$' | '\\' => quoted.extend(['\\', char]),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(char),
        }
    }
    quoted + "\""
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_keeps_its_id() {
        let first = id("https://www.Music.example/start?a=1");
        assert_eq!(first, id("https://www.Music.example/start?a=1#top"));
        assert_ne!(first, id("https://www.Music.example/start?a=2"));
        assert!(first.starts_with("music-example-"));
        assert!(kept(&first).is_ok());
        assert!(kept(&id("http://[::1]:80/ä")).is_ok());
    }

    #[test]
    fn an_id_is_no_path() {
        for id in ["", "../tabs", "a/b", "a.b", "A"] {
            assert!(kept(id).is_err(), "{id}");
        }
    }

    #[test]
    fn a_name_is_one_line_of_the_entry() {
        let entry = entry("a-1", "A\nExec=evil \\", "/opt/my $app/vector5", "/i.png");
        let lines: Vec<_> = entry.lines().collect();
        assert!(lines.contains(&"Name=A Exec=evil \\\\"));
        assert!(lines.contains(&r#"Exec="/opt/my \\$app/vector5" --app=a-1"#));
        assert!(lines.contains(&"TryExec=/opt/my $app/vector5"));
        assert!(lines.contains(&"StartupWMClass=org.denialwm.Vector5.a-1"));
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.starts_with("Exec="))
                .count(),
            2
        );
    }

    #[test]
    fn an_app_comes_back() {
        assert_eq!(
            parse(r#"{"name":"A","url":"https://a.b/"}"#),
            Some(("A".into(), "https://a.b/".into()))
        );
        assert_eq!(parse(r#"{"name":"A"}"#), None);
    }
}
