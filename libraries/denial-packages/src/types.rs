//! What the service says over D-Bus.

use serde::{Deserialize, Serialize};
use zbus::zvariant::Type;

/// A package a search or the installed list found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Found {
    pub name: String,
    /// The repositories' version; empty for a package no repository has.
    pub version: String,
    /// The installed version; empty when it is not installed.
    pub installed: String,
    /// The repository that has it; empty for a package no repository has.
    pub repo: String,
    pub description: String,
}

/// Everything about one package.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Details {
    pub found: Found,
    pub url: String,
    pub licenses: Vec<String>,
    pub depends: Vec<String>,
    /// Bytes to download; 0 when it is in pacman's cache or installed.
    pub download: u64,
    /// Bytes it takes once installed.
    pub installed_size: u64,
    /// Seconds since the epoch.
    pub build_date: i64,
    pub packager: String,
    /// Installed on its own, not as what another package needs.
    pub explicit: bool,
}

/// One package a transaction changes. `old` is empty for a package it adds,
/// `new` for one it removes.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
pub struct Change {
    pub name: String,
    pub repo: String,
    pub old: String,
    pub new: String,
    /// Bytes to download for it.
    pub download: u64,
}

/// What a transaction would do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Plan {
    pub changes: Vec<Change>,
    /// Bytes to download in all.
    pub download: u64,
    /// How the installed size moves, in bytes.
    pub size_change: i64,
}

impl Plan {
    /// Whether two plans do the same thing, whatever is already downloaded.
    pub fn same_as(&self, other: &Plan) -> bool {
        let key = |plan: &Plan| {
            let mut changes: Vec<_> = plan
                .changes
                .iter()
                .map(|change| (change.name.clone(), change.old.clone(), change.new.clone()))
                .collect();
            changes.sort();
            changes
        };
        key(self) == key(other)
    }
}

/// The phone's boot images, as Phonewave's phonewave-boot reports them
/// (`phonewave-boot status --json`): a `device` left empty where it is not
/// installed, which hides Packages' device section.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Boot {
    /// The codename, roadstr.
    pub device: String,
    pub model: String,
    /// "_a" or "_b"; empty on a phone without slots.
    pub slot: String,
    /// The running kernel's release, `uname -r`.
    pub kernel: String,
    /// The day the running kernel was built, YYYY-MM-DD.
    pub built: String,
    /// "running" (Packages writes them), "bootloader" (only the
    /// bootloader's fastboot does), or empty while the phone is in no list
    /// it holds.
    pub writes: String,
    /// The bootloader's fastboot writes boot images: the way back from a
    /// kernel that never starts.
    pub bootloader: bool,
    /// When the list the phone holds was signed; empty before it checked.
    pub checked: String,
    /// The partition whose update has not proved itself yet, and its
    /// release.
    pub trial: String,
    pub trial_release: String,
    /// The partition whose update did not start three times, which the
    /// phone put back by itself, and its release; `restore_failed` when it
    /// had nothing sound to put back and kept the update.
    pub restored: String,
    pub restored_release: String,
    pub restore_failed: bool,
    pub parts: Vec<BootPart>,
}

/// One partition a boot update writes: "boot", the kernel, or "init_boot",
/// the early userspace every phone shares.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BootPart {
    pub name: String,
    /// The release it holds; empty when it is none of the list's.
    pub installed: String,
    /// The release of the image kept to go back to; empty when it was none
    /// of the list's.
    pub previous: String,
    /// An image other than the installed one is kept to go back to.
    pub kept: bool,
    /// The release newer than the installed one; empty when none is.
    pub update: String,
    /// Newest first.
    pub releases: Vec<BootRelease>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BootRelease {
    pub id: String,
    /// The day it was built, YYYY-MM-DD.
    pub date: String,
    /// The kernel release, or the init_boot's Phonewave commit.
    pub version: String,
    /// One line on what changed; may be empty.
    pub note: String,
    /// Bytes to download.
    pub download: u64,
}

impl Boot {
    pub fn part(&self, name: &str) -> Option<&BootPart> {
        self.parts.iter().find(|part| part.name == name)
    }

    /// The updates waiting, kernel first.
    pub fn updates(&self) -> impl Iterator<Item = &BootPart> {
        self.parts.iter().filter(|part| !part.update.is_empty())
    }
}

impl BootPart {
    pub fn release(&self, id: &str) -> Option<&BootRelease> {
        self.releases.iter().find(|release| release.id == id)
    }
}

/// What a transaction does: the three things pacman is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `pacman -Syu`.
    Upgrade,
    /// `pacman -Syu NAMES`: never an install without the upgrade, so the
    /// system is never partly upgraded.
    Install,
    /// `pacman -Rs NAMES`.
    Remove,
}

impl Kind {
    pub fn parse(kind: &str) -> Option<Kind> {
        match kind {
            "upgrade" => Some(Kind::Upgrade),
            "install" => Some(Kind::Install),
            "remove" => Some(Kind::Remove),
            _ => None,
        }
    }

    /// The name `Plan` and `Apply` take.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Upgrade => "upgrade",
            Kind::Install => "install",
            Kind::Remove => "remove",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(name: &str, old: &str, new: &str, download: u64) -> Change {
        Change {
            name: name.into(),
            repo: "extra".into(),
            old: old.into(),
            new: new.into(),
            download,
        }
    }

    #[test]
    fn plans_match_whatever_the_order_and_the_cache() {
        let a = Plan {
            changes: vec![change("a", "1", "2", 10), change("b", "", "1", 5)],
            download: 15,
            size_change: 3,
        };
        let b = Plan {
            changes: vec![change("b", "", "1", 0), change("a", "1", "2", 0)],
            download: 0,
            size_change: 3,
        };
        assert!(a.same_as(&b));
    }

    #[test]
    fn a_new_removal_is_a_different_plan() {
        let a = Plan {
            changes: vec![change("a", "1", "2", 0)],
            ..Plan::default()
        };
        let b = Plan {
            changes: vec![change("a", "1", "2", 0), change("c", "1", "", 0)],
            ..Plan::default()
        };
        assert!(!a.same_as(&b));
    }

    #[test]
    fn boot_status_reads_as_phonewave_boot_writes_it() {
        let text = r#"{"device":"nx809j","model":"Nubia RedMagic 11 Pro","slot":"_a",
            "kernel":"7.3.7-devices578-nx809j","built":"2026-12-20","writes":"running",
            "bootloader":false,"checked":"2026-12-20T18:00:00Z","trial":"","trial_release":"",
            "restored":"","restored_release":"","restore_failed":false,
            "parts":[{"name":"boot","installed":"boot-509","previous":"","kept":false,
            "update":"boot-578","releases":[{"id":"boot-578","date":"2026-12-20",
            "version":"7.3.7-devices578-nx809j","note":"","download":45982089}]}]}"#;
        let boot: Boot = serde_json::from_str(text).unwrap();
        assert_eq!(boot.updates().count(), 1);
        assert_eq!(
            boot.part("boot")
                .and_then(|part| part.release("boot-578"))
                .map(|r| r.download),
            Some(45982089)
        );
    }

    #[test]
    fn kinds_parse() {
        assert_eq!(Kind::parse("upgrade"), Some(Kind::Upgrade));
        assert_eq!(Kind::parse("install"), Some(Kind::Install));
        assert_eq!(Kind::parse("remove"), Some(Kind::Remove));
        assert_eq!(Kind::parse("sync"), None);
    }
}
