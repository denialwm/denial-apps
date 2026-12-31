//! Android through Droidloom. Whether it runs is Droidloom's user unit,
//! which starts with the session while the user's
//! `graphical-session.target.wants` links it. The link points at the unit
//! in /usr/lib when present, as Droidloom's updater expects, or wherever
//! systemd's user unit search path holds it; `systemctl enable` would pin
//! the release the unit comes from. How it runs, and its apps, come from
//! droidloomd's control socket: one JSON request, one JSON answer.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zbus::Connection;

const UNIT: &str = "droidloom.service";
const SYSTEM_UNIT_DIR: &str = "/usr/lib/systemd/user";
const SOCKET: &str = "/run/droidloom/control.sock";
const SPEC: &str = "/etc/droidloom/cell.json";
const CONTROL: &str = "droidloomctl";
const RELEASE: &str = "/usr/lib/droidloom/last-update.json";
/// Google's uncertified-device registration page.
pub const GOOGLE_UNCERTIFIED_URL: &str = "https://www.google.com/android/uncertified";
/// droidloomd answers one request at a time, and opening an app may wait
/// for Android to start.
const ANSWER: Duration = Duration::from_secs(150);
const MAX_ANSWER: u64 = 8 << 20;

/// How Android runs, while it does.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Apps can be opened.
    pub ready: bool,
    pub up: Duration,
    /// How long it took until apps could be opened.
    pub ready_in: Option<Duration>,
    pub memory: Option<u64>,
    pub swap: Option<u64>,
    /// Processor time used since it started, in microseconds.
    pub cpu_usec: Option<u64>,
    pub processes: Option<u64>,
    pub threads: Option<u64>,
    /// The processes Android runs for apps.
    pub app_processes: Option<u64>,
    /// Android's version: "17".
    pub android: Option<String>,
    /// The model and the name Android gives apps.
    pub model: Option<String>,
    pub name: Option<String>,
}

/// Android, as droidloomd sees it.
#[derive(Clone, Debug)]
pub enum Cell {
    Running(Stats),
    /// Not running; why it ended, when it did not end on request.
    Stopped(Option<String>),
    /// droidloomd does not run.
    Absent,
}

/// Droidloom's user unit, as the user's service manager sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    /// Its last start, or its run, ended in an error.
    Failed,
}

/// The unit's state, and its last run, which names its output in the
/// journal. A start refused for starting too often is no run of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnitState {
    pub unit: Unit,
    pub invocation: [u8; 16],
}

/// One Android app, as Android describes it.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub version: String,
    /// Part of Android itself: it cannot be uninstalled.
    pub system: bool,
    /// Milliseconds since the epoch.
    pub installed_ms: i64,
    pub updated_ms: i64,
    pub app_bytes: u64,
    pub data_bytes: u64,
    pub cache_bytes: u64,
    /// It may run in the background; `None` when Droidloom does not say.
    pub background: Option<bool>,
    /// Android keeps it running in the background: it cannot be restricted.
    pub background_fixed: bool,
}

/// What can be done to an Android app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Stop,
    Uninstall,
    ClearCache,
    ClearData,
    /// Opens Android's own settings for it: permissions, notifications.
    Settings,
    /// Lets it run in the background, as Android's "Optimized".
    AllowBackground,
    /// Keeps it from running in the background, as Android's "Restricted".
    RestrictBackground,
}

impl Action {
    fn wire(self) -> &'static str {
        match self {
            Action::Stop => "stop",
            Action::Uninstall => "uninstall",
            Action::ClearCache => "clear_cache",
            Action::ClearData => "clear_data",
            Action::Settings => "settings",
            Action::AllowBackground => "allow_background",
            Action::RestrictBackground => "restrict_background",
        }
    }
}

/// Asks droidloomd, and waits for its answer; blocks.
fn ask(request: Value) -> Result<Value, String> {
    let mut stream =
        UnixStream::connect(SOCKET).map_err(|_| "Droidloom does not run".to_owned())?;
    let answer = (|| {
        stream.set_read_timeout(Some(ANSWER))?;
        stream.write_all(&serde_json::to_vec(&request)?)?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut text = String::new();
        (&mut stream).take(MAX_ANSWER).read_to_string(&mut text)?;
        Ok::<_, std::io::Error>(text)
    })()
    .map_err(|error| error.to_string())?;
    let answer: Value = serde_json::from_str(answer.trim()).map_err(|error| error.to_string())?;
    if answer["ok"] == true {
        Ok(answer)
    } else {
        Err(answer["message"]
            .as_str()
            .unwrap_or("Droidloom did not answer")
            .to_owned())
    }
}

/// How Android runs, or why it does not. Cheap: droidloomd only reads files
/// for it.
pub fn cell() -> Cell {
    let answer = match ask(json!({"command": "stats"})) {
        Ok(answer) => answer,
        Err(_) => return Cell::Absent,
    };
    let Some(stats) = answer.get("stats") else {
        // droidloomd says "cell is stopped" when nothing ended it.
        let why = answer["message"]
            .as_str()
            .filter(|message| *message != "cell is stopped")
            .map(str::to_owned);
        return Cell::Stopped(why);
    };
    let number = |key: &str| stats[key].as_u64();
    let text = |key: &str| stats[key].as_str().map(str::to_owned);
    Cell::Running(Stats {
        ready: stats["ready"] == true,
        up: Duration::from_millis(number("uptime_ms").unwrap_or(0)),
        ready_in: number("ready_ms").map(Duration::from_millis),
        memory: number("memory_bytes"),
        swap: number("swap_bytes"),
        cpu_usec: number("cpu_usec"),
        processes: number("processes"),
        threads: number("threads"),
        app_processes: number("app_processes"),
        android: text("android_version"),
        model: text("model"),
        name: text("device_name"),
    })
}

/// The state of Droidloom's unit; Stopped while the manager has not
/// loaded it.
pub async fn unit() -> Result<UnitState, String> {
    let bus = Connection::session()
        .await
        .map_err(|error| error.to_string())?;
    let path: zbus::zvariant::OwnedObjectPath = match bus
        .call_method(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "GetUnit",
            &(UNIT,),
        )
        .await
    {
        Ok(reply) => reply
            .body()
            .deserialize()
            .map_err(|error| error.to_string())?,
        Err(_) => return Ok(UnitState::default()),
    };
    let unit = zbus::proxy::Builder::<zbus::Proxy>::new(&bus)
        .destination("org.freedesktop.systemd1")
        .and_then(|builder| builder.path(path))
        .and_then(|builder| builder.interface("org.freedesktop.systemd1.Unit"))
        .map_err(|error| error.to_string())?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .map_err(|error| error.to_string())?;
    let active: String = unit
        .get_property("ActiveState")
        .await
        .map_err(|error| error.to_string())?;
    let invocation: Vec<u8> = unit.get_property("InvocationID").await.unwrap_or_default();
    Ok(UnitState {
        unit: match active.as_str() {
            "active" | "reloading" | "refreshing" => Unit::Running,
            "activating" => Unit::Starting,
            "deactivating" => Unit::Stopping,
            "failed" => Unit::Failed,
            _ => Unit::Stopped,
        },
        invocation: invocation.try_into().unwrap_or_default(),
    })
}

/// What Droidloom said last in the run of `state`: why it failed. Blocks.
pub fn failure(state: UnitState) -> Option<String> {
    let invocation: String = state
        .invocation
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let output = std::process::Command::new("journalctl")
        .args([
            "--user",
            "--quiet",
            "--no-pager",
            "--output=cat",
            "--lines=1",
        ])
        .arg(format!("_SYSTEMD_USER_UNIT={UNIT}"))
        .arg(format!("_SYSTEMD_INVOCATION_ID={invocation}"))
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    // Droidloom's tools name themselves first: "droidloomctl: …".
    let said = match line.split_once(": ") {
        Some((tool, said)) if tool.starts_with("droidloom") && !tool.contains(' ') => said,
        _ => &line,
    };
    (!said.is_empty()).then(|| said.to_owned())
}

/// The density Android draws its display at, and the one it started with,
/// in dots per inch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Density {
    pub dpi: u32,
    pub initial: u32,
}

/// Asks Android for its display's density; it must be running.
pub fn density() -> Result<Density, String> {
    let answer = ask(json!({"command": "display"}))?;
    let display = &answer["display"];
    let dpi = |key: &str| {
        display[key]
            .as_u64()
            .and_then(|dpi| u32::try_from(dpi).ok())
            .ok_or_else(|| "Droidloom did not say the density".to_owned())
    };
    Ok(Density {
        dpi: dpi("dpi")?,
        initial: dpi("initial_dpi")?,
    })
}

/// Makes Android draw at `dpi` from now on; its apps redraw at once.
pub fn set_density(dpi: u32) -> Result<(), String> {
    ask(json!({"command": "set_dpi", "spec": SPEC, "dpi": dpi})).map(drop)
}

/// The OpenGL driver Android games start with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamesDriver {
    /// ANGLE, over the Vulkan driver.
    Angle,
    /// Mesa's own OpenGL driver.
    Mesa,
}

/// Asks Droidloom which OpenGL driver games start with; Android must be
/// running.
pub fn games_driver() -> Result<GamesDriver, String> {
    let answer = ask(json!({"command": "games_driver"}))?;
    match answer["games_driver"].as_str() {
        Some("angle") => Ok(GamesDriver::Angle),
        Some("mesa") => Ok(GamesDriver::Mesa),
        _ => Err("Droidloom did not say the driver".to_owned()),
    }
}

/// Starts games on `driver` from now on; open games keep theirs until they
/// start again.
pub fn set_games_driver(driver: GamesDriver) -> Result<(), String> {
    let driver = match driver {
        GamesDriver::Angle => "angle",
        GamesDriver::Mesa => "mesa",
    };
    ask(json!({"command": "set_games_driver", "driver": driver})).map(drop)
}

/// Whether Android is isolated: its root is an ordinary user of this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Isolation {
    pub on: bool,
    /// Android last started with the other choice.
    pub pending: bool,
}

/// Google Play uncertified-device registration state for the running Android.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GoogleRegistration {
    /// Google apps are active and Google assigned this check-in ID.
    Ready(String),
    /// Google apps are installed, waiting for Play services to check in.
    Waiting,
    /// Bare AOSP, microG, or an older Droidloom: registration does not apply.
    #[default]
    NotApplicable,
}

/// The isolation chosen; None where Droidloom has no such choice. Blocks.
pub fn isolation() -> Option<Isolation> {
    let output = std::process::Command::new(CONTROL)
        .args(["--json", "isolation"])
        .output()
        .ok()?;
    read_isolation(&output.stdout)
}

fn read_isolation(said: &[u8]) -> Option<Isolation> {
    let state: Value = serde_json::from_slice(said).ok()?;
    Some(Isolation {
        on: state["isolated"].as_bool()?,
        pending: state["pending"] == true,
    })
}

/// Isolates Android from its next start on, or no more. Blocks like [`choose`].
pub fn set_isolation(on: bool) -> Result<(), String> {
    choose("isolation", on)
}

/// Whether Android apps get this device's contacts; None where Droidloom has
/// no such choice. Blocks.
pub fn contacts() -> Option<bool> {
    let output = std::process::Command::new(CONTROL)
        .args(["--json", "contacts"])
        .output()
        .ok()?;
    read_contacts(&output.stdout)
}

fn read_contacts(said: &[u8]) -> Option<bool> {
    let state: Value = serde_json::from_slice(said).ok()?;
    state["host_contacts"].as_bool()
}

/// Gives Android apps this device's contacts from its next start on, or
/// Android's own again. Blocks like [`choose`].
pub fn set_contacts(on: bool) -> Result<(), String> {
    choose("contacts", on)
}

/// Turns one of Droidloom's choices on or off; blocks until its setup is
/// done. Denial's polkit agent asks for a password.
fn choose(choice: &str, on: bool) -> Result<(), String> {
    let output = std::process::Command::new(CONTROL)
        .args([choice, if on { "on" } else { "off" }])
        .output()
        .map_err(|error| error.to_string())?;
    match output.status.code() {
        Some(0) => Ok(()),
        // pkexec's own: the password asked for was not given, or the
        // rules do not allow it.
        Some(126 | 127) => Err("Not allowed".to_owned()),
        _ => Err(setup_failure(&String::from_utf8_lossy(&output.stderr))),
    }
}

/// Why Droidloom's setup failed: the first it says so is the cause.
fn setup_failure(said: &str) -> String {
    said.lines()
        .find_map(|line| line.strip_prefix("Droidloom package setup failed: "))
        .or_else(|| said.lines().last())
        .unwrap_or("Droidloom did not answer")
        .to_owned()
}

/// The release Droidloom runs, as its updater recorded it.
pub fn release() -> Option<String> {
    let record: Value = serde_json::from_str(&std::fs::read_to_string(RELEASE).ok()?).ok()?;
    record["release"].as_str().map(str::to_owned)
}

/// Asks Android about the app `package`.
pub fn details(package: &str) -> Result<Details, String> {
    let answer = ask(json!({
        "command": "application_details",
        "package": package,
        "user": 0,
    }))?;
    let app = &answer["application"];
    let number = |key: &str| app[key].as_u64().unwrap_or(0);
    Ok(Details {
        version: app["version"].as_str().unwrap_or_default().to_owned(),
        system: app["system"] == true,
        installed_ms: app["installed_ms"].as_i64().unwrap_or(0),
        updated_ms: app["updated_ms"].as_i64().unwrap_or(0),
        app_bytes: number("app_bytes"),
        data_bytes: number("data_bytes"),
        cache_bytes: number("cache_bytes"),
        background: app["background"].as_bool(),
        background_fixed: app["background_fixed"] == true,
    })
}

/// Does `action` to the app `package`.
pub fn act(package: &str, action: Action) -> Result<(), String> {
    ask(json!({
        "command": "application_action",
        "package": package,
        "user": 0,
        "action": action.wire(),
    }))
    .map(drop)
}

/// Reads Google's uncertified-device registration ID from the running Android.
pub fn google_id() -> GoogleRegistration {
    google_id_of(ask(json!({"command": "google_id"})))
}

fn google_id_of(answer: Result<Value, String>) -> GoogleRegistration {
    match answer {
        Ok(answer) => match answer["google_id"].as_str().filter(|id| !id.is_empty()) {
            Some(id) => GoogleRegistration::Ready(id.to_owned()),
            None => GoogleRegistration::NotApplicable,
        },
        Err(why) if why.contains("not given this Android an ID yet") => GoogleRegistration::Waiting,
        Err(_) => GoogleRegistration::NotApplicable,
    }
}

/// Clears only Google Play Store and Google Play services storage so they pick
/// up a new registration on the next start.
pub fn clear_google_play_data() -> Result<(), String> {
    act("com.android.vending", Action::ClearData)?;
    act("com.google.android.gms", Action::ClearData)
}

/// Opens an Android app in its window.
pub fn open(app: &crate::apps::Android) -> Result<(), String> {
    let mut request = json!({
        "command": "launch",
        "spec": SPEC,
        "package": app.package,
        "user": 0,
    });
    if let Some(component) = &app.component {
        request["component"] = json!(component);
    }
    ask(request).map(drop)
}

/// Starts Android afresh: its apps close, and open again on a tap.
pub async fn restart() -> Result<(), String> {
    let bus = Connection::session()
        .await
        .map_err(|error| error.to_string())?;
    let _ = manager(&bus, "ResetFailedUnit", &(UNIT,)).await;
    manager(&bus, "RestartUnit", &(UNIT, "replace")).await
}

/// The link that starts Droidloom with the session.
fn link() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|config| {
            config
                .join("systemd/user/graphical-session.target.wants")
                .join(UNIT)
        })
}

/// User unit directories to search: `/usr/lib/systemd/user` first so the wants
/// link stays where Droidloom's updater expects it, then the user manager's
/// other unit folders in `systemd.unit(5)` order.
fn unit_dirs() -> Vec<PathBuf> {
    let xdg_or_home = |var: &str, suffix: &str| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(suffix)))
            .map(|base| base.join("systemd/user"))
    };
    let mut dirs = vec![PathBuf::from(SYSTEM_UNIT_DIR)];
    if let Some(dir) = xdg_or_home("XDG_CONFIG_HOME", ".config") {
        dirs.push(dir);
    }
    dirs.push(PathBuf::from("/etc/systemd/user"));
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|runtime| runtime.join("systemd/user"))
    {
        dirs.push(dir);
    }
    dirs.push(PathBuf::from("/run/systemd/user"));
    if let Some(dir) = xdg_or_home("XDG_DATA_HOME", ".local/share") {
        dirs.push(dir);
    }
    dirs.push(PathBuf::from("/usr/local/lib/systemd/user"));
    dirs
}

fn unit_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(UNIT))
        .find(|path| path.is_file())
}

fn unit_file() -> Option<PathBuf> {
    unit_in(&unit_dirs())
}

pub fn installed() -> bool {
    const HOLD: Duration = Duration::from_secs(1);
    static SEEN: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut seen = SEEN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    match *seen {
        Some((at, there)) if now.duration_since(at) < HOLD => there,
        _ => {
            let there = unit_file().is_some();
            *seen = Some((now, there));
            there
        }
    }
}

/// The densities Droidloom gives Android apps by the screen they are on, in
/// dots per inch per unit of the screen's scale: one for every screen, and
/// one for some screens by connector. Droidloom watches the file
/// (`$XDG_CONFIG_HOME/droidloom/density-v1.json`), so open apps follow.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Densities {
    pub every: Option<f32>,
    pub outputs: std::collections::BTreeMap<String, f32>,
}

fn densities_file() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|config| config.join("droidloom/density-v1.json"))
}

fn read_densities() -> Value {
    densities_file()
        .and_then(|file| std::fs::read(file).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub fn densities() -> Densities {
    let file = read_densities();
    let number = |value: &Value| value.as_f64().map(|n| n as f32);
    Densities {
        every: number(&file["dpiPerScale"]),
        outputs: file["outputs"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, value)| Some((name.clone(), number(value)?)))
            .collect(),
    }
}

/// Sets the density for every screen, or with `output` for that screen
/// alone; None for a screen drops its own, so it takes every screen's.
pub fn set_densities(output: Option<&str>, per_scale: Option<f32>) -> std::io::Result<()> {
    let file = densities_file().ok_or(std::io::ErrorKind::NotFound)?;
    let mut densities = read_densities();
    match (output, per_scale) {
        (None, per_scale) => densities["dpiPerScale"] = json!(per_scale),
        (Some(name), Some(per_scale)) => {
            if !densities["outputs"].is_object() {
                densities["outputs"] = json!({});
            }
            densities["outputs"][name] = json!(per_scale);
        }
        (Some(name), None) => {
            if let Some(outputs) = densities["outputs"].as_object_mut() {
                outputs.remove(name);
            }
        }
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = file.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(&densities)?)?;
    std::fs::rename(&temporary, &file)
}

/// Whether Droidloom starts with the session.
pub fn starts() -> bool {
    link().is_some_and(|link| link.symlink_metadata().is_ok())
}

/// Points `link` at `target`, replacing a stale symlink if one already exists.
fn link_unit(target: &Path, link: &Path) -> std::io::Result<()> {
    if std::fs::read_link(link).ok().as_deref() == Some(target) {
        return Ok(());
    }
    if link
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_symlink())
    {
        std::fs::remove_file(link)?;
    }
    match std::os::unix::fs::symlink(target, link) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

/// Starts Droidloom now and with each session, or stops it and leaves it
/// stopped.
pub async fn set(on: bool) -> Result<(), String> {
    let link = link().ok_or("No home folder")?;
    if on {
        let target = unit_file().ok_or("Droidloom is not installed")?;
        if let Some(folder) = link.parent() {
            std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        link_unit(&target, &link).map_err(|error| error.to_string())?;
    } else {
        match std::fs::remove_file(&link) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string());
            }
            _ => {}
        }
    }
    let bus = Connection::session()
        .await
        .map_err(|error| error.to_string())?;
    // The user's manager reads the link again, for the next session.
    manager(&bus, "Reload", &()).await?;
    if on {
        // A start that failed before leaves the unit refusing more.
        let _ = manager(&bus, "ResetFailedUnit", &(UNIT,)).await;
        manager(&bus, "StartUnit", &(UNIT, "replace")).await
    } else {
        manager(&bus, "StopUnit", &(UNIT, "replace")).await
    }
}

async fn manager<B>(bus: &Connection, method: &str, body: &B) -> Result<(), String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    bus.call_method(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        Some("org.freedesktop.systemd1.Manager"),
        method,
        body,
    )
    .await
    .map(drop)
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolation_is_read_where_droidloom_has_it() {
        let read = |said: &str| read_isolation(said.as_bytes());
        let state = |on, pending| Some(Isolation { on, pending });
        assert_eq!(
            read("{\"isolated\":true,\"pending\":false}\n"),
            state(true, false)
        );
        assert_eq!(
            read("{\"isolated\":false,\"pending\":true}"),
            state(false, true)
        );
        // An older droidloomctl says nothing on its output.
        assert_eq!(read(""), None);
    }

    #[test]
    fn contacts_are_read_where_droidloom_has_the_choice() {
        assert_eq!(read_contacts(b"{\"host_contacts\":true}\n"), Some(true));
        assert_eq!(read_contacts(b"{\"host_contacts\":false}\n"), Some(false));
        assert_eq!(read_contacts(b""), None);
    }

    #[test]
    fn setup_says_the_cause_first() {
        let said = "Administrator authentication is needed to write /etc/droidloom/cell.json.\n\
            Droidloom package setup failed: /data: no idmapped mounts\n\
            Droidloom package setup failed: setup failed; the reason is above\n";
        assert_eq!(setup_failure(said), "/data: no idmapped mounts");
        assert_eq!(
            setup_failure("droidloomctl: no package\n"),
            "droidloomctl: no package"
        );
        assert_eq!(setup_failure(""), "Droidloom did not answer");
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "denial-settings-droidloom-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn prefers_first_dir_and_falls_back_through_unit_search_path() {
        let root = temp_dir("search");
        let usr = root.join("usr");
        let etc = root.join("etc");
        let store = root.join("store");
        std::fs::create_dir_all(&usr).unwrap();
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::create_dir_all(&store).unwrap();

        let dirs = vec![usr.clone(), etc.clone()];
        assert_eq!(unit_in(&dirs), None);

        // Symlinked unit file (as on NixOS in /etc/systemd/user).
        let store_unit = store.join(UNIT);
        std::fs::write(&store_unit, "[Unit]\n").unwrap();
        let etc_unit = etc.join(UNIT);
        std::os::unix::fs::symlink(&store_unit, &etc_unit).unwrap();
        assert_eq!(unit_in(&dirs), Some(etc_unit.clone()));

        // /usr/lib wins when present so Droidloom's updater sees the expected path.
        let usr_unit = usr.join(UNIT);
        std::fs::write(&usr_unit, "[Unit]\n").unwrap();
        assert_eq!(unit_in(&dirs), Some(usr_unit));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn link_unit_creates_and_updates_stale_symlinks() {
        let root = temp_dir("link");
        let wants = root.join("wants");
        std::fs::create_dir_all(&wants).unwrap();
        let link = wants.join(UNIT);
        let old = root.join("missing/droidloom.service");
        let target = root.join("etc/droidloom.service");

        std::os::unix::fs::symlink(&old, &link).unwrap();
        link_unit(&target, &link).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), target);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn google_registration_distinguishes_ready_waiting_and_absent() {
        assert_eq!(
            google_id_of(Ok(json!({
                "ok": true,
                "google_id": "1234567890123456789"
            }))),
            GoogleRegistration::Ready("1234567890123456789".into())
        );
        assert_eq!(
            google_id_of(Err(
                "Google has not given this Android an ID yet. Open the Play Store".into()
            )),
            GoogleRegistration::Waiting
        );
        assert_eq!(
            google_id_of(Err(
                "microG is active in Android; Google uncertified-device registration is only needed with droidloom-gapps".into()
            )),
            GoogleRegistration::NotApplicable
        );
        assert_eq!(
            google_id_of(Err(
                "Google Play services is not installed in Android".into()
            )),
            GoogleRegistration::NotApplicable
        );
        assert_eq!(
            google_id_of(Err("unknown variant `google_id`".into())),
            GoogleRegistration::NotApplicable
        );
    }
}
