//! The user's half, `denial-packages --notifier`, started with the
//! graphical session: five minutes after login and then once a day it has
//! the service refresh its copy and plan the upgrade, and posts one
//! notification when a package of Denial's own repositories has a version
//! it has not announced yet. After a change, or at that daily look, a
//! running Denial whose program was replaced on disk posts "Restart Denial
//! to finish the update". Tapping a notification opens Packages, when it
//! is installed.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use async_io::Timer;
use denial_look::words::{fill, tr};
use futures_lite::{FutureExt, StreamExt};
use zbus::zvariant::Value;
use zbus::{Connection, proxy};

use crate::bus::{NAME, PATH};
use crate::types::{Found, Plan};

/// Denial's repositories: their updates are announced.
const OURS: [&str; 3] = ["denial", "denial-phone", "droidloom"];
const FIRST_LOOK: Duration = Duration::from_secs(5 * 60);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const APP: &str = "/usr/lib/denial-apps/packages";

pub static CHINESE: &[(&str, &str)] = &[
    ("Denial updates", "Denial 更新"),
    ("Restart Denial", "重启 Denial"),
    (
        "Denial was updated. Restart it to finish the update.",
        "Denial 已更新。重启以完成更新。",
    ),
    ("{list} and {count} more", "{list} 及另外 {count} 个"),
];

#[proxy(
    interface = "org.denialwm.Packages1",
    default_service = "org.denialwm.Packages1",
    default_path = "/org/denialwm/Packages1"
)]
trait Packages1 {
    fn refresh(&self) -> zbus::Result<()>;
    fn plan(&self, kind: &str, names: &[&str]) -> zbus::Result<Plan>;
    fn installed(&self) -> zbus::Result<Vec<Found>>;
    #[zbus(signal)]
    fn finished(&self, ok: bool, text: String, changed: Vec<String>) -> zbus::Result<()>;
}

#[proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;
}

enum Wake {
    Look,
    Finished,
    Invoked(u32),
}

pub async fn run() -> zbus::Result<()> {
    let _ = (NAME, PATH);
    let system = Connection::system().await?;
    let session = Connection::session().await?;
    let packages = Packages1Proxy::builder(&system)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    let notifications = NotificationsProxy::new(&session).await?;
    let mut finished = packages.receive_finished().await?;
    let mut invoked = notifications.receive_action_invoked().await?;
    let mut ours: HashSet<u32> = HashSet::new();
    let mut restart_told: Option<u32> = None;
    let mut wait = FIRST_LOOK;
    loop {
        let wake = async {
            Timer::after(wait).await;
            Wake::Look
        }
        .or(async {
            match finished.next().await {
                Some(_) => Wake::Finished,
                None => std::future::pending().await,
            }
        })
        .or(async {
            match invoked.next().await {
                Some(signal) => match signal.args() {
                    Ok(args) => Wake::Invoked(args.id),
                    Err(_) => std::future::pending().await,
                },
                None => std::future::pending().await,
            }
        })
        .await;
        match wake {
            Wake::Look => {
                wait = EVERY;
                match look(&packages).await {
                    Ok(Some(body)) => {
                        if let Ok(id) = notify(&notifications, tr("Denial updates"), &body).await {
                            ours.insert(id);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => eprintln!("denial-packages notifier: {error}"),
                }
                restart(&notifications, &mut restart_told, &mut ours).await;
            }
            Wake::Finished => restart(&notifications, &mut restart_told, &mut ours).await,
            Wake::Invoked(id) if ours.contains(&id) => {
                if std::path::Path::new(APP).exists() {
                    let _ = std::process::Command::new(APP).spawn();
                }
            }
            Wake::Invoked(_) => {}
        }
    }
}

/// The new versions of Denial's packages, as one line; None when there is
/// nothing new to say.
async fn look(packages: &Packages1Proxy<'_>) -> zbus::Result<Option<String>> {
    packages.refresh().await?;
    let plan = packages.plan("upgrade", &[]).await?;
    let mut announced = read_announced();
    let fresh: Vec<_> = plan
        .changes
        .into_iter()
        .filter(|change| !change.new.is_empty() && OURS.contains(&change.repo.as_str()))
        .filter(|change| announced.get(&change.name) != Some(&change.new))
        .collect();
    let new: Vec<String> = fresh
        .into_iter()
        .map(|change| {
            let line = format!("{} {}", change.name, change.new);
            announced.insert(change.name, change.new);
            line
        })
        .collect();
    if new.is_empty() {
        return Ok(None);
    }
    write_announced(&announced);
    Ok(Some(listed(&new)))
}

/// Up to three, then how many more.
fn listed(items: &[String]) -> String {
    const SHOWN: usize = 3;
    if items.len() <= SHOWN {
        return items.join(", ");
    }
    fill(
        "{list} and {count} more",
        &[
            ("list", &items[..SHOWN].join(", ")),
            ("count", &(items.len() - SHOWN).to_string()),
        ],
    )
}

/// Says once, for this Denial, that its program was replaced.
async fn restart(
    notifications: &NotificationsProxy<'_>,
    told: &mut Option<u32>,
    ours: &mut HashSet<u32>,
) {
    let Some(pid) = replaced_denial() else {
        return;
    };
    if *told == Some(pid) {
        return;
    }
    if let Ok(id) = notify(
        notifications,
        tr("Restart Denial"),
        tr("Denial was updated. Restart it to finish the update."),
    )
    .await
    {
        ours.insert(id);
        *told = Some(pid);
    }
}

/// This user's deniald whose program file was replaced since it started.
fn replaced_denial() -> Option<u32> {
    let me = unsafe { libc::getuid() };
    fs::read_dir("/proc").ok()?.flatten().find_map(|entry| {
        let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
        let dir = entry.path();
        if fs::read_to_string(dir.join("comm")).ok()?.trim() != "deniald" {
            return None;
        }
        use std::os::unix::fs::MetadataExt;
        if fs::metadata(&dir).ok()?.uid() != me {
            return None;
        }
        let exe = fs::read_link(dir.join("exe")).ok()?;
        exe.to_string_lossy().ends_with(" (deleted)").then_some(pid)
    })
}

async fn notify(
    notifications: &NotificationsProxy<'_>,
    summary: &str,
    body: &str,
) -> zbus::Result<u32> {
    let hints = HashMap::from([
        ("desktop-entry", Value::from("org.denialwm.Packages")),
        ("urgency", Value::from(1u8)),
    ]);
    notifications
        .notify(
            "Packages",
            0,
            "system-software-update",
            summary,
            body,
            &["default", ""],
            hints,
            -1,
        )
        .await
}

fn state_file() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(state.join("denial-packages/announced"))
}

/// The versions already announced: `name version` lines.
fn read_announced() -> HashMap<String, String> {
    let Some(text) = state_file().and_then(|file| fs::read_to_string(file).ok()) else {
        return HashMap::new();
    };
    parse_announced(&text)
}

fn parse_announced(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (name, version) = line.split_once(' ')?;
            Some((name.to_owned(), version.to_owned()))
        })
        .collect()
}

fn write_announced(announced: &HashMap<String, String>) {
    let Some(file) = state_file() else {
        return;
    };
    let mut lines: Vec<String> = announced
        .iter()
        .map(|(name, version)| format!("{name} {version}\n"))
        .collect();
    lines.sort();
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(file, lines.concat());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_are_cut() {
        let items: Vec<String> = ["a 1", "b 2", "c 3", "d 4", "e 5"]
            .iter()
            .map(|item| item.to_string())
            .collect();
        assert_eq!(listed(&items[..2]), "a 1, b 2");
        assert_eq!(listed(&items), "a 1, b 2, c 3 and 2 more");
    }

    #[test]
    fn announced_versions_read_back() {
        let announced = parse_announced("denial 0.7.3-1\ndroidloom 63-1\nbroken\n");
        assert_eq!(announced.get("denial").map(String::as_str), Some("0.7.3-1"));
        assert_eq!(announced.len(), 2);
    }

    #[test]
    fn chinese_words_are_whole() {
        assert_eq!(denial_look::words::faults(CHINESE), Vec::<String>::new());
    }
}
