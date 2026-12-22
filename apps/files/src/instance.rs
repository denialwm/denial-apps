//! Files' own name on the session bus, `org.denialwm.Files`. The running
//! Files owns it; a second `files` raises its window instead of opening
//! another, at the path it names if it names one (unless `--new-window` is
//! passed).

use std::path::PathBuf;

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Files";
pub const PATH: &str = "/org/denialwm/Files";

/// What a start of `files` asks of the running one.
pub struct Open {
    /// An xdg-activation token to raise the window with; empty when there
    /// is none.
    pub token: String,
    /// The folder or file to show.
    pub path: Option<PathBuf>,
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
                path: None,
            })
            .await;
    }

    /// Raises the window at `path`.
    async fn open_path(&self, path: String, activation_token: String) {
        let _ = self
            .0
            .send(Open {
                token: activation_token,
                path: (!path.is_empty()).then(|| crate::model::decode_file_uri(&path)),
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
