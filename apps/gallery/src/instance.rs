//! Gallery's own name on the session bus, `org.denialwm.Gallery`. The running
//! Gallery owns it; a second `gallery` raises its window instead of opening
//! another, opening the photo or folder it names if it names one.

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Gallery";
pub const PATH: &str = "/org/denialwm/Gallery";

/// What a start of `gallery` asks of the running one.
pub struct Open {
    /// An xdg-activation token to raise the window with; empty when there
    /// is none.
    pub token: String,
    /// Optional photo or folder path to open.
    pub path: Option<String>,
}

/// `org.denialwm.GalleryApp1` on Gallery's bus name.
pub struct Opener(pub Sender<Open>);

#[zbus::interface(name = "org.denialwm.GalleryApp1")]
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

    /// Raises the window and opens `path` (an image, video or folder).
    async fn open_path(&self, path: String, activation_token: String) {
        let _ = self
            .0
            .send(Open {
                token: activation_token,
                path: (!path.is_empty()).then_some(path),
            })
            .await;
    }
}

#[proxy(
    interface = "org.denialwm.GalleryApp1",
    default_service = "org.denialwm.Gallery",
    default_path = "/org/denialwm/Gallery"
)]
pub trait Instance {
    fn open(&self, activation_token: &str) -> zbus::Result<()>;
    fn open_path(&self, path: &str, activation_token: &str) -> zbus::Result<()>;
}
