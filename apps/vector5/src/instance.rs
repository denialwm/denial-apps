//! Vector5's own name on the session bus, `org.denialwm.Vector5`. The running
//! Vector5 owns it; a second `vector5` raises its window instead of opening
//! another.

use async_channel::Sender;
use zbus::proxy;

pub const NAME: &str = "org.denialwm.Vector5";
pub const PATH: &str = "/org/denialwm/Vector5";
/// Its bus name before it was called Vector5.
pub const OLD_NAME: &str = "org.denialwm.Browser";

/// What a second start of the browser wants of the running one.
#[derive(Clone, Default)]
pub struct Request {
    /// To raise the window with; empty when there is none.
    pub token: String,
    /// What it opens; empty when it only shows the window.
    pub address: String,
}

/// `org.denialwm.Vector5.Instance1` on Vector5's bus name; it passes on each request.
pub struct Opener(pub Sender<Request>);

#[zbus::interface(name = "org.denialwm.Vector5.Instance1")]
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
    interface = "org.denialwm.Vector5.Instance1",
    default_service = "org.denialwm.Vector5",
    default_path = "/org/denialwm/Vector5"
)]
pub trait Instance {
    /// Raises the window with `activation_token` (an xdg-activation token;
    /// empty when there is none), and opens `address` in a new tab unless it
    /// is empty.
    fn open(&self, activation_token: &str, address: &str) -> zbus::Result<()>;
}
