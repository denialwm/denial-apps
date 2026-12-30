//! libalpm, configured from pacman.conf as pacman is.
//!
//! Search, details and previews read a copy of the package databases, kept
//! in the service's own folder: its `local` is a link to the system's
//! installed packages, its `sync` the copy, which the service refreshes as
//! often as it likes. The system's own databases move only with a
//! transaction, and only together with the upgrade, so the system is never
//! partly upgraded. A transaction is first prepared again on the system's
//! databases; when it would do anything else than the plan the user
//! approved, it stops before touching a file.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use alpm::{
    Alpm, AnyDownloadEvent, AnyEvent, AnyQuestion, CommitData, Conflict, DownloadEvent,
    DownloadResult, Event, LogLevel, Package, PackageReason, Pkg, PrepareData, Progress, Question,
    SigLevel, TransFlag, Usage,
};
use pacmanconf::{Config, Options};

use denial_packages::{CHANGED, Change, Details, Found, Kind, Plan};

/// A refresh asked for sooner than this after the last one does nothing.
const MIN_REFRESH: Duration = Duration::from_secs(60);
/// The most packages a search returns.
const MAX_FOUND: usize = 300;
/// Where packages put their libalpm hooks; pacman adds it to every handle
/// before pacman.conf's HookDir (`SYSHOOKDIR`).
const SYSTEM_HOOKS: &str = "/usr/share/libalpm/hooks/";

/// What a transaction tells while it runs.
pub trait Report: Send + Sync + 'static {
    /// `stage` is "refresh", "download", "install", "remove", "hooks" or
    /// "done"; `percent` covers the stage, `current` of `total` counts its
    /// packages or hooks.
    fn progress(&self, stage: &str, package: &str, percent: u32, current: u32, total: u32);
    /// A line pacman would print: a scriptlet's output, a warning, a
    /// `.pacnew` kept.
    fn message(&self, text: &str);
}

/// pacman.conf.
#[derive(Clone)]
pub struct Conf {
    pacman: Config,
    /// Each repository's `CacheServer`s, by its name: pacmanconf 3.1 leaves
    /// them out.
    cache_servers: HashMap<String, Vec<String>>,
}

/// pacman.conf, read through `pacman-conf` with its includes.
pub fn config() -> Result<Conf, String> {
    read(&Config::options())
}

fn read(options: &Options) -> Result<Conf, String> {
    let failed = |error: pacmanconf::Error| format!("reading pacman.conf: {error}");
    let text = options.expand().map_err(failed)?;
    Ok(Conf {
        pacman: text.parse().map_err(failed)?,
        cache_servers: cache_servers(&text),
    })
}

/// The `CacheServer` lines of what `pacman-conf` prints.
fn cache_servers(text: &str) -> HashMap<String, Vec<String>> {
    let mut servers: HashMap<String, Vec<String>> = HashMap::new();
    let mut section = "";
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if let Some(url) = line.strip_prefix("CacheServer = ") {
            servers
                .entry(section.to_owned())
                .or_default()
                .push(url.to_owned());
        }
    }
    servers
}

/// libalpm with pacman.conf, its databases in `db_path`.
fn open(conf: &Conf, db_path: &str, log_file: &str, sandbox: bool) -> Result<Alpm, String> {
    let mut handle = Alpm::new(conf.pacman.root_dir.as_str(), db_path)
        .map_err(|error| format!("libalpm: {error}"))?;
    let mut conf = conf.clone();
    conf.pacman.log_file = log_file.to_owned();
    if !sandbox {
        conf.pacman.download_user = None;
    }
    handle.set_log_cb((), |level, text, _| {
        trouble(level, text);
    });
    configure(&mut handle, &conf).map_err(|error| format!("configuring libalpm: {error}"))?;
    handle.set_question_cb((), |question, _| answer(question));
    Ok(handle)
}

/// An error or a warning of libalpm's, None for the rest of its log. The
/// journal keeps each.
fn trouble(level: LogLevel, text: &str) -> Option<&str> {
    if !level.intersects(LogLevel::ERROR | LogLevel::WARNING) {
        return None;
    }
    let line = text.trim_end();
    eprintln!("denial-packages: {line}");
    Some(line)
}

/// Sets `HTTP_USER_AGENT` for libalpm's libcurl downloads when the
/// environment does not already carry one, matching pacman's own format.
/// Call at startup before spawning threads.
pub fn ensure_user_agent() {
    if std::env::var_os("HTTP_USER_AGENT").is_some_and(|value| !value.is_empty()) {
        return;
    }
    let agent = user_agent();
    // SAFETY: called once from main() before spawning any background threads.
    unsafe { std::env::set_var("HTTP_USER_AGENT", agent) };
}

fn user_agent() -> String {
    let (sysname, machine) = utsname();
    let pacman = pacman_version();
    format_user_agent(pacman.as_deref(), &sysname, &machine, alpm::version())
}

fn format_user_agent(pacman: Option<&str>, sysname: &str, machine: &str, alpm: &str) -> String {
    match pacman {
        Some(version) => format!("pacman/{version} ({sysname} {machine}) libalpm/{alpm}"),
        None => format!(
            "denial-packages/{} ({sysname} {machine}) libalpm/{alpm}",
            env!("CARGO_PKG_VERSION")
        ),
    }
}

fn pacman_version() -> Option<String> {
    let output = std::process::Command::new("pacman")
        .arg("--version")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    pacman_version_from(&stdout).map(str::to_owned)
}

fn pacman_version_from(output: &str) -> Option<&str> {
    let rest = output.split_once("Pacman v")?.1;
    let version = rest.split_whitespace().next()?;
    (!version.is_empty()).then_some(version)
}

fn utsname() -> (String, String) {
    // SAFETY: libc::uname initializes the zeroed struct on success.
    unsafe {
        let mut un: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut un) == 0 {
            let text = |buf: &[libc::c_char]| {
                std::ffi::CStr::from_ptr(buf.as_ptr())
                    .to_string_lossy()
                    .into_owned()
            };
            return (text(&un.sysname), text(&un.machine));
        }
    }
    ("Linux".into(), std::env::consts::ARCH.into())
}

/// System hooks first, then pacman.conf's HookDir, without repeating the
/// system directory if pacman.conf already lists it.
fn hook_dirs(configured: &[String]) -> Vec<&str> {
    let system = SYSTEM_HOOKS.trim_end_matches('/');
    let mut dirs = vec![SYSTEM_HOOKS];
    for dir in configured {
        if dir.trim_end_matches('/') != system {
            dirs.push(dir.as_str());
        }
    }
    dirs
}

/// Everything of pacman.conf that libalpm takes.
fn configure(handle: &mut Alpm, conf: &Conf) -> alpm::Result<()> {
    let Conf {
        pacman: conf,
        cache_servers,
    } = conf;
    handle.set_cachedirs(conf.cache_dir.iter())?;
    // pacman adds the packages' own hooks before pacman.conf's HookDir,
    // which names only /etc/pacman.d/hooks: without them no transaction
    // would update the desktop and icon caches or reload systemd.
    handle.set_hookdirs(hook_dirs(&conf.hook_dir).into_iter())?;
    handle.set_gpgdir(conf.gpg_dir.as_str())?;
    handle.set_logfile(conf.log_file.as_str())?;
    handle.set_ignorepkgs(conf.ignore_pkg.iter())?;
    handle.set_ignoregroups(conf.ignore_group.iter())?;
    handle.set_architectures(conf.architecture.iter())?;
    handle.set_noupgrades(conf.no_upgrade.iter())?;
    handle.set_noextracts(conf.no_extract.iter())?;
    handle.set_default_siglevel(sig_level(&conf.sig_level))?;
    handle.set_local_file_siglevel(sig_level(&conf.local_file_sig_level))?;
    handle.set_remote_file_siglevel(sig_level(&conf.remote_file_sig_level))?;
    handle.set_use_syslog(conf.use_syslog);
    handle.set_check_space(conf.check_space);
    handle.set_disable_dl_timeout(conf.disable_download_timeout);
    handle.set_parallel_downloads(conf.parallel_downloads.max(1) as u32);
    handle.set_disable_sandbox_filesystem(conf.disable_sandbox_filesystem || conf.disable_sandbox);
    handle.set_disable_sandbox_syscalls(conf.disable_sandbox_syscalls || conf.disable_sandbox);
    handle.set_sandbox_user(conf.download_user.clone())?;
    for repo in &conf.repos {
        let level = if repo.sig_level.is_empty() {
            SigLevel::USE_DEFAULT
        } else {
            sig_level(&repo.sig_level)
        };
        let db = handle.register_syncdb_mut(repo.name.as_str(), level)?;
        // Tried before the servers, and for packages only; a file missing
        // there is no error. The alpm crate has no call for them.
        for url in cache_servers.get(&repo.name).into_iter().flatten() {
            let url = CString::new(url.as_str()).expect("a line of text");
            // SAFETY: the handle holds db, and libalpm copies the address.
            let ret = unsafe { alpm_sys::alpm_db_add_cache_server(db.as_ptr(), url.as_ptr()) };
            if ret != 0 {
                return Err(handle.last_error());
            }
        }
        db.set_servers(repo.servers.iter())?;
        db.set_usage(usage(&repo.usage))?;
    }
    Ok(())
}

/// A SigLevel as pacman-conf prints it: each half named, "PackageRequired
/// DatabaseOptional"; TrustedOnly is what is left without TrustAll.
fn sig_level(levels: &[String]) -> SigLevel {
    let mut level = SigLevel::NONE;
    for each in levels {
        match each.as_str() {
            "PackageNever" => level.remove(SigLevel::PACKAGE | SigLevel::PACKAGE_OPTIONAL),
            "PackageOptional" => level.insert(SigLevel::PACKAGE | SigLevel::PACKAGE_OPTIONAL),
            "PackageRequired" => {
                level.insert(SigLevel::PACKAGE);
                level.remove(SigLevel::PACKAGE_OPTIONAL);
            }
            "PackageTrustedOnly" => {
                level.remove(SigLevel::PACKAGE_MARGINAL_OK | SigLevel::PACKAGE_UNKNOWN_OK)
            }
            "PackageTrustAll" => {
                level.insert(SigLevel::PACKAGE_MARGINAL_OK | SigLevel::PACKAGE_UNKNOWN_OK)
            }
            "DatabaseNever" => level.remove(SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL),
            "DatabaseOptional" => level.insert(SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL),
            "DatabaseRequired" => {
                level.insert(SigLevel::DATABASE);
                level.remove(SigLevel::DATABASE_OPTIONAL);
            }
            "DatabaseTrustedOnly" => {
                level.remove(SigLevel::DATABASE_MARGINAL_OK | SigLevel::DATABASE_UNKNOWN_OK)
            }
            "DatabaseTrustAll" => {
                level.insert(SigLevel::DATABASE_MARGINAL_OK | SigLevel::DATABASE_UNKNOWN_OK)
            }
            _ => {}
        }
    }
    level
}

/// A repository's Usage; all of it when pacman.conf names none.
fn usage(names: &[String]) -> Usage {
    let usage = names.iter().fold(Usage::NONE, |usage, name| {
        usage
            | match name.as_str() {
                "Sync" => Usage::SYNC,
                "Search" => Usage::SEARCH,
                "Install" => Usage::INSTALL,
                "Upgrade" => Usage::UPGRADE,
                "All" => Usage::ALL,
                _ => Usage::NONE,
            }
    });
    if usage == Usage::NONE {
        Usage::ALL
    } else {
        usage
    }
}

/// pacman's own answers, except a conflict, which removes the package in
/// the way: the plan shows that removal, and a transaction runs only as
/// planned.
fn answer(question: AnyQuestion) {
    match question.question() {
        Question::Replace(replace) => replace.set_replace(true),
        Question::Conflict(mut conflict) => conflict.set_remove(true),
        Question::Corrupted(mut corrupted) => corrupted.set_remove(true),
        // Never leave packages behind to get past a dependency.
        Question::RemovePkgs(mut remove) => remove.set_skip(false),
        // Keys come with the keyring packages, never from a key server.
        Question::ImportKey(mut import) => import.set_import(false),
        Question::InstallIgnorepkg(mut ignored) => ignored.set_install(false),
        // The first provider, as pacman's default.
        Question::SelectProvider(_) => {}
    }
}

/// The copy's folder: `sync` of its own, `local` a link to the system's.
/// A system database newer than the copy's, as after `pacman -Sy` in a
/// terminal, replaces it.
fn prepare_copy(dir: &Path, real: &Path) -> io::Result<()> {
    let sync = dir.join("sync");
    fs::create_dir_all(&sync)?;
    let local = dir.join("local");
    let target = real.join("local");
    if fs::read_link(&local).ok().as_deref() != Some(target.as_path()) {
        match fs::remove_file(&local) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        std::os::unix::fs::symlink(&target, &local)?;
    }
    let Ok(entries) = fs::read_dir(real.join("sync")) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let from = entry.path();
        // A database and its signature, which SigLevel may require.
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".db") && !name.ends_with(".db.sig") {
            continue;
        }
        let to = sync.join(entry.file_name());
        let Some(time) = modified(&from) else {
            continue;
        };
        if Some(time) > modified(&to) {
            fs::copy(&from, &to)?;
            // libalpm asks the mirror for what changed since this date.
            fs::File::options()
                .write(true)
                .open(&to)?
                .set_modified(time)?;
        }
    }
    Ok(())
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

/// Search, details and plans, on the copy.
pub struct Reader {
    conf: Conf,
    dir: PathBuf,
    sandbox: bool,
    handle: Option<Alpm>,
    /// When the installed packages last changed, as the handle saw them.
    stamp: Option<SystemTime>,
    refreshed: Option<Instant>,
}

impl Reader {
    /// `sandbox`: download as pacman.conf's DownloadUser, which only root
    /// can.
    pub fn new(conf: Conf, dir: PathBuf, sandbox: bool) -> Result<Reader, String> {
        prepare_copy(&dir, Path::new(&conf.pacman.db_path))
            .map_err(|error| format!("preparing {}: {error}", dir.display()))?;
        Ok(Reader {
            conf,
            dir,
            sandbox,
            handle: None,
            stamp: None,
            refreshed: None,
        })
    }

    fn local_stamp(&self) -> Option<SystemTime> {
        modified(&Path::new(&self.conf.pacman.db_path).join("local"))
    }

    /// The handle, opened again when the installed packages changed.
    fn handle(&mut self) -> Result<&mut Alpm, String> {
        let stamp = self.local_stamp();
        if self.handle.is_none() || stamp != self.stamp {
            prepare_copy(&self.dir, Path::new(&self.conf.pacman.db_path))
                .map_err(|error| format!("preparing {}: {error}", self.dir.display()))?;
            let dir = self.dir.to_string_lossy().into_owned();
            self.handle = Some(open(&self.conf, &dir, "/dev/null", self.sandbox)?);
            self.stamp = stamp;
        }
        Ok(self.handle.as_mut().expect("opened above"))
    }

    /// Downloads the repositories' databases into the copy.
    pub fn refresh(&mut self) -> Result<(), String> {
        if self.refreshed.is_some_and(|at| at.elapsed() < MIN_REFRESH) {
            return Ok(());
        }
        let handle = self.handle()?;
        handle
            .syncdbs_mut()
            .update(false)
            .map_err(|error| format!("refreshing the databases: {error}"))?;
        self.handle = None;
        self.refreshed = Some(Instant::now());
        Ok(())
    }

    pub fn search(&mut self, query: &str) -> Result<Vec<Found>, String> {
        let terms: Vec<String> = query.split_whitespace().map(escape).collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let handle = self.handle()?;
        let mut found = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for db in handle.syncdbs() {
            let hits = db
                .search(terms.iter())
                .map_err(|error| format!("searching: {error}"))?;
            for pkg in hits.iter() {
                if seen.insert(pkg.name().to_owned()) {
                    found.push(found_sync(handle, pkg));
                }
            }
        }
        // Installed packages no repository has.
        let local = handle
            .localdb()
            .search(terms.iter())
            .map_err(|error| format!("searching: {error}"))?;
        for pkg in local.iter() {
            if seen.insert(pkg.name().to_owned()) {
                found.push(found_local(pkg));
            }
        }
        let query = query.trim().to_lowercase();
        found.sort_by_cached_key(|found| (rank(&found.name, &query), found.name.clone()));
        found.truncate(MAX_FOUND);
        Ok(found)
    }

    /// These packages, as search finds them; a name no repository and
    /// nothing installed has is left out.
    pub fn lookup(&mut self, names: &[String]) -> Result<Vec<Found>, String> {
        let handle = self.handle()?;
        Ok(names
            .iter()
            .filter_map(|name| {
                let sync = handle
                    .syncdbs()
                    .iter()
                    .find_map(|db| db.pkg(name.as_str()).ok());
                match sync {
                    Some(sync) => Some(found_sync(handle, sync)),
                    None => handle.localdb().pkg(name.as_str()).ok().map(|local| found_local(local)),
                }
            })
            .collect())
    }

    /// The packages installed on their own, not for another one.
    pub fn installed(&mut self) -> Result<Vec<Found>, String> {
        let handle = self.handle()?;
        let mut found: Vec<Found> = handle
            .localdb()
            .pkgs()
            .iter()
            .filter(|pkg| pkg.reason() == PackageReason::Explicit)
            .map(|pkg| match sync_package(handle, pkg.name()) {
                Some(sync) => found_sync(handle, sync),
                None => found_local(pkg),
            })
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }

    /// The installed package that owns the file at `path` (absolute), or
    /// an empty name when none does.
    pub fn owner(&mut self, path: &str) -> Result<String, String> {
        let root = self.conf.pacman.root_dir.trim_end_matches('/').to_owned();
        let Some(relative) = path
            .strip_prefix(&root)
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|rest| !rest.is_empty())
        else {
            return Err(format!("{path} is not a path under {root}/"));
        };
        let handle = self.handle()?;
        Ok(handle
            .localdb()
            .pkgs()
            .iter()
            .find(|pkg| pkg.files().contains(relative).is_some())
            .map(|pkg| pkg.name().to_owned())
            .unwrap_or_default())
    }

    pub fn details(&mut self, name: &str) -> Result<Details, String> {
        let handle = self.handle()?;
        let local = handle.localdb().pkg(name).ok();
        let (pkg, found) = match sync_package(handle, name) {
            Some(sync) => (sync, found_sync(handle, sync)),
            None => {
                let local = local.ok_or_else(|| format!("{name} is in no repository"))?;
                (local, found_local(local))
            }
        };
        Ok(Details {
            found,
            url: pkg.url().unwrap_or_default().to_owned(),
            licenses: pkg.licenses().iter().map(str::to_owned).collect(),
            depends: pkg.depends().iter().map(|dep| dep.to_string()).collect(),
            download: if local.is_some() {
                0
            } else {
                pkg.download_size().max(0) as u64
            },
            installed_size: pkg.isize().max(0) as u64,
            build_date: pkg.build_date(),
            packager: pkg.packager().unwrap_or_default().to_owned(),
            explicit: local.is_some_and(|local| local.reason() == PackageReason::Explicit),
        })
    }

    pub fn plan(&mut self, kind: Kind, names: &[String]) -> Result<Plan, String> {
        let handle = self.handle()?;
        plan(handle, kind, names, TransFlag::NO_LOCK)
    }
}

/// A package from the repositories, with what is installed of it.
fn found_sync(handle: &Alpm, pkg: &Pkg) -> Found {
    Found {
        name: pkg.name().to_owned(),
        version: pkg.version().as_str().to_owned(),
        installed: handle
            .localdb()
            .pkg(pkg.name())
            .map(|local| local.version().as_str().to_owned())
            .unwrap_or_default(),
        repo: pkg.db().map(|db| db.name().to_owned()).unwrap_or_default(),
        description: pkg.desc().unwrap_or_default().to_owned(),
    }
}

/// An installed package no repository has.
fn found_local(pkg: &Pkg) -> Found {
    Found {
        name: pkg.name().to_owned(),
        version: String::new(),
        installed: pkg.version().as_str().to_owned(),
        repo: String::new(),
        description: pkg.desc().unwrap_or_default().to_owned(),
    }
}

/// The package of this name in the first repository that has it, as pacman
/// takes it; else the first that provides it.
fn sync_package<'h>(handle: &'h Alpm, name: &str) -> Option<&'h Package> {
    handle
        .syncdbs()
        .iter()
        .find_map(|db| db.pkg(name).ok())
        .or_else(|| handle.syncdbs().find_satisfier(name))
}

/// An exact name first, then names starting with the query, then names
/// holding it, then descriptions.
fn rank(name: &str, query: &str) -> u8 {
    let name = name.to_lowercase();
    if name == query {
        0
    } else if name.starts_with(query) {
        1
    } else if name.contains(query) {
        2
    } else {
        3
    }
}

/// libalpm searches with POSIX regular expressions: what was typed is
/// taken literally.
fn escape(term: &str) -> String {
    let mut escaped = String::with_capacity(term.len());
    for c in term.chars() {
        if "\\^$.|?*+()[]{}".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Prepares the transaction and says what it would do, then lets it go.
fn plan(handle: &mut Alpm, kind: Kind, names: &[String], flags: TransFlag) -> Result<Plan, String> {
    handle
        .trans_init(flags | kind_flags(kind))
        .map_err(|error| format!("starting the transaction: {error}"))?;
    let plan = stage(handle, kind, names)
        .and_then(|()| prepare(handle))
        .map(|()| read_plan(handle));
    let _ = handle.trans_release();
    plan
}

fn kind_flags(kind: Kind) -> TransFlag {
    match kind {
        // pacman -Rs: what only these needed goes with them.
        Kind::Remove => TransFlag::RECURSE,
        Kind::Upgrade | Kind::Install => TransFlag::NONE,
    }
}

/// Puts the targets in the transaction.
fn stage(handle: &Alpm, kind: Kind, names: &[String]) -> Result<(), String> {
    match kind {
        Kind::Upgrade | Kind::Install => {
            handle
                .sync_sysupgrade(false)
                .map_err(|error| format!("upgrading: {error}"))?;
            for name in names {
                let pkg = sync_package(handle, name)
                    .ok_or_else(|| format!("{name} is in no repository"))?;
                // pacman --needed: what is installed as it is stays.
                let installed = handle.localdb().pkg(pkg.name()).ok();
                if installed.is_some_and(|installed| installed.version() == pkg.version()) {
                    continue;
                }
                match handle.trans_add_pkg(pkg) {
                    Ok(()) => {}
                    // The upgrade has it already.
                    Err(error) if error.error == alpm::Error::TransDupTarget => {}
                    Err(error) => return Err(format!("{name}: {error}")),
                }
            }
        }
        Kind::Remove => {
            for name in names {
                let pkg = handle
                    .localdb()
                    .pkg(name.as_str())
                    .map_err(|_| format!("{name} is not installed"))?;
                handle
                    .trans_remove_pkg(pkg)
                    .map_err(|error| format!("{name}: {error}"))?;
            }
        }
    }
    Ok(())
}

/// libalpm's checks: dependencies, conflicts, architectures.
fn prepare(handle: &mut Alpm) -> Result<(), String> {
    let error = match handle.trans_prepare() {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    let lines: Vec<String> = match error.data() {
        Some(PrepareData::UnsatisfiedDeps(missing)) => missing
            .iter()
            .map(|missing| format!("{} needs {}", missing.target(), missing.depend()))
            .collect(),
        Some(PrepareData::ConflictingDeps(conflicts)) => conflicts
            .iter()
            .map(|conflict| {
                format!(
                    "{} conflicts with {}",
                    conflict.package1().name(),
                    conflict.package2().name()
                )
            })
            .collect(),
        Some(PrepareData::PkgInvalidArch(pkgs)) => pkgs
            .iter()
            .map(|pkg| format!("{} is not for this architecture", pkg.name()))
            .collect(),
        None => Vec::new(),
    };
    Err(with_lines(error.to_string(), lines))
}

fn with_lines(error: String, lines: Vec<String>) -> String {
    if lines.is_empty() {
        error
    } else {
        format!("{error}: {}", lines.join("; "))
    }
}

/// What the prepared transaction adds and removes.
fn read_plan(handle: &Alpm) -> Plan {
    let local = handle.localdb();
    let mut plan = Plan::default();
    for pkg in handle.trans_add() {
        let old = local.pkg(pkg.name()).ok();
        let download = pkg.download_size().max(0) as u64;
        plan.download += download;
        plan.size_change += pkg.isize() - old.map_or(0, |old| old.isize());
        plan.changes.push(Change {
            name: pkg.name().to_owned(),
            repo: pkg.db().map(|db| db.name().to_owned()).unwrap_or_default(),
            old: old
                .map(|old| old.version().as_str().to_owned())
                .unwrap_or_default(),
            new: pkg.version().as_str().to_owned(),
            download,
        });
    }
    for pkg in handle.trans_remove() {
        plan.size_change -= pkg.isize();
        plan.changes.push(Change {
            name: pkg.name().to_owned(),
            repo: String::new(),
            old: pkg.version().as_str().to_owned(),
            new: String::new(),
            download: 0,
        });
    }
    plan.changes.sort();
    plan
}

/// Runs the transaction on the system's databases, exactly as `approved`.
/// Returns the names of the packages it changed.
pub fn apply(
    conf: &Conf,
    kind: Kind,
    names: &[String],
    approved: &Plan,
    report: Arc<dyn Report>,
) -> Result<Vec<String>, String> {
    let mut handle = open(conf, &conf.pacman.db_path, &conf.pacman.log_file, true)?;
    let missing = follow(&handle, report.clone(), approved.download);
    if kind != Kind::Remove {
        report.progress("refresh", "", 0, 0, 0);
        if let Err(error) = handle.syncdbs_mut().update(false) {
            let missing = missing.lock().expect("not poisoned");
            let repos: Vec<&str> = handle
                .syncdbs()
                .iter()
                .map(|db| db.name())
                .filter(|name| missing.contains(&format!("{name}.db")))
                .collect();
            return Err(if repos.is_empty() {
                format!("refreshing the databases: {error}")
            } else {
                format!(
                    "Could not download the package list of {}. Nothing changed.",
                    repos.join(", ")
                )
            });
        }
    }
    handle
        .trans_init(kind_flags(kind))
        .map_err(|error| format!("starting the transaction: {error}"))?;
    let result = run(&mut handle, kind, names, approved, &missing);
    let _ = handle.trans_release();
    if result.is_ok() {
        report.progress("done", "", 100, 0, 0);
    }
    result
}

fn run(
    handle: &mut Alpm,
    kind: Kind,
    names: &[String],
    approved: &Plan,
    missing: &Missing,
) -> Result<Vec<String>, String> {
    stage(handle, kind, names)?;
    prepare(handle)?;
    let plan = read_plan(handle);
    if !plan.same_as(approved) {
        return Err(CHANGED.to_owned());
    }
    if plan.changes.is_empty() {
        return Ok(Vec::new());
    }
    if let Err(error) = handle.trans_commit() {
        let missing = missing.lock().expect("not poisoned");
        let packages: Vec<&str> = handle
            .trans_add()
            .iter()
            .filter(|pkg| pkg.filename().is_some_and(|file| missing.contains(file)))
            .map(|pkg| pkg.name())
            .collect();
        if !packages.is_empty() {
            return Err(format!(
                "Could not download {}. Nothing changed.",
                packages.join(", ")
            ));
        }
        let lines: Vec<String> = match error.data() {
            Some(CommitData::FileConflict(conflicts)) => {
                conflicts.iter().map(file_conflict).collect()
            }
            Some(CommitData::PkgInvalid(files)) => files
                .iter()
                .map(|file| format!("{file} is damaged"))
                .collect(),
            None => Vec::new(),
        };
        return Err(with_lines(error.to_string(), lines));
    }
    Ok(plan.changes.into_iter().map(|change| change.name).collect())
}

/// The file two packages, or a package and the system, both have. alpm 5.0
/// gives libalpm's file conflicts the type of package conflicts: nothing may
/// read them as one.
fn file_conflict(conflict: &Conflict) -> String {
    let conflict = std::ptr::from_ref(conflict).cast::<alpm_sys::alpm_fileconflict_t>();
    // SAFETY: with FileConflicts, libalpm's list holds alpm_fileconflict_t,
    // whose target and file are always set.
    let (package, file) = unsafe {
        (
            CStr::from_ptr((*conflict).target),
            CStr::from_ptr((*conflict).file),
        )
    };
    format!(
        "{} and something else both have {}",
        package.to_string_lossy(),
        file.to_string_lossy()
    )
}

/// The files no server had, by name; for a missing signature, the file it
/// signs.
type Missing = Arc<Mutex<HashSet<String>>>;

/// libalpm's callbacks, told on as `report`. Returns the downloads that
/// fail, filled in as they do.
fn follow(handle: &Alpm, report: Arc<dyn Report>, download: u64) -> Missing {
    struct Downloads {
        report: Arc<dyn Report>,
        total: u64,
        files: HashMap<String, u64>,
        /// Signatures SigLevel does without.
        optional: HashSet<String>,
        missing: Missing,
    }
    let missing = Missing::default();
    handle.set_dl_cb(
        Downloads {
            report: report.clone(),
            total: download,
            files: HashMap::new(),
            optional: HashSet::new(),
            missing: missing.clone(),
        },
        |file, event: AnyDownloadEvent, downloads| {
            let event = event.event();
            match event {
                DownloadEvent::Init(init) if init.optional => {
                    downloads.optional.insert(file.to_owned());
                }
                DownloadEvent::Completed(completed)
                    if completed.result == DownloadResult::Failed
                        && !downloads.optional.contains(file) =>
                {
                    let signed = file.strip_suffix(".sig").unwrap_or(file);
                    let mut missing = downloads.missing.lock().expect("not poisoned");
                    missing.insert(signed.to_owned());
                }
                _ => {}
            }
            // The databases come first, before the plan's packages.
            if file.ends_with(".db") || file.ends_with(".db.sig") || downloads.total == 0 {
                return;
            }
            let done = match event {
                DownloadEvent::Progress(progress) => progress.downloaded.max(0) as u64,
                DownloadEvent::Completed(completed) => completed.total.max(0) as u64,
                _ => return,
            };
            downloads.files.insert(file.to_owned(), done);
            let sum: u64 = downloads.files.values().sum();
            let percent = (sum.min(downloads.total) * 100 / downloads.total) as u32;
            downloads.report.progress("download", file, percent, 0, 0);
        },
    );
    handle.set_progress_cb(
        report.clone(),
        |progress: Progress, package, percent, howmany, current, report| {
            let stage = match progress {
                Progress::AddStart
                | Progress::UpgradeStart
                | Progress::DowngradeStart
                | Progress::ReinstallStart => "install",
                Progress::RemoveStart => "remove",
                _ => return,
            };
            report.progress(
                stage,
                package,
                percent.clamp(0, 100) as u32,
                current as u32,
                howmany as u32,
            );
        },
    );
    handle.set_event_cb(report.clone(), |event: AnyEvent, report| {
        match event.event() {
            Event::ScriptletInfo(info) => report.message(info.line().trim_end()),
            Event::HookRunStart(hook) => report.progress(
                "hooks",
                hook.desc().unwrap_or(hook.name()),
                0,
                hook.position() as u32,
                hook.total() as u32,
            ),
            Event::PacnewCreated(pacnew) => report.message(&format!(
                "{} kept; the new one is {}.pacnew",
                pacnew.file(),
                pacnew.file()
            )),
            Event::PacsaveCreated(pacsave) => report.message(&format!(
                "{} saved as {}.pacsave",
                pacsave.file(),
                pacsave.file()
            )),
            _ => {}
        }
    });
    handle.set_log_cb(report, |level, text, report| {
        if let Some(line) = trouble(level, text) {
            report.message(line);
        }
    });
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_levels_read_as_pacman_conf_prints_them() {
        let names = |levels: &[&str]| {
            levels
                .iter()
                .map(|level| level.to_string())
                .collect::<Vec<_>>()
        };
        let denial = sig_level(&names(&[
            "PackageRequired",
            "PackageTrustedOnly",
            "DatabaseRequired",
            "DatabaseTrustedOnly",
        ]));
        assert_eq!(denial, SigLevel::PACKAGE | SigLevel::DATABASE);
        let optional = sig_level(&names(&["PackageRequired", "DatabaseOptional"]));
        assert_eq!(
            optional,
            SigLevel::PACKAGE | SigLevel::DATABASE | SigLevel::DATABASE_OPTIONAL
        );
        assert_eq!(usage(&[]), Usage::ALL);
        assert_eq!(
            usage(&names(&["Sync", "Search"])),
            Usage::SYNC | Usage::SEARCH
        );
    }

    #[test]
    fn what_was_typed_is_taken_literally() {
        assert_eq!(escape("c++"), "c\\+\\+");
        assert_eq!(escape("qt6.base"), "qt6\\.base");
        assert_eq!(escape("plain"), "plain");
    }

    #[test]
    fn exact_names_come_first() {
        assert!(rank("firefox", "firefox") < rank("firefox-i18n", "firefox"));
        assert!(rank("firefox-i18n", "firefox") < rank("librefox", "firefox"));
        assert!(rank("librefox", "fox") < rank("browser", "fox"));
    }

    #[test]
    fn the_copy_links_the_installed_packages_and_takes_newer_databases() {
        let root =
            std::env::temp_dir().join(format!("denial-packages-test-{}", std::process::id()));
        let real = root.join("real");
        let copy = root.join("copy");
        fs::create_dir_all(real.join("local")).unwrap();
        fs::create_dir_all(real.join("sync")).unwrap();
        fs::write(real.join("sync/core.db"), b"core").unwrap();
        fs::write(real.join("sync/core.db.sig"), b"sig").unwrap();
        fs::write(real.join("sync/core.files"), b"files").unwrap();
        prepare_copy(&copy, &real).unwrap();
        assert_eq!(
            fs::read_link(copy.join("local")).unwrap(),
            real.join("local")
        );
        assert_eq!(fs::read(copy.join("sync/core.db")).unwrap(), b"core");
        assert_eq!(fs::read(copy.join("sync/core.db.sig")).unwrap(), b"sig");
        assert!(!copy.join("sync/core.files").exists());
        // The copy keeps the system database's date.
        assert_eq!(
            modified(&copy.join("sync/core.db")),
            modified(&real.join("sync/core.db"))
        );
        // A copy newer than the system's stays.
        std::thread::sleep(Duration::from_millis(20));
        fs::write(copy.join("sync/core.db"), b"newer").unwrap();
        prepare_copy(&copy, &real).unwrap();
        assert_eq!(fs::read(copy.join("sync/core.db")).unwrap(), b"newer");
        fs::remove_dir_all(&root).unwrap();
    }

    /// What a change told.
    #[derive(Default)]
    struct Told(Mutex<Vec<String>>);

    impl Report for Told {
        fn progress(&self, _: &str, _: &str, _: u32, _: u32, _: u32) {}
        fn message(&self, text: &str) {
            self.0.lock().unwrap().push(text.to_owned());
        }
    }

    fn pack(archive: &Path, dir: &Path, entries: &[&str]) {
        let packed = std::process::Command::new("bsdtar")
            .arg("-cf")
            .args([archive, Path::new("-C"), dir])
            .args(entries)
            .status()
            .unwrap();
        assert!(packed.success());
    }

    /// A root of its own under a temporary folder and a repository as
    /// Droidloom's: its database on a `Server`, its one package, `image`
    /// with the file /etc/image, only on the second of two `CacheServer`s.
    fn droidloom(name: &str) -> (PathBuf, Conf) {
        let dir =
            std::env::temp_dir().join(format!("denial-packages-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for folder in [
            "root/etc",
            "db/local",
            "cache",
            "server",
            "empty",
            "release",
            "files/etc",
            "desc/image-1-1",
        ] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        fs::write(
            dir.join("files/.PKGINFO"),
            "pkgname = image\npkgver = 1-1\narch = any\nsize = 5\n",
        )
        .unwrap();
        fs::write(dir.join("files/etc/image"), "image").unwrap();
        let package = dir.join("release/image-1-1-any.pkg.tar");
        pack(&package, &dir.join("files"), &[".PKGINFO", "etc"]);
        let size = fs::metadata(&package).unwrap().len();
        fs::write(
            dir.join("desc/image-1-1/desc"),
            format!(
                "%FILENAME%\nimage-1-1-any.pkg.tar\n\n%NAME%\nimage\n\n%VERSION%\n1-1\n\n\
                 %CSIZE%\n{size}\n\n%ISIZE%\n5\n\n%ARCH%\nany\n\n"
            ),
        )
        .unwrap();
        pack(
            &dir.join("server/droidloom.db"),
            &dir.join("desc"),
            &["image-1-1"],
        );
        let at = dir.display();
        let conf = dir.join("pacman.conf");
        fs::write(
            &conf,
            format!(
                "[options]\nRootDir = {at}/root\nDBPath = {at}/db\nCacheDir = {at}/cache\n\
                 LogFile = {at}/log\nArchitecture = auto\nSigLevel = Never\n\
                 [droidloom]\nServer = file://{at}/server\n\
                 CacheServer = file://{at}/empty\nCacheServer = file://{at}/release\n"
            ),
        )
        .unwrap();
        let conf = read(Config::options().pacman_conf(conf.to_str().unwrap())).unwrap();
        (dir, conf)
    }

    /// The plan that installs `image`.
    fn image() -> Plan {
        Plan {
            changes: vec![Change {
                name: "image".into(),
                new: "1-1".into(),
                ..Change::default()
            }],
            ..Plan::default()
        }
    }

    #[test]
    fn a_package_only_on_a_cache_server_downloads() {
        let (dir, conf) = droidloom("cache-server");
        let told = Arc::new(Told::default());
        let mut handle = open(&conf, &conf.pacman.db_path, "/dev/null", false).unwrap();
        let missing = follow(&handle, told.clone(), 0);
        handle.syncdbs_mut().update(false).unwrap();
        handle.trans_init(TransFlag::DOWNLOAD_ONLY).unwrap();
        let names = ["image".to_owned()];
        assert_eq!(
            run(&mut handle, Kind::Install, &names, &image(), &missing),
            Ok(names.to_vec())
        );
        assert!(dir.join("cache/image-1-1-any.pkg.tar").exists());
        // The first cache server does not have it, which is no error.
        assert_eq!(*told.0.lock().unwrap(), Vec::<String>::new());
        drop(handle);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_change_says_what_is_missing_or_in_the_way() {
        let (dir, conf) = droidloom("failures");
        let names = ["image".to_owned()];
        let install = || {
            let told = Arc::new(Told::default());
            let error = apply(&conf, Kind::Install, &names, &image(), told.clone()).unwrap_err();
            let told = told.0.lock().unwrap().join("\n");
            (error, told)
        };
        // The system has the package's file already.
        let file = dir.join("root/etc/image");
        fs::write(&file, "mine").unwrap();
        let in_the_way = format!("image and something else both have {}", file.display());
        assert_eq!(install().0, format!("conflicting files: {in_the_way}"));
        assert_eq!(fs::read(&file).unwrap(), b"mine");
        // No server has the package.
        fs::remove_dir_all(dir.join("cache")).unwrap();
        fs::remove_dir_all(dir.join("release")).unwrap();
        let (error, told) = install();
        assert_eq!(error, "Could not download image. Nothing changed.");
        assert!(
            told.contains("failed retrieving file 'image-1-1-any.pkg.tar'"),
            "{told}"
        );
        // Nor the database.
        fs::remove_dir_all(dir.join("server")).unwrap();
        assert_eq!(
            install().0,
            "Could not download the package list of droidloom. Nothing changed."
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn system_hooks_precede_configured_hook_dirs() {
        let configured = vec!["/etc/pacman.d/hooks/".to_owned()];
        assert_eq!(
            hook_dirs(&configured),
            vec!["/usr/share/libalpm/hooks/", "/etc/pacman.d/hooks/"]
        );
        let duplicate = vec![
            "/usr/share/libalpm/hooks".to_owned(),
            "/etc/pacman.d/hooks/".to_owned(),
        ];
        assert_eq!(
            hook_dirs(&duplicate),
            vec!["/usr/share/libalpm/hooks/", "/etc/pacman.d/hooks/"]
        );
    }

    #[test]
    fn user_agent_matches_pacman_format() {
        assert_eq!(
            pacman_version_from(" .--.   Pacman v7.1.0 - libalpm v16.0.1\n"),
            Some("7.1.0")
        );
        assert_eq!(pacman_version_from("unrelated"), None);
        assert_eq!(
            format_user_agent(Some("7.1.0"), "Linux", "aarch64", "16.0.1"),
            "pacman/7.1.0 (Linux aarch64) libalpm/16.0.1"
        );
        assert_eq!(
            format_user_agent(None, "Linux", "aarch64", "16.0.1"),
            format!(
                "denial-packages/{} (Linux aarch64) libalpm/16.0.1",
                env!("CARGO_PKG_VERSION")
            )
        );
    }
}
