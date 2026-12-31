//! Keeps the screen awake while the camera viewfinder or video recording is
//! active.
//!
//! Acquires both:
//! 1. `org.freedesktop.login1.Manager.Inhibit("idle", ...)` on the system bus
//!    (released automatically when its `OwnedFd` closes on drop).
//! 2. `org.freedesktop.ScreenSaver.Inhibit(...)` on a dedicated session bus
//!    connection (which `denial-portal` and standard desktops serve; released
//!    automatically when the dedicated connection drops or via `release()`).

use zbus::Connection;
use zbus::zvariant::OwnedFd;

const APP_NAME: &str = "Denial Camera";
const DEFAULT_REASON: &str = "Camera viewfinder active";

struct ScreenSaverHold {
    bus: Connection,
    cookie: u32,
}

/// An active idle / screen-blank wake lock. Dropping it releases all acquired
/// inhibitors cleanly without blocking the caller.
pub struct WakeLock {
    _logind_fd: Option<OwnedFd>,
    screensaver: Option<ScreenSaverHold>,
}

impl WakeLock {
    /// Acquires an idle wake lock with the default viewfinder reason. Returns
    /// `None` only if neither `login1` nor `ScreenSaver` is reachable.
    pub async fn acquire() -> Option<Self> {
        Self::acquire_with_reason(DEFAULT_REASON).await
    }

    /// Acquires an idle wake lock with a custom reason string.
    pub async fn acquire_with_reason(reason: &str) -> Option<Self> {
        let logind_fd = acquire_logind(reason).await;
        let screensaver = acquire_screensaver(reason).await;
        if logind_fd.is_none() && screensaver.is_none() {
            return None;
        }
        Some(Self {
            _logind_fd: logind_fd,
            screensaver,
        })
    }

    /// Explicitly calls `ScreenSaver.UnInhibit` and closes all inhibitors.
    /// Dropping `WakeLock` without awaiting `release()` also releases both
    /// inhibitors automatically (closing the logind pipe FD and disconnecting
    /// the dedicated session bus client).
    pub async fn release(mut self) {
        if let Some(hold) = self.screensaver.take() {
            let _ = hold
                .bus
                .call_method(
                    Some("org.freedesktop.ScreenSaver"),
                    "/org/freedesktop/ScreenSaver",
                    Some("org.freedesktop.ScreenSaver"),
                    "UnInhibit",
                    &(hold.cookie,),
                )
                .await;
        }
    }
}

async fn acquire_logind(reason: &str) -> Option<OwnedFd> {
    let bus = Connection::system().await.ok()?;
    let reply = bus
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "Inhibit",
            &("idle", APP_NAME, reason, "block"),
        )
        .await
        .ok()?;
    reply.body().deserialize::<OwnedFd>().ok()
}

async fn acquire_screensaver(reason: &str) -> Option<ScreenSaverHold> {
    let bus = Connection::session().await.ok()?;
    let reply = bus
        .call_method(
            Some("org.freedesktop.ScreenSaver"),
            "/org/freedesktop/ScreenSaver",
            Some("org.freedesktop.ScreenSaver"),
            "Inhibit",
            &(APP_NAME, reason),
        )
        .await
        .ok()?;
    let cookie = reply.body().deserialize::<u32>().ok()?;
    Some(ScreenSaverHold { bus, cookie })
}
