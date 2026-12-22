//! Browser' own name on the session bus, `org.denialwm.Browser`. The running
//! Browser owns it; a second `browser` raises its window instead of opening
//! another.

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Browser";
pub const PATH: &str = "/org/denialwm/Browser";

/// `org.denialwm.Browser1` on Browser' bus name; it passes on the
/// activation token to raise the window with.
pub struct Opener(pub Sender<String>);

#[zbus::interface(name = "org.denialwm.Browser1")]
impl Opener {
    /// Fails while the app is quitting.
    async fn open(&self, activation_token: String) -> zbus::fdo::Result<()> {
        self.0
            .send(activation_token)
            .await
            .map_err(|_| zbus::fdo::Error::Failed("quitting".into()))
    }
}

#[proxy(
    interface = "org.denialwm.Browser1",
    default_service = "org.denialwm.Browser",
    default_path = "/org/denialwm/Browser"
)]
pub trait Instance {
    /// Raises the window with `activation_token` (an xdg-activation token;
    /// empty when there is none).
    fn open(&self, activation_token: &str) -> zbus::Result<()>;
}
