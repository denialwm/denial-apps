//! Files' data model: entries, places, mounted volumes, sorting, formatting
//! and persisted preferences. All values drawn by GPUI are pre-formatted here
//! off the main thread so `render()` never computes or formats lists.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use denial_look::words::{fill, tr};
use denial_look_gpui::Icon;
pub use denial_places::{
    Mount, Place, config_dir, decode_file_uri, decode_percent, encode_uri_path, expand_path,
    format_size, mounts, natural_cmp, shown_path, user_places,
};
use denial_places::statvfs_bytes;
use gpui::SharedString;
use serde::{Deserialize, Serialize};

/// Where the browser currently is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    Folder(PathBuf),
    Recent,
    Trash,
}

impl Location {
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Location::Folder(path) => Some(path.as_path()),
            Location::Recent | Location::Trash => None,
        }
    }

    pub fn title(&self, home: &Path) -> SharedString {
        match self {
            Location::Folder(path) => {
                if path == home {
                    tr("Home").into()
                } else if path == Path::new("/") {
                    tr("File system").into()
                } else {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string())
                        .into()
                }
            }
            Location::Recent => tr("Recent").into(),
            Location::Trash => tr("Trash").into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    List,
    Grid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortField {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
}

impl SortField {
    pub const ALL: [SortField; 4] = [
        SortField::Name,
        SortField::Modified,
        SortField::Size,
        SortField::Kind,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortField::Name => tr("Name"),
            SortField::Modified => tr("Modified"),
            SortField::Size => tr("Size"),
            SortField::Kind => tr("Type"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sort {
    pub field: SortField,
    pub ascending: bool,
    pub folders_first: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            field: SortField::Name,
            ascending: true,
            folders_first: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Preferences {
    pub view_mode: ViewMode,
    pub sort: Sort,
    pub show_hidden: bool,
    pub bookmarks: Vec<PathBuf>,
}

impl Preferences {
    fn path() -> Option<PathBuf> {
        config_dir().map(|dir| dir.join("denial-files/state.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read(&path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec_pretty(self) else {
            return;
        };
        let fresh = path.with_extension("json.new");
        if std::fs::write(&fresh, bytes).is_ok() {
            let _ = std::fs::rename(&fresh, &path);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileKind {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Code,
    Archive,
    App,
    BrokenLink,
    Other,
}

impl FileKind {
    pub fn classify(is_dir: bool, broken_link: bool, ext: &str, mode: u32) -> Self {
        if broken_link {
            return FileKind::BrokenLink;
        }
        if is_dir {
            return FileKind::Folder;
        }
        match ext {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "svg" | "avif" | "jxl"
            | "heic" | "heif" | "tif" | "tiff" | "raw" | "dng" => FileKind::Image,
            "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "flv" | "wmv" | "ogv" | "mts"
            | "m2ts" | "3gp" => FileKind::Video,
            "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma" | "aiff" | "mid"
            | "midi" => FileKind::Audio,
            "pdf" | "txt" | "md" | "markdown" | "rst" | "rtf" | "doc" | "docx" | "odt" | "ods"
            | "odp" | "xls" | "xlsx" | "ppt" | "pptx" | "csv" | "epub" | "djvu" | "tex" | "org" => {
                FileKind::Document
            }
            "rs" | "c" | "h" | "cc" | "cpp" | "hpp" | "py" | "js" | "mjs" | "cjs" | "ts"
            | "tsx" | "jsx" | "go" | "java" | "kt" | "swift" | "dart" | "rb" | "php" | "lua"
            | "zig" | "sh" | "bash" | "zsh" | "fish" | "json" | "toml" | "yaml" | "yml" | "xml"
            | "html" | "htm" | "css" | "scss" | "sql" | "nix" | "ini" | "conf" | "cfg" | "env"
            | "service" | "desktop" | "rules" | "mk" | "cmake" | "gradle" | "lock" | "diff"
            | "patch" | "log" => FileKind::Code,
            "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "lz4" | "iso"
            | "img" | "deb" | "rpm" | "pkg" | "apk" | "flatpak" | "appimage" => FileKind::Archive,
            _ if mode & 0o111 != 0 => FileKind::App,
            _ => FileKind::Other,
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            FileKind::Folder => Icon::FolderFilled,
            FileKind::Image => Icon::Image,
            FileKind::Video => Icon::Video,
            FileKind::Audio => Icon::Audio,
            FileKind::Document => Icon::Document,
            FileKind::Code => Icon::Code,
            FileKind::Archive => Icon::Archive,
            FileKind::App => Icon::Apps,
            FileKind::BrokenLink => Icon::Alert,
            FileKind::Other => Icon::File,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FileKind::Folder => tr("Folder"),
            FileKind::Image => tr("Image"),
            FileKind::Video => tr("Video"),
            FileKind::Audio => tr("Audio"),
            FileKind::Document => tr("Document"),
            FileKind::Code => tr("Code"),
            FileKind::Archive => tr("Archive"),
            FileKind::App => tr("Program"),
            FileKind::BrokenLink => tr("Broken link"),
            FileKind::Other => tr("File"),
        }
    }

    /// Subtle tint for a file-kind badge tile; Folders take the user's accent
    /// color instead of a fixed hue.
    pub fn tint(self) -> Option<u32> {
        match self {
            FileKind::Folder => None,
            FileKind::Image => Some(0x4F7A8C),
            FileKind::Video => Some(0x6E5A8A),
            FileKind::Audio => Some(0x8A5560),
            FileKind::Document => Some(0x4E6585),
            FileKind::Code => Some(0x5B7F62),
            FileKind::Archive => Some(0x7C6A4E),
            FileKind::App => Some(0x6A7B4F),
            FileKind::BrokenLink => Some(0xB3261E),
            FileKind::Other => None,
        }
    }
}

/// Whether `ext` is an image format our thumbnail worker decodes.
pub fn is_thumbnail_image(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
}

/// Whether a file of `kind` and `ext` can be previewed as plain UTF-8 text.
pub fn is_text_previewable(kind: FileKind, ext: &str, name: &str) -> bool {
    if kind == FileKind::Code {
        return true;
    }
    if matches!(
        ext,
        "txt" | "md" | "markdown" | "rst" | "csv" | "tex" | "org" | "svg" | "xbel" | "trashinfo"
    ) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "readme"
            | "license"
            | "makefile"
            | "dockerfile"
            | "pkgbuild"
            | "cargo.toml"
            | "cargo.lock"
            | ".gitignore"
            | ".bashrc"
            | ".zshrc"
            | ".profile"
    )
}

#[derive(Clone, Debug)]
pub struct TrashInfo {
    pub original: PathBuf,
    pub original_display: SharedString,
    pub deleted: SharedString,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: SharedString,
    /// Relative folder or original path shown in search, recent, and trash views.
    pub subtitle_prefix: SharedString,
    pub kind: FileKind,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub symlink_target: Option<SharedString>,
    pub hidden: bool,
    pub size: u64,
    pub modified_secs: i64,
    pub mode: u32,
    pub ext: String,
    pub size_text: SharedString,
    pub date_text: SharedString,
    pub meta_line: SharedString,
    pub trash: Option<TrashInfo>,
}

impl Entry {
    pub fn can_thumbnail(&self) -> bool {
        !self.is_dir && self.kind == FileKind::Image && is_thumbnail_image(&self.ext)
    }

    pub fn from_path(
        path: PathBuf,
        name: String,
        subtitle_prefix: SharedString,
        trash: Option<TrashInfo>,
        clock: DateClock,
    ) -> Option<Self> {
        let symlink_meta = std::fs::symlink_metadata(&path).ok()?;
        let is_symlink = symlink_meta.file_type().is_symlink();
        let symlink_target = is_symlink
            .then(|| {
                std::fs::read_link(&path)
                    .ok()
                    .map(|target| target.display().to_string().into())
            })
            .flatten();
        let (meta, broken_link) = if is_symlink {
            match std::fs::metadata(&path) {
                Ok(target_meta) => (target_meta, false),
                Err(_) => (symlink_meta, true),
            }
        } else {
            (symlink_meta, false)
        };
        let is_dir = !broken_link && meta.is_dir();
        let mode = meta.permissions().mode();
        let ext = if is_dir {
            String::new()
        } else {
            extension_of(&name)
        };
        let kind = FileKind::classify(is_dir, broken_link, &ext, mode);
        let size = if is_dir { 0 } else { meta.len() };
        let modified = meta.modified().ok();
        let modified_secs = modified.map(unix_secs).unwrap_or(0);
        let date_text: SharedString = modified
            .map(|time| clock.format(time))
            .unwrap_or_default()
            .into();
        let size_text: SharedString = if is_dir {
            SharedString::default()
        } else if broken_link {
            tr("Broken link").into()
        } else {
            format_size(size).into()
        };
        let hidden = name.starts_with('.');
        let mut parts: Vec<String> = Vec::new();
        if !subtitle_prefix.is_empty() {
            parts.push(subtitle_prefix.to_string());
        }
        if let Some(trash_info) = &trash {
            if !trash_info.original_display.is_empty() {
                parts.push(trash_info.original_display.to_string());
            }
            if !trash_info.deleted.is_empty() {
                parts.push(trash_info.deleted.to_string());
            }
        } else {
            if !size_text.is_empty() {
                parts.push(size_text.to_string());
            } else if is_dir {
                parts.push(tr("Folder").to_owned());
            }
            if !date_text.is_empty() {
                parts.push(date_text.to_string());
            }
        }
        let meta_line = parts.join(" · ").into();
        Some(Self {
            path,
            name: name.into(),
            subtitle_prefix,
            kind,
            is_dir,
            is_symlink,
            symlink_target,
            hidden,
            size,
            modified_secs,
            mode,
            ext,
            size_text,
            date_text,
            meta_line,
            trash,
        })
    }
}

/// Snapshot of today's local date so formatting thousands of entries does not
/// repeatedly ask for the current wall clock.
#[derive(Clone, Copy, Debug)]
pub struct DateClock {
    pub year: i32,
    pub yday: i32,
}

impl DateClock {
    pub fn now() -> Self {
        let secs = unix_secs(SystemTime::now());
        let tm = local_tm(secs);
        Self {
            year: tm.tm_year + 1900,
            yday: tm.tm_yday,
        }
    }

    pub fn format(self, time: SystemTime) -> String {
        let tm = local_tm(unix_secs(time));
        let year = tm.tm_year + 1900;
        let month = tm.tm_mon;
        let day = tm.tm_mday;
        let hour = tm.tm_hour;
        let minute = tm.tm_min;
        if year == self.year && tm.tm_yday == self.yday {
            return format!("{:02}:{:02}", hour, minute);
        }
        if year == self.year && tm.tm_yday + 1 == self.yday {
            return tr("Yesterday").to_owned();
        }
        if year == self.year {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            let mon = MONTHS.get(month as usize).copied().unwrap_or("Jan");
            return format!("{mon} {day}");
        }
        format!("{year}-{:02}-{:02}", month + 1, day)
    }

    pub fn format_full(secs: i64) -> String {
        if secs == 0 {
            return String::new();
        }
        let tm = local_tm(secs);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min
        )
    }
}

fn unix_secs(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

fn local_tm(secs: i64) -> libc::tm {
    let time_t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r writes into our stack-allocated `tm` and is thread-safe.
    unsafe {
        libc::localtime_r(&time_t, &mut tm);
    }
    tm
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
}

pub fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
}

#[derive(Clone, Debug)]
pub struct VolumeInfo {
    pub free_label: SharedString,
    pub used_ratio: f32,
}

pub fn volume_info(path: &Path) -> Option<VolumeInfo> {
    let (total, available) = statvfs_bytes(path)?;
    if total == 0 {
        return None;
    }
    let used = total.saturating_sub(available);
    let used_ratio = (used as f64 / total as f64).clamp(0.0, 1.0) as f32;
    Some(VolumeInfo {
        free_label: fill("{free} free", &[("free", &format_size(available))]).into(),
        used_ratio,
    })
}

/// Segments for the clickable breadcrumb bar. Paths under `home` begin at
/// Home (`~`); other paths begin at `/`.
pub fn breadcrumbs(path: &Path, home: &Path) -> Vec<(SharedString, PathBuf)> {
    let mut crumbs = Vec::new();
    if home != Path::new("/")
        && let Ok(rest) = path.strip_prefix(home)
    {
        crumbs.push((tr("Home").into(), home.to_path_buf()));
        let mut cursor = home.to_path_buf();
        for comp in rest.components() {
            let part = comp.as_os_str();
            if part.is_empty() {
                continue;
            }
            cursor.push(part);
            crumbs.push((part.to_string_lossy().into_owned().into(), cursor.clone()));
        }
        return crumbs;
    }

    let mut cursor = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::RootDir => {
                cursor.push("/");
                crumbs.push(("/".into(), cursor.clone()));
            }
            std::path::Component::Normal(part) => {
                cursor.push(part);
                crumbs.push((part.to_string_lossy().into_owned().into(), cursor.clone()));
            }
            _ => {}
        }
    }
    if crumbs.is_empty() {
        crumbs.push(("/".into(), PathBuf::from("/")));
    }
    crumbs
}

pub fn extension_of(name: &str) -> String {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return String::new();
    };
    if name.starts_with('.') && name.matches('.').count() == 1 {
        return String::new();
    }
    ext.to_ascii_lowercase()
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

pub fn format_permissions(mode: u32) -> String {
    let bits = mode & 0o777;
    let mut rwx = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let triad = (bits >> shift) & 0o7;
        rwx.push(if triad & 4 != 0 { 'r' } else { '-' });
        rwx.push(if triad & 2 != 0 { 'w' } else { '-' });
        rwx.push(if triad & 1 != 0 { 'x' } else { '-' });
    }
    format!("{rwx} ({bits:03o})")
}

pub fn sort_indices(entries: &[Entry], shown: &mut [usize], sort: Sort) {
    shown.sort_by(|&ai, &bi| {
        let (a, b) = (&entries[ai], &entries[bi]);
        if sort.folders_first && a.is_dir != b.is_dir {
            return b.is_dir.cmp(&a.is_dir);
        }
        let primary = match sort.field {
            SortField::Name => natural_cmp(&a.name, &b.name),
            SortField::Modified => a.modified_secs.cmp(&b.modified_secs),
            SortField::Size => a.size.cmp(&b.size),
            SortField::Kind => a.kind.cmp(&b.kind).then_with(|| a.ext.cmp(&b.ext)),
        };
        let ordered = if sort.ascending {
            primary
        } else {
            primary.reverse()
        };
        ordered.then_with(|| natural_cmp(&a.name, &b.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumbs_shorten_home_and_keep_root() {
        let home = Path::new("/home/alex");
        let crumbs = breadcrumbs(Path::new("/home/alex/Documents/Work"), home);
        let labels: Vec<&str> = crumbs.iter().map(|(l, _)| l.as_ref()).collect();
        assert_eq!(labels, ["Home", "Documents", "Work"]);
        assert_eq!(crumbs[2].1, PathBuf::from("/home/alex/Documents/Work"));

        let sys = breadcrumbs(Path::new("/etc/systemd"), home);
        let labels: Vec<&str> = sys.iter().map(|(l, _)| l.as_ref()).collect();
        assert_eq!(labels, ["/", "etc", "systemd"]);
    }

    #[test]
    fn permissions_format_readable_and_octal() {
        assert_eq!(format_permissions(0o100755), "rwxr-xr-x (755)");
        assert_eq!(format_permissions(0o100644), "rw-r--r-- (644)");
    }

}
