//! Filesystem operations run off the main thread: directory listing, XDG
//! Recent and Trash reading, recursive search, folder size accounting,
//! opening files through the desktop portal or `gio`, and cancellable
//! copy/move/trash/restore/delete transfers with progress.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use denial_look::words::{fill, tr};
use gpui::SharedString;

use crate::extract;
use crate::model::{
    DateClock, Entry, TrashInfo, data_dir, decode_file_uri, decode_percent, encode_uri_path,
    shown_path, valid_name,
};

const COPY_BUF: usize = 64 * 1024;
const MAX_SEARCH_HITS: usize = 400;
const PROGRESS_STEP: Duration = Duration::from_millis(60);

/// Reads every entry in `folder`.
pub fn read_directory(folder: &Path) -> Result<Vec<Entry>, String> {
    let clock = DateClock::now();
    let dir = fs::read_dir(folder).map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for item in dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if let Some(entry) = Entry::from_path(
            item.path(),
            name,
            SharedString::default(),
            None,
            clock,
        ) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// Reads recently used files from XDG `recently-used.xbel`, falling back to
/// the newest files in the user's common folders when XBEL is absent.
pub fn read_recent(home: &Path) -> Vec<Entry> {
    let clock = DateClock::now();
    let mut entries = Vec::new();
    let mut seen = HashSet::new();

    if let Some(data) = data_dir()
        && let Ok(xbel) = fs::read_to_string(data.join("recently-used.xbel"))
    {
        let mut records: Vec<(String, PathBuf)> = parse_xbel_bookmarks(&xbel);
        records.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, path) in records {
            if entries.len() >= 120 {
                break;
            }
            if !seen.insert(path.clone()) || !path.exists() {
                continue;
            }
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let parent = path
                .parent()
                .map(|p| shown_path(p, home))
                .unwrap_or_default();
            if let Some(entry) = Entry::from_path(path, name, parent.into(), None, clock) {
                entries.push(entry);
            }
        }
    }

    if !entries.is_empty() {
        return entries;
    }

    // Fallback: gather recent non-hidden files from standard user folders.
    let folders = recent_source_dirs(home);
    for folder in folders {
        let Ok(dir) = fs::read_dir(&folder) else {
            continue;
        };
        let parent_label: SharedString = shown_path(&folder, home).into();
        for item in dir.flatten() {
            let path = item.path();
            if !seen.insert(path.clone()) {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if let Some(entry) = Entry::from_path(path, name, parent_label.clone(), None, clock)
                && !entry.is_dir
            {
                entries.push(entry);
            }
        }
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.modified_secs));
    entries.truncate(100);
    entries
}

fn recent_source_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join("Downloads"),
        home.join("Documents"),
        home.join("Pictures"),
        home.join("Pictures/Camera"),
        home.join("Pictures/Screenshots"),
        home.join("Videos"),
        home.join("Videos/Screen recordings"),
        home.join("Music"),
        home.join("Desktop"),
    ]
}

/// Directories to watch with inotify while showing the Recent view.
pub fn recent_watch_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = recent_source_dirs(home);
    if let Some(data) = data_dir() {
        dirs.push(data);
    }
    dirs.retain(|dir| dir.is_dir());
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Directories to watch with inotify while showing the mobile Browse home.
pub fn browse_watch_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = recent_source_dirs(home);
    dirs.push(home.to_path_buf());
    if let Some(trash) = trash_root() {
        let files = trash.join("files");
        if files.is_dir() {
            dirs.push(files);
        } else if trash.is_dir() {
            dirs.push(trash);
        }
    }
    dirs.retain(|dir| dir.is_dir());
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Lightweight parser for `<bookmark href="file://..." modified="..." visited="..."/>`
/// lines in FreeDesktop `recently-used.xbel`.
fn parse_xbel_bookmarks(xml: &str) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<bookmark ") {
        rest = &rest[start + 10..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let Some(href) = xml_attr(tag, "href") else {
            continue;
        };
        if !href.starts_with("file://") {
            continue;
        }
        let stamp = xml_attr(tag, "visited")
            .or_else(|| xml_attr(tag, "modified"))
            .or_else(|| xml_attr(tag, "added"))
            .unwrap_or_default();
        let path = decode_file_uri(&unescape_xml(&href));
        out.push((stamp, path));
    }
    out
}

fn xml_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let (_, after) = tag.split_once(&needle)?;
    let (value, _) = after.split_once('"')?;
    Some(value.to_owned())
}

fn unescape_xml(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// FreeDesktop Trash directory (`~/.local/share/Trash`).
pub fn trash_root() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("Trash"))
}

pub fn trash_count() -> usize {
    let Some(root) = trash_root() else {
        return 0;
    };
    fs::read_dir(root.join("files"))
        .map(|dir| dir.flatten().count())
        .unwrap_or(0)
}

/// Reads entries in `~/.local/share/Trash/files` paired with their `.trashinfo`.
pub fn read_trash(home: &Path) -> Vec<Entry> {
    let Some(root) = trash_root() else {
        return Vec::new();
    };
    let files_dir = root.join("files");
    let info_dir = root.join("info");
    let Ok(dir) = fs::read_dir(&files_dir) else {
        return Vec::new();
    };
    let clock = DateClock::now();
    let mut entries = Vec::new();
    for item in dir.flatten() {
        let file_name = item.file_name();
        let name = file_name.to_string_lossy().into_owned();
        let mut info_name = file_name.clone();
        info_name.push(".trashinfo");
        let info_file = info_dir.join(info_name);
        let trash_info = parse_trashinfo(&info_file, home);
        let display_name = trash_info
            .as_ref()
            .and_then(|info| info.original.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(name);
        if let Some(entry) =
            Entry::from_path(item.path(), display_name, SharedString::default(), trash_info, clock)
        {
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| {
        let ad = a.trash.as_ref().map(|t| t.deleted.as_ref()).unwrap_or("");
        let bd = b.trash.as_ref().map(|t| t.deleted.as_ref()).unwrap_or("");
        bd.cmp(ad)
    });
    entries
}

fn parse_trashinfo(info_file: &Path, home: &Path) -> Option<TrashInfo> {
    let text = fs::read_to_string(info_file).ok()?;
    let mut original_raw = None;
    let mut deleted_raw = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Path=") {
            original_raw = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("DeletionDate=") {
            deleted_raw = Some(value.trim().to_owned());
        }
    }
    let original_raw = original_raw?;
    let bytes = decode_percent(&original_raw);
    let decoded = PathBuf::from(<std::ffi::OsStr as OsStrExt>::from_bytes(&bytes));
    let original = if decoded.is_absolute() {
        decoded
    } else {
        home.join(decoded)
    };
    let original_display: SharedString = original
        .parent()
        .map(|parent| shown_path(parent, home))
        .unwrap_or_default()
        .into();
    let deleted: SharedString = deleted_raw
        .map(|s| s.replace('T', " "))
        .unwrap_or_default()
        .into();
    Some(TrashInfo {
        original,
        original_display,
        deleted,
    })
}

/// Breadth-first recursive search under `root`, matching `query` case-insensitively.
pub fn search_recursive(
    root: &Path,
    query: &str,
    show_hidden: bool,
    cancel: &AtomicBool,
) -> Vec<Entry> {
    let needles: Vec<String> = query
        .split_whitespace()
        .map(|word| word.to_lowercase())
        .collect();
    if needles.is_empty() {
        return Vec::new();
    }
    let clock = DateClock::now();
    let mut hits = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(root.to_path_buf());

    while let Some(dir_path) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) || hits.len() >= MAX_SEARCH_HITS {
            break;
        }
        let Ok(read) = fs::read_dir(&dir_path) else {
            continue;
        };
        let rel_parent: SharedString = dir_path
            .strip_prefix(root)
            .ok()
            .filter(|rel| !rel.as_os_str().is_empty())
            .map(|rel| rel.display().to_string())
            .unwrap_or_default()
            .into();
        for item in read.flatten() {
            if cancel.load(Ordering::Relaxed) || hits.len() >= MAX_SEARCH_HITS {
                break;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let path = item.path();
            let is_symlink = item
                .file_type()
                .map(|kind| kind.is_symlink())
                .unwrap_or(false);
            let is_dir = !is_symlink
                && item
                    .file_type()
                    .map(|kind| kind.is_dir())
                    .unwrap_or(false);
            let lower = name.to_lowercase();
            if needles.iter().all(|needle| lower.contains(needle))
                && let Some(entry) =
                    Entry::from_path(path.clone(), name, rel_parent.clone(), None, clock)
            {
                hits.push(entry);
            }
            if is_dir {
                queue.push_back(path);
            }
        }
    }
    hits
}

/// Computes recursive bytes, file count, and folder count for `root` without
/// following symlinks.
pub fn folder_stats(root: &Path, cancel: &AtomicBool) -> (u64, usize, usize) {
    let mut total_bytes = 0u64;
    let mut files = 0usize;
    let mut folders = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(read) = fs::read_dir(&dir) else {
            continue;
        };
        for item in read.flatten() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let Ok(meta) = fs::symlink_metadata(item.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                files += 1;
            } else if meta.is_dir() {
                folders += 1;
                stack.push(item.path());
            } else {
                files += 1;
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
    }
    (total_bytes, files, folders)
}

/// Opens `path` in the default app: tries `org.freedesktop.portal.OpenURI`
/// (`OpenFile` with a file descriptor and activation token, which uses
/// Denial's app chooser when needed), falling back to `gio open` and finally
/// `xdg-open`.
pub fn open_path(path: &Path, activation_token: Option<&str>) -> Result<(), String> {
    let token = activation_token.filter(|t| !t.is_empty());
    if open_via_portal(path, token).is_ok() {
        return Ok(());
    }
    if launch_detached("gio", &["open".as_ref(), path.as_os_str()], token).is_ok() {
        return Ok(());
    }
    launch_detached("xdg-open", &[path.as_os_str()], token).map_err(|error| error.to_string())
}

fn open_via_portal(path: &Path, activation_token: Option<&str>) -> Result<(), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let fd = zbus::zvariant::Fd::from(file.as_fd());
    let mut options: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
        std::collections::HashMap::new();
    if let Some(token) = activation_token {
        options.insert("activation_token", zbus::zvariant::Value::from(token));
    }
    let bus = zbus::blocking::Connection::session().map_err(|error| error.to_string())?;
    bus.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.OpenURI"),
        "OpenFile",
        &("", fd, options),
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

/// Opens a terminal emulator in `folder` (desktop convenience).
pub fn open_terminal(folder: &Path) -> Result<(), String> {
    let candidates: &[(&str, &[&str])] = &[
        ("ghostty", &[]),
        ("alacritty", &[]),
        ("kitty", &[]),
        ("foot", &[]),
        ("wezterm", &["start", "--cwd", "."]),
        ("konsole", &[]),
        ("gnome-terminal", &[]),
        ("xterm", &[]),
    ];
    for (bin, args) in candidates {
        let mut cmd = Command::new(bin);
        cmd.args(*args)
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        if cmd.spawn().is_ok() {
            return Ok(());
        }
    }
    Err(tr("No terminal app found").to_owned())
}

fn launch_detached(
    program: &str,
    args: &[&std::ffi::OsStr],
    activation_token: Option<&str>,
) -> io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(token) = activation_token {
        cmd.env("XDG_ACTIVATION_TOKEN", token);
    }
    // SAFETY: setsid is async-signal-safe and detaches the launched app from our process group.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ())
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if !valid_name(name) {
        return Err(tr("Invalid name").to_owned());
    }
    let path = parent.join(name);
    if path.exists() {
        return Err(fill("{name} already exists", &[("name", name)]));
    }
    fs::create_dir(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

pub fn create_file(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if !valid_name(name) {
        return Err(tr("Invalid name").to_owned());
    }
    let path = parent.join(name);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                fill("{name} already exists", &[("name", name)])
            } else {
                error.to_string()
            }
        })?;
    Ok(path)
}

pub fn rename_entry(from: &Path, new_name: &str) -> Result<PathBuf, String> {
    let new_name = new_name.trim();
    if !valid_name(new_name) {
        return Err(tr("Invalid name").to_owned());
    }
    let Some(parent) = from.parent() else {
        return Err(tr("Cannot rename this item").to_owned());
    };
    let to = parent.join(new_name);
    if to == from {
        return Ok(to);
    }
    if to.symlink_metadata().is_ok() {
        return Err(fill("{name} already exists", &[("name", new_name)]));
    }
    fs::rename(from, &to).map_err(|error| error.to_string())?;
    Ok(to)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    Copy,
    Move,
    Trash,
    Restore,
    Delete,
    EmptyTrash,
    /// Each archive into a new folder beside it (`extract`).
    Extract,
}

impl TransferKind {
    pub fn title(self) -> &'static str {
        match self {
            TransferKind::Copy => tr("Copying"),
            TransferKind::Move => tr("Moving"),
            TransferKind::Trash => tr("Moving to Trash"),
            TransferKind::Restore => tr("Restoring"),
            TransferKind::Delete => tr("Deleting"),
            TransferKind::EmptyTrash => tr("Emptying Trash"),
            TransferKind::Extract => tr("Extracting"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub current: String,
    pub done_items: usize,
    pub total_items: usize,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

impl TransferProgress {
    pub fn fraction(&self) -> f32 {
        if self.total_bytes > 0 {
            (self.done_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else if self.total_items > 0 {
            (self.done_items as f64 / self.total_items as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug)]
pub struct TransferOutcome {
    pub ok: bool,
    pub cancelled: bool,
    pub summary: String,
    pub created: Vec<PathBuf>,
}

pub(crate) struct Reporter<'a> {
    tx: &'a async_channel::Sender<TransferProgress>,
    pub(crate) state: TransferProgress,
    last: Instant,
}

impl<'a> Reporter<'a> {
    fn new(
        tx: &'a async_channel::Sender<TransferProgress>,
        total_items: usize,
        total_bytes: u64,
    ) -> Self {
        let reporter = Self {
            tx,
            state: TransferProgress {
                current: String::new(),
                done_items: 0,
                total_items,
                done_bytes: 0,
                total_bytes,
            },
            last: Instant::now() - PROGRESS_STEP,
        };
        let _ = reporter.tx.try_send(reporter.state.clone());
        reporter
    }

    pub(crate) fn tick(&mut self, current: &str, force: bool) {
        self.state.current = current.to_owned();
        let now = Instant::now();
        if force || now.duration_since(self.last) >= PROGRESS_STEP {
            self.last = now;
            let _ = self.tx.try_send(self.state.clone());
        }
    }
}

/// Executes a bulk file transfer off the main thread, streaming progress updates.
pub fn run_transfer(
    kind: TransferKind,
    sources: Vec<PathBuf>,
    destination: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
    tx: async_channel::Sender<TransferProgress>,
) -> TransferOutcome {
    if kind == TransferKind::EmptyTrash {
        return empty_trash(&cancel, &tx);
    }

    // Estimate totals for progress reporting.
    let (total_items, total_bytes) = if matches!(kind, TransferKind::Copy | TransferKind::Extract) {
        estimate_totals(&sources, &cancel)
    } else {
        (sources.len().max(1), 0)
    };
    let mut reporter = Reporter::new(&tx, total_items, total_bytes);
    let mut errors = Vec::new();
    let mut created = Vec::new();
    let mut completed = 0usize;

    for source in sources {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| source.display().to_string());
        reporter.tick(&name, true);
        let res: Result<Option<PathBuf>, String> = match kind {
            TransferKind::Copy => match destination.as_deref() {
                Some(dest_dir) => copy_into(&source, dest_dir, &cancel, &mut reporter).map(Some),
                None => Err(tr("No destination folder").to_owned()),
            },
            TransferKind::Move => match destination.as_deref() {
                Some(dest_dir) => move_into(&source, dest_dir, &cancel, &mut reporter).map(Some),
                None => Err(tr("No destination folder").to_owned()),
            },
            TransferKind::Trash => move_to_trash(&source, &cancel, &mut reporter).map(|()| None),
            TransferKind::Restore => {
                restore_from_trash(&source, &cancel, &mut reporter).map(Some)
            }
            TransferKind::Delete => delete_path(&source, &cancel).map(|()| None),
            TransferKind::EmptyTrash => Ok(None),
            TransferKind::Extract => {
                extract::extract(&source, &cancel, &mut reporter, &mut created).map(Some)
            }
        };
        match res {
            Ok(Some(path)) => {
                created.push(path);
                completed += 1;
            }
            Ok(None) => completed += 1,
            Err(error) => errors.push(format!("{name}: {error}")),
        }
        if !matches!(kind, TransferKind::Copy) {
            reporter.state.done_items = completed;
            reporter.tick(&name, true);
        }
    }

    let cancelled = cancel.load(Ordering::Relaxed);
    let ok = !cancelled && errors.is_empty();
    let summary = if cancelled {
        tr("Cancelled").to_owned()
    } else if !errors.is_empty() {
        errors[0].clone()
    } else {
        match kind {
            TransferKind::Copy => fill("Copied {count} items", &[("count", &completed.to_string())]),
            TransferKind::Move => fill("Moved {count} items", &[("count", &completed.to_string())]),
            TransferKind::Trash => {
                fill("Moved {count} items to Trash", &[("count", &completed.to_string())])
            }
            TransferKind::Restore => {
                fill("Restored {count} items", &[("count", &completed.to_string())])
            }
            TransferKind::Delete => {
                fill("Deleted {count} items", &[("count", &completed.to_string())])
            }
            TransferKind::EmptyTrash => tr("Trash emptied").to_owned(),
            TransferKind::Extract => match created.as_slice() {
                [folder] => fill(
                    "Extracted to {name}",
                    &[(
                        "name",
                        &folder.file_name().unwrap_or_default().to_string_lossy(),
                    )],
                ),
                _ => fill(
                    "Extracted {count} archives",
                    &[("count", &completed.to_string())],
                ),
            },
        }
    };
    TransferOutcome {
        ok,
        cancelled,
        summary,
        created,
    }
}

fn estimate_totals(sources: &[PathBuf], cancel: &AtomicBool) -> (usize, u64) {
    let mut items = 0usize;
    let mut bytes = 0u64;
    let mut stack: Vec<PathBuf> = sources.to_vec();
    while let Some(path) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        items += 1;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if let Ok(read) = fs::read_dir(&path) {
                for entry in read.flatten() {
                    stack.push(entry.path());
                }
            }
        } else {
            bytes = bytes.saturating_add(meta.len());
        }
    }
    (items.max(1), bytes)
}

fn is_self_or_descendant(source: &Path, dest_dir: &Path) -> bool {
    let src = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    let dst = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_path_buf());
    dst == src || dst.starts_with(&src)
}

pub fn unique_dest(dest_dir: &Path, name: &str) -> PathBuf {
    let candidate = dest_dir.join(name);
    if candidate.symlink_metadata().is_err() {
        return candidate;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    };
    for n in 1u32.. {
        let next = dest_dir.join(format!("{stem} ({n}){ext}"));
        if next.symlink_metadata().is_err() {
            return next;
        }
    }
    candidate
}

fn copy_into(
    source: &Path,
    dest_dir: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<PathBuf, String> {
    let meta = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if !meta.file_type().is_symlink() && meta.is_dir() && is_self_or_descendant(source, dest_dir) {
        return Err(tr("Cannot copy a folder into itself").to_owned());
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| tr("Invalid name").to_owned())?;
    let target = unique_dest(dest_dir, &name);
    copy_recursive(source, &target, cancel, reporter)?;
    Ok(target)
}

fn copy_recursive(
    source: &Path,
    target: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(tr("Cancelled").to_owned());
    }
    let meta = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    let label = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if meta.file_type().is_symlink() {
        let link_target = fs::read_link(source).map_err(|error| error.to_string())?;
        symlink(&link_target, target).map_err(|error| error.to_string())?;
        reporter.state.done_items += 1;
        reporter.tick(&label, false);
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir(target).map_err(|error| error.to_string())?;
        let _ = fs::set_permissions(target, meta.permissions());
        reporter.state.done_items += 1;
        reporter.tick(&label, false);
        let entries: Vec<PathBuf> = fs::read_dir(source)
            .map_err(|error| error.to_string())?
            .flatten()
            .map(|e| e.path())
            .collect();
        for child in entries {
            if let Some(child_name) = child.file_name() {
                copy_recursive(&child, &target.join(child_name), cancel, reporter)?;
            }
        }
        return Ok(());
    }
    let mut input = File::open(source).map_err(|error| error.to_string())?;
    let mut output = File::create(target).map_err(|error| error.to_string())?;
    let mut buf = vec![0u8; COPY_BUF];
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(output);
            let _ = fs::remove_file(target);
            return Err(tr("Cancelled").to_owned());
        }
        let read = input.read(&mut buf).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buf[..read])
            .map_err(|error| error.to_string())?;
        reporter.state.done_bytes = reporter.state.done_bytes.saturating_add(read as u64);
        reporter.tick(&label, false);
    }
    let _ = fs::set_permissions(target, meta.permissions());
    reporter.state.done_items += 1;
    reporter.tick(&label, false);
    Ok(())
}

fn move_into(
    source: &Path,
    dest_dir: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<PathBuf, String> {
    if source.parent() == Some(dest_dir) {
        return Ok(source.to_path_buf());
    }
    let meta = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if !meta.file_type().is_symlink() && meta.is_dir() && is_self_or_descendant(source, dest_dir) {
        return Err(tr("Cannot move a folder into itself").to_owned());
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| tr("Invalid name").to_owned())?;
    let target = unique_dest(dest_dir, &name);
    match fs::rename(source, &target) {
        Ok(()) => Ok(target),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            copy_recursive(source, &target, cancel, reporter)?;
            delete_path(source, cancel)?;
            Ok(target)
        }
        Err(error) => Err(error.to_string()),
    }
}

fn move_to_trash(
    source: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<(), String> {
    let root = trash_root().ok_or_else(|| tr("Trash is unavailable").to_owned())?;
    let files_dir = root.join("files");
    let info_dir = root.join("info");
    fs::create_dir_all(&files_dir).map_err(|error| error.to_string())?;
    fs::create_dir_all(&info_dir).map_err(|error| error.to_string())?;

    let base_name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| tr("Invalid name").to_owned())?;

    // Reserve a unique `.trashinfo` atomically first per FreeDesktop Trash spec.
    let (trash_name, info_path) = reserve_trash_slot(&info_dir, &files_dir, &base_name)?;
    let abs = if source.is_absolute() {
        source.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(source))
            .unwrap_or_else(|_| source.to_path_buf())
    };
    let info_body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode_uri_path(&abs),
        deletion_timestamp()
    );
    if let Err(error) = fs::write(&info_path, info_body) {
        let _ = fs::remove_file(&info_path);
        return Err(error.to_string());
    }

    let dest = files_dir.join(&trash_name);
    let moved = match fs::rename(source, &dest) {
        Ok(()) => Ok(()),
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            copy_recursive(source, &dest, cancel, reporter)
                .and_then(|()| delete_path(source, cancel))
        }
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = moved {
        let _ = fs::remove_file(&info_path);
        return Err(error);
    }
    Ok(())
}

fn reserve_trash_slot(
    info_dir: &Path,
    files_dir: &Path,
    base_name: &str,
) -> Result<(String, PathBuf), String> {
    let (stem, ext) = match base_name.rfind('.') {
        Some(at) if at > 0 => base_name.split_at(at),
        _ => (base_name, ""),
    };
    for attempt in 0u32..10_000 {
        let name = if attempt == 0 {
            base_name.to_owned()
        } else {
            format!("{stem}.{attempt}{ext}")
        };
        let info_path = info_dir.join(format!("{name}.trashinfo"));
        let file_path = files_dir.join(&name);
        if file_path.symlink_metadata().is_ok() {
            continue;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_path)
        {
            Ok(_) => return Ok((name, info_path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(tr("Could not reserve space in Trash").to_owned())
}

fn deletion_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r writes to our stack-allocated `tm`.
    unsafe {
        libc::localtime_r(&secs, &mut tm);
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

fn restore_from_trash(
    trashed_file: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<PathBuf, String> {
    let root = trash_root().ok_or_else(|| tr("Trash is unavailable").to_owned())?;
    let mut info_name = trashed_file
        .file_name()
        .ok_or_else(|| tr("Invalid name").to_owned())?
        .to_os_string();
    info_name.push(".trashinfo");
    let info_file = root.join("info").join(info_name);
    let home = crate::model::home_dir();
    let info = parse_trashinfo(&info_file, &home)
        .ok_or_else(|| tr("Original location is unknown").to_owned())?;
    let dest_dir = info
        .original
        .parent()
        .ok_or_else(|| tr("Original location is unknown").to_owned())?;
    fs::create_dir_all(dest_dir).map_err(|error| error.to_string())?;
    let orig_name = info
        .original
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| tr("Invalid name").to_owned())?;
    let target = unique_dest(dest_dir, &orig_name);
    match fs::rename(trashed_file, &target) {
        Ok(()) => {}
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            copy_recursive(trashed_file, &target, cancel, reporter)?;
            delete_path(trashed_file, cancel)?;
        }
        Err(error) => return Err(error.to_string()),
    }
    let _ = fs::remove_file(&info_file);
    Ok(target)
}

fn delete_path(path: &Path, cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(tr("Cancelled").to_owned());
    }
    let meta = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !meta.file_type().is_symlink() && meta.is_dir() {
        fs::remove_dir_all(path).map_err(|error| error.to_string())?;
    } else {
        fs::remove_file(path).map_err(|error| error.to_string())?;
    }
    // If deleting a file directly inside Trash/files, clean up its .trashinfo too.
    if let Some(root) = trash_root()
        && path.parent() == Some(root.join("files").as_path())
        && let Some(file_name) = path.file_name()
    {
        let mut info_name = file_name.to_os_string();
        info_name.push(".trashinfo");
        let _ = fs::remove_file(root.join("info").join(info_name));
    }
    Ok(())
}

fn empty_trash(
    cancel: &AtomicBool,
    tx: &async_channel::Sender<TransferProgress>,
) -> TransferOutcome {
    let Some(root) = trash_root() else {
        return TransferOutcome {
            ok: false,
            cancelled: false,
            summary: tr("Trash is unavailable").to_owned(),
            created: Vec::new(),
        };
    };
    let files_dir = root.join("files");
    let info_dir = root.join("info");
    let entries: Vec<PathBuf> = fs::read_dir(&files_dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    let mut reporter = Reporter::new(tx, entries.len().max(1), 0);
    let mut errors = Vec::new();
    for (idx, path) in entries.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        reporter.tick(&name, true);
        if let Err(error) = delete_path(&path, cancel) {
            errors.push(format!("{name}: {error}"));
        }
        reporter.state.done_items = idx + 1;
        reporter.tick(&name, true);
    }
    // Remove any orphaned `.trashinfo` files left behind.
    if !cancel.load(Ordering::Relaxed)
        && let Ok(read) = fs::read_dir(&info_dir)
    {
        for item in read.flatten() {
            let _ = fs::remove_file(item.path());
        }
    }
    let cancelled = cancel.load(Ordering::Relaxed);
    TransferOutcome {
        ok: !cancelled && errors.is_empty(),
        cancelled,
        summary: if cancelled {
            tr("Cancelled").to_owned()
        } else if let Some(first) = errors.first() {
            first.clone()
        } else {
            tr("Trash emptied").to_owned()
        },
        created: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "denial-files-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn create_rename_copy_move_and_search_work() {
        let root = temp_dir("ops");
        let sub = create_folder(&root, "Notes").unwrap();
        let file = create_file(&sub, "todo.txt").unwrap();
        fs::write(&file, b"hello denial").unwrap();
        let renamed = rename_entry(&file, "tasks.txt").unwrap();
        assert!(renamed.ends_with("tasks.txt"));

        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = async_channel::unbounded();
        // Copy in the same folder produces a unique name.
        let copy = run_transfer(
            TransferKind::Copy,
            vec![renamed.clone()],
            Some(sub.clone()),
            cancel.clone(),
            tx.clone(),
        );
        assert!(copy.ok);
        assert_eq!(copy.created.len(), 1);
        assert!(copy.created[0].ends_with("tasks (1).txt"));
        assert_eq!(fs::read(&copy.created[0]).unwrap(), b"hello denial");

        // Copying a folder into itself is refused cleanly.
        let nested = run_transfer(
            TransferKind::Copy,
            vec![sub.clone()],
            Some(sub.clone()),
            cancel.clone(),
            tx.clone(),
        );
        assert!(!nested.ok);

        // Recursive search finds both files.
        let hits = search_recursive(&root, "tasks", false, &cancel);
        assert_eq!(hits.len(), 2);

        // Move to root and delete.
        let moved = run_transfer(
            TransferKind::Move,
            vec![copy.created[0].clone()],
            Some(root.clone()),
            cancel.clone(),
            tx.clone(),
        );
        assert!(moved.ok);
        assert!(root.join("tasks (1).txt").exists());

        let (bytes, files, folders) = folder_stats(&root, &cancel);
        assert_eq!(bytes, 24);
        assert_eq!(files, 2);
        assert_eq!(folders, 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn xbel_bookmark_parser_extracts_file_uris() {
        let xml = r#"<xbel><bookmark href="file:///home/me/a%20b.txt" added="2026-12-20T10:00:00Z" modified="2026-12-21T12:00:00Z" visited="2026-12-22T09:00:00Z"/></xbel>"#;
        let parsed = parse_xbel_bookmarks(xml);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "2026-12-22T09:00:00Z");
        assert_eq!(parsed[0].1, PathBuf::from("/home/me/a b.txt"));
    }
}
