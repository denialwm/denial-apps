//! The apps on the phone, as their desktop entries list them, with their
//! icons found as Denial's launcher finds them: a picture in `pixmaps`, then
//! the icon themes, hicolor and Adwaita first, the largest size first.
//!
//! One app's entry ([read_entry]) also says where the app came from, and so
//! who can remove it: Droidloom, Flatpak, pacman, or an AppImage the user's
//! own entry runs.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use denial_look::words::{Language, language};

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// The desktop entry's id: "dev.denial.Settings.desktop".
    pub id: String,
    pub name: String,
    pub startup_wm_class: Option<String>,
    pub desktop_file: PathBuf,
    pub icon: Option<PathBuf>,
    /// For an Android app Droidloom put in the launcher: its package and
    /// launcher activity.
    pub android: Option<Android>,
    /// A camera that Denial shows over the lock screen without the PIN: its
    /// entry says so from a folder only root writes.
    pub over_lock: bool,
}

/// An app that can draw the always-on display.
#[derive(Clone, Debug, PartialEq)]
pub struct AlwaysOn {
    pub app: App,
    /// The user unit that draws it.
    pub unit: String,
}

impl AlwaysOn {
    /// Its desktop entry's id without `.desktop`, as Denial's settings and
    /// the app's surface name it.
    pub fn id(&self) -> &str {
        self.app.short_id()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Android {
    pub package: String,
    pub component: Option<String>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// The user's data folder.
pub(crate) fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".local/share")))
}

/// The user's Flatpak installation.
fn user_flatpak() -> Option<PathBuf> {
    data_home().map(|data| data.join("flatpak"))
}

const SYSTEM_FLATPAK: &str = "/var/lib/flatpak";

/// The data folders, the user's first, then the system's, then Flatpak's
/// exports as Denial's launcher reads them.
fn data_dirs() -> Vec<PathBuf> {
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    let flatpaks = user_flatpak()
        .into_iter()
        .chain([PathBuf::from(SYSTEM_FLATPAK)])
        .map(|flatpak| flatpak.join("exports/share"));
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in data_home()
        .into_iter()
        .chain(
            system
                .split(':')
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from),
        )
        .chain(flatpaks)
    {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

impl App {
    /// The entry's id without `.desktop`, as Denial's settings name apps.
    pub fn short_id(&self) -> &str {
        self.id.strip_suffix(".desktop").unwrap_or(&self.id)
    }
}

/// The apps the launcher would show, by name.
pub fn read() -> Vec<App> {
    let dirs = data_dirs();
    let mut apps = each(&dirs, |id, path| entry(id, path, &dirs));
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

/// The apps that can draw the always-on display, by name: those whose entry
/// names a user unit for it, in the launcher or not.
pub fn always_on() -> Vec<AlwaysOn> {
    let dirs = data_dirs();
    let mut apps = each(&dirs, |id, path| {
        let text = std::fs::read_to_string(path).ok()?;
        always_on_of(id, path, &fields(&text), &dirs)
    });
    apps.sort_by_key(|app| app.app.name.to_lowercase());
    apps
}

fn always_on_of(
    id: &str,
    path: &Path,
    fields: &std::collections::HashMap<&str, &str>,
    dirs: &[PathBuf],
) -> Option<AlwaysOn> {
    let unit = *fields.get("X-Denial-AlwaysOn")?;
    if !denial_wallpaper::units::is_service(unit) {
        eprintln!(
            "settings: {}: X-Denial-AlwaysOn={unit} is no service",
            path.display()
        );
        return None;
    }
    Some(AlwaysOn {
        app: described(id, path, fields, dirs)?,
        unit: unit.to_owned(),
    })
}

/// What `read` makes of the desktop entries, by id and file: of those with
/// one id, the first folder's.
fn each<T>(dirs: &[PathBuf], read: impl Fn(&str, &Path) -> Option<T>) -> Vec<T> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let mut entries = Vec::new();
        collect(&dir.join("applications"), "", &mut entries);
        for (id, path) in entries {
            // An entry in an earlier folder hides one with its id after.
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(app) = read(&id, &path) {
                apps.push(app);
            }
        }
    }
    apps
}

/// The desktop entries under `folder`, with their ids: a subfolder's name
/// and a dash before the file's.
fn collect(folder: &Path, prefix: &str, entries: &mut Vec<(String, PathBuf)>) {
    let Ok(read) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            collect(&path, &format!("{prefix}{name}-"), entries);
        } else if name.ends_with(".desktop") {
            entries.push((format!("{prefix}{name}"), path));
        }
    }
}

/// The `[Desktop Entry]` group's keys.
fn fields(text: &str) -> std::collections::HashMap<&str, &str> {
    let mut fields = std::collections::HashMap::new();
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry && let Some((key, value)) = line.split_once('=') {
            fields.entry(key.trim()).or_insert(value.trim());
        }
    }
    fields
}

/// The name in the app's language.
fn localized<'a>(fields: &std::collections::HashMap<&str, &'a str>, key: &str) -> Option<&'a str> {
    let local = match language() {
        Language::Chinese => [format!("{key}[zh_CN]"), format!("{key}[zh]")]
            .into_iter()
            .find_map(|key| fields.get(key.as_str()).copied()),
        Language::English => None,
    };
    local.or_else(|| fields.get(key).copied())
}

fn entry(id: &str, path: &Path, dirs: &[PathBuf]) -> Option<App> {
    let text = std::fs::read_to_string(path).ok()?;
    app_of(id, path, &fields(&text), dirs)
}

fn app_of(
    id: &str,
    path: &Path,
    fields: &std::collections::HashMap<&str, &str>,
    dirs: &[PathBuf],
) -> Option<App> {
    if fields.get("NoDisplay") == Some(&"true") {
        return None;
    }
    described(id, path, fields, dirs)
}

/// The app an entry describes, in the launcher or not; none for one that is
/// not for Denial.
fn described(
    id: &str,
    path: &Path,
    fields: &std::collections::HashMap<&str, &str>,
    dirs: &[PathBuf],
) -> Option<App> {
    let yes = |key| fields.get(key).is_some_and(|value| *value == "true");
    let lists_denial = |key| {
        fields
            .get(key)
            .map(|list| list.split(';').any(|desktop| desktop == "Denial"))
    };
    if fields.get("Type") != Some(&"Application")
        || yes("Hidden")
        || lists_denial("OnlyShowIn") == Some(false)
        || lists_denial("NotShowIn") == Some(true)
    {
        return None;
    }
    let name = localized(fields, "Name")?;
    Some(App {
        id: id.to_owned(),
        desktop_file: path.to_owned(),
        name: name.to_owned(),
        startup_wm_class: fields
            .get("StartupWMClass")
            .map(|class| (*class).to_owned()),
        icon: fields
            .get("Icon")
            .filter(|icon| !icon.is_empty())
            .and_then(|icon| icon_path(icon, dirs)),
        android: fields
            .get("X-Droidloom-Package")
            .filter(|_| yes("X-Droidloom-Managed"))
            .map(|package| Android {
                package: (*package).to_owned(),
                component: fields
                    .get("X-Droidloom-Component")
                    .map(|component| (*component).to_owned()),
            }),
        over_lock: fields.get("X-Denial-LockScreen") == Some(&"camera")
            && ["/usr/share/applications", "/usr/local/share/applications"]
                .iter()
                .any(|folder| path.parent() == Some(Path::new(folder))),
    })
}

/// The entry with id `id` the launcher shows, and the one it hides with the
/// same id in a later folder, if any: a user's copy of a system entry.
fn entry_files(id: &str, dirs: &[PathBuf]) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut found = dirs.iter().filter_map(|dir| {
        let mut entries = Vec::new();
        collect(&dir.join("applications"), "", &mut entries);
        entries
            .into_iter()
            .find(|(each, _)| each == id)
            .map(|(_, path)| path)
    });
    (found.next(), found.next())
}

/// The app with id `id`, as the launcher shows it.
pub fn find(id: &str) -> Option<App> {
    let dirs = data_dirs();
    let (path, _) = entry_files(id, &dirs);
    entry(id, &path?, &dirs)
}

/// The program Packages' entry runs, when Packages is installed.
pub fn packages_program() -> Option<String> {
    let dirs = data_dirs();
    let (path, _) = entry_files("org.denialwm.Packages.desktop", &dirs);
    let text = std::fs::read_to_string(path?).ok()?;
    program_of(fields(&text).get("Exec")?)
}

/// Where an app came from, and so who can remove it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Droidloom put it there; its screen is the Android app's.
    Droidloom,
    /// Flatpak installed it, for the user only or for everyone.
    Flatpak { id: String, user: bool },
    /// The user's own entry runs this AppImage of theirs.
    AppImage { file: PathBuf, bytes: u64 },
    /// An entry in a system folder: a package installed it, when Packages'
    /// service says which ([Entry::system_file] is the file to ask about).
    System,
    /// The user's own entry, running something else.
    Own,
}

/// One app's entry, as its screen in Settings shows it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub app: App,
    pub comment: Option<String>,
    /// What it runs, as the entry says.
    pub exec: String,
    /// Its own shortcuts' names, in their order.
    pub shortcuts: Vec<String>,
    /// The entry's text without its translations and comments.
    pub text: String,
    pub origin: Origin,
    /// The system entry with the same id the user's entry hides, if it
    /// does: the system's package is then the app's.
    pub hides: Option<PathBuf>,
}

impl Entry {
    /// The file in a system folder a package would own: the entry itself,
    /// or the one the user's copy hides.
    pub fn system_file(&self) -> Option<&Path> {
        match self.origin {
            Origin::System => Some(&self.app.desktop_file),
            Origin::Own => self.hides.as_deref(),
            _ => None,
        }
    }
}

/// The lines of an entry shown on its screen at most.
const SHOWN_LINES: usize = 200;

/// Reads the app with id `id`: what its screen shows and where it came from.
pub fn read_entry(id: &str) -> Option<Entry> {
    let dirs = data_dirs();
    let (path, hidden) = entry_files(id, &dirs);
    let path = path?;
    let text = std::fs::read_to_string(&path).ok()?;
    let fields = fields(&text);
    let app = app_of(id, &path, &fields, &dirs)?;
    let data_home = data_home();
    let in_user_folder = data_home
        .as_ref()
        .is_some_and(|data| path.starts_with(data.join("applications")));
    let origin = origin(&app, &fields, &path, in_user_folder);
    let hides = match origin {
        Origin::Own => hidden.filter(|hidden| {
            data_home
                .as_ref()
                .is_none_or(|data| !hidden.starts_with(data))
        }),
        _ => None,
    };
    Some(Entry {
        comment: localized(&fields, "Comment").map(str::to_owned),
        exec: fields.get("Exec").copied().unwrap_or_default().to_owned(),
        shortcuts: shortcuts(&text),
        text: shown_text(&text),
        app,
        origin,
        hides,
    })
}

fn origin(
    app: &App,
    fields: &std::collections::HashMap<&str, &str>,
    path: &Path,
    in_user_folder: bool,
) -> Origin {
    if app.android.is_some() {
        return Origin::Droidloom;
    }
    if let Some(id) = fields.get("X-Flatpak").filter(|id| !id.is_empty()) {
        let user = user_flatpak().is_some_and(|flatpak| path.starts_with(flatpak));
        if user || path.starts_with(SYSTEM_FLATPAK) {
            return Origin::Flatpak {
                id: (*id).to_owned(),
                user,
            };
        }
    }
    if !in_user_folder {
        return Origin::System;
    }
    let program = fields
        .get("TryExec")
        .map(|program| (*program).to_owned())
        .or_else(|| fields.get("Exec").and_then(|exec| program_of(exec)));
    match program.and_then(|program| own_appimage(Path::new(&program))) {
        Some((file, bytes)) => Origin::AppImage { file, bytes },
        None => Origin::Own,
    }
}

/// The program an `Exec` line runs: its first word, quotes taken off, past
/// `env` and the variables it sets.
fn program_of(exec: &str) -> Option<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => word.extend(chars.next()),
            ' ' | '\t' if !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            _ => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    let mut words = words.into_iter().peekable();
    if words
        .peek()
        .is_some_and(|first| first == "env" || first.ends_with("/env"))
    {
        words.next();
        while words.peek().is_some_and(|word| word.contains('=')) {
            words.next();
        }
    }
    words.next()
}

/// `program`, with its size, when it is an AppImage the user owns in their
/// home folder.
fn own_appimage(program: &Path) -> Option<(PathBuf, u64)> {
    let named = program
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("appimage"));
    if !named || !program.is_absolute() || !program.starts_with(home()?) {
        return None;
    }
    let metadata = std::fs::symlink_metadata(program).ok()?;
    let mine = metadata.uid() == unsafe { libc::getuid() };
    (metadata.is_file() && mine).then(|| (program.to_owned(), metadata.len()))
}

/// The names of the entry's own shortcuts, in the order `Actions` lists
/// them.
fn shortcuts(text: &str) -> Vec<String> {
    let fields = fields(text);
    let Some(actions) = fields.get("Actions") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for action in actions.split(';').filter(|action| !action.is_empty()) {
        let group = format!("[Desktop Action {action}]");
        let mut in_group = false;
        let mut group_fields = std::collections::HashMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_group = line == group;
            } else if in_group && let Some((key, value)) = line.split_once('=') {
                group_fields.entry(key.trim()).or_insert(value.trim());
            }
        }
        if let Some(name) = localized(&group_fields, "Name") {
            names.push(name.to_owned());
        }
    }
    names
}

/// The entry as its screen shows it: without comments, blank lines and the
/// translations (`Name[de]=`), at most [SHOWN_LINES] lines.
fn shown_text(text: &str) -> String {
    let mut shown: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| {
            let key = line.split_once('=').map(|(key, _)| key.trim());
            !line.trim().is_empty()
                && !line.trim_start().starts_with('#')
                && !key.is_some_and(|key| key.ends_with(']'))
        })
        .collect();
    let more = shown.len() > SHOWN_LINES;
    shown.truncate(SHOWN_LINES);
    let mut text = shown.join("\n");
    if more {
        text.push_str("\n…");
    }
    text
}

/// Moves `path` to the user's trash, as the freedesktop.org Trash
/// specification says, so that a file manager can put it back. Only within
/// the filesystem of the user's data folder: a file on another one is left
/// where it is.
pub fn trash(path: &Path) -> Result<(), String> {
    trash_into(&data_home().ok_or("no home folder")?.join("Trash"), path)
}

fn trash_into(trash: &Path, path: &Path) -> Result<(), String> {
    let (files, info) = (trash.join("files"), trash.join("info"));
    for dir in [&files, &info] {
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    }
    let name = path
        .file_name()
        .ok_or_else(|| format!("{} has no name", path.display()))?
        .to_string_lossy()
        .into_owned();
    let date = local_now();
    for n in 1..1000 {
        let taken = match n {
            1 => name.clone(),
            n => format!("{name}.{n}"),
        };
        let info_file = info.join(format!("{taken}.trashinfo"));
        // The info file claims the name; one already there means taken.
        let mut written = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_file)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("{}: {error}", info_file.display())),
        };
        let record = format!(
            "[Trash Info]\nPath={}\nDeletionDate={date}\n",
            escape_path(path)
        );
        use std::io::Write;
        if let Err(error) = written.write_all(record.as_bytes()) {
            let _ = std::fs::remove_file(&info_file);
            return Err(format!("{}: {error}", info_file.display()));
        }
        let target = files.join(&taken);
        if target.exists() {
            let _ = std::fs::remove_file(&info_file);
            continue;
        }
        return match std::fs::rename(path, &target) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&info_file);
                Err(format!("{}: {error}", path.display()))
            }
        };
    }
    Err(format!("the trash has too many files named {name}"))
}

/// `path` as the trash records it: absolute, with bytes outside the
/// unreserved ones and `/` in percent escapes.
fn escape_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut escaped = String::new();
    for byte in path.as_os_str().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                escaped.push(*byte as char)
            }
            _ => escaped.push_str(&format!("%{byte:02X}")),
        }
    }
    escaped
}

/// The local time now, as the trash records it: `2026-12-19T14:05:00`.
fn local_now() -> String {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&now, &mut tm) };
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

const PICTURES: [&str; 3] = ["png", "svg", "jpg"];

/// The file of the icon named `icon`, or `icon` itself when it is a path.
fn icon_path(icon: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    if icon.starts_with('/') {
        return Path::new(icon).is_file().then(|| PathBuf::from(icon));
    }
    for dir in dirs {
        for extension in PICTURES {
            let picture = dir.join(format!("pixmaps/{icon}.{extension}"));
            if picture.is_file() {
                return Some(picture);
            }
        }
        let icons = dir.join("icons");
        let mut themes = vec![icons.join("hicolor"), icons.join("Adwaita")];
        if let Ok(read) = std::fs::read_dir(&icons) {
            themes.extend(read.flatten().map(|entry| entry.path()));
        }
        for theme in themes {
            if let Some(found) = in_theme(&theme, icon) {
                return Some(found);
            }
        }
    }
    None
}

/// `icon` in a theme, the sharpest at the size Settings draws it: a picture
/// of 128 pixels or more, then the largest drawing, then the largest
/// smaller picture. GPUI draws a drawing at its own size. Themes keep their folders by size
/// then kind (hicolor's `48x48/apps`) or by kind then size (Breeze's
/// `apps/48`).
fn in_theme(theme: &Path, icon: &str) -> Option<PathBuf> {
    let size = |name: &str| match name {
        "scalable" => Some(512),
        _ => name.split('x').next()?.parse::<u32>().ok(),
    };
    let folders = |path: &Path| {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            })
            .collect::<Vec<_>>()
    };
    let mut found: Vec<((u8, u32), PathBuf)> = Vec::new();
    for (outer, path) in folders(theme) {
        for (inner, folder) in folders(&path) {
            let Some(pixels) = size(&outer).or_else(|| size(&inner)) else {
                continue;
            };
            for extension in PICTURES {
                let file = folder.join(format!("{icon}.{extension}"));
                if file.is_file() {
                    let rank = match (extension, pixels) {
                        (_, 128..) if extension != "svg" => (2, pixels),
                        ("svg", _) => (1, pixels),
                        _ => (0, pixels),
                    };
                    found.push((rank, file));
                }
            }
        }
    }
    found
        .into_iter()
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, file)| file)
}

#[cfg(test)]
mod tests {
    use super::{
        always_on_of, described, escape_path, fields, program_of, shortcuts, shown_text, trash_into,
    };
    use std::path::Path;

    #[test]
    fn only_a_system_entry_opens_over_the_lock_screen() {
        let text = "[Desktop Entry]\nType=Application\nName=Cam\nX-Denial-LockScreen=camera\n";
        let over_lock = |path: &str| {
            described("cam.desktop", Path::new(path), &fields(text), &[])
                .unwrap()
                .over_lock
        };
        assert!(over_lock("/usr/share/applications/cam.desktop"));
        assert!(over_lock("/usr/local/share/applications/cam.desktop"));
        assert!(!over_lock("/home/me/.local/share/applications/cam.desktop"));
    }

    #[test]
    fn an_always_on_app_names_a_plain_service() {
        let read = |lines: &str| {
            let text = format!("[Desktop Entry]\nType=Application\nName=Pet\n{lines}");
            let path = Path::new("/a/org.example.Pet.desktop");
            always_on_of("org.example.Pet.desktop", path, &fields(&text), &[])
        };
        let pet = read("NoDisplay=true\nX-Denial-AlwaysOn=pet.service\n").unwrap();
        assert_eq!(
            (pet.id(), pet.unit.as_str()),
            ("org.example.Pet", "pet.service")
        );
        for wrong in ["pet", "../pet.service", "--now.service", "a b.service", ""] {
            assert!(
                read(&format!("X-Denial-AlwaysOn={wrong}\n")).is_none(),
                "{wrong}"
            );
        }
        assert!(read("").is_none());
        assert!(read("X-Denial-AlwaysOn=pet.service\nHidden=true\n").is_none());
    }

    #[test]
    fn trash_keeps_where_each_file_was() {
        let root = std::env::temp_dir().join(format!("settings-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let trash = root.join("Trash");
        for _ in 0..2 {
            let file = root.join("A b.AppImage");
            std::fs::write(&file, "x").unwrap();
            trash_into(&trash, &file).unwrap();
            assert!(!file.exists());
        }
        assert!(trash.join("files/A b.AppImage").is_file());
        assert!(trash.join("files/A b.AppImage.2").is_file());
        let info = std::fs::read_to_string(trash.join("info/A b.AppImage.2.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath=/"));
        assert!(info.contains("A%20b.AppImage\nDeletionDate="));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_program_is_the_first_word_past_env() {
        assert_eq!(
            program_of(r#""/home/me/Apps/My App.AppImage" %U"#).as_deref(),
            Some("/home/me/Apps/My App.AppImage")
        );
        assert_eq!(
            program_of("env DESKTOPINTEGRATION=1 /home/me/a.AppImage --no-sandbox").as_deref(),
            Some("/home/me/a.AppImage")
        );
        assert_eq!(program_of("firefox %u").as_deref(), Some("firefox"));
        assert_eq!(program_of("  ").as_deref(), None);
    }

    #[test]
    fn shown_text_leaves_out_translations_and_comments() {
        let text =
            "# A comment\n[Desktop Entry]\nName=Firefox\nName[de]=Firefox\n\nExec=firefox %u\n";
        assert_eq!(
            shown_text(text),
            "[Desktop Entry]\nName=Firefox\nExec=firefox %u"
        );
    }

    #[test]
    fn shortcuts_follow_the_actions_order() {
        let text = "[Desktop Entry]\nName=Browser\nActions=private;window;\n\n\
            [Desktop Action window]\nName=New Window\nExec=b --new\n\n\
            [Desktop Action private]\nName=New Private Window\nExec=b --private\n";
        assert_eq!(shortcuts(text), ["New Private Window", "New Window"]);
    }

    #[test]
    fn trash_paths_are_escaped() {
        assert_eq!(
            escape_path(Path::new("/home/me/My App.AppImage")),
            "/home/me/My%20App.AppImage"
        );
    }

    /// Says where each app came from: `cargo test -- --ignored --nocapture
    /// reads_origins`, as the session's user.
    #[test]
    #[ignore]
    fn reads_origins() {
        for app in super::read() {
            if let Some(entry) = super::read_entry(&app.id) {
                println!(
                    "{} {:?} system file {:?} shortcuts {:?}",
                    app.id,
                    entry.origin,
                    entry.system_file(),
                    entry.shortcuts
                );
            }
        }
    }

    /// Lists the apps on a phone: `cargo test -- --ignored --nocapture
    /// lists_apps`, as the session's user.
    #[test]
    #[ignore]
    fn lists_apps() {
        for app in super::read() {
            println!("{} {} {:?}", app.id, app.name, app.icon);
        }
    }
}
