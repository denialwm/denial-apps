//! What the session tells Camera: whether it is locked, logind's
//! `LockedHint` on the user's graphical session, which Denial keeps; and
//! that a newer Camera has started, which takes this one's place.

use futures_lite::StreamExt;
use zbus::Connection;
use zbus::fdo::{DBusProxy, RequestNameFlags};
use zbus::proxy;
use zbus::zvariant::OwnedObjectPath;

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
pub trait Manager {
    fn get_user(&self, uid: u32) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "org.freedesktop.login1.User",
    default_service = "org.freedesktop.login1"
)]
pub trait User {
    /// The user's graphical session: its id and object.
    #[zbus(property)]
    fn display(&self) -> zbus::Result<(String, OwnedObjectPath)>;
}

#[proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1"
)]
pub trait Session {
    #[zbus(property)]
    fn locked_hint(&self) -> zbus::Result<bool>;
}

/// The user's graphical session, on the system bus.
pub async fn graphical(bus: &Connection) -> zbus::Result<SessionProxy<'static>> {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let user = ManagerProxy::new(bus).await?.get_user(uid).await?;
    let user = UserProxy::builder(bus).path(user)?.build().await?;
    let (_, session) = user.display().await?;
    SessionProxy::builder(bus).path(session)?.build().await
}

/// Takes the app's name from a Camera already running and returns once a
/// newer one takes it from this one. Over the lock screen Denial starts a
/// Camera of its own whatever else runs; only the newest stays.
pub async fn replaced(name: &'static str) -> zbus::Result<()> {
    let bus = Connection::session().await?;
    let mut lost = DBusProxy::new(&bus).await?.receive_name_lost().await?;
    bus.request_name_with_flags(
        name,
        RequestNameFlags::AllowReplacement | RequestNameFlags::ReplaceExisting | RequestNameFlags::DoNotQueue,
    )
    .await?;
    while let Some(signal) = lost.next().await {
        if signal.args()?.name() == name {
            return Ok(());
        }
    }
    // The bus went away, not the name.
    Err(zbus::Error::Failure("the session bus closed".into()))
}
