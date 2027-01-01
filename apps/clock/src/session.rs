//! Follows `systemd-logind`'s `LockedHint` for the user's graphical session.
//! When locked, Clock shows only the full-screen ringing screen and refuses to
//! navigate into alarms or world clocks behind the lock screen.

use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, proxy};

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

pub async fn graphical(bus: &Connection) -> zbus::Result<SessionProxy<'static>> {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let user_path = ManagerProxy::new(bus).await?.get_user(uid).await?;
    let user = UserProxy::builder(bus).path(user_path)?.build().await?;
    let (_, session_path) = user.display().await?;
    SessionProxy::builder(bus).path(session_path)?.build().await
}
