//! Packages' own name on the session bus, `org.denialwm.Packages`. The running
//! Packages owns it; a second `packages` raises its window instead of opening
//! another. Its interface is not the service's `org.denialwm.Packages1`.

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Packages";
pub const PATH: &str = "/org/denialwm/Packages";

/// `org.denialwm.PackagesApp1` on Packages' bus name; it passes on the
/// activation token to raise the window with.
pub struct Opener(pub Sender<String>);

#[zbus::interface(name = "org.denialwm.PackagesApp1")]
impl Opener {
    async fn open(&self, activation_token: String) {
        // Closed only once the app is quitting.
        let _ = self.0.send(activation_token).await;
    }
}

#[proxy(
    interface = "org.denialwm.PackagesApp1",
    default_service = "org.denialwm.Packages",
    default_path = "/org/denialwm/Packages"
)]
pub trait Instance {
    /// Raises the window with `activation_token` (an xdg-activation token;
    /// empty when there is none).
    fn open(&self, activation_token: &str) -> zbus::Result<()>;
}
