//! What the store's screens show, worked out once when the catalog, the
//! installed packages or the updates change, never while drawing
//! (denial-apps AGENTS.md, "Render builds, it never computes").

use denial_packages::{Change, Found, OURS, Plan};

use crate::catalog::{App, Catalog};

/// Apps on a category's card in Discover.
pub const CARD_FACES: usize = 3;

/// A shelf of Discover: its title, its card's color, the catalog
/// categories it takes, and the apps it leads with, by package, before the
/// rest by name.
pub struct ShelfKind {
    pub title: &'static str,
    color: u32,
    categories: &'static [&'static str],
    leads: &'static [&'static str],
}

impl ShelfKind {
    /// Whether the shelf takes apps of `category`.
    pub fn has(&self, category: &str) -> bool {
        self.categories.contains(&category)
    }
}

/// Discover's shelves, in order. An app is on the first shelf whose
/// categories it has.
pub const SHELVES: [ShelfKind; 7] = [
    ShelfKind {
        title: "Create",
        color: 0xD4537E,
        categories: &["Graphics", "2DGraphics", "3DGraphics", "Photography"],
        leads: &["krita", "gimp", "inkscape", "blender", "darktable", "pinta"],
    },
    ShelfKind {
        title: "Watch and listen",
        color: 0xD85A30,
        categories: &["AudioVideo", "Audio", "Video", "Player"],
        leads: &[
            "vlc",
            "mpv",
            "celluloid",
            "amberol",
            "shortwave",
            "kdenlive",
            "audacity",
            "obs-studio",
        ],
    },
    ShelfKind {
        title: "Play",
        color: 0x639922,
        categories: &["Game"],
        leads: &["supertuxkart", "luanti", "0ad", "xonotic", "endless-sky"],
    },
    ShelfKind {
        title: "Talk",
        color: 0x378ADD,
        categories: &[
            "InstantMessaging",
            "Chat",
            "Email",
            "Telephony",
            "VideoConference",
        ],
        leads: &[
            "signal-desktop",
            "telegram-desktop",
            "fractal",
            "thunderbird",
            "tuba",
            "dino",
        ],
    },
    ShelfKind {
        title: "Work",
        color: 0x7F77DD,
        categories: &["Office"],
        leads: &["libreoffice-fresh", "foliate", "papers", "apostrophe"],
    },
    ShelfKind {
        title: "Code",
        color: 0x1D9E75,
        categories: &["Development"],
        leads: &["code", "godot", "kate", "gnome-builder", "zed"],
    },
    ShelfKind {
        title: "Tools",
        color: 0xBA7517,
        categories: &["Utility", "System", "Network"],
        leads: &[
            "keepassxc",
            "firefox",
            "chromium",
            "kitty",
            "transmission-gtk",
        ],
    },
];

/// Apps that can be the pick of the week, one a week in turn; a pick the
/// catalog or the repositories lack passes to the next.
pub const PICKS: [&str; 16] = [
    "foliate",
    "krita",
    "amberol",
    "fractal",
    "keepassxc",
    "blender",
    "shortwave",
    "godot",
    "tuba",
    "inkscape",
    "supertuxkart",
    "celluloid",
    "apostrophe",
    "darktable",
    "kdenlive",
    "thunderbird",
];

/// Apps most people want, in the order Discover's Essentials offers them:
/// the first few this system lacks.
pub const ESSENTIALS: [&str; 11] = [
    "firefox",
    "signal-desktop",
    "vlc",
    "keepassxc",
    "thunderbird",
    "krita",
    "telegram-desktop",
    "foliate",
    "amberol",
    "shortwave",
    "supertuxkart",
];

/// Apps Essentials shows.
pub const ESSENTIALS_SHOWN: usize = 4;

/// Essentials: the apps of `ESSENTIALS` the catalog has with an icon, those
/// not `installed` first.
pub fn essentials(catalog: &Catalog, installed: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut apps: Vec<&str> = ESSENTIALS
        .iter()
        .copied()
        .filter(|package| catalog.app(package).is_some_and(|app| app.icon.is_some()))
        .collect();
    apps.sort_by_key(|package| installed(package));
    apps.into_iter()
        .take(ESSENTIALS_SHOWN)
        .map(str::to_owned)
        .collect()
}

/// Where the `denial-featured` package puts the list of the apps Discover
/// features.
const FEATURED: &str = "/usr/share/denial-packages/featured";

/// The packages of the featured apps, in the order shown; none without the
/// list.
pub fn read_featured() -> Vec<String> {
    std::fs::read_to_string(FEATURED)
        .map(|list| parse_featured(&list))
        .unwrap_or_default()
}

/// One package a line; `#` starts a comment.
fn parse_featured(list: &str) -> Vec<String> {
    list.lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .filter(|package| !package.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The `listed` apps the catalog has with an icon and that were `found` in
/// the repositories or installed, in the list's order.
pub fn featured(catalog: &Catalog, listed: &[String], found: &[Found]) -> Vec<String> {
    listed
        .iter()
        .filter(|package| catalog.app(package).is_some_and(|app| app.icon.is_some()))
        .filter(|package| found.iter().any(|found| &found.name == *package))
        .cloned()
        .collect()
}

/// A shelf as Discover shows it.
pub struct Shelf {
    pub title: &'static str,
    /// Its card's color, as `0xRRGGBB`.
    pub color: u32,
    /// Its apps by package: the leads, then those with an icon by name,
    /// then the rest by name.
    pub apps: Vec<String>,
}

/// The shelves the catalog fills, empty ones left out.
pub fn shelves(catalog: &Catalog) -> Vec<Shelf> {
    let mut placed: Vec<Vec<&App>> = SHELVES.iter().map(|_| Vec::new()).collect();
    for app in catalog.apps() {
        let shelf = SHELVES
            .iter()
            .position(|shelf| app.categories.iter().any(|category| shelf.has(category)));
        if let Some(shelf) = shelf {
            placed[shelf].push(app);
        }
    }
    SHELVES
        .iter()
        .zip(placed)
        .filter(|(_, apps)| !apps.is_empty())
        .map(|(kind, mut apps)| {
            apps.sort_by_cached_key(|app| {
                let lead = kind.leads.iter().position(|lead| *lead == app.package);
                (
                    lead.unwrap_or(usize::MAX),
                    app.icon.is_none(),
                    app.name.to_lowercase(),
                )
            });
            Shelf {
                title: kind.title,
                color: kind.color,
                apps: apps.into_iter().map(|app| app.package.clone()).collect(),
            }
        })
        .collect()
}

/// The picks to try this `week` (weeks since the epoch), in order: the
/// week's own first, and only apps the catalog has with an icon.
pub fn picks(catalog: &Catalog, week: u64) -> Vec<&'static str> {
    let start = (week % PICKS.len() as u64) as usize;
    PICKS[start..]
        .iter()
        .chain(&PICKS[..start])
        .copied()
        .filter(|package| catalog.app(package).is_some_and(|app| app.icon.is_some()))
        .collect()
}

/// Weeks since the epoch, now.
pub fn this_week() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs() / (7 * 24 * 3600))
        .unwrap_or(0)
}

/// What an app is, in a word or two: its most telling category. Narrow
/// categories come before the broad ones that hold them.
const KINDS: [(&str, &str); 40] = [
    ("WebBrowser", "Web browser"),
    ("Email", "Email"),
    ("InstantMessaging", "Messaging"),
    ("Chat", "Chat"),
    ("VideoConference", "Video calls"),
    ("Telephony", "Calls"),
    ("TerminalEmulator", "Terminal"),
    ("TextEditor", "Text editor"),
    ("IDE", "Code editor"),
    ("Photography", "Photos"),
    ("RasterGraphics", "Painting"),
    ("VectorGraphics", "Drawing"),
    ("3DGraphics", "3D"),
    ("Viewer", "Viewer"),
    ("Music", "Music"),
    ("Recorder", "Recorder"),
    ("AudioVideoEditing", "Media editor"),
    ("Player", "Player"),
    ("Video", "Video"),
    ("Audio", "Audio"),
    ("WordProcessor", "Writing"),
    ("Spreadsheet", "Spreadsheets"),
    ("Presentation", "Slides"),
    ("Finance", "Money"),
    ("Calendar", "Calendar"),
    ("ContactManagement", "Contacts"),
    ("Security", "Security"),
    ("FileTransfer", "Downloads"),
    ("P2P", "Sharing"),
    ("FileManager", "Files"),
    ("Archiving", "Archives"),
    ("Monitor", "System monitor"),
    ("ActionGame", "Action game"),
    ("AdventureGame", "Adventure game"),
    ("ArcadeGame", "Arcade game"),
    ("BoardGame", "Board game"),
    ("LogicGame", "Puzzle game"),
    ("StrategyGame", "Strategy game"),
    ("Simulation", "Simulation"),
    ("Education", "Learning"),
];

/// What an app is, in a word or two, when the catalog says.
pub fn kind_of(app: &App) -> Option<&'static str> {
    KINDS
        .iter()
        .find(|(category, _)| app.categories.iter().any(|c| c == category))
        .map(|(_, kind)| *kind)
}

/// What people call a package: its app's name, else the package's.
pub fn name_of(catalog: &Catalog, package: &str) -> String {
    catalog
        .app(package)
        .map(|app| app.name.clone())
        .unwrap_or_else(|| package.to_owned())
}

/// The installed packages split into apps and the rest, each by name.
pub fn installed(catalog: &Catalog, installed: &[Found]) -> (Vec<Found>, Vec<Found>) {
    let (mut apps, mut others): (Vec<Found>, Vec<Found>) = installed
        .iter()
        .cloned()
        .partition(|found| catalog.app(&found.name).is_some());
    apps.sort_by_cached_key(|found| name_of(catalog, &found.name).to_lowercase());
    others.sort_by(|a, b| a.name.cmp(&b.name));
    (apps, others)
}

/// The groups of an upgrade, as indices into its changes: Denial's own
/// repositories, apps, and everything else.
#[derive(Debug, Default, PartialEq)]
pub struct UpdateGroups {
    pub denial: Vec<usize>,
    pub apps: Vec<usize>,
    pub system: Vec<usize>,
}

impl UpdateGroups {
    pub fn of(catalog: &Catalog, plan: &Plan) -> Self {
        let mut groups = UpdateGroups::default();
        for (ix, change) in plan.changes.iter().enumerate() {
            if OURS.contains(&change.repo.as_str()) {
                groups.denial.push(ix);
            } else if catalog.app(&change.name).is_some() {
                groups.apps.push(ix);
            } else {
                groups.system.push(ix);
            }
        }
        // Denial and Droidloom lead their group; the rest by name.
        groups.denial.sort_by_key(|&ix| {
            let name = &plan.changes[ix].name;
            let lead = PRODUCTS.iter().position(|(package, _)| package == name);
            (lead.unwrap_or(usize::MAX), name.clone())
        });
        groups
            .apps
            .sort_by_cached_key(|&ix| name_of(catalog, &plan.changes[ix].name).to_lowercase());
        groups
    }
}

/// Denial's products among its packages, by their names.
const PRODUCTS: [(&str, &str); 2] = [("denial", "Denial"), ("droidloom", "Droidloom")];

/// Whether a change takes effect only after Denial or the phone restarts.
pub fn restart_after(change: &Change) -> bool {
    change.name == "denial"
        || change.name.starts_with("denial-flutter")
        || change.name.starts_with("linux")
}

/// A version as people read it: no epoch, no package release.
pub fn short_version(version: &str) -> &str {
    let version = version.split_once(':').map_or(version, |(_, rest)| rest);
    version
        .rsplit_once('-')
        .map_or(version, |(upstream, _)| upstream)
}

/// The name of one of Denial's packages: Denial and Droidloom by their
/// names, an app by its own, the rest as packages.
pub fn ours_name(catalog: &Catalog, package: &str) -> String {
    match PRODUCTS.iter().find(|(name, _)| *name == package) {
        Some((_, product)) => (*product).to_owned(),
        None => name_of(catalog, package),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(package: &str, name: &str, categories: &[&str], icon: bool) -> App {
        App {
            package: package.into(),
            name: name.into(),
            categories: categories.iter().map(|c| c.to_string()).collect(),
            icon: icon.then(|| format!("/icons/{package}.png").into()),
            ..App::default()
        }
    }

    fn catalog() -> Catalog {
        Catalog::from_apps(vec![
            app("zim", "Zim", &["Office"], true),
            app("abiword", "AbiWord", &["Office"], false),
            app("foliate", "Foliate", &["Office"], true),
            app("gimp", "GIMP", &["Graphics", "Office"], true),
            app("supertuxkart", "SuperTuxKart", &["Game"], true),
        ])
    }

    #[test]
    fn shelves_lead_then_icons_then_names() {
        let shelves = shelves(&catalog());
        let titles: Vec<&str> = shelves.iter().map(|shelf| shelf.title).collect();
        assert_eq!(titles, ["Create", "Play", "Work"]);
        // GIMP is on Create only, the first shelf it fits.
        assert_eq!(shelves[2].apps, ["foliate", "zim", "abiword"]);
    }

    #[test]
    fn essentials_offer_what_is_missing_first() {
        let catalog = Catalog::from_apps(vec![
            app("firefox", "Firefox", &["Network"], true),
            app("vlc", "VLC", &["Video"], true),
            app("krita", "Krita", &["Graphics"], false),
            app("foliate", "Foliate", &["Office"], true),
        ]);
        let installed = |package: &str| package == "firefox";
        assert_eq!(
            essentials(&catalog, &installed),
            ["vlc", "foliate", "firefox"]
        );
    }

    #[test]
    fn featured_shows_what_can_be_installed() {
        let listed = parse_featured("# Ours to choose.\n\nzim # notes\ngimp\nabiword\nfoliate\n");
        assert_eq!(listed, ["zim", "gimp", "abiword", "foliate"]);
        let found = |name: &str| Found {
            name: name.into(),
            ..Found::default()
        };
        // GIMP is in no repository, AbiWord has no icon.
        assert_eq!(
            featured(
                &catalog(),
                &listed,
                &[found("foliate"), found("abiword"), found("zim")]
            ),
            ["zim", "foliate"]
        );
    }

    #[test]
    fn kinds_take_the_narrowest() {
        let player = app("vlc", "VLC", &["AudioVideo", "Video", "Player"], true);
        assert_eq!(kind_of(&player), Some("Player"));
        let office = app("zim", "Zim", &["Office"], true);
        assert_eq!(kind_of(&office), None);
    }

    #[test]
    fn picks_turn_weekly_and_skip_what_is_missing() {
        let catalog = catalog();
        assert_eq!(picks(&catalog, 0), ["foliate", "supertuxkart"]);
        assert_eq!(picks(&catalog, 1), ["supertuxkart", "foliate"]);
    }

    #[test]
    fn updates_fall_into_groups() {
        let change = |name: &str, repo: &str| Change {
            name: name.into(),
            repo: repo.into(),
            old: "1".into(),
            new: "2".into(),
            download: 0,
        };
        let plan = Plan {
            changes: vec![
                change("zim", "extra"),
                change("glibc", "core"),
                change("denial", "denial"),
                change("foliate", "extra"),
                change("braun", "denial-phone"),
                change("droidloom", "droidloom"),
            ],
            ..Plan::default()
        };
        let groups = UpdateGroups::of(&catalog(), &plan);
        assert_eq!(
            groups,
            UpdateGroups {
                denial: vec![2, 5, 4],
                apps: vec![3, 0],
                system: vec![1],
            }
        );
    }

    #[test]
    fn versions_read_short() {
        assert_eq!(short_version("146.0-1"), "146.0");
        assert_eq!(short_version("1:2.3.4-2"), "2.3.4");
        assert_eq!(short_version("63"), "63");
        assert_eq!(ours_name(&catalog(), "droidloom"), "Droidloom");
        assert_eq!(ours_name(&catalog(), "braun"), "braun");
    }
}
