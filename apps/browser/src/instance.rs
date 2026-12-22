//! Browser' own name on the session bus, `org.denialwm.Browser`. The running
//! Browser owns it; a second `browser` raises its window instead of opening
//! another.

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Browser";
pub const PATH: &str = "/org/denialwm/Browser";

/// What a second start of the browser wants of the running one.
#[derive(Clone, Default)]
pub struct Request {
    /// To raise the window with; empty when there is none.
    pub token: String,
    /// What it opens; empty when it only shows the window.
    pub address: String,
}

/// `org.denialwm.Browser1` on Browser' bus name; it passes on each request.
pub struct Opener(pub Sender<Request>);

#[zbus::interface(name = "org.denialwm.Browser1")]
impl Opener {
    /// Fails while the app is quitting.
    async fn open(&self, activation_token: String, address: String) -> zbus::fdo::Result<()> {
        let request = Request {
            token: activation_token,
            address,
        };
        self.0
            .send(request)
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
    /// empty when there is none), and opens `address` in a new tab unless it
    /// is empty.
    fn open(&self, activation_token: &str, address: &str) -> zbus::Result<()>;
}
