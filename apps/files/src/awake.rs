//! Keeps the system from sleeping while files are copied, moved or deleted. A
//! phone sleeps soon after its screen goes dark.

use zbus::Connection;
use zbus::zvariant::OwnedFd;

/// logind's block on sleep, for as long as it is kept; None without logind.
pub async fn hold() -> Option<OwnedFd> {
    let bus = Connection::system().await.ok()?;
    bus.call_method(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1",
        Some("org.freedesktop.login1.Manager"),
        "Inhibit",
        &("sleep", "Denial Files", "Working on files", "block"),
    )
    .await
    .map_err(|error| eprintln!("files: no sleep inhibitor: {error}"))
    .ok()?
    .body()
    .deserialize()
    .ok()
}
