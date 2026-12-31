//! Files' session-bus services: `org.denialwm.Files` (single-instance
//! activation so a second `files` raises the running window) and
//! `org.freedesktop.FileManager1` (so browsers, portals and other apps can
//! reveal and focus a file or folder in Files).

use std::path::PathBuf;

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Files";
pub const PATH: &str = "/org/denialwm/Files";
pub const FILE_MANAGER_NAME: &str = "org.freedesktop.FileManager1";
pub const FILE_MANAGER_PATH: &str = "/org/freedesktop/FileManager1";

/// What another process asks Files to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenKind {
    /// Just raise the window without changing folders.
    Activate,
    /// Open a folder, or open a file's parent folder with the file focused.
    OpenPath(PathBuf),
    /// Open the given folder(s) (`FileManager1.ShowFolders`).
    ShowFolders(Vec<PathBuf>),
    /// Open the parent folder and focus/select the item(s), even directories
    /// (`FileManager1.ShowItems`).
    ShowItems(Vec<PathBuf>),
    /// Same as `ShowItems` and open the properties inspector
    /// (`FileManager1.ShowItemProperties`).
    ShowItemProperties(Vec<PathBuf>),
}

/// What a start of `files` or a `FileManager1` call asks of the running window.
pub struct Open {
    /// An xdg-activation token or startup ID to raise the window with; empty
    /// when there is none.
    pub token: String,
    pub kind: OpenKind,
}

/// `org.denialwm.FilesApp1` on Files' bus name; it passes on the activation
/// token to raise the window with.
pub struct Opener(pub Sender<Open>);

#[zbus::interface(name = "org.denialwm.FilesApp1")]
impl Opener {
    async fn open(&self, activation_token: String) {
        let _ = self
            .0
            .send(Open {
                token: activation_token,
                kind: OpenKind::Activate,
            })
            .await;
    }

    /// Raises the window at `path`.
    async fn open_path(&self, path: String, activation_token: String) {
        let kind = if path.is_empty() {
            OpenKind::Activate
        } else {
            OpenKind::OpenPath(crate::model::decode_file_uri(&path))
        };
        let _ = self
            .0
            .send(Open {
                token: activation_token,
                kind,
            })
            .await;
    }
}

/// Standard FreeDesktop `org.freedesktop.FileManager1` service so other apps
/// and `xdg-desktop-portal` (`OpenURI.OpenDirectory`) can open Files with a
/// specific file or directory focused.
pub struct FileManager1(pub Sender<Open>);

fn decode_uris(uris: Vec<String>) -> Vec<PathBuf> {
    uris.into_iter()
        .filter(|uri| !uri.is_empty())
        .map(|uri| crate::model::decode_file_uri(&uri))
        .collect()
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManager1 {
    async fn show_folders(&self, uris: Vec<String>, startup_id: String) {
        let paths = decode_uris(uris);
        let kind = if paths.is_empty() {
            OpenKind::Activate
        } else {
            OpenKind::ShowFolders(paths)
        };
        let _ = self
            .0
            .send(Open {
                token: startup_id,
                kind,
            })
            .await;
    }

    async fn show_items(&self, uris: Vec<String>, startup_id: String) {
        let paths = decode_uris(uris);
        let kind = if paths.is_empty() {
            OpenKind::Activate
        } else {
            OpenKind::ShowItems(paths)
        };
        let _ = self
            .0
            .send(Open {
                token: startup_id,
                kind,
            })
            .await;
    }

    async fn show_item_properties(&self, uris: Vec<String>, startup_id: String) {
        let paths = decode_uris(uris);
        let kind = if paths.is_empty() {
            OpenKind::Activate
        } else {
            OpenKind::ShowItemProperties(paths)
        };
        let _ = self
            .0
            .send(Open {
                token: startup_id,
                kind,
            })
            .await;
    }
}

#[proxy(
    interface = "org.denialwm.FilesApp1",
    default_service = "org.denialwm.Files",
    default_path = "/org/denialwm/Files"
)]
pub trait Instance {
    fn open(&self, activation_token: &str) -> zbus::Result<()>;
    fn open_path(&self, path: &str, activation_token: &str) -> zbus::Result<()>;
}
