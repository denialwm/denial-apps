//! Filesystem operations run off the main thread: directory listing, XDG
//! Recent and Trash reading, recursive search, folder size accounting,
//! opening files through the desktop portal or `gio`, and cancellable
//! copy/move/trash/restore/delete transfers with progress.

use std::collections::{HashSet, VecDeque};
use std::ffi::CString;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use denial_look::words::{fill, tr};
use denial_places::statvfs_bytes;
use gpui::SharedString;

use crate::extract;
use crate::model::{
    DateClock, Entry, TrashInfo, data_dir, decode_file_uri, decode_percent, encode_uri_path,
    format_size, shown_path, valid_name,
};

const COPY_BUF: usize = 64 * 1024;
/// How much of a file is copied before the drive starts writing it.
const WRITE_STEP: u64 = 2 * 1024 * 1024;
/// How long copies gather before they wait for the disk together.
const SETTLE: Duration = Duration::from_secs(1);
/// How many characters of its name an unfinished copy shows, so that a very
/// long name still has room for `.part`.
const PART_NAME: usize = 32;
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
    if kind == TransferKind::Copy
        && let Some(folder) = destination.as_deref()
        && let Err(summary) = check_space(folder, total_bytes)
    {
        return TransferOutcome {
            ok: false,
            cancelled: false,
            summary,
            created: Vec::new(),
        };
    }
    let mut reporter = Reporter::new(&tx, total_items, total_bytes);
    let mut done = Done::default();
    let mut waiting: Vec<Copied> = Vec::new();
    let mut since = Instant::now();

    for source in sources {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| source.display().to_string());
        reporter.tick(&name, true);
        if waiting.is_empty() {
            since = Instant::now();
        }
        let res = match kind {
            TransferKind::Copy => match destination.as_deref() {
                Some(dest_dir) => copy_into(&source, dest_dir, &cancel, &mut reporter),
                None => Err(tr("No destination folder").to_owned()),
            },
            TransferKind::Move => match destination.as_deref() {
                Some(dest_dir) => move_into(&source, dest_dir, &cancel, &mut reporter),
                None => Err(tr("No destination folder").to_owned()),
            },
            TransferKind::Trash => move_to_trash(&source, &cancel, &mut reporter),
            TransferKind::Restore => restore_from_trash(&source, &cancel, &mut reporter),
            TransferKind::Delete => delete_path(&source).map(|()| Placed::There(None)),
            TransferKind::EmptyTrash => Ok(Placed::There(None)),
            TransferKind::Extract => {
                extract::extract(&source, &cancel, &mut reporter, &mut done.created)
                    .map(|folder| Placed::There(Some(folder)))
            }
        };
        match res {
            Ok(Placed::There(path)) => done.add(&name, Ok(path)),
            Ok(Placed::Waiting(copy)) => {
                if waiting
                    .first()
                    .is_some_and(|first| first.folder != copy.folder)
                {
                    settle(&mut waiting, &cancel, &mut reporter, &mut done);
                }
                waiting.push(copy);
            }
            Err(error) => done.add(&name, Err(error)),
        }
        if since.elapsed() >= SETTLE {
            settle(&mut waiting, &cancel, &mut reporter, &mut done);
        }
        if !matches!(kind, TransferKind::Copy) {
            reporter.state.done_items = done.completed + waiting.len();
            reporter.tick(&name, true);
        }
    }
    settle(&mut waiting, &cancel, &mut reporter, &mut done);
    if kind == TransferKind::Trash {
        // Nothing of it is in the folder shown.
        done.created.clear();
    }

    let Done {
        created,
        errors,
        completed,
    } = done;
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

/// What came of a transfer so far.
#[derive(Default)]
struct Done {
    created: Vec<PathBuf>,
    errors: Vec<String>,
    completed: usize,
}

impl Done {
    fn add(&mut self, name: &str, result: Result<Option<PathBuf>, String>) {
        match result {
            Ok(path) => {
                self.created.extend(path);
                self.completed += 1;
            }
            Err(error) => self.errors.push(format!("{name}: {error}")),
        }
    }
}

/// Where a transferred item is.
enum Placed {
    /// Where it belongs, or gone.
    There(Option<PathBuf>),
    Waiting(Copied),
}

/// A complete copy that may not be on the disk yet. Until it is, it is called
/// `NAME.part`: one that stops half way, even with the power, never looks
/// complete.
struct Copied {
    part: PathBuf,
    folder: PathBuf,
    name: String,
    /// What a move deletes once the copy is safe.
    original: Option<PathBuf>,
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

/// Refuses what cannot fit before any of it is copied. It is only a hint: some
/// drives do not say what is free, and one that fills up on the way is found
/// by the copy itself.
fn check_space(folder: &Path, needed: u64) -> Result<(), String> {
    match statvfs_bytes(folder) {
        Some((_, free)) if free > 0 && needed > free => Err(fill(
            "Not enough space: needs {size}, {free} free",
            &[("size", &format_size(needed)), ("free", &format_size(free))],
        )),
        _ => Ok(()),
    }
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

/// Renames `from` to `to`, unless something has that name by now: a plain
/// rename would replace it.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let old = CString::new(from.as_os_str().as_bytes())?;
    let new = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and outlive the call.
    let renamed = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            old.as_ptr(),
            libc::AT_FDCWD,
            new.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if renamed == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    // Some network drives cannot do that; `to` was free a moment ago.
    if error.raw_os_error() == Some(libc::EINVAL) {
        return fs::rename(from, to);
    }
    Err(error)
}

/// Moves `from` into `dest_dir` as `name`, or as `name (1)` and on when it is
/// taken.
fn rename_into(from: &Path, dest_dir: &Path, name: &str) -> io::Result<PathBuf> {
    loop {
        let target = unique_dest(dest_dir, name);
        match rename_new(from, &target) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            renamed => return renamed.map(|()| target),
        }
    }
}

fn copy_into(
    source: &Path,
    dest_dir: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<Placed, String> {
    let meta = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if !meta.file_type().is_symlink() && meta.is_dir() && is_self_or_descendant(source, dest_dir) {
        return Err(tr("Cannot copy a folder into itself").to_owned());
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| tr("Invalid name").to_owned())?;
    copy_part(source, dest_dir, name, cancel, reporter).map(Placed::Waiting)
}

fn copy_part(
    source: &Path,
    dest_dir: &Path,
    name: String,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<Copied, String> {
    let short: String = name.chars().take(PART_NAME).collect();
    let part = unique_dest(dest_dir, &format!("{short}.part"));
    copy_recursive(source, &part, cancel, reporter)?;
    Ok(Copied {
        part,
        folder: dest_dir.to_path_buf(),
        name,
        original: None,
    })
}

/// Waits until `copies`, all in one folder, are on the disk, then gives them
/// their names, or `NAME (1)` and on when those are taken, and deletes the
/// originals of a move. Copies that are not safe go, and their originals stay.
fn settle(
    copies: &mut Vec<Copied>,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
    done: &mut Done,
) {
    let Some(folder) = copies.first().map(|copy| copy.folder.clone()) else {
        return;
    };
    let written = wait_for_disk(copies, cancel, reporter);
    let mut moved = Vec::new();
    for copy in copies.drain(..) {
        let named = written.clone().and_then(|()| {
            rename_into(&copy.part, &copy.folder, &copy.name).map_err(|error| error.to_string())
        });
        match (named, copy.original) {
            (Ok(target), Some(original)) => moved.push((copy.name, target, original)),
            (Ok(target), None) => done.add(&copy.name, Ok(Some(target))),
            (Err(error), _) => {
                discard(&copy.part);
                forget_trashed(&copy.folder.join(&copy.name));
                done.add(&copy.name, Err(error));
            }
        }
    }
    if moved.is_empty() {
        return;
    }
    // The names have to be on the disk as well before the originals go.
    let safe = File::open(&folder)
        .and_then(|folder| sync(&folder))
        .map_err(|error| error.to_string());
    for (name, target, original) in moved {
        let gone = safe
            .clone()
            .and_then(|()| remove_copied(&original, &target).map_err(|error| error.to_string()));
        let result = match gone {
            Ok(true) => {
                forget_trashed(&original);
                Ok(Some(target))
            }
            Ok(false) => {
                Err(tr("It changed during the move, so the original stays too").to_owned())
            }
            Err(error) => Err(error),
        };
        done.add(&name, result);
    }
}

fn go_on(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err(tr("Cancelled").to_owned())
    } else {
        Ok(())
    }
}

/// Copies `source` to `target`, which must not exist, and takes away what it
/// made when it fails or is cancelled.
fn copy_recursive(
    source: &Path,
    target: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<(), String> {
    go_on(cancel)?;
    let meta = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    let label = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if meta.file_type().is_symlink() {
        let link_target = fs::read_link(source).map_err(|error| error.to_string())?;
        symlink(&link_target, target).map_err(|error| error.to_string())?;
        keep_dates(target, &meta);
        reporter.state.done_items += 1;
        reporter.tick(&label, false);
        return Ok(());
    }
    if meta.is_dir() {
        // Its own permissions may forbid writing into it, and what is written
        // into it changes its date: both come last.
        DirBuilder::new()
            .mode(meta.mode() | 0o700)
            .create(target)
            .map_err(|error| error.to_string())?;
        reporter.state.done_items += 1;
        reporter.tick(&label, false);
        if let Err(error) = copy_children(source, target, cancel, reporter) {
            discard(target);
            return Err(error);
        }
        keep_dates(target, &meta);
        let _ = fs::set_permissions(target, meta.permissions());
        return Ok(());
    }
    let mut input = File::open(source).map_err(|error| error.to_string())?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|error| error.to_string())?;
    let copied = copy_contents(&mut input, &mut output, &label, cancel, reporter)
        .and_then(|()| close(output).map_err(|error| error.to_string()));
    if let Err(error) = copied {
        let _ = fs::remove_file(target);
        return Err(error);
    }
    keep_dates(target, &meta);
    let _ = fs::set_permissions(target, meta.permissions());
    reporter.state.done_items += 1;
    reporter.tick(&label, false);
    Ok(())
}

fn copy_children(
    source: &Path,
    target: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<(), String> {
    let entries = fs::read_dir(source)
        .and_then(|read| read.collect::<io::Result<Vec<_>>>())
        .map_err(|error| error.to_string())?;
    for entry in entries {
        let copy = target.join(entry.file_name());
        copy_recursive(&entry.path(), &copy, cancel, reporter)?;
    }
    Ok(())
}

fn copy_contents(
    input: &mut File,
    output: &mut File,
    label: &str,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<(), String> {
    let mut buf = vec![0u8; COPY_BUF];
    let mut waiting = 0u64;
    let mut started = 0u64;
    loop {
        go_on(cancel)?;
        let read = input.read(&mut buf).map_err(|error| error.to_string())?;
        if read == 0 {
            return Ok(());
        }
        output
            .write_all(&buf[..read])
            .map_err(|error| error.to_string())?;
        waiting += read as u64;
        if waiting >= WRITE_STEP {
            start_writing(output, started, waiting);
            started += waiting;
            waiting = 0;
        }
        reporter.state.done_bytes = reporter.state.done_bytes.saturating_add(read as u64);
        reporter.tick(label, false);
    }
}

/// Has the drive write this part while the next one is read, so that the
/// progress is the drive's and little is left to wait for at the end. That
/// wait also tells of a write that fails here.
fn start_writing(file: &File, from: u64, len: u64) {
    // SAFETY: the call takes a live descriptor and numbers.
    unsafe {
        libc::sync_file_range(
            file.as_raw_fd(),
            from as libc::off64_t,
            len as libc::off64_t,
            libc::SYNC_FILE_RANGE_WRITE,
        );
    }
}

/// Waits until `copies` are on the disk: a file by itself, and more than that
/// with all that was written to the drive. A wait for each of a thousand small
/// files takes far longer than copying them.
fn wait_for_disk(
    copies: &[Copied],
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<(), String> {
    go_on(cancel)?;
    let first = &copies[0];
    let copy = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&first.part)
        .or_else(|_| File::open(&first.folder))
        .map_err(|error| error.to_string())?;
    let alone = copies.len() == 1 && copy.metadata().is_ok_and(|meta| meta.is_file());
    let (tx, rx) = mpsc::channel();
    // A slow drive may take minutes over a call that nothing can stop. A
    // cancel leaves the thread to it.
    thread::spawn(move || {
        let written = if alone {
            Ok(())
        } else {
            // SAFETY: the descriptor is open for the whole call.
            result(unsafe { libc::syncfs(copy.as_raw_fd()) })
        };
        // Also has the drive empty its own cache, which `syncfs` does not on
        // every file system.
        let _ = tx.send(written.and_then(|()| sync(&copy)));
    });
    loop {
        go_on(cancel)?;
        match rx.recv_timeout(PROGRESS_STEP) {
            Ok(written) => return written.map_err(|error| error.to_string()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                reporter.tick(tr("Writing to the drive"), false)
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// Waits until a file, or the names in a folder, are on the disk. A drive that
/// has no such call writes at once or cannot promise it.
fn sync(file: &File) -> io::Result<()> {
    match file.sync_all() {
        Err(error) if matches!(error.raw_os_error(), Some(libc::EINVAL | libc::EOPNOTSUPP)) => {
            Ok(())
        }
        synced => synced,
    }
}

/// Closes a written file. Network drives may only now say that a write failed,
/// and dropping the file would not tell.
fn close(file: File) -> io::Result<()> {
    // SAFETY: the descriptor was the file's own and is not used again.
    result(unsafe { libc::close(file.into_raw_fd()) })
}

fn result(code: libc::c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Gives a copy the dates of its original. A drive that cannot keep them still
/// holds a whole copy.
fn keep_dates(copy: &Path, original: &Metadata) {
    let Ok(path) = CString::new(copy.as_os_str().as_bytes()) else {
        return;
    };
    let times = [
        (original.atime(), original.atime_nsec()),
        (original.mtime(), original.mtime_nsec()),
    ]
    .map(|(secs, nanos)| libc::timespec {
        tv_sec: secs as _,
        tv_nsec: nanos as _,
    });
    // SAFETY: `path` is NUL-terminated and `times` holds the two it reads.
    unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            path.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        );
    }
}

/// Takes away an unfinished copy, whose folders may already forbid it.
fn discard(copy: &Path) {
    if !copy.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        let _ = fs::remove_file(copy);
        return;
    }
    let _ = fs::set_permissions(copy, Permissions::from_mode(0o700));
    for entry in fs::read_dir(copy).into_iter().flatten().flatten() {
        discard(&entry.path());
    }
    let _ = fs::remove_dir(copy);
}

fn move_into(
    source: &Path,
    dest_dir: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<Placed, String> {
    if source.parent() == Some(dest_dir) {
        return Ok(Placed::There(Some(source.to_path_buf())));
    }
    let meta = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if !meta.file_type().is_symlink() && meta.is_dir() && is_self_or_descendant(source, dest_dir) {
        return Err(tr("Cannot move a folder into itself").to_owned());
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| tr("Invalid name").to_owned())?;
    move_as(source, dest_dir, name, cancel, reporter)
}

/// Moves `source` into `dest_dir` as `name`, or as `name (1)` and on when it is
/// taken. To another drive it is copied: `settle` finishes that.
fn move_as(
    source: &Path,
    dest_dir: &Path,
    name: String,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<Placed, String> {
    match rename_into(source, dest_dir, &name) {
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {}
        renamed => {
            return renamed
                .map(|target| Placed::There(Some(target)))
                .map_err(|error| error.to_string());
        }
    }
    check_space(dest_dir, estimate_totals(&[source.to_path_buf()], cancel).1)?;
    let copy = copy_part(source, dest_dir, name, cancel, reporter)?;
    Ok(Placed::Waiting(Copied {
        original: Some(source.to_path_buf()),
        ..copy
    }))
}

/// Deletes from `source` what `copy` has whole, and says whether that was all.
/// What came or grew after it was read stays, such as a photo taken into the
/// folder meanwhile.
fn remove_copied(source: &Path, copy: &Path) -> io::Result<bool> {
    let original = fs::symlink_metadata(source)?;
    let Ok(copied) = fs::symlink_metadata(copy) else {
        return Ok(false);
    };
    if copied.file_type() != original.file_type()
        || (original.is_file() && copied.len() != original.len())
    {
        return Ok(false);
    }
    if !original.is_dir() {
        return fs::remove_file(source).map(|()| true);
    }
    let mut all = true;
    for entry in fs::read_dir(source)? {
        let name = entry?.file_name();
        all &= remove_copied(&source.join(&name), &copy.join(&name))?;
    }
    if all {
        fs::remove_dir(source)?;
    }
    Ok(all)
}

fn move_to_trash(
    source: &Path,
    cancel: &AtomicBool,
    reporter: &mut Reporter<'_>,
) -> Result<Placed, String> {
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

    let moved = move_as(source, &files_dir, trash_name, cancel, reporter);
    if moved.is_err() {
        let _ = fs::remove_file(&info_path);
    }
    moved
}

/// Deletes the `.trashinfo` of `path`, if it was directly inside `Trash/files`
/// and is not there any more.
fn forget_trashed(path: &Path) {
    if let Some(root) = trash_root()
        && path.parent() == Some(root.join("files").as_path())
        && path.symlink_metadata().is_err()
        && let Some(file_name) = path.file_name()
    {
        let mut info_name = file_name.to_os_string();
        info_name.push(".trashinfo");
        let _ = fs::remove_file(root.join("info").join(info_name));
    }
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
) -> Result<Placed, String> {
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
    let restored = move_as(trashed_file, dest_dir, orig_name, cancel, reporter)?;
    forget_trashed(trashed_file);
    Ok(restored)
}

fn delete_path(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !meta.file_type().is_symlink() && meta.is_dir() {
        fs::remove_dir_all(path).map_err(|error| error.to_string())?;
    } else {
        fs::remove_file(path).map_err(|error| error.to_string())?;
    }
    forget_trashed(path);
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
        if let Err(error) = delete_path(&path) {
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

    const LONG_AGO: i64 = 1_000_000_000;

    fn date(path: &Path) -> i64 {
        fs::symlink_metadata(path).unwrap().mtime()
    }

    /// A folder with a file, a link and a folder in it, all from long ago.
    fn old_album(parent: &Path) -> PathBuf {
        let album = parent.join("Album");
        fs::create_dir_all(album.join("Trip")).unwrap();
        fs::write(album.join("Trip/photo.jpg"), b"a photo").unwrap();
        symlink("Trip/photo.jpg", album.join("best.jpg")).unwrap();
        let dated = Command::new("touch")
            .args(["-h", "-d", &format!("@{LONG_AGO}")])
            .args(["Trip/photo.jpg", "best.jpg", "Trip", "."].map(|name| album.join(name)))
            .status();
        assert!(dated.unwrap().success());
        album
    }

    fn assert_old_album(album: &Path) {
        assert_eq!(fs::read(album.join("best.jpg")).unwrap(), b"a photo");
        for name in ["Trip/photo.jpg", "best.jpg", "Trip", "."] {
            assert_eq!(date(&album.join(name)), LONG_AGO, "{name}");
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn transfer(
        kind: TransferKind,
        source: &Path,
        destination: Option<&Path>,
        cancel: &Arc<AtomicBool>,
    ) -> TransferOutcome {
        run_transfer(
            kind,
            vec![source.to_path_buf()],
            destination.map(Path::to_path_buf),
            cancel.clone(),
            async_channel::unbounded().0,
        )
    }

    #[test]
    fn copies_keep_their_dates() {
        let root = temp_dir("dates");
        let album = old_album(&root);
        let to = create_folder(&root, "To").unwrap();
        let copied = transfer(TransferKind::Copy, &album, Some(&to), &Arc::default());
        assert!(copied.ok, "{}", copied.summary);
        assert_old_album(&to.join("Album"));
        let photo = album.join("Trip/photo.jpg");
        let copied = transfer(TransferKind::Copy, &photo, Some(&to), &Arc::default());
        assert!(copied.ok, "{}", copied.summary);
        assert_eq!(date(&to.join("photo.jpg")), LONG_AGO);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_that_forbids_writing_is_copied_and_taken_away() {
        let root = temp_dir("forbids");
        let album = old_album(&root);
        fs::set_permissions(album.join("Trip"), Permissions::from_mode(0o555)).unwrap();
        let to = create_folder(&root, "To").unwrap();
        let copied = transfer(TransferKind::Copy, &album, Some(&to), &Arc::default());
        assert!(copied.ok, "{}", copied.summary);
        let trip = to.join("Album/Trip");
        assert_eq!(fs::metadata(&trip).unwrap().mode() & 0o777, 0o555);
        assert_eq!(date(&trip), LONG_AGO);
        discard(&root);
        assert!(!root.exists());
    }

    /// The source is a pipe, so the test says how far the copy is.
    #[test]
    fn an_unfinished_copy_never_has_the_name() {
        let root = temp_dir("unfinished");
        let to = create_folder(&root, "To").unwrap();
        let source = root.join("photo.jpg");
        let made = Command::new("mkfifo").arg(&source).status();
        assert!(made.unwrap().success());
        let cancel = Arc::new(AtomicBool::new(false));
        // More than a pipe holds: once written, the copy is under way.
        let data = vec![7u8; 1024 * 1024];

        thread::scope(|scope| {
            let copy = scope.spawn(|| transfer(TransferKind::Copy, &source, Some(&to), &cancel));
            let mut pipe = OpenOptions::new().write(true).open(&source).unwrap();
            pipe.write_all(&data).unwrap();
            assert_eq!(names(&to), ["photo.jpg.part"]);
            // Someone else takes the name meanwhile, and keeps it.
            fs::write(to.join("photo.jpg"), b"other").unwrap();
            drop(pipe);
            let outcome = copy.join().unwrap();
            assert!(outcome.ok, "{}", outcome.summary);
        });
        assert_eq!(names(&to), ["photo (1).jpg", "photo.jpg"]);
        assert_eq!(fs::read(to.join("photo.jpg")).unwrap(), b"other");
        assert_eq!(fs::read(to.join("photo (1).jpg")).unwrap(), data);

        thread::scope(|scope| {
            let copy = scope.spawn(|| transfer(TransferKind::Copy, &source, Some(&to), &cancel));
            let mut pipe = OpenOptions::new().write(true).open(&source).unwrap();
            pipe.write_all(&data).unwrap();
            cancel.store(true, Ordering::Relaxed);
            drop(pipe);
            assert!(copy.join().unwrap().cancelled);
        });
        assert_eq!(names(&to), ["photo (1).jpg", "photo.jpg"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_as_long_as_can_be_is_copied() {
        let root = temp_dir("long");
        let to = create_folder(&root, "To").unwrap();
        let name = format!("{}.txt", "x".repeat(251));
        fs::write(root.join(&name), b"text").unwrap();
        let copied = transfer(
            TransferKind::Copy,
            &root.join(&name),
            Some(&to),
            &Arc::default(),
        );
        assert!(copied.ok, "{}", copied.summary);
        assert_eq!(names(&to), [name]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_move_deletes_only_what_was_copied() {
        let root = temp_dir("copied");
        let album = old_album(&root);
        let to = create_folder(&root, "To").unwrap();
        fs::write(album.join("growing.mp4"), b"half").unwrap();
        assert!(transfer(TransferKind::Copy, &album, Some(&to), &Arc::default()).ok);
        fs::write(album.join("growing.mp4"), b"half and more").unwrap();
        fs::write(album.join("new.jpg"), b"new").unwrap();
        assert!(!remove_copied(&album, &to.join("Album")).unwrap());
        assert_eq!(names(&album), ["growing.mp4", "new.jpg"]);
        assert!(!remove_copied(&album, &root.join("nothing")).unwrap());
        assert_eq!(names(&album), ["growing.mp4", "new.jpg"]);
        let _ = fs::remove_dir_all(&root);
    }

    /// Runs the tests in `drives` where `one`, `two` and `small`, which holds
    /// 1 MB, are drives. A user namespace mounts them without root.
    #[test]
    fn between_drives() {
        let namespace = ["--user", "--map-root-user", "--mount"];
        let allowed = Command::new("unshare").args(namespace).arg("true").status();
        if !allowed.is_ok_and(|status| status.success()) {
            eprintln!("no user namespaces here: nothing tested between drives");
            return;
        }
        let root = temp_dir("drives");
        let tests = Command::new("unshare")
            .args(namespace)
            .args(["sh", "-ec"])
            .arg(
                "cd \"$TMPDIR\"; mkdir one two small
                mount -t tmpfs one one; mount -t tmpfs two two
                mount -t tmpfs -o size=1m small small
                exec \"$@\"",
            )
            .arg("sh")
            .arg(std::env::current_exe().unwrap())
            .args(["--ignored", "ops::tests::drives::"])
            .env("TMPDIR", &root)
            .env("XDG_DATA_HOME", root.join("two/data"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&tests.stdout);
        assert!(tests.status.success(), "{said}");
        assert!(said.contains("4 passed"), "{said}");
        let _ = fs::remove_dir_all(&root);
    }

    mod drives {
        use super::*;

        fn drive(name: &str) -> PathBuf {
            std::env::temp_dir().join(name)
        }

        #[test]
        #[ignore = "between_drives runs it"]
        fn a_move_keeps_the_dates() {
            let album = old_album(&drive("one"));
            let to = create_folder(&drive("two"), "To").unwrap();
            let moved = transfer(TransferKind::Move, &album, Some(&to), &Arc::default());
            assert!(moved.ok, "{}", moved.summary);
            assert_eq!(names(&to), ["Album"]);
            assert_old_album(&to.join("Album"));
            assert!(!album.exists());
        }

        #[test]
        #[ignore = "between_drives runs it"]
        fn many_move_together_and_none_is_lost_to_a_cancel() {
            let from = create_folder(&drive("one"), "Many").unwrap();
            let to = create_folder(&drive("two"), "Many").unwrap();
            let mut photos: Vec<PathBuf> =
                (100..150).map(|n| from.join(format!("{n}.jpg"))).collect();
            for photo in &photos {
                fs::write(photo, b"a photo").unwrap();
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let tx = async_channel::unbounded().0;
            let moved = run_transfer(
                TransferKind::Move,
                photos.clone(),
                Some(to.clone()),
                cancel.clone(),
                tx.clone(),
            );
            assert!(moved.ok, "{}", moved.summary);
            assert_eq!(moved.created.len(), 50);
            assert_eq!(names(&to).len(), 50);
            assert!(names(&to).iter().all(|name| name.ends_with(".jpg")));
            assert!(names(&from).is_empty());

            // The photo waits for the disk when the pipe after it is cancelled.
            photos = vec![from.join("last.jpg"), from.join("pipe")];
            fs::write(&photos[0], b"a photo").unwrap();
            let made = Command::new("mkfifo").arg(&photos[1]).status();
            assert!(made.unwrap().success());
            thread::scope(|scope| {
                let sources = photos.clone();
                let run = scope.spawn(|| {
                    run_transfer(
                        TransferKind::Move,
                        sources,
                        Some(to.clone()),
                        cancel.clone(),
                        tx,
                    )
                });
                let mut pipe = OpenOptions::new().write(true).open(&photos[1]).unwrap();
                pipe.write_all(&vec![7u8; 1024 * 1024]).unwrap();
                cancel.store(true, Ordering::Relaxed);
                drop(pipe);
                assert!(run.join().unwrap().cancelled);
            });
            assert!(photos[0].exists() != to.join("last.jpg").exists());
            assert!(photos[1].symlink_metadata().is_ok());
            assert!(!names(&to).iter().any(|name| name.ends_with(".part")));
        }

        #[test]
        #[ignore = "between_drives runs it"]
        fn trash_and_restore_keep_the_dates() {
            let from = create_folder(&drive("one"), "From").unwrap();
            let album = old_album(&from);
            let trashed = transfer(TransferKind::Trash, &album, None, &Arc::default());
            assert!(trashed.ok, "{}", trashed.summary);
            assert!(names(&from).is_empty());
            let trash = trash_root().unwrap();
            assert_eq!(names(&trash.join("info")), ["Album.trashinfo"]);
            let in_trash = trash.join("files/Album");
            assert_old_album(&in_trash);

            let restored = transfer(TransferKind::Restore, &in_trash, None, &Arc::default());
            assert!(restored.ok, "{}", restored.summary);
            assert_old_album(&album);
            assert!(names(&trash.join("info")).is_empty());
            assert!(names(&trash.join("files")).is_empty());
        }

        #[test]
        #[ignore = "between_drives runs it"]
        fn a_drive_that_fills_up_keeps_nothing_and_costs_nothing() {
            let small = drive("small");
            let video = drive("one").join("video.mp4");
            fs::write(&video, vec![7u8; 2 * 1024 * 1024]).unwrap();
            for kind in [TransferKind::Copy, TransferKind::Move] {
                let refused = transfer(kind, &video, Some(&small), &Arc::default());
                assert!(
                    refused.summary.contains("Not enough space"),
                    "{}",
                    refused.summary
                );
            }
            // Each of these takes a whole page, which their sizes do not say:
            // the drive fills up on the way.
            let notes = create_folder(&drive("one"), "Notes").unwrap();
            for n in 0..400 {
                fs::write(notes.join(format!("{n}.txt")), b"note").unwrap();
            }
            for kind in [TransferKind::Copy, TransferKind::Move] {
                let failed = transfer(kind, &notes, Some(&small), &Arc::default());
                assert!(
                    failed.summary.contains("No space left"),
                    "{}",
                    failed.summary
                );
                assert!(names(&small).is_empty());
                assert_eq!(names(&notes).len(), 400);
            }
        }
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
