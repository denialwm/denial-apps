//! External editor and media player discovery via XDG desktop entries, plus
//! launching files in a chosen desktop app or through `xdg-open`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use denial_look::words::{Language, language};

/// An installed desktop app that can open or edit a photo or video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalApp {
    pub id: String,
    pub name: String,
    pub exec: String,
    /// True when the entry looks like a dedicated graphics/photo editor
    /// rather than a generic image viewer.
    pub is_editor: bool,
}

/// MIME type for a media file path based on its extension.
pub fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("tif" | "tiff") => "image/tiff",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mkv") => "video/x-matroska",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("avi") => "video/x-msvideo",
        Some("3gp") => "video/3gpp",
        _ => "application/octet-stream",
    }
}

/// Discovers installed desktop apps that accept `path`'s image MIME type,
/// ranking dedicated image editors first.
pub fn image_editors(path: &Path) -> Vec<ExternalApp> {
    let mime = mime_for_path(path);
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in application_dirs() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let entry_path = entry.path();
            if entry_path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(id) = entry_path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if id == "org.denialwm.Gallery" || !seen.insert(id.to_owned()) {
                continue;
            }
            if let Some(app) = parse_desktop_entry(id, &entry_path, mime) {
                apps.push(app);
            }
        }
    }
    apps.sort_by(|a, b| {
        b.is_editor
            .cmp(&a.is_editor)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    apps
}

/// Launches `app` with `path`, detached from Gallery.
pub fn launch(
    app: &ExternalApp,
    path: &Path,
    activation_token: Option<&str>,
) -> std::io::Result<()> {
    let args = expand_exec(&app.exec, path);
    let Some((program, rest)) = args.split_first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty Exec command",
        ));
    };
    spawn_detached(program, rest, activation_token)
}

/// Opens `path` using the system's default handler (OpenURI portal when
/// available, falling back to `gio open` and `xdg-open`).
pub fn open_system_default(
    path: &Path,
    activation_token: Option<&str>,
) -> std::io::Result<()> {
    let token = activation_token.filter(|t| !t.is_empty());
    if open_via_portal(path, token).is_ok() {
        return Ok(());
    }
    let target = path.to_string_lossy().into_owned();
    if spawn_detached("gio", &["open".to_owned(), target.clone()], token).is_ok() {
        return Ok(());
    }
    spawn_detached("xdg-open", std::slice::from_ref(&target), token)
}

fn open_via_portal(path: &Path, activation_token: Option<&str>) -> std::io::Result<()> {
    let file = File::open(path)?;
    let fd = zbus::zvariant::Fd::from(file.as_fd());
    let mut options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
    if let Some(token) = activation_token {
        options.insert("activation_token", zbus::zvariant::Value::from(token));
    }
    let bus = zbus::blocking::Connection::session().map_err(std::io::Error::other)?;
    bus.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.OpenURI"),
        "OpenFile",
        &("", fd, options),
    )
    .map_err(std::io::Error::other)?;
    Ok(())
}

fn spawn_detached(
    program: &str,
    args: &[String],
    activation_token: Option<&str>,
) -> std::io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(token) = activation_token.filter(|t| !t.is_empty()) {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn application_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let user = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/share")));
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    user.into_iter()
        .chain(
            system
                .split(':')
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
        )
        .map(|d| d.join("applications"))
        .collect()
}

fn parse_desktop_entry(id: &str, path: &Path, target_mime: &str) -> Option<ExternalApp> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut fields: HashMap<&str, &str> = HashMap::new();
    let mut in_entry = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            if in_entry {
                break;
            }
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            fields.entry(k.trim()).or_insert(v.trim());
        }
    }
    if fields.get("Type").copied() != Some("Application") {
        return None;
    }
    if fields.get("NoDisplay").copied() == Some("true")
        || fields.get("Hidden").copied() == Some("true")
        || fields.get("Terminal").copied() == Some("true")
    {
        return None;
    }
    let mimes = fields.get("MimeType").copied()?;
    if !supports_mime(mimes, target_mime) {
        return None;
    }
    let exec = fields.get("Exec").copied()?.to_owned();
    let name = localized_name(&fields)?.to_owned();
    let categories = fields.get("Categories").copied().unwrap_or("");
    let is_editor = looks_like_editor(id, &name, categories);
    Some(ExternalApp {
        id: id.to_owned(),
        name,
        exec,
        is_editor,
    })
}

fn localized_name<'a>(fields: &HashMap<&str, &'a str>) -> Option<&'a str> {
    if language() == Language::Chinese {
        for key in ["Name[zh_CN]", "Name[zh]"] {
            if let Some(name) = fields.get(key) {
                return Some(name);
            }
        }
    }
    fields.get("Name").copied()
}

fn supports_mime(mimes: &str, target: &str) -> bool {
    let wildcard = target
        .split_once('/')
        .map(|(major, _)| format!("{major}/*"));
    mimes.split(';').any(|entry| {
        let entry = entry.trim();
        entry == target || wildcard.as_deref() == Some(entry)
    })
}

fn looks_like_editor(id: &str, name: &str, categories: &str) -> bool {
    let lower_id = id.to_ascii_lowercase();
    let lower_name = name.to_ascii_lowercase();
    let known = [
        "gimp",
        "krita",
        "darktable",
        "rawtherapee",
        "inkscape",
        "pinta",
        "drawing",
        "kolourpaint",
        "digikam",
        "shotwell",
        "showfoto",
        "photopea",
        "art",
        "lightzone",
        "pixelorama",
        "mypaint",
        "aseprite",
    ];
    if known
        .iter()
        .any(|k| lower_id.contains(k) || lower_name.contains(k))
    {
        return true;
    }
    let cats: Vec<&str> = categories.split(';').collect();
    let has_graphics = cats
        .iter()
        .any(|c| matches!(*c, "2DGraphics" | "RasterGraphics" | "VectorGraphics" | "Photography"));
    let is_viewer = cats.contains(&"Viewer");
    has_graphics && !is_viewer
}

/// Parses a freedesktop `Exec=` line and substitutes `%f`/`%F`/`%u`/`%U`.
pub fn expand_exec(exec: &str, path: &Path) -> Vec<String> {
    let tokens = split_exec_tokens(exec);
    let path_str = path.to_string_lossy().into_owned();
    let uri_str = format!("file://{}", percent_encode_path(&path_str));
    let mut out = Vec::new();
    let mut placed_file = false;
    for token in tokens {
        match token.as_str() {
            "%f" | "%F" => {
                out.push(path_str.clone());
                placed_file = true;
            }
            "%u" | "%U" => {
                out.push(uri_str.clone());
                placed_file = true;
            }
            "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => {
                let mut replaced = token;
                if replaced.contains("%f") || replaced.contains("%F") {
                    replaced = replaced.replace("%f", &path_str).replace("%F", &path_str);
                    placed_file = true;
                }
                if replaced.contains("%u") || replaced.contains("%U") {
                    replaced = replaced.replace("%u", &uri_str).replace("%U", &uri_str);
                    placed_file = true;
                }
                replaced = replaced.replace("%%", "%");
                out.push(replaced);
            }
        }
    }
    if !out.is_empty() && !placed_file {
        out.push(path_str);
    }
    out
}

fn split_exec_tokens(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in exec.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn percent_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_desktop_exec_field_codes() {
        let path = Path::new("/home/user/My Photos/img 1.jpg");
        assert_eq!(
            expand_exec("gimp-3.0 %U", path),
            vec!["gimp-3.0", "file:///home/user/My%20Photos/img%201.jpg"]
        );
        assert_eq!(
            expand_exec("krita --nosplash %F %i", path),
            vec!["krita", "--nosplash", "/home/user/My Photos/img 1.jpg"]
        );
        assert_eq!(
            expand_exec("/usr/bin/my-editor", path),
            vec!["/usr/bin/my-editor", "/home/user/My Photos/img 1.jpg"]
        );
    }

    #[test]
    fn matches_exact_and_wildcard_mimes() {
        assert!(supports_mime("image/png;image/jpeg;", "image/jpeg"));
        assert!(supports_mime("image/*;", "image/webp"));
        assert!(!supports_mime("text/plain;video/mp4;", "image/jpeg"));
    }
}
