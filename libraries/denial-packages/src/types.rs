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
    fn kinds_parse() {
        assert_eq!(Kind::parse("upgrade"), Some(Kind::Upgrade));
        assert_eq!(Kind::parse("install"), Some(Kind::Install));
        assert_eq!(Kind::parse("remove"), Some(Kind::Remove));
        assert_eq!(Kind::parse("sync"), None);
    }
}
