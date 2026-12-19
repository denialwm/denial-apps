//! Packages' own name on the session bus, `org.denialwm.Packages`. The running
//! Packages owns it; a second `packages` raises its window instead of opening
//! another, on the package it names if it names one. Its interface is not
//! the service's `org.denialwm.Packages1`.

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Packages";
pub const PATH: &str = "/org/denialwm/Packages";

/// What a start of `packages` asks of the running one.
pub struct Open {
    /// An xdg-activation token to raise the window with; empty when there
    /// is none.
    pub token: String,
    /// The package whose page to show.
    pub package: Option<String>,
}

/// `org.denialwm.PackagesApp1` on Packages' bus name; it passes on the
/// activation token to raise the window with.
pub struct Opener(pub Sender<Open>);

#[zbus::interface(name = "org.denialwm.PackagesApp1")]
impl Opener {
    async fn open(&self, activation_token: String) {
        // Closed only once the app is quitting.
        let _ = self
            .0
            .send(Open {
                token: activation_token,
                package: None,
            })
            .await;
    }

    /// Raises the window on `package`'s page.
    async fn open_package(&self, package: String, activation_token: String) {
        let _ = self
            .0
            .send(Open {
                token: activation_token,
                package: Some(package),
            })
            .await;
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
    /// Raises the window on `package`'s page.
    fn open_package(&self, package: &str, activation_token: &str) -> zbus::Result<()>;
}
